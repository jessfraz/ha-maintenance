"""Reconcile the catalog cards and their photos through the shipped application."""

import asyncio
import hashlib
import os
import struct
import zlib
from collections.abc import AsyncGenerator, AsyncIterator
from contextlib import asynccontextmanager

import pytest
from aiohttp import ClientSession
from homeassistant.core import HomeAssistant
from homeassistant.helpers.aiohttp_client import async_get_clientsession
from playwright.async_api import (
    Browser,
    ElementHandle,
    Locator,
    Page,
    Request,
    async_playwright,
    expect,
)

from tests_frontend.test_equipment import connect, populate_equipment, publish_areas
from tests_ha.test_rust_backend import RustBackend
from tests_ha.test_rust_backend import rust_backend as rust_backend


@pytest.fixture
async def catalog_page(monkeypatch: pytest.MonkeyPatch) -> AsyncIterator[Page]:
    """Use the installed browser in a background target when running on the desktop."""
    endpoint = os.environ.get("MAINTENANCE_TEST_CHROME_CDP")
    if endpoint:
        monkeypatch.setenv("PW_CHROMIUM_ATTACH_TO_OTHER", "1")
    async with async_playwright() as playwright:
        browser = await (
            playwright.chromium.connect_over_cdp(endpoint, no_defaults=True)
            if endpoint
            else playwright.chromium.launch()
        )
        try:
            if endpoint:
                async with background_page(browser) as page:
                    yield page
            else:
                yield await browser.new_page(viewport={"width": 1150, "height": 920})
        finally:
            await browser.close()


@asynccontextmanager
async def background_page(browser: Browser) -> AsyncGenerator[Page]:
    control = await browser.new_browser_cdp_session()
    target_id = None
    try:
        for _ in range(3):
            before = set(
                (await control.send("Target.getBrowserContexts"))["browserContextIds"]
            )
            context = await browser.new_context(viewport={"width": 1150, "height": 920})
            try:
                after = set(
                    (await control.send("Target.getBrowserContexts"))[
                        "browserContextIds"
                    ]
                )
                created = after - before
                if len(created) == 1:
                    async with context.expect_page() as opened:
                        target = await control.send(
                            "Target.createTarget",
                            {
                                "url": "about:blank",
                                "browserContextId": created.pop(),
                                "hidden": True,
                                "background": True,
                            },
                        )
                        target_id = target["targetId"]
                    yield await opened.value
                    return
            finally:
                await context.close()
            await asyncio.sleep(0.1)
        pytest.fail("A task-owned Chrome context could not be identified.")
    finally:
        try:
            if target_id:
                for attempt in range(50):
                    targets = (await control.send("Target.getTargets"))["targetInfos"]
                    if not any(target["targetId"] == target_id for target in targets):
                        break
                    if attempt == 10:
                        await control.send(
                            "Target.closeTarget", {"targetId": target_id}
                        )
                    await asyncio.sleep(0.1)
                else:
                    pytest.fail("A task-owned Chrome target remained open.")
        finally:
            await control.detach()


def png(width: int) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data))
        )

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, 1, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(b"\x00" + b"\x12\x80\xc0" * width))
        + chunk(b"IEND", b"")
    )


async def same_element(loc: Locator, original: ElementHandle) -> bool:
    return bool(
        await loc.evaluate("(element, original) => element === original", original)
    )


async def upload_photo(session: ClientSession, backend: RustBackend) -> str:
    image = png(3)
    digest = hashlib.sha256(image).hexdigest()
    async with session.put(
        f"{backend.origin}/v1/equipment-photos/{digest}",
        data=image,
        headers={
            "Authorization": f"Bearer {backend.owner_token}",
            "Content-Type": "image/png",
        },
    ) as response:
        assert response.status == 204, await response.text()
    return digest


async def test_catalog_keeps_matching_cards_and_reconciles_changes(
    hass: HomeAssistant, rust_backend: RustBackend, catalog_page: Page
) -> None:
    session = async_get_clientsession(hass)
    await populate_equipment(
        hass, rust_backend, product_photo=await upload_photo(session, rust_backend)
    )
    page = catalog_page
    photo_requests: list[str] = []

    def photo_request(request: Request) -> None:
        if request.url.endswith("/photo"):
            photo_requests.append(request.url)

    page.on("request", photo_request)
    await page.goto(rust_backend.origin)
    await connect(page, rust_backend)
    await page.get_by_role("link", name="Equipment", exact=True).click()
    grid = page.locator("#equipment-grid")
    search = page.get_by_role("searchbox", name="Search", exact=True)
    group = grid.locator(".equipment-card").filter(has_text="Example controller family")
    picture = group.locator("img")
    await expect(picture).to_be_visible()
    original_group = await group.element_handle()
    original_picture = await picture.element_handle()
    group_photo = (
        f"{rust_backend.origin}/v1/equipment-products/example-controller/photo"
    )

    for term in ("Example controller family", "Example controller", ""):
        await search.fill(term)
        await expect(group).to_contain_text("2 units")
        assert await same_element(group, original_group), "Matching card was replaced"
        assert await same_element(picture, original_picture), (
            "Matching photo was replaced"
        )
    assert photo_requests.count(group_photo) == 1

    await search.fill("Receipt Printer")
    await expect(group).to_contain_text("1 unit · 1 matching component")
    assert await same_element(group, original_group)
    assert await same_element(picture, original_picture)
    await group.click()
    dialog = page.get_by_role("dialog", name="Example controller family")
    await expect(dialog.get_by_role("link", name="Garden controller")).to_have_count(0)
    await expect(dialog.get_by_role("link", name="Workshop controller")).to_be_visible()
    await dialog.get_by_role("button", name="Close equipment details").click()
    await expect(group).to_be_focused()

    await search.clear()
    await publish_areas(
        session, rust_backend, garage_area="Front Hall", garage_availability="offline"
    )
    await group.click()
    await expect(dialog.get_by_role("link", name="Garden controller")).to_be_visible()
    await dialog.get_by_role("link", name="Workshop controller").click()
    workshop = page.get_by_role("dialog", name="Workshop controller")
    await expect(workshop.locator("#equipment-place")).to_contain_text("Front Hall")
    await workshop.get_by_role("button", name="Close equipment details").click()
    await expect(group).to_contain_text("Front Hall")
    location = page.get_by_role("combobox", name="Location", exact=True)
    await location.select_option(label="Front Hall")
    await expect(group.get_by_text("Location differs")).to_have_count(0)
    assert await same_element(group, original_group)
    assert await same_element(picture, original_picture)
    assert photo_requests.count(group_photo) == 1
    await location.select_option(value="")

    await search.fill("unlisted equipment")
    await expect(group).to_have_count(0)
    assert not await original_group.evaluate("element => element.isConnected")
    await search.clear()
    await expect(group).to_be_visible()
    assert not await same_element(group, original_group)

    await page.get_by_role("button", name="Add equipment").click()
    editor = page.get_by_role("dialog", name="Add equipment")
    await editor.get_by_label("Name", exact=True).fill("Test meter")
    await editor.locator("input[type=file]").set_input_files(
        {"name": "one.png", "mimeType": "image/png", "buffer": png(1)}
    )
    await editor.get_by_role("button", name="Save equipment").click()
    meter = page.get_by_role("dialog", name="Test meter")
    await meter.get_by_role("button", name="Close equipment details").click()
    meter_card = grid.get_by_role("link", name="Test meter")
    meter_picture = meter_card.locator("img")
    await expect(meter_picture).to_be_visible()
    original_meter = await meter_card.element_handle()
    old_photo = await meter_picture.element_handle()
    await meter_card.click()
    await meter.get_by_role("button", name="Edit equipment").click()
    editor = page.get_by_role("dialog", name="Edit equipment")
    await editor.get_by_label("Name", exact=True).fill("Updated meter")
    await editor.locator("input[type=file]").set_input_files(
        {"name": "two.png", "mimeType": "image/png", "buffer": png(2)}
    )
    await editor.get_by_role("button", name="Save equipment").click()
    updated = page.get_by_role("dialog", name="Updated meter")
    await updated.get_by_role("button", name="Close equipment details").click()
    new_card = grid.get_by_role("link", name="Updated meter")
    new_photo = new_card.locator("img")
    await expect(new_photo).to_be_visible()
    assert await same_element(new_card, original_meter)
    assert not await same_element(new_photo, old_photo)
    assert await new_photo.evaluate("image => image.naturalWidth") == 2
    await new_card.click()
    await expect(updated).to_be_visible()
    await updated.get_by_role("button", name="Close equipment details").click()
    current_meter = await new_card.element_handle()
    await page.get_by_role("link", name="Tasks", exact=True).click()
    await expect(grid.locator(".equipment-card")).to_have_count(0)
    assert not await current_meter.evaluate("element => element.isConnected")
    await page.get_by_role("link", name="Equipment", exact=True).click()
    await expect(new_photo).to_be_visible()
