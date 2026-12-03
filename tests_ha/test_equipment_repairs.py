"""Online equipment detection through native registries and the companion HTTP path."""

import asyncio
import json
from datetime import timedelta

from freezegun.api import FrozenDateTimeFactory
from homeassistant.core import HomeAssistant
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers import instance_id
from homeassistant.helpers import issue_registry as ir
from homeassistant.util import dt as dt_util
from pytest_homeassistant.common import MockConfigEntry, async_fire_time_changed

from custom_components.home_maintenance import MaintenanceConfigEntry
from custom_components.home_maintenance.const import DOMAIN

from .conftest import Backend

LINKS_PATH = "/v1/integration/equipment-links"


def equipment_issues(hass: HomeAssistant) -> dict[str, ir.IssueEntry]:
    return {
        issue.issue_id.rsplit("_", 1)[-1]: issue
        for issue in ir.async_get(hass).issues.values()
        if issue.domain == DOMAIN
        and issue.translation_key == "equipment_unlinked"
        and issue.active
    }


def device_fixture(
    hass: HomeAssistant,
    platform: str,
    domain: str,
    name: str,
    state: str,
    *,
    service: bool = False,
    model: str | None = None,
    manufacturer: str | None = None,
    hw_version: str | None = None,
) -> tuple[str, er.RegistryEntry]:
    source = MockConfigEntry(domain=platform)
    source.add_to_hass(hass)
    device = dr.async_get(hass).async_get_or_create(
        config_entry_id=source.entry_id,
        identifiers={(platform, name)},
        entry_type=dr.DeviceEntryType.SERVICE if service else None,
        manufacturer=manufacturer,
        model=model,
        hw_version=hw_version,
        name=name,
    )
    entity = er.async_get(hass).async_get_or_create(
        domain, platform, name, config_entry=source, device_id=device.id
    )
    hass.states.async_set(entity.entity_id, state)
    return device.id, entity


def equipment_links(
    backend: Backend, identity: str, references: list[dict[str, str]]
) -> None:
    backend.responses["GET", LINKS_PATH] = (
        200,
        json.dumps({"instance_id": identity, "references": references}).encode(),
        {},
    )


async def test_online_appliance_repair_respects_ignore_and_clears_after_entity_link(
    hass: HomeAssistant,
    entry: MaintenanceConfigEntry,
    backend: Backend,
    freezer: FrozenDateTimeFactory,
) -> None:
    identity = await instance_id.async_get(hass)
    device, entity = device_fixture(
        hass, "unifiprotect", "camera", "Example camera", "streaming"
    )
    device_fixture(hass, "mobile_app", "sensor", "Example phone", "70")
    device_fixture(hass, "template", "switch", "Virtual switch", "on")
    device_fixture(hass, "unifi", "sensor", "Network client", "1")
    device_fixture(hass, "unifiprotect", "camera", "Service", "idle", service=True)
    device_fixture(hass, "unifiprotect", "camera", "Offline camera", "unavailable")
    equipment_links(backend, identity, [])
    coordinator = entry.runtime_data
    await coordinator.async_refresh()
    assert not equipment_issues(hass)
    freezer.tick(timedelta(seconds=61))
    await coordinator.async_refresh()
    assert equipment_issues(hass).keys() == {device}
    issue = equipment_issues(hass)[device]
    assert issue.config_entry_id == entry.entry_id
    assert issue.translation_placeholders == {"device": "Example camera"}
    assert issue.learn_more_url == f"{backend.url}/#equipment"
    assert not issue.is_fixable
    ir.async_ignore_issue(hass, DOMAIN, issue.issue_id, True)
    await coordinator.async_refresh()
    assert equipment_issues(hass)[device].dismissed_version is not None
    equipment_links(
        backend,
        identity,
        [{"kind": "entity", "instance_id": identity, "id": entity.id}],
    )
    await coordinator.async_refresh()
    assert not equipment_issues(hass)
    equipment_links(backend, identity, [])
    await coordinator.async_refresh()
    freezer.tick(timedelta(seconds=61))
    await coordinator.async_refresh()
    assert equipment_issues(hass).keys() == {device}
    assert await hass.config_entries.async_unload(entry.entry_id)
    assert not equipment_issues(hass)


async def test_equipment_repair_requires_fresh_complete_link_and_online_observations(
    hass: HomeAssistant,
    entry: MaintenanceConfigEntry,
    backend: Backend,
    freezer: FrozenDateTimeFactory,
) -> None:
    identity = await instance_id.async_get(hass)
    device, entity = device_fixture(
        hass,
        "unifi",
        "sensor",
        "Example switch",
        "23",
        manufacturer="Ubiquiti Networks",
        model="Example switch model",
        hw_version="1",
    )
    other, _ = device_fixture(hass, "esphome", "cover", "Example shade", "closed")
    linked = {"kind": "device", "instance_id": identity, "id": other}
    equipment_links(backend, identity, [linked])
    coordinator = entry.runtime_data
    await coordinator.async_refresh()
    freezer.tick(timedelta(seconds=61))
    backend.responses["GET", LINKS_PATH] = (503, b"private error", {})
    await coordinator.async_refresh()
    assert not equipment_issues(hass)
    equipment_links(backend, identity, [linked])
    await coordinator.async_refresh()
    assert not equipment_issues(hass)
    freezer.tick(timedelta(seconds=61))
    hass.states.async_set(entity.entity_id, "unavailable")
    hass.states.async_set(entity.entity_id, "23")
    await hass.async_block_till_done()
    await coordinator.async_refresh()
    assert not equipment_issues(hass)
    freezer.tick(timedelta(seconds=61))
    await coordinator.async_refresh()
    assert equipment_issues(hass).keys() == {device}

    backend.responses["GET", LINKS_PATH] = (200, b'{"references": []}', {})
    await coordinator.async_refresh()
    assert equipment_issues(hass).keys() == {device}
    snapshot = next(req for req in reversed(backend.requests) if req.path == LINKS_PATH)
    assert snapshot.query == {"instance_id": identity}
    assert snapshot.headers["X-Maintenance-System-Actor"] == "ha:integration"

    equipment_links(backend, identity, [linked])
    coordinator._unschedule_refresh()
    hass.states.async_set(entity.entity_id, "unavailable")
    await hass.async_block_till_done()
    freezer.tick(timedelta(seconds=1))
    async_fire_time_changed(hass, dt_util.utcnow())
    await hass.async_block_till_done(wait_background_tasks=True)
    assert not equipment_issues(hass)


async def test_late_equipment_link_observation_cannot_recreate_repair_after_unload(
    hass: HomeAssistant,
    entry: MaintenanceConfigEntry,
    backend: Backend,
    freezer: FrozenDateTimeFactory,
) -> None:
    identity = await instance_id.async_get(hass)
    device_fixture(hass, "esphome", "fan", "Example fan", "off")
    coordinator = entry.runtime_data
    equipment_links(backend, identity, [])
    await coordinator.async_refresh()
    freezer.tick(timedelta(seconds=61))
    backend.blocked_path = LINKS_PATH
    backend.requests.clear()
    work = hass.async_create_background_task(
        coordinator.async_report_registry(), "delayed inventory response"
    )
    try:
        async with asyncio.timeout(2):
            while not any(request.path == LINKS_PATH for request in backend.requests):
                backend.request_received.clear()
                await backend.request_received.wait()
        assert await hass.config_entries.async_unload(entry.entry_id)
    finally:
        backend.response_release.set()
        await work
    assert not equipment_issues(hass)


async def test_unifi_access_controller_repair_clears_and_hardware_stays_eligible(
    hass: HomeAssistant,
    entry: MaintenanceConfigEntry,
    backend: Backend,
    freezer: FrozenDateTimeFactory,
) -> None:
    hardware, device_entity = device_fixture(
        hass, "unifi_access", "binary_sensor", "Example access hardware", "on"
    )
    assert device_entity.config_entry_id is not None
    source = hass.config_entries.async_get_entry(device_entity.config_entry_id)
    assert source is not None
    controller = dr.async_get(hass).async_get_or_create(
        config_entry_id=source.entry_id,
        identifiers={("unifi_access", source.entry_id)},
        name="Renamed access controller",
    )
    control = er.async_get(hass).async_get_or_create(
        "switch",
        "unifi_access",
        "site_control",
        config_entry=source,
        device_id=controller.id,
    )
    hass.states.async_set(control.entity_id, "off")
    # A previous release may already have raised this issue.
    ir.async_create_issue(
        hass,
        DOMAIN,
        f"{entry.entry_id}_equipment_{controller.id}",
        config_entry_id=entry.entry_id,
        is_fixable=False,
        severity=ir.IssueSeverity.WARNING,
        translation_key="equipment_unlinked",
        translation_placeholders={"device": "Renamed access controller"},
    )
    equipment_links(backend, await instance_id.async_get(hass), [])
    await entry.runtime_data.async_refresh()
    freezer.tick(timedelta(seconds=61))
    await entry.runtime_data.async_refresh()
    assert equipment_issues(hass).keys() == {hardware}
