"""Lets connected houses reach the Fleet Assistant Chat app on Home Assistant's own address.

The app opens no port. This passes requests for exactly the paths that two Matrix servers need, and
the app's own few calls, on to it, and nothing else. It makes no decisions about access: Matrix
requests are signed by the sender, and the app checks every request itself.
"""

from __future__ import annotations

import asyncio
import logging
import re

import aiohttp
from aiohttp import web
from yarl import URL

from homeassistant.components.hassio import SupervisorError, get_supervisor_client
from homeassistant.components.http import HomeAssistantView
from homeassistant.config_entries import ConfigEntry
from homeassistant.core import HomeAssistant
from homeassistant.exceptions import ConfigEntryNotReady
from homeassistant.helpers.aiohttp_client import async_get_clientsession
from homeassistant.helpers.hassio import is_hassio

from .const import DOMAIN, PORT

_LOGGER = logging.getLogger(__name__)

# The app's own calls between two houses.
_OWN = {"GET": re.compile(r"hello|people"), "POST": re.compile(r"pair|confirm|knows|goodbye")}
# What two Matrix servers need for text in channels. No files, no public lists. Checked against the
# path as it was sent, because the signature covers it and it is passed on unchanged.
_ID = r"[A-Za-z0-9%$!@:._~=+-]+"
_MATRIX = {
    "GET": re.compile(
        rf"/_matrix/key/v2/server|/_matrix/federation/v1/(version|(state|state_ids|event_auth|"
        rf"backfill|event|make_join|make_leave|user/devices|query/profile)(/{_ID}){{0,2}})"
    ),
    "POST": re.compile(
        rf"/_matrix/federation/v1/(get_missing_events/{_ID}|user/keys/(query|claim))"
    ),
    "PUT": re.compile(
        rf"/_matrix/federation/v[12]/(send/{_ID}|(invite|send_join|send_leave)/{_ID}/{_ID})"
    ),
}
_REQUEST_HEADERS = ("Authorization", "Content-Type", "X-Fac-Access")
_MAX_BODY = 4 * 1024 * 1024
_MAX_AT_ONCE = 32
_TIMEOUT = aiohttp.ClientTimeout(total=130, connect=10)


async def async_find_app(hass: HomeAssistant) -> str | None:
    """Ask the Supervisor for the app's address on the internal network."""
    # The slug starts with "local" or a checksum of the repository it was installed from.
    for app in await get_supervisor_client(hass).addons.list():
        if app.slug.endswith(f"_{DOMAIN}"):
            return _hostname(app.slug)
    return None


def _hostname(slug: str) -> str:
    return slug.replace("_", "-")


async def async_setup_entry(hass: HomeAssistant, entry: ConfigEntry) -> bool:
    """Find the app and open the way to it."""
    if not is_hassio(hass):
        raise ConfigEntryNotReady("This needs Home Assistant OS")
    try:
        host = await async_find_app(hass)
    except SupervisorError as err:
        raise ConfigEntryNotReady("The Supervisor did not answer") from err
    if host is None:
        raise ConfigEntryNotReady("The Fleet Assistant Chat app is not installed")
    # A view cannot be removed again, so it stays and answers 503 while there is no address.
    first = DOMAIN not in hass.data
    hass.data[DOMAIN] = host
    if first:
        slots = asyncio.Semaphore(_MAX_AT_ONCE)
        hass.http.register_view(OwnView(slots))
        hass.http.register_view(MatrixView(slots))
    return True


async def async_unload_entry(hass: HomeAssistant, entry: ConfigEntry) -> bool:
    """Close the way in."""
    hass.data[DOMAIN] = None
    return True


class PassOnView(HomeAssistantView):
    """Passes requests on to the app."""

    # The other house has no user here. The app checks its access.
    requires_auth = False
    cors_allowed = False

    def __init__(self, slots: asyncio.Semaphore) -> None:
        """Share the number that may be served at once."""
        self._slots = slots

    async def _pass_on(self, request: web.Request, path: str) -> web.StreamResponse:
        hass = request.app["hass"]
        # 503 and not 404 when the app is away: a shared proxy may take many 404s for an attack
        # and shut the other house out.
        if (host := hass.data.get(DOMAIN)) is None or self._slots.locked():
            return web.Response(status=503)
        # Known in advance, so nobody can keep on sending.
        size = request.content_length or 0
        if size > _MAX_BODY or "Transfer-Encoding" in request.headers:
            return web.Response(status=413)
        async with self._slots:
            return await self._exchange(hass, request, host, path, size)

    async def _exchange(
        self, hass: HomeAssistant, request: web.Request, host: str, path: str, size: int
    ) -> web.StreamResponse:
        headers = {h: request.headers[h] for h in _REQUEST_HEADERS if h in request.headers}
        headers["Content-Length"] = str(size)
        response: web.StreamResponse | None = None
        try:
            async with async_get_clientsession(hass).request(
                request.method,
                URL(f"http://{host}:{PORT}{path}", encoded=True),
                headers=headers,
                data=request.content if size else None,
                timeout=_TIMEOUT,
                allow_redirects=False,
            ) as answer:
                response = web.StreamResponse(status=answer.status)
                response.content_type = "application/json"
                response.headers["Cache-Control"] = "no-store"
                await response.prepare(request)
                async for data in answer.content.iter_chunked(65536):
                    await response.write(data)
                await response.write_eof()
                return response
        except (aiohttp.ClientError, TimeoutError, ConnectionError) as err:
            if response is not None and response.prepared:
                raise  # Half an answer is sent. Break off, so the other side sees it.
            _LOGGER.debug("The app did not answer: %s", err)
            return web.Response(status=503)


class OwnView(PassOnView):
    """Connecting two houses, and the list of people to invite."""

    url = f"/api/{DOMAIN}" + "/{what}"
    name = f"api:{DOMAIN}"

    async def _own(self, request: web.Request, what: str) -> web.StreamResponse:
        if not _OWN[request.method].fullmatch(what) or request.query_string:
            return web.Response(status=404)
        return await self._pass_on(request, f"/peer/{what}")

    async def get(self, request: web.Request, what: str) -> web.StreamResponse:
        """Hello and people."""
        return await self._own(request, what)

    async def post(self, request: web.Request, what: str) -> web.StreamResponse:
        """Connect and disconnect."""
        return await self._own(request, what)


class MatrixView(PassOnView):
    """Signed messages between two Matrix servers."""

    url = "/_matrix/{path:.+}"
    name = "matrix:federation"

    async def _matrix(self, request: web.Request) -> web.StreamResponse:
        path, _, query = request.raw_path.partition("?")
        if not _MATRIX[request.method].fullmatch(path) or len(query) > 8000:
            return web.Response(status=404)
        return await self._pass_on(request, request.raw_path)

    async def get(self, request: web.Request, path: str) -> web.StreamResponse:
        """Keys and history."""
        return await self._matrix(request)

    async def post(self, request: web.Request, path: str) -> web.StreamResponse:
        """Missing messages and encryption keys."""
        return await self._matrix(request)

    async def put(self, request: web.Request, path: str) -> web.StreamResponse:
        """New messages, invitations and people."""
        return await self._matrix(request)
