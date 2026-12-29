"""Four houses on this machine: real Home Assistant, the integration, the app and its Matrix server.

  python dev/houses.py         run the checks
  python dev/houses.py keep    leave them running for trying the page:
                               http://localhost:18400/a/kari/  /a/per/  /b/ola/  /c/eva/  /d/gro/

Needs `pip install homeassistant` in the Python that runs it, a debug build, openssl, and the Tuwunel
program in FAC_TUWUNEL. Everything is in target/houses and is thrown away at the next start.
"""

import asyncio
import json
import os
import re
import secrets
import shutil
import ssl
import subprocess
import sys
import time
from pathlib import Path
from urllib.parse import quote

import aiohttp
from aiohttp import web
from yarl import URL

ROOT = Path(__file__).resolve().parents[2]
WORK = ROOT / "fleet_assistant_chat/target/houses"
APP = Path(os.environ.get("FAC_APP") or ROOT / "fleet_assistant_chat/target/debug/fleet-assistant-chat")
SUPERVISOR, INGRESS = 18401, 18400
HOUSES = {"a": ("Fjord", 18500), "b": ("Forest", 18600), "c": ("Pier", 18700), "d": ("Bay", 18800)}
NAMES = {"kari": "Kari Nordmann", "per": "Per Ødegård", "ola": "Ola", "eva": "Eva", "gro": "Gro"}

LAUNCHER = """
import sys
sys.path.insert(0, sys.argv[1])
import custom_components.fleet_assistant_chat as integration
# No internal Docker network here, so the app's name is this machine and each house has its port.
integration._hostname = lambda slug: "127.0.0.1"
integration.PORT = int(sys.argv[2])
from homeassistant.__main__ import main
sys.argv = ["hass", "-c", sys.argv[1]]
sys.exit(main())
"""


def openssl(*args: str) -> None:
    subprocess.run(["openssl", *args], cwd=WORK, check=True, capture_output=True)


def certificates() -> None:
    """An ordinary certificate from an authority the apps are told to trust."""
    openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem",
            "-days", "3", "-subj", "/CN=Test CA", "-addext", "basicConstraints=critical,CA:TRUE",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "csr.pem", "-subj", "/CN=localhost")
    (WORK / "ext").write_text("subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\nauthorityKeyIdentifier=keyid\n")
    openssl("x509", "-req", "-in", "csr.pem", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial",
            "-days", "3", "-extfile", "ext", "-out", "cert.pem")


class House:
    def __init__(self, key: str) -> None:
        self.key = key
        self.name, self.port = HOUSES[key]
        self.server = f"localhost:{self.port}"
        self.data = WORK / key
        self.app: subprocess.Popen | None = None
        self.data.mkdir()
        options = {"name": self.name, "external_address": f"https://{self.server}"}
        if key == "b":  # Filled in before 0.4.0, and then upgraded.
            options = {"name": "", "external_address": "", "navn": self.name, "ekstern_adresse": f"https://{self.server}"}
        (self.data / "options.json").write_text(json.dumps(options))

    def start_app(self) -> None:
        env = {**os.environ, "FAC_DATA": str(self.data), "FAC_PAUSE": "6", "FAC_DEV_PORT": str(self.port + 10),
               "SSL_CERT_FILE": str(WORK / "ca.pem")}
        log = (WORK / f"{self.key}-app.log").open("a")
        self.app = subprocess.Popen([APP], env=env, stdout=log, stderr=log)

    def stop_app(self) -> int:
        self.app.terminate()
        return self.app.wait(20)

    def start_ha(self) -> subprocess.Popen:
        config = WORK / f"{self.key}-ha"
        (config / ".storage").mkdir(parents=True)
        (config / "custom_components").symlink_to(ROOT / "custom_components")
        (config / "configuration.yaml").write_text(
            f"http:\n  server_host: 127.0.0.1\n  server_port: {self.port}\n"
            f"  ssl_certificate: {WORK}/cert.pem\n  ssl_key: {WORK}/key.pem\n"
            "  ip_ban_enabled: true\n  login_attempts_threshold: 3\n"
        )
        entry = {
            "created_at": "2026-01-01T00:00:00+00:00", "modified_at": "2026-01-01T00:00:00+00:00",
            "data": {}, "disabled_by": None, "discovery_keys": {}, "domain": "fleet_assistant_chat",
            "entry_id": secrets.token_hex(16), "minor_version": 1, "options": {},
            "pref_disable_new_entities": False, "pref_disable_polling": False, "source": "user",
            "subentries": [], "title": "Fleet Assistant Chat", "unique_id": None, "version": 1,
        }
        (config / ".storage/core.config_entries").write_text(json.dumps(
            {"version": 1, "minor_version": 5, "key": "core.config_entries", "data": {"entries": [entry]}}
        ))
        env = {**os.environ, "SUPERVISOR": f"127.0.0.1:{SUPERVISOR}", "SUPERVISOR_TOKEN": "test"}
        log = (WORK / f"{self.key}-ha.log").open("w")
        command = [sys.executable, "-c", LAUNCHER, str(config), str(self.port + 11)]
        return subprocess.Popen(command, env=env, stdout=log, stderr=log)


async def supervisor() -> None:
    info = {
        "slug": "local_fleet_assistant_chat", "name": "Fleet Assistant Chat", "description": "",
        "advanced": False, "available": True, "build": True, "detached": False,
        "homeassistant": None, "icon": True, "logo": True, "repository": "local",
        "stage": "stable", "state": "started", "update_available": False, "url": None,
        "version": "0.1.0", "version_latest": "0.1.0", "system_managed": False,
    }

    async def apps(_: web.Request) -> web.Response:
        return web.json_response({"result": "ok", "data": {"addons": [info]}})

    await serve([web.get("/addons", apps)], SUPERVISOR)


async def ingress(s: aiohttp.ClientSession) -> None:
    """Adds the user like the Supervisor does."""

    async def forward(request: web.Request) -> web.Response:
        _, house, user, rest = request.raw_path.split("/", 3)
        headers = {k: v for k, v in request.headers.items() if k.lower() in ("x-fac", "content-type")}
        headers |= {"X-Remote-User-Id": f"id-{user}", "X-Remote-User-Name": user,
                    "X-Remote-User-Display-Name": NAMES.get(user, user)}
        url = URL(f"http://127.0.0.1:{HOUSES[house][1] + 10}/{rest}", encoded=True)
        try:
            async with s.request(request.method, url, data=await request.read(), headers=headers) as r:
                kept = {k: v for k, v in r.headers.items() if k.lower() in ("content-type", "content-security-policy")}
                return web.Response(status=r.status, body=await r.read(), headers=kept)
        except aiohttp.ClientError:
            return web.Response(status=502)

    await serve([web.route("*", "/{house:[a-d]}/{user}/{rest:.*}", forward)], INGRESS)


async def serve(routes: list, port: int) -> None:
    server = web.Application()
    server.router.add_routes(routes)
    runner = web.AppRunner(server)
    await runner.setup()
    await web.TCPSite(runner, "127.0.0.1", port).start()


class Person:
    def __init__(self, s: aiohttp.ClientSession, house: House, user: str) -> None:
        self.s, self.house, self.user = s, house, user

    async def __call__(self, method: str, path: str, body=None, status: int = 200):
        url = URL(f"http://127.0.0.1:{INGRESS}/{self.house.key}/{self.user}/api/{path}", encoded=True)
        begin = time.monotonic()
        async with self.s.request(method, url, json=body, headers={"x-fac": "1"}) as r:
            text = await r.text()
            if (took := time.monotonic() - begin) > 1.5:
                print(f"         slow: {took:.1f} s {self.user} {method} {path[:12]}…{path[-8:]}")
            assert r.status == status, (self.user, method, path, r.status, text)
            return json.loads(text)

    async def texts(self, room: str) -> list[str]:
        page = await self("GET", f"rooms/{quote(room)}")
        return [m.get("text", m["kind"]) for m in page["messages"] if m["kind"] != "event"]

    async def say(self, room: str, text: str) -> None:
        await self("POST", f"rooms/{quote(room)}", {"text": text})

    async def sees(self, room: str, text: str, seconds: float = 20) -> float:
        begin = time.monotonic()
        while text not in (got := await self.texts(room)):
            assert time.monotonic() - begin < seconds, (self.user, "never saw", text, got)
            await asyncio.sleep(0.05)
        return time.monotonic() - begin

    async def sees_member(self, room: str, who: str) -> None:
        for _ in range(400):
            members = (await self("GET", f"rooms/{quote(room)}"))["members"]
            if any(m["id"] == who and not m["invited"] for m in members):
                return
            await asyncio.sleep(0.05)
        raise AssertionError(f"{self.user} never saw that {who} joined")

    async def invited(self, name: str) -> str:
        for _ in range(200):
            for i in (await self("GET", "state"))["invites"]:
                if i["name"] == name:
                    return i["id"]
            await asyncio.sleep(0.05)
        raise AssertionError(f"{self.user} was never invited to {name}")


async def connect(one: Person, other: Person) -> str:
    code = (await one("POST", "code"))["code"]
    await other("POST", "links", {"text": f"Hi, here is the code: {code}"})
    return code


def done(text: str) -> None:
    print(f"{time.monotonic() - BEGIN:5.1f} s  {text}", flush=True)


async def check(s: aiohttp.ClientSession, a: House, b: House, c: House, d: House) -> None:
    kari, per, ola = Person(s, a, "kari"), Person(s, a, "per"), Person(s, b, "ola")
    eva, gro = Person(s, c, "eva"), Person(s, d, "gro")
    assert (await kari("GET", "state"))["address"] == a.server
    await kari("GET", "public", status=409)
    for p in (kari, ola, eva, gro):
        assert (await p("GET", "check"))["problem"] is None
        await p("POST", "start")
        assert (await p("GET", "state"))["started"]
    await per("GET", "state")
    done("Four houses reach themselves from the outside and have started")

    public = (await kari("POST", "rooms", {"name": "Whole house", "public": True}))["id"]
    await kari.say(public, "Hi everyone at home")
    assert [r["name"] for r in await per("GET", "public")] == ["Whole house"]
    await per("GET", f"rooms/{quote(public)}", status=404)
    await per("POST", f"rooms/{quote(public)}/join", {"text": ""})
    assert "Hi everyone at home" not in await per.texts(public)
    await per.sees_member(public, (await per("GET", "state"))["me"])
    await per.say(public, "Hi Kari ✨ æøå <b>")
    await kari.sees(public, "Hi Kari ✨ æøå <b>")
    for _ in range(100):
        unread = {r["name"]: r["unread"] for r in (await kari("GET", "state"))["rooms"]}
        if unread["Whole house"]:
            break
        await asyncio.sleep(0.05)
    assert unread["Whole house"] == 1, unread
    last = (await kari("GET", f"rooms/{quote(public)}"))["last"]
    await kari("POST", f"rooms/{quote(public)}/read", {"text": last})
    for _ in range(100):
        if not (await kari("GET", "state"))["rooms"][0]["unread"]:
            break
        await asyncio.sleep(0.05)
    else:
        raise AssertionError("still unread")
    home = await old_channel(s, a)
    assert [(r["id"], r["home"]) for r in await per("GET", "public")] == [(home, True)]
    done("Public channel: found and joined without an invitation, unread counter")

    await kari("POST", "links", {"text": "nonsense"}, status=400)
    code = await connect(kari, ola)
    await ola("POST", "links", {"text": code}, status=502)
    await kari("POST", "links", {"text": (await kari("POST", "code"))["code"]}, status=400)
    withdrawn = (await kari("POST", "code"))["code"]
    await kari("DELETE", "code")
    await eva("POST", "links", {"text": withdrawn}, status=502)
    assert [l["name"] for l in (await kari("GET", "state"))["links"]] == ["Forest"]
    assert [l["name"] for l in (await ola("GET", "state"))["links"]] == ["Fjord"]
    done("Connected with a code that works once, and not after it is withdrawn")

    people = await kari("GET", "people")
    assert people["online"] == [b.server]
    ola_id = next(p["id"] for p in people["people"] if p["name"] == "Ola")
    assert {p["name"] for p in (await ola("GET", "people"))["people"]} == {"Ola", "Kari Nordmann", "Per Ødegård"}

    # Ola finds the public channel in Kari's house. Not the one that was made to stay there.
    found = await ola("GET", "public")
    assert [(r["id"], r["name"], r["house"], r["from"]) for r in found] == [(public, "Whole house", "Fjord", a.server)], found
    await ola("POST", f"rooms/{quote(home)}/join", {"text": a.server}, status=502)
    await kari("POST", f"rooms/{quote(home)}/invite", {"text": ola_id}, status=400)
    await ola("POST", f"rooms/{quote(public)}/join", {"text": a.server})
    assert await ola("GET", "public") == []
    await asyncio.gather(kari.sees_member(public, ola_id), per.sees_member(public, ola_id))
    await per.say(public, "Welcome to the channel")
    first = await ola.sees(public, "Welcome to the channel")
    await ola.say(public, "Hi from Forest")
    await asyncio.gather(kari.sees(public, "Hi from Forest"), per.sees(public, "Hi from Forest"))
    assert "Hi everyone at home" not in await ola.texts(public)
    done(f"Public channel in another house: found and joined without an invitation, {first:.1f} s first message")

    private = (await kari("POST", "rooms", {"name": "Garden", "public": False}))["id"]
    await kari.say(private, "Written before Ola came")
    await kari("POST", f"rooms/{quote(private)}/invite", {"text": ola_id})
    assert await ola.invited("Garden") == private
    await ola("POST", f"rooms/{quote(private)}/join", {"text": ""})
    await per("GET", f"rooms/{quote(private)}", status=404)
    await per("POST", f"rooms/{quote(private)}/join", {"text": ""}, status=502)
    assert private not in [r["id"] for r in await per("GET", "public")]
    secret = "The key is under the stone"
    await kari.say(private, secret)
    first = await ola.sees(private, secret)
    await ola.say(private, "Thanks!")
    back = await kari.sees(private, "Thanks!")
    done(f"Private channel between two houses: {first:.1f} s first message, {back:.1f} s answer")

    # Anyone in a public channel can invite. In those from before 0.4.1, after a restart where it was made.
    shared = (await kari("POST", "rooms", {"name": "Shared", "public": True}))["id"]
    await per("POST", f"rooms/{quote(shared)}/join", {"text": ""})
    await per("POST", f"rooms/{quote(shared)}/invite", {"text": ola_id})
    assert await ola.invited("Shared") == shared
    closed = await raw_channel(s, a, {"name": "Closed", "preset": "public_chat", "initial_state": [
        {"type": "m.room.encryption", "state_key": "", "content": {"algorithm": "m.megolm.v1.aes-sha2"}}]})
    await per("POST", f"rooms/{quote(closed)}/join", {"text": ""})
    no = await per("POST", f"rooms/{quote(closed)}/invite", {"text": ola_id}, status=400)
    assert "Only the one who made" in no["error"], no
    done("Anyone in a public channel can invite, also to another house")

    # What the Matrix servers themselves hold, and so what passes through a proxy.
    for house, user, port, room in ((h, u, h.port + 12, r) for h, u in ((a, "kari"), (b, "ola")) for r in (private, public)):
        token = json.loads((house.data / f"people/{user}/session.json").read_text())["access_token"]
        url = f"http://127.0.0.1:{port}/_matrix/client/v3/rooms/{quote(room)}/messages?dir=b&limit=50"
        async with s.get(URL(url, encoded=True), headers={"Authorization": f"Bearer {token}"}) as r:
            raw = await r.text()
        assert r.status == 200 and "m.room.encrypted" in raw
        assert "m.room.message" not in raw and "under the stone" not in raw and "Welcome to" not in raw
    done("Only encrypted text on both servers")

    # Eva is only connected to Kari's house, which vouches for the two others to each other.
    await connect(eva, kari)
    await ola("POST", "rooms", {"name": "Only in Forest", "public": True})
    assert {r["id"] for r in await eva("GET", "public")} == {public, shared, closed}
    await eva("POST", f"rooms/{quote(private)}/join", {"text": a.server}, status=502)
    await eva("POST", f"rooms/{quote(public)}/join", {"text": a.server})
    assert await guests(eva) == {("Forest", "Fjord")} and await guests(ola) == {("Pier", "Fjord")}
    assert await guests(kari) == set()
    eva_id = (await eva("GET", "state"))["me"]
    await asyncio.gather(*(p.sees_member(public, eva_id) for p in (kari, per, ola)))
    await ola.say(public, "Three houses")
    await asyncio.gather(*(p.sees(public, "Three houses") for p in (kari, per, eva)))
    await eva.say(public, "Hi from Pier")
    await asyncio.gather(*(p.sees(public, "Hi from Pier") for p in (kari, per, ola)))
    # A guest is in the common channel, and that is all.
    assert "Ola" not in {p["name"] for p in (await eva("GET", "people"))["people"]}
    assert {r["id"] for r in await eva("GET", "public")} == {shared, closed}
    await eva("POST", f"rooms/{quote(public)}/invite", {"text": "@per:" + b.server}, status=400)
    done("Third house joins after one connection, and talks with both. It sees nothing else")

    await kari("POST", f"rooms/{quote(private)}/invite", {"text": eva_id})
    await eva.invited("Garden")
    await eva("POST", f"rooms/{quote(private)}/join", {"text": ""})
    # Ola's house must hear that she has joined before it can encrypt for her.
    await ola.sees_member(private, eva_id)
    await ola.say(private, "Welcome, Eva")
    await eva.sees(private, "Welcome, Eva")
    assert secret not in (seen := await eva.texts(private)), seen
    done("The same in a private channel. Newcomers cannot read back")

    await attack(s, a, b, code)
    done("Everything else is stopped at the door")

    # Forest is away while a fourth house comes in, two steps away from it: Gro only knows Eva.
    assert b.stop_app() == 0
    await connect(gro, eva)
    gro_id = (await gro("GET", "state"))["me"]
    await eva("POST", f"rooms/{quote(private)}/invite", {"text": gro_id})
    await gro.invited("Garden")
    await gro("POST", f"rooms/{quote(private)}/join", {"text": ""})
    assert await guests(gro) == {("Forest", "Pier"), ("Fjord", "Pier")}
    assert await guests(kari) == {("Bay", "Pier")}
    await kari.sees_member(private, gro_id)
    await kari.say(private, "Sent while Forest was away")
    await gro.sees(private, "Sent while Forest was away")
    await gro.say(private, "Hi from Bay")
    await asyncio.gather(kari.sees(private, "Hi from Bay"), eva.sees(private, "Hi from Bay"))
    await asyncio.sleep(3)
    b.start_app()
    begin = time.monotonic()
    while True:
        try:
            await ola("GET", "state")
            break
        except AssertionError:
            assert time.monotonic() - begin < 30
            await asyncio.sleep(0.2)
    waited = await ola.sees(private, "Sent while Forest was away", 60)
    assert secret in await ola.texts(private)
    assert await guests(ola) == {("Pier", "Fjord"), ("Bay", "Fjord")}, await guests(ola)
    # Bay came while Forest was away, so it must get the members again before it hears Ola.
    await ola.say(private, "Right after the start")
    await gro.sees_member(private, (await ola("GET", "state"))["me"])
    # What was written before the two found each other can be missing or locked, but nothing after it.
    gap = (await gro.texts(private))[2:]
    assert gap in ([], ["locked"], ["Right after the start"]), gap
    await asyncio.sleep(3)
    await ola.say(private, "Back from Forest")
    await asyncio.gather(*(p.sees(private, "Back from Forest", 40) for p in (kari, eva, gro)))
    assert (await gro.texts(private))[-1] == "Back from Forest"
    await gro.say(private, "Welcome back")
    await ola.sees(private, "Welcome back", 40)
    done(f"A house that was away gets the message {waited:.1f} s after it is back, and keeps its history")

    assert a.stop_app() == 0
    a.start_app()
    await asyncio.sleep(4)
    assert {secret, "Thanks!"} <= set(await kari.texts(private))
    await kari.say(private, "Back")
    await asyncio.gather(ola.sees(private, "Back", 40), eva.sees(private, "Back", 40), gro.sees(private, "Back", 40))
    await per("POST", f"rooms/{quote(closed)}/invite", {"text": ola_id})
    assert await ola.invited("Closed") == closed
    done("Restart: same user, same keys. The old public channel is mended")
    await kari("DELETE", f"rooms/{quote(closed)}")
    await per("DELETE", f"rooms/{quote(closed)}")
    await kari("DELETE", f"rooms/{quote(shared)}")
    await per("DELETE", f"rooms/{quote(shared)}")

    await ola("DELETE", f"links/{quote(a.server)}")
    assert [l["name"] for l in (await kari("GET", "state"))["links"]] == ["Pier"]
    # Pier still knows both, but cannot bring them together again. A start asks for that.
    assert a.stop_app() == 0
    a.start_app()
    await asyncio.sleep(4)
    assert await guests(kari) == {("Bay", "Pier")}
    assert await guests(ola) == {("Pier", None), ("Bay", None)}
    await kari.say(private, "Must not arrive")
    await eva.sees(private, "Must not arrive", 40)
    await asyncio.sleep(3)
    assert "Must not arrive" not in await ola.texts(private)
    later = (await kari("POST", "rooms", {"name": "Later", "public": True}))["id"]
    assert await ola("GET", "public") == []
    await ola("POST", f"rooms/{quote(later)}/join", {"text": a.server}, status=400)
    assert [r["id"] for r in await eva("GET", "public")] == [later]
    done("Disconnected on both sides at once, messages stop, and nobody else can undo it")

    await connect(ola, kari)
    await kari.say(private, "Together again")
    await ola.sees(private, "Together again", 60)
    await eva("DELETE", f"links/{quote(b.server)}")
    await ola.say(private, "Not to Pier")
    await kari.sees(private, "Not to Pier", 40)
    await asyncio.sleep(2)
    assert "Not to Pier" not in await eva.texts(private)
    done("Together again with a new code. A guest can be disconnected too")

    # Both guests are made old. Only the one without a common channel is let go.
    assert d.stop_app() == 0
    file = d.data / "state.json"
    state = json.loads(file.read_text())
    kept = {g["name"] for g in state["guests"].values()}
    state["guests"]["gone.example.org:443"] = {"name": "Gone", "via": c.server, "since": 0}
    for guest in state["guests"].values():
        guest["since"] = 0
    file.write_text(json.dumps(state))
    d.start_app()
    await asyncio.sleep(3)
    for _ in range(100):
        now = {g[0] for g in await guests(gro)}
        if "Gone" not in now:
            break
        await asyncio.sleep(0.2)
    assert now == kept and kept, (now, kept)
    done("A house we no longer share a channel with is let go, the others stay")

    await kari("DELETE", f"rooms/{quote(private)}")
    await kari("GET", f"rooms/{quote(private)}", status=404)
    for house in (a, b, c, d):
        used = []
        for pid in (house.app.pid, *map(int, Path(f"/proc/{house.app.pid}/task/{house.app.pid}/children").read_text().split())):
            status = Path(f"/proc/{pid}/status").read_text()
            used.append([int(re.search(rf"{k}:\s+(\d+)", status)[1]) // 1024 for k in ("VmRSS", "RssAnon")])
        size = sum(f.stat().st_size for f in house.data.rglob("*") if f.is_file()) // 1_000_000
        print(f"         {house.name}: {used} MB memory [total, without program code] (app, Matrix server), {size} MB disk")


async def guests(p: Person) -> set:
    return {(g["name"], g["via"]) for g in (await p("GET", "state"))["guests"]}


async def raw_channel(s: aiohttp.ClientSession, house: House, body: dict) -> str:
    """A channel as another version would have made it."""
    token = json.loads((house.data / "people/kari/session.json").read_text())["access_token"]
    url = f"http://127.0.0.1:{house.port + 12}/_matrix/client/v3/createRoom"
    async with s.post(url, json=body, headers={"Authorization": f"Bearer {token}"}) as r:
        return (await r.json())["room_id"]


async def old_channel(s: aiohttp.ClientSession, house: House) -> str:
    """A public channel from before 0.2.0: only for this house, and not encrypted."""
    room = await raw_channel(s, house, {"name": "Old", "preset": "public_chat", "creation_content": {"m.federate": False}})
    kari = Person(s, house, "kari")
    for _ in range(100):
        if any(r["id"] == room and r["public"] and r["home"] for r in (await kari("GET", "state"))["rooms"]):
            await kari.say(room, "Still in use")
            return room
        await asyncio.sleep(0.05)
    raise AssertionError("the old channel never came")


async def attack(s: aiohttp.ClientSession, a: House, b: House, code: str) -> None:
    base = f"https://{a.server}"

    async def call(method: str, path: str, **kw) -> tuple[int, str]:
        async with s.request(method, URL(base + path, encoded=True), **kw) as r:
            return r.status, await r.text()

    own = "/api/fleet_assistant_chat"
    fed = "/_matrix/federation/v1"
    for method, path in [
        ("GET", "/_matrix/client/versions"), ("POST", "/_matrix/client/v3/login"), ("GET", f"{fed}/publicRooms"),
        ("GET", "/_matrix/media/v3/download/x/y"), ("GET", f"{fed}/media/download/x"), ("GET", "/_matrix/key/v2/query/x"),
        ("GET", f"{fed}/../../client/versions"), ("GET", f"{fed}/state/%2e%2e/%2e%2e"), ("GET", f"{fed}/state/a%0ab"),
        ("GET", "/_matrix/federation/v1/event/../../../client/versions"), ("GET", f"{own}/state"), ("GET", f"{own}/pair"),
        ("POST", f"{own}/hello"), ("GET", f"{own}/hello?x=1"), ("GET", f"{own}/..%2f_matrix"), ("DELETE", f"{own}/people"),
        ("GET", "/_tuwunel/server_version"), ("PATCH", f"{fed}/send/1"),
    ]:
        status, body = await call(method, path)
        assert status in (400, 401, 404, 405, 503), (method, path, status, body)
        assert "tuwunel" not in body.lower() and "unstable_features" not in body, (path, body)
    # Not connected, or claims to be someone who is.
    for origin in ("evil.no", "evil.no:443"):
        status, _ = await call("PUT", f"{fed}/send/1", json={}, headers={"Authorization": f'X-Matrix origin="{origin}",key="ed25519:1",sig="x"'})
        assert status == 503, status
    status, body = await call("PUT", f"{fed}/send/1", json={"origin": b.server, "origin_server_ts": 1, "pdus": []},
                              headers={"Authorization": f'X-Matrix origin="{b.server}",destination="{a.server}",key="ed25519:1",sig="YWJj"'})
    assert status in (400, 401, 403), (status, body)
    for _ in range(6):
        for path in ("people", "confirm", "knows", "goodbye"):
            method = "GET" if path == "people" else "POST"
            for access in ("", f"{b.server} x", "x y"):
                status, _ = await call(method, f"{own}/{path}", headers={"X-Fac-Access": access}, json={"meet": {"server": "evil.no:443", "name": "x"}, "channels": True})
                assert status == 401, (path, access, status)
    status, _ = await call("POST", f"{own}/pair", json={"token": "x", "server": b.server, "name": "x", "secret": "x"})
    assert status == 401, status
    status, _ = await call("PUT", f"{fed}/send/1", data=bytes(5 << 20))
    assert status == 413, status
    # Home Assistant itself is still closed, and has not banned the address.
    assert (await call("GET", "/api/states"))[0] == 401
    assert (await call("GET", f"{own}/hello"))[0] == 200
    # The page only listens to the Supervisor's address (here: this machine) with a user.
    async with s.get(f"http://127.0.0.1:{a.port + 10}/api/state") as r:
        assert r.status == 403


async def ready(s: aiohttp.ClientSession, house: House) -> None:
    for _ in range(120):
        try:
            async with s.get(f"https://{house.server}/api/fleet_assistant_chat/hello") as r:
                if r.status == 200:
                    return
        except aiohttp.ClientError:
            pass
        await asyncio.sleep(0.25)
    raise SystemExit(f"Home Assistant never let us through, see target/houses/{house.key}-ha.log")


async def main() -> None:
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    certificates()
    await supervisor()
    houses = [House(key) for key in HOUSES]
    ha = []
    trust = ssl.create_default_context(cafile=str(WORK / "ca.pem"))
    async with aiohttp.ClientSession(connector=aiohttp.TCPConnector(ssl=trust)) as s:
        try:
            await ingress(s)
            for house in houses:
                house.start_app()
                ha.append(house.start_ha())
            await asyncio.gather(*(ready(s, house) for house in houses))
            done("Home Assistant is up in all houses")
            if "keep" in sys.argv:
                print("Running. Stop with Ctrl-C.", flush=True)
                await asyncio.Event().wait()
            async with asyncio.timeout(110):
                await check(s, *houses)
        finally:
            for p in [*ha, *(h.app for h in houses)]:
                p.terminate()
            for p in [*ha, *(h.app for h in houses)]:
                p.wait()
    logs = "".join((WORK / f"{k}-{w}.log").read_text() for k in HOUSES for w in ("app", "ha"))
    for secret in re.findall(r'"(?:login_key|ours|access_token)": ?"([^"]+)"', "".join(
        f.read_text() for h in houses for f in [h.data / "state.json", *h.data.glob("people/*/session.json")])):
        assert secret not in logs, "a secret is in a log"
    print("Log lines about us:", *(l for l in logs.splitlines() if re.search("fleet_assistant_chat|Banned|ERROR|WARNING: ", l)), sep="\n  ")
    print("OK")


BEGIN = time.monotonic()
if __name__ == "__main__":
    asyncio.run(main())
