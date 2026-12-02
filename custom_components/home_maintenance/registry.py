"""Project HA registry identities without retaining state or hardware inventories."""

import json
import re
from collections import defaultdict
from dataclasses import dataclass
from itertools import chain
from typing import Literal, NotRequired, TypedDict
from urllib.parse import urlencode

from homeassistant.const import (
    ATTR_ASSUMED_STATE,
    ATTR_DEVICE_CLASS,
    ATTR_RESTORED,
    STATE_OFF,
    STATE_ON,
    STATE_UNAVAILABLE,
    STATE_UNKNOWN,
)
from homeassistant.core import HomeAssistant, State
from homeassistant.helpers import area_registry as ar
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers.network import NoURLAvailableError, get_url

from .client import InvalidBackendURL, normalize_backend_url
from .const import MAX_REGISTRY_BYTES
from .models import HomeAssistantKind, HomeAssistantReference

MAX_REGISTRY_TARGETS = 20_000
_MARKDOWN = re.compile(r"([\\`*_{}\[\]()<>#+.!|])")
_CONTROL = re.compile(r"[\x00-\x1f\x7f-\x9f]")


type Availability = Literal["online", "offline", "unknown"]


class Area(TypedDict):
    id: str
    name: str


class Target(TypedDict):
    id: str
    name: str
    disabled: bool
    availability: Availability
    area: NotRequired[Area]


class DeviceTarget(Target):
    kind: Literal["device"]


class EntityTarget(Target):
    kind: Literal["entity"]
    entity_id: str
    device_id: str | None


class ReadyRegistry(TypedDict):
    status: Literal["ready"]
    instance_id: str
    base_url: str | None
    targets: list[DeviceTarget | EntityTarget]


class UnavailableRegistry(TypedDict):
    status: Literal["unavailable"]
    instance_id: str
    reason: Literal["limit_exceeded", "unavailable"]


@dataclass(frozen=True, slots=True)
class RegistrySnapshot:
    """A bounded report for transport and optional local reconciliation."""

    payload: bytes
    ready: ReadyRegistry | None = None


def base_url(hass: HomeAssistant) -> str | None:
    """Prefer HA's configured external origin, with its supported internal fallback."""
    try:
        return normalize_backend_url(get_url(hass, prefer_external=True))
    except NoURLAvailableError, InvalidBackendURL:
        return None


def device_name(device: dr.AnyDeviceEntry) -> str:
    return device.name_by_user or device.name or device.id


def entity_name(entry: er.RegistryEntry, state: State | None) -> str:
    return (
        entry.name
        or (state.name if state is not None else None)
        or entry.original_name
        or entry.entity_id
    )


def _display_name(value: str, identity: str) -> str:
    """Bound a display label while preserving the object's complete identity."""
    value = _CONTROL.sub(" ", value).strip() or identity
    return value if len(value) <= 200 else value[:199] + "…"


# Commands, event timestamps, presence and software-update metadata may persist
# when the device is unreachable. Only equipment-facing states report availability.
_EQUIPMENT_DOMAINS = frozenset(
    {
        "alarm_control_panel",
        "binary_sensor",
        "camera",
        "climate",
        "cover",
        "fan",
        "humidifier",
        "lawn_mower",
        "light",
        "lock",
        "media_player",
        "sensor",
        "siren",
        "switch",
        "vacuum",
        "valve",
        "water_heater",
    }
)


def availability_evidence(
    entry: er.RegistryEntry, state: State | None
) -> tuple[bool, Availability]:
    """Return explicit connectivity and availability without exporting a state value."""
    device_class = entry.device_class or entry.original_device_class
    if device_class is None and state is not None:
        device_class = state.attributes.get(ATTR_DEVICE_CLASS)
    connectivity = entry.domain == "binary_sensor" and device_class == "connectivity"
    if state is None or entry.domain not in _EQUIPMENT_DOMAINS:
        return connectivity, "unknown"
    if state.attributes.get(ATTR_RESTORED) or state.attributes.get(ATTR_ASSUMED_STATE):
        return connectivity, "unknown"
    if state.state == STATE_UNAVAILABLE:
        return connectivity, "offline"
    if state.state == STATE_UNKNOWN:
        return connectivity, "unknown"
    if connectivity:
        if state.state == STATE_OFF:
            return True, "offline"
        if state.state != STATE_ON:
            return True, "unknown"
    return connectivity, "online"


def _area(areas: ar.AreaRegistry, area_id: str | None) -> Area | None:
    if area_id is None or (entry := areas.async_get_area(area_id)) is None:
        return None
    return {"id": entry.id, "name": _display_name(entry.name, entry.id)}


def registry_snapshot(hass: HomeAssistant, instance_id: str) -> RegistrySnapshot:
    """Serialize one complete, bounded snapshot; an over-limit snapshot is unusable."""
    devices = dr.async_get(hass)
    entities = er.async_get(hass)
    areas = ar.async_get(hass)
    targets: list[DeviceTarget | EntityTarget] = []
    by_device: dict[str, DeviceTarget] = {}
    explicit: defaultdict[str, set[Availability]] = defaultdict(set)
    observed: defaultdict[str, set[Availability]] = defaultdict(set)
    for device in chain(devices.devices, devices.child_devices):
        if len(targets) == MAX_REGISTRY_TARGETS:
            return RegistrySnapshot(unavailable_payload(instance_id, "limit_exceeded"))
        device_target: DeviceTarget = {
            "kind": "device",
            "id": device.id,
            "name": _display_name(device_name(device), device.id),
            "disabled": device.disabled_by is not None,
            "availability": "unknown",
        }
        if assigned := _area(areas, device.area_id):
            device_target["area"] = assigned
        by_device[device.id] = device_target
        targets.append(device_target)
    for entry in entities.entities.values():
        if len(targets) == MAX_REGISTRY_TARGETS:
            return RegistrySnapshot(unavailable_payload(instance_id, "limit_exceeded"))
        parent = by_device.get(entry.device_id) if entry.device_id else None
        disabled = entry.disabled_by is not None
        state = hass.states.get(entry.entity_id)
        connectivity, availability = availability_evidence(entry, state)
        if disabled or (parent and parent["disabled"]):
            availability = "unknown"
        elif parent and entry.domain in _EQUIPMENT_DOMAINS:
            readings = explicit if connectivity else observed
            readings[parent["id"]].add(availability)
        entity_target: EntityTarget = {
            "kind": "entity",
            "id": entry.id,
            "name": _display_name(entity_name(entry, state), entry.entity_id),
            "disabled": disabled,
            "entity_id": entry.entity_id,
            "device_id": entry.device_id,
            "availability": availability,
        }
        if entry.area_id is not None:
            assigned = _area(areas, entry.area_id)
        else:
            assigned = parent.get("area") if parent else None
        if assigned:
            entity_target["area"] = assigned
        targets.append(entity_target)
    for device_target in by_device.values():
        readings = explicit.get(device_target["id"]) or observed.get(
            device_target["id"]
        )
        if readings and len(readings) == 1:
            device_target["availability"] = next(iter(readings))
    # Integrations can retain a last reading alongside a disconnected device.
    # An entity with that reading cannot establish that the equipment is online.
    if explicit:
        for target in targets:
            if (
                target["kind"] == "entity"
                and target["availability"] == "online"
                and (parent_id := target["device_id"]) in explicit
            ):
                target["availability"] = by_device[parent_id]["availability"]
    report: ReadyRegistry = {
        "status": "ready",
        "instance_id": instance_id,
        "base_url": base_url(hass),
        "targets": targets,
    }
    payload = json.dumps(report, separators=(",", ":"), ensure_ascii=False).encode()
    if len(payload) > MAX_REGISTRY_BYTES:
        return RegistrySnapshot(unavailable_payload(instance_id, "limit_exceeded"))
    return RegistrySnapshot(payload, report)


def unavailable_payload(
    instance_id: str, reason: Literal["limit_exceeded", "unavailable"]
) -> bytes:
    report: UnavailableRegistry = {
        "status": "unavailable",
        "instance_id": instance_id,
        "reason": reason,
    }
    return json.dumps(report).encode()


def describe_references(
    hass: HomeAssistant,
    instance_id: str | None,
    references: tuple[HomeAssistantReference, ...],
    *,
    markdown: bool = True,
) -> str | None:
    """Resolve selected links locally; missing objects never become another object."""
    if not references:
        return None
    origin = base_url(hass) or ""
    lines = ["Home Assistant"]
    for reference in references:
        kind = reference.kind.value.capitalize()
        if reference.instance_id != instance_id:
            lines.append(f"- {kind} {reference.id} (another Home Assistant instance)")
            continue
        if reference.kind is HomeAssistantKind.DEVICE:
            device = dr.async_get(hass).async_get(
                reference.id, include_composite_devices=False
            )
            if device is None:
                lines.append(f"- Device {reference.id} (removed from Home Assistant)")
                continue
            name = device_name(device)
            disabled = device.disabled_by is not None
            path = f"/config/devices/device/{device.id}"
        else:
            entry = er.async_get(hass).async_get(reference.id)
            if entry is None:
                lines.append(f"- Entity {reference.id} (removed from Home Assistant)")
                continue
            name = entity_name(entry, hass.states.get(entry.entity_id))
            disabled = entry.disabled_by is not None
            path = "/?" + urlencode(
                {
                    "more-info-entity-id": entry.entity_id,
                    "more-info-view": "info",
                }
            )
        label = _display_name(name, reference.id)
        if markdown:
            label = _MARKDOWN.sub(r"\\\1", label)
            link = f"[{label}]({origin}{path})"
        else:
            link = f"{label}: {origin}{path}"
        lines.append(f"- {link}" + (" (disabled)" if disabled else ""))
    return "\n".join(lines)
