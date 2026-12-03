"""Repairs for physical HA devices that lack a Maintenance catalog link."""

import logging
import re
from collections.abc import Callable
from datetime import datetime, timedelta
from urllib.parse import urlencode

from aiohttp import ClientError
from homeassistant.config_entries import ConfigEntry
from homeassistant.core import HomeAssistant, callback
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers import issue_registry as ir
from homeassistant.util import dt as dt_util

from .client import Actor, MaintenanceClient, ResponseTooLarge, normalize_backend_url
from .const import CONF_ADDON_SLUG, CONF_BACKEND_URL, DOMAIN, MAX_REGISTRY_BYTES
from .models import HomeAssistantKind, HomeAssistantReference
from .registry import MAX_REGISTRY_TARGETS, ReadyRegistry

_LOGGER = logging.getLogger(__name__)
_CONFIRM_AFTER = timedelta(minutes=1)

# Only known hardware providers establish eligibility. A tracker, service,
# helper, or a device advertised by a portable client is insufficient on its own.
_HARDWARE_PLATFORMS = frozenset(
    {
        "dyson_local",
        "ecobee",
        "esphome",
        "homekit_controller",
        "hue",
        "linktap",
        "lutron_caseta",
        "matter",
        "nest",
        "rachio",
        "ring",
        "roborock",
        "shelly",
        "sonos",
        "tplink",
        "unifi_access",
        "unifiprotect",
        "wled",
        "zha",
        "zwave_js",
    }
)


def _online_equipment(hass: HomeAssistant, registry: ReadyRegistry) -> dict[str, str]:
    devices = dr.async_get(hass)
    entities = er.async_get(hass)
    online = {
        target["id"]: target["name"]
        for target in registry["targets"]
        if target["kind"] == "device" and target["availability"] == "online"
    }
    equipment: dict[str, str] = {}
    for target in registry["targets"]:
        if (
            target["kind"] != "entity"
            or target["availability"] != "online"
            or (owner := target["device_id"]) is None
            or owner not in online
            or owner in equipment
            or (entity := entities.async_get(target["id"])) is None
        ):
            continue
        device = devices.async_get(owner)
        if not isinstance(device, dr.DeviceEntry) or device.entry_type is not None:
            continue
        # UniFi Access registers its site-wide controls under the config entry ID.
        if (
            entity.platform == "unifi_access"
            and entity.config_entry_id is not None
            and (entity.platform, entity.config_entry_id) in device.identifiers
        ):
            continue
        if entity.platform == "unifi":
            # UniFi Network also creates clients, which have no hardware model
            # or board revision. WLANs are service entries. See Core unifi/entity.py.
            physical = bool(
                device.manufacturer == "Ubiquiti Networks"
                and device.model
                and device.hw_version
            )
        else:
            physical = (
                entity.platform in _HARDWARE_PLATFORMS
                and entity.entity_category is None
            )
        if physical:
            equipment[owner] = online[owner]
    return equipment


class EquipmentRepairs:
    """Own one issue per missing device and confirm new observations independently."""

    def __init__(
        self, hass: HomeAssistant, entry: ConfigEntry, client: MaintenanceClient
    ) -> None:
        self._hass = hass
        self._entry = entry
        self._client = client
        self._prefix = f"{entry.entry_id}_equipment_"
        self._pending: dict[str, datetime] = {}
        slug = entry.data.get(CONF_ADDON_SLUG)
        self._link = (
            f"homeassistant://app/{slug}/equipment"
            if isinstance(slug, str) and re.fullmatch(r"[a-z0-9_]+", slug)
            else normalize_backend_url(entry.data[CONF_BACKEND_URL]) + "/#equipment"
        )

    @callback
    def async_clear(self) -> None:
        self.discard_pending()
        self._async_reconcile({})

    @callback
    def discard_pending(self) -> None:
        """An incomplete observation cannot confirm a new Repair."""
        self._pending.clear()

    @callback
    def availability_changed(self, device_id: str) -> None:
        """Require fresh evidence after a connectivity transition, even if debounced."""
        self._pending.pop(device_id, None)

    async def async_check(
        self, registry: ReadyRegistry | None, snapshot_is_current: Callable[[], bool]
    ) -> None:
        if registry is None:
            self.discard_pending()
            return
        equipment = _online_equipment(self._hass, registry)
        if equipment:
            try:
                linked = await self._async_linked_devices(registry)
            except ClientError, TimeoutError, ResponseTooLarge, ValueError:
                _LOGGER.debug("Cannot verify Maintenance equipment links")
                self.discard_pending()
                return
            for device_id in linked:
                equipment.pop(device_id, None)
        if snapshot_is_current():
            self._async_reconcile(equipment)

    async def _async_linked_devices(self, registry: ReadyRegistry) -> set[str]:
        instance = registry["instance_id"]
        query = urlencode({"instance_id": instance})
        response = await self._client.request(
            "GET",
            f"/v1/integration/equipment-links?{query}",
            actor=Actor(system_actor="ha:integration"),
            max_response_bytes=MAX_REGISTRY_BYTES,
        )
        if response.status != 200:
            raise ValueError("Equipment link inventory unavailable")
        data = response.json()
        if (
            not isinstance(data, dict)
            or data.get("instance_id") != instance
            or not isinstance(references := data.get("references"), list)
            or len(references) > MAX_REGISTRY_TARGETS
        ):
            raise ValueError("Incomplete equipment link inventory")
        owners = {
            target["id"]: target["device_id"]
            for target in registry["targets"]
            if target["kind"] == "entity"
        }
        linked: set[str] = set()
        for value in references:
            ref = HomeAssistantReference.parse(value)
            if ref.instance_id != instance:
                raise ValueError("Equipment links belong to another instance")
            device = (
                ref.id if ref.kind is HomeAssistantKind.DEVICE else owners.get(ref.id)
            )
            if device is not None:
                linked.add(device)
        return linked

    @callback
    def _async_reconcile(self, missing: dict[str, str]) -> None:
        issue_registry = ir.async_get(self._hass)
        now = dt_util.utcnow()
        pending: dict[str, datetime] = {}
        with ir.async_refresh_issues(
            self._hass,
            DOMAIN,
            issue_id_pattern=re.escape(self._prefix),
        ):
            for device_id, name in missing.items():
                issue_id = f"{self._prefix}{device_id}"
                existing = issue_registry.async_get_issue(DOMAIN, issue_id)
                first_observed = self._pending.get(device_id, now)
                if (existing is None or not existing.active) and (
                    now - first_observed < _CONFIRM_AFTER
                ):
                    pending[device_id] = first_observed
                    ir.async_keep_issue(self._hass, DOMAIN, issue_id)
                    continue
                ir.async_create_issue(
                    self._hass,
                    DOMAIN,
                    issue_id,
                    config_entry_id=self._entry.entry_id,
                    is_fixable=False,
                    severity=ir.IssueSeverity.WARNING,
                    translation_key="equipment_unlinked",
                    translation_placeholders={"device": name},
                    learn_more_url=self._link,
                )
        self._pending = pending
