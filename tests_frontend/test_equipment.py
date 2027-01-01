"""Browse equipment and its linked Home Assistant locations in the shipped UI."""

from pathlib import Path
from typing import Literal, TypedDict

from aiohttp import ClientSession
from homeassistant.core import HomeAssistant
from homeassistant.helpers.aiohttp_client import async_get_clientsession
from playwright.async_api import Page, async_playwright, expect

from tests_ha.test_rust_backend import RustBackend
from tests_ha.test_rust_backend import rust_backend as rust_backend

INSTANCE = "fixture-home-assistant"


class DeviceReference(TypedDict):
    kind: Literal["device"]
    id: str
    instance_id: str


def device(id_: str, instance: str = INSTANCE) -> DeviceReference:
    return {"kind": "device", "id": id_, "instance_id": instance}


async def import_equipment(
    session: ClientSession,
    backend: RustBackend,
    equipment: list[dict[str, object]],
    *,
    archive: bool,
    product_photo: str | None = None,
) -> None:
    url = f"{backend.origin}/v1/equipment-imports"
    auth = {"Authorization": f"Bearer {backend.owner_token}"}
    catalog = {
        "catalog": {
            "equipment": equipment,
            "products": [
                {
                    "id": "example-controller",
                    "name": "Example controller family",
                    "manufacturer": "Honeywell",
                    "model": "CM-5",
                    "category": "Control systems",
                    "photo_sha256": product_photo,
                }
            ],
        },
        "archive_missing": archive,
    }
    async with session.post(f"{url}/preview", json=catalog, headers=auth) as response:
        assert response.status == 200, await response.text()
        preview = await response.json()
    async with session.post(
        url,
        json={"input": catalog, "preview_token": preview["preview_token"]},
        headers=auth | {"Idempotency-Key": f"example-equipment-archive-{archive}"},
    ) as response:
        assert response.status == 200, await response.text()


async def publish_areas(
    session: ClientSession,
    backend: RustBackend,
    *,
    garage_area: str = "Garage",
    garage_availability: Literal["online", "offline"] = "online",
) -> None:
    async with session.put(
        f"{backend.origin}/v1/integration/registry",
        json={
            "status": "ready",
            "instance_id": INSTANCE,
            "base_url": None,
            "targets": [
                {
                    "id": id_,
                    "kind": "device",
                    "name": f"Example {id_}",
                    "disabled": False,
                    "area": {"id": id_, "name": area},
                    "availability": availability,
                }
                for id_, area, availability in [
                    ("garage", garage_area, garage_availability),
                    ("back-hall", "Back Hall", "offline"),
                    ("office", "Office", "online"),
                ]
            ],
        },
        headers={
            "Authorization": f"Bearer {backend.integration_token}",
            "X-Maintenance-System-Actor": "ha:integration",
        },
    ) as response:
        assert response.status == 204, await response.text()


async def populate_equipment(
    hass: HomeAssistant, backend: RustBackend, *, product_photo: str | None = None
) -> None:
    session = async_get_clientsession(hass)
    auth = {"Authorization": f"Bearer {backend.owner_token}"}
    async with session.post(
        f"{backend.origin}/v1/items",
        headers=auth | {"Idempotency-Key": "example-printer-paper-tray"},
        json={
            "id": "example-printer-paper-tray",
            "name": "Example printer",
            "summary": "Check paper tray",
            "timezone": "UTC",
            "schedule": {"kind": "once"},
            "due": "2030-02-17",
        },
    ) as response:
        assert response.status == 201, await response.text()
    await publish_areas(session, backend)

    equipment: list[dict[str, object]] = [
        {
            "id": "example-workshop",
            "name": "Workshop controller",
            "product_id": "example-controller",
            "location": "Catalog Utility Room",
            "home_assistant": [device("garage")],
        },
        {
            "id": "example-garden",
            "name": "Garden controller",
            "product_id": "example-controller",
            "location": "Catalog Porch",
            "home_assistant": [device("back-hall")],
        },
        {
            "id": "example-printer",
            "name": "Receipt Printer",
            "part_of": "example-workshop",
            "manufacturer": "Epson",
            "model": "TM-m30 (M335A)",
            "category": "Printers",
            "item_ids": ["example-printer-paper-tray"],
            "reorder_url": "https://example.com/printer",
            "resources": [
                {
                    "kind": "reorder",
                    "label": "Thermal paper",
                    "url": "https://example.com/paper",
                }
            ],
        },
        {
            "id": "example-other-printer",
            "name": "Label printer",
            "part_of": "example-garden",
            "manufacturer": "Epson",
            "model": "Label printer",
            "category": "Printers",
            "location": "Catalog Desk",
            "home_assistant": [device("office")],
        },
        {
            "id": "example-dueling-areas",
            "name": "Shared sensor",
            "part_of": "example-workshop",
            "category": "Sensors",
            "location": "Fallback Workroom",
            "home_assistant": [device("garage"), device("office")],
        },
        {
            "id": "example-older",
            "name": "Legacy monitor",
            "status": "installed",
            "location": "Storage",
            "home_assistant": [device("garage", "different-home-assistant")],
        },
        {"id": "example-retired", "name": "Retired receiver", "status": "retired"},
        {
            "id": "example-receiver-remote",
            "name": "Spare remote",
            "part_of": "example-retired",
        },
    ]
    await import_equipment(
        session,
        backend,
        [*equipment, {"id": "example-archived", "name": "Archived scanner"}],
        archive=False,
        product_photo=product_photo,
    )
    await import_equipment(
        session, backend, equipment, archive=True, product_photo=product_photo
    )


async def connect(page: Page, backend: RustBackend) -> None:
    await page.get_by_label("API token", exact=True).fill(backend.owner_token)
    await page.get_by_role("button", name="Connect", exact=True).click()


async def verify_layout(page: Page, tmp_path: Path, name: str) -> None:
    panel = page.locator("#equipment-view")
    assert not await panel.evaluate("panel => panel.scrollWidth > panel.clientWidth")
    for field in await panel.get_by_role("combobox").all():
        bounds = await field.bounding_box()
        assert bounds is not None
        assert bounds["width"] >= 44 and bounds["height"] >= 44
    await page.screenshot(path=str(tmp_path / f"{name}.png"))


async def test_catalog_filters_resolve_home_assistant_locations_and_browse_parts(
    hass: HomeAssistant, rust_backend: RustBackend, tmp_path: Path
) -> None:
    await populate_equipment(hass, rust_backend)
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch()
        try:
            page = await browser.new_page(viewport={"width": 390, "height": 844})
            await page.goto(rust_backend.origin)
            await connect(page, rust_backend)
            await page.get_by_role("link", name="Equipment", exact=True).click()
            grid = page.locator("#equipment-grid")
            card = grid.get_by_role("link", name="Example controller family")
            await expect(card).to_contain_text("Back Hall")
            await expect(card).to_contain_text("Garage")
            await expect(card).to_contain_text("Honeywell · CM-5 · 2 units")
            await expect(
                card.get_by_text("Location differs", exact=True)
            ).to_be_visible()
            await expect(
                grid.get_by_role("link", name="Receipt Printer")
            ).to_have_count(0)
            legacy = grid.get_by_role("link", name="Legacy monitor")
            await expect(legacy.locator(".equipment-card-meta")).to_have_text("Storage")
            await verify_layout(page, tmp_path, "equipment-mobile")

            original_size = page.viewport_size
            assert original_size
            manufacturer = page.get_by_role("combobox", name="Manufacturer", exact=True)
            await page.set_viewport_size({"width": 669, "height": 867})
            await expect(manufacturer).to_be_visible()
            await page.set_viewport_size(original_size)
            await expect(manufacturer).to_be_hidden()
            await page.get_by_text("Filters", exact=True).click()
            location = page.get_by_role("combobox", name="Location", exact=True)
            category = page.get_by_role("combobox", name="Category", exact=True)
            search = page.get_by_role("searchbox", name="Search", exact=True)
            await manufacturer.select_option(label="Epson")
            await location.select_option(label="Garage")
            await category.select_option(label="Printers")
            await search.fill("receipt")
            await expect(page.locator("#equipment-status")).to_have_text(
                "1 item · 1 unit · 1 component"
            )
            await expect(card).to_contain_text("1 matching component")
            await search.focus()
            await page.set_viewport_size({"width": 951, "height": 585})
            await expect(search).to_be_focused()
            await page.set_viewport_size(original_size)
            await expect(search).to_have_value("receipt")
            await expect(location).to_be_visible()
            await expect(card).to_contain_text("1 matching component")
            await search.fill("label")
            await expect(
                page.get_by_text("No equipment matches these filters.")
            ).to_be_visible()
            await search.fill("receipt")
            await card.click()
            product = page.get_by_role("dialog", name="Example controller family")
            await expect(
                product.get_by_role("link", name="Garden controller")
            ).to_have_count(0)
            workshop_link = product.get_by_role("link", name="Workshop controller")
            await expect(workshop_link).to_have_attribute(
                "href",
                f"{rust_backend.origin}/#equipment/unit/example-workshop",
            )
            await workshop_link.click()
            workshop = page.get_by_role("dialog", name="Workshop controller")
            await expect(
                workshop.get_by_text("Garage · Honeywell · CM-5")
            ).to_be_visible()
            await expect(
                workshop.get_by_text(
                    "Home Assistant area is Garage. "
                    "Catalog location is Catalog Utility Room."
                )
            ).to_be_visible()
            await page.screenshot(path=str(tmp_path / "system-mobile.png"))
            await workshop.get_by_role("link", name="Shared sensor").click()
            sensor = page.get_by_role("dialog", name="Shared sensor")
            await expect(sensor.locator("#equipment-place")).to_have_text(
                "Fallback Workroom"
            )
            await expect(
                sensor.get_by_text("Catalog location is", exact=False)
            ).to_have_count(0)
            await sensor.get_by_role("link", name="Workshop controller").click()
            await workshop.get_by_role("link", name="Receipt Printer").click()
            printer = page.get_by_role("dialog", name="Receipt Printer")
            await expect(
                printer.get_by_role("link", name="Original product")
            ).to_have_attribute("href", "https://example.com/printer")
            supplies = printer.locator("section").filter(
                has=page.get_by_role("heading", name="Replacement parts & supplies")
            )
            await expect(supplies.get_by_role("link")).to_have_count(1)
            await expect(
                supplies.get_by_role("link", name="Thermal paper")
            ).to_have_attribute("href", "https://example.com/paper")
            await expect(printer.locator("#equipment-place")).to_have_text(
                "Garage · Epson · TM-m30 (M335A)"
            )
            assert page.url.endswith("#equipment/unit/example-printer")
            await page.screenshot(path=str(tmp_path / "component-mobile.png"))

            await page.set_viewport_size({"width": 1440, "height": 900})
            await page.reload()
            await connect(page, rust_backend)
            await expect(printer).to_be_visible()
            await printer.get_by_role("link", name="Check paper tray").click()
            task = page.get_by_role("dialog", name="Check paper tray")
            await expect(task).to_be_visible()
            await task.get_by_role("link", name="Receipt Printer").click()
            await expect(printer).to_be_visible()
            await printer.get_by_role("button", name="Close equipment details").click()
            await verify_layout(page, tmp_path, "equipment-desktop")

            await card.click()
            await product.get_by_role("link", name="Garden controller").click()
            garden = page.get_by_role("dialog", name="Garden controller")
            await expect(garden.locator("#equipment-place")).to_have_text(
                "Back Hall · Honeywell · CM-5"
            )
            await expect(
                garden.get_by_text("Catalog Porch", exact=False)
            ).to_have_count(0)
            await garden.get_by_role("link", name="Label printer").click()
            label = page.get_by_role("dialog", name="Label printer")
            await expect(label.locator("#equipment-place")).to_have_text(
                "Office · Epson"
            )
            await expect(
                label.get_by_text("Catalog location is Catalog Desk.", exact=False)
            ).to_be_visible()
            await label.get_by_role("button", name="Close equipment details").click()

            await publish_areas(
                async_get_clientsession(hass),
                rust_backend,
                garage_area="Front Hall",
                garage_availability="offline",
            )
            await card.click()
            await product.get_by_role("link", name="Workshop controller").click()
            await expect(workshop.locator("#equipment-place")).to_have_text(
                "Front Hall · Honeywell · CM-5"
            )
            await expect(
                workshop.get_by_text("Catalog Utility Room", exact=False)
            ).to_have_count(0)
            await workshop.get_by_role("button", name="Close equipment details").click()
            await expect(card).to_be_focused()
            if not await location.is_visible():
                await page.get_by_text("Filters", exact=True).click()
            await location.select_option(label="Front Hall")
            await expect(
                card.get_by_text("Location differs", exact=True)
            ).to_have_count(0)
            await location.select_option(value="")

            retired = grid.get_by_role("link", name="Retired receiver")
            archived = grid.get_by_role("link", name="Archived scanner")
            remote = grid.get_by_role("link", name="Spare remote")
            await expect(retired).to_have_count(0)
            await expect(archived).to_have_count(0)
            await search.fill("Spare remote")
            await expect(remote).to_be_visible()
            await page.get_by_label("Show retired", exact=True).check()
            await expect(retired.locator(".equipment-card-meta")).to_have_text(
                "Retired · 1 matching component"
            )
            await expect(remote).to_have_count(0)
            await retired.click()
            receiver = page.get_by_role("dialog", name="Retired receiver", exact=True)
            await expect(
                receiver.get_by_role("link", name="Spare remote")
            ).to_be_visible()
            await receiver.get_by_role("button", name="Close equipment details").click()
            await search.clear()
            await expect(archived).to_have_count(0)
            await page.get_by_label("Show archived", exact=True).check()
            await expect(archived.get_by_text("Archived", exact=True)).to_be_visible()
            await page.get_by_label("Show retired", exact=True).uncheck()
            await expect(retired).to_have_count(0)
            await expect(archived).to_be_visible()
            await page.get_by_role("button", name="Add equipment").click()
            editor = page.get_by_role("dialog", name="Add equipment")
            status = editor.get_by_role("combobox", name="Status", exact=True)
            await expect(status.locator("option")).to_have_text(["Current", "Retired"])
            await expect(status).to_have_value("current")
            maker = editor.get_by_role("combobox", name="Manufacturer", exact=True)
            await maker.select_option(label="Epson")
            await editor.get_by_label("Name", exact=True).fill("Spare printer")
            await editor.get_by_role("button", name="Save equipment").click()
            spare = page.get_by_role("dialog", name="Spare printer")
            await expect(spare.locator("#equipment-place")).to_have_text("Epson")
        finally:
            await browser.close()
