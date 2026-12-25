"""Setup from the user interface: one confirmation."""

from __future__ import annotations

from typing import Any

from homeassistant.components.hassio import SupervisorError
from homeassistant.config_entries import ConfigFlow, ConfigFlowResult
from homeassistant.helpers.hassio import is_hassio

from . import async_find_app
from .const import DOMAIN


class ChatConfigFlow(ConfigFlow, domain=DOMAIN):
    """Confirm, after checking that the app is there."""

    VERSION = 1

    async def async_step_user(self, user_input: dict[str, Any] | None = None) -> ConfigFlowResult:
        """Handle the only step."""
        if not is_hassio(self.hass):
            return self.async_abort(reason="cannot_connect")
        try:
            host = await async_find_app(self.hass)
        except SupervisorError:
            return self.async_abort(reason="cannot_connect")
        if host is None:
            return self.async_abort(reason="app_missing")
        if user_input is None:
            return self.async_show_form(step_id="user")
        return self.async_create_entry(title="Fleet Assistant Chat", data={})
