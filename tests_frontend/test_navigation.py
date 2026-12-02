"""The shipped app restores routes in a standalone browser and in HA's panel."""

from homeassistant.core import HomeAssistant
from homeassistant.helpers.aiohttp_client import async_get_clientsession
from playwright.async_api import FrameLocator, Page, Route, async_playwright, expect

from tests_ha.test_rust_backend import RustBackend
from tests_ha.test_rust_backend import rust_backend as rust_backend

TASK = "example-clean-filter"
EQUIPMENT = "example-filter"
PANEL_PREFIX = "/app/example-maintenance"
INGRESS_PREFIX = "/api/hassio_ingress/example-session/"


async def seed(hass: HomeAssistant, backend: RustBackend) -> None:
    session = async_get_clientsession(hass)
    for endpoint, id_, record in [
        (
            "items",
            TASK,
            {
                "name": "Example filter",
                "summary": "Clean the filter",
                "timezone": "UTC",
                "schedule": {"kind": "once"},
                "due": "2030-02-17",
            },
        ),
        ("equipment", EQUIPMENT, {"name": "Filter housing", "item_ids": [TASK]}),
    ]:
        async with session.post(
            f"{backend.origin}/v1/{endpoint}",
            json={"id": id_, **record},
            headers={
                "Authorization": f"Bearer {backend.owner_token}",
                "Idempotency-Key": id_,
            },
        ) as response:
            assert response.status == (201 if endpoint == "items" else 200), (
                await response.text()
            )


async def connect(view: Page | FrameLocator, backend: RustBackend) -> None:
    token = view.get_by_label("API token", exact=True)
    await token.fill(backend.owner_token)
    await token.press("Enter")


async def test_standalone_view_and_dialog_history(
    hass: HomeAssistant, rust_backend: RustBackend
) -> None:
    await seed(hass, rust_backend)
    base = f"{rust_backend.origin}/"
    equipment = f"{base}#equipment"
    unit = f"{equipment}/unit/{EQUIPMENT}"
    task = f"{base}items/{TASK}"
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch()
        try:
            page = await browser.new_page()
            await page.goto(base)
            await connect(page, rust_backend)
            equipment_tab = page.get_by_role("link", name="Equipment", exact=True)
            tasks_tab = page.get_by_role("link", name="Tasks", exact=True)
            equipment_dialog = page.get_by_role("dialog", name="Filter housing")
            task_dialog = page.get_by_role("dialog", name="Clean the filter")
            await equipment_tab.click()
            await expect(page).to_have_url(equipment)
            await page.get_by_role("button", name="Filter housing").click()
            await expect(equipment_dialog).to_be_visible()
            await expect(page).to_have_url(unit)

            await page.go_back()
            await expect(page).to_have_url(equipment)
            await expect(equipment_dialog).to_be_hidden()
            await page.go_back()
            await expect(page).to_have_url(base)
            await expect(tasks_tab).to_have_attribute("aria-current", "page")
            await page.go_forward()
            await expect(equipment_tab).to_have_attribute("aria-current", "page")
            await page.go_forward()
            await expect(equipment_dialog).to_be_visible()

            await equipment_dialog.get_by_role("button", name="Edit equipment").click()
            editor = page.get_by_role("dialog", name="Edit equipment")
            await expect(editor).to_be_visible()
            await expect(page).to_have_url(f"{unit}/edit")
            await editor.get_by_label("Name", exact=True).fill("Unsaved fixture value")
            await page.reload()
            await connect(page, rust_backend)
            await expect(editor.get_by_label("Name", exact=True)).to_have_value(
                "Filter housing"
            )
            await page.keyboard.press("Escape")
            await expect(editor).to_be_hidden()
            await expect(page).to_have_url(unit)
            await expect(equipment_dialog).to_be_visible()

            await equipment_dialog.get_by_role("button", name="Edit equipment").click()
            await editor.get_by_label("Location", exact=True).fill("Example workshop")
            await editor.get_by_role("button", name="Save equipment").click()
            await expect(page).to_have_url(unit)
            await expect(equipment_dialog.locator("#equipment-place")).to_have_text(
                "Example workshop"
            )
            await page.go_back()
            await expect(page).to_have_url(equipment)
            await expect(equipment_dialog).to_be_hidden()
            await page.go_forward()
            await expect(equipment_dialog).to_be_visible()

            await equipment_dialog.get_by_role(
                "button", name="Clean the filter"
            ).click()
            await expect(task_dialog).to_be_visible()
            await expect(page).to_have_url(task)
            await expect(tasks_tab).to_have_attribute("aria-current", "page")
            await page.go_back()
            await expect(equipment_dialog).to_be_visible()
            await expect(page).to_have_url(unit)
            await page.go_forward()
            await expect(task_dialog).to_be_visible()
            await task_dialog.get_by_role("button", name="Filter housing").click()
            await expect(equipment_dialog).to_be_visible()
            await expect(page).to_have_url(unit)

            await equipment_dialog.get_by_role(
                "button", name="Close equipment details"
            ).click()
            await expect(equipment_dialog).to_be_hidden()
            await expect(page).to_have_url(equipment)
            await page.get_by_role("button", name="Add equipment").click()
            add_equipment = page.get_by_role("dialog", name="Add equipment")
            await expect(page).to_have_url(f"{equipment}/new")
            await page.reload()
            await connect(page, rust_backend)
            await expect(add_equipment).to_be_visible()
            await add_equipment.get_by_role("button", name="Cancel").click()
            await expect(page).to_have_url(equipment)

            await tasks_tab.click()
            await page.get_by_role("link", name="Clean the filter", exact=True).click()
            await task_dialog.get_by_role("button", name="Edit", exact=True).click()
            edit_item = page.get_by_role("dialog", name="Edit maintenance item")
            await expect(page).to_have_url(f"{task}#edit")
            await page.reload()
            await connect(page, rust_backend)
            await expect(edit_item.get_by_label("Item name", exact=True)).to_have_value(
                "Example filter"
            )
            await edit_item.get_by_role("button", name="Close editor").click()
            await expect(page).to_have_url(task)
            await task_dialog.get_by_role("button", name="Edit", exact=True).click()
            await edit_item.get_by_label("Item name", exact=True).fill("Updated filter")
            await edit_item.get_by_role("button", name="Save changes").click()
            await expect(page).to_have_url(task)
            await expect(edit_item).to_be_hidden()
            await page.go_back()
            await expect(page).to_have_url(base)
            await expect(task_dialog).to_be_hidden()
            await page.get_by_role("button", name="Add item", exact=True).click()
            await expect(page).to_have_url(f"{base}#tasks/new")
            await page.reload()
            await connect(page, rust_backend)
            add_item = page.get_by_role("dialog", name="Add maintenance item")
            await expect(add_item).to_be_visible()
            await add_item.get_by_role("button", name="Cancel", exact=True).click()
            await expect(page).to_have_url(base)

            await page.goto(f"{equipment}/product/missing-product")
            await expect(page).to_have_url(equipment)
            await expect(page.locator("#equipment-error")).to_have_text(
                "Equipment model is unavailable."
            )
            await page.goto(f"{equipment}/unit/missing-unit/edit")
            await expect(page).to_have_url(equipment)
            await expect(page.locator("dialog[open]")).to_have_count(0)
            await page.goto(f"{base}items/missing-task#edit")
            await connect(page, rust_backend)
            await expect(page).to_have_url(base)
            await expect(page.locator("dialog[open]")).to_have_count(0)
        finally:
            await browser.close()


async def panel(route: Route) -> None:
    await route.fulfill(
        content_type="text/html",
        body=f"""<!doctype html>
          <title>Home Assistant panel fixture</title>
          <iframe title="Maintenance" style="width:95%;height:800px"></iframe>
          <script>
          const iframe = document.querySelector('iframe');
          const prefix = {PANEL_PREFIX!r};
          function publish() {{
            iframe.contentWindow.postMessage({{
              type: 'home-assistant/properties',
              route: {{prefix, path: location.pathname.slice(prefix.length)}},
            }}, location.origin);
          }}
          addEventListener('message', event => {{
            if (event.source !== iframe.contentWindow ||
                event.origin !== location.origin)
              return;
            if (event.data.type === 'home-assistant/subscribe-properties') publish();
            if (event.data.type === 'home-assistant/navigate') {{
              const {{data, replace}} = event.data.options;
              const method = replace ? 'replaceState' : 'pushState';
              history[method](data, '', event.data.path);
              publish();
            }}
          }});
          addEventListener('popstate', publish);
          iframe.src = {INGRESS_PREFIX!r};
          </script>""",
    )


async def test_home_assistant_panel_owns_the_visible_route(
    hass: HomeAssistant, rust_backend: RustBackend
) -> None:
    await seed(hass, rust_backend)
    base = f"{rust_backend.origin}{PANEL_PREFIX}"
    equipment = f"{base}/equipment"
    unit = f"{equipment}/unit/{EQUIPMENT}"
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch()
        try:
            page = await browser.new_page(viewport={"width": 1280, "height": 900})

            async def forward_ingress(route: Route) -> None:
                suffix = route.request.url.removeprefix(
                    rust_backend.origin + INGRESS_PREFIX
                )
                response = await route.fetch(url=f"{rust_backend.origin}/{suffix}")
                if route.request.resource_type == "document":
                    html = (await response.text()).replace(
                        '<base href="/">', f'<base href="{INGRESS_PREFIX}">'
                    )
                    await route.fulfill(response=response, body=html)
                else:
                    await route.fulfill(response=response)

            await page.route(
                f"{rust_backend.origin}{INGRESS_PREFIX}**", forward_ingress
            )
            await page.route(
                lambda url: url == base or url.startswith(f"{base}/"), panel
            )
            await page.goto(base)
            frame = page.frame_locator("iframe[title=Maintenance]")
            await connect(frame, rust_backend)
            equipment_tab = frame.get_by_role("link", name="Equipment", exact=True)
            await expect(equipment_tab).to_have_attribute("href", equipment)
            task = frame.get_by_role("link", name="Clean the filter", exact=True)
            await expect(task).to_have_attribute("href", f"{base}/items/{TASK}")
            await equipment_tab.click()
            await expect(page).to_have_url(equipment)
            await frame.get_by_role("button", name="Filter housing").click()
            await expect(page).to_have_url(unit)
            dialog = frame.get_by_role("dialog", name="Filter housing")
            await expect(dialog).to_be_visible()
            await page.go_back()
            await expect(page).to_have_url(equipment)
            await expect(dialog).to_be_hidden()
            await page.go_back()
            await expect(page).to_have_url(base)
            await expect(task).to_be_visible()
            await page.go_forward()
            await expect(page).to_have_url(equipment)
            await page.go_forward()
            await expect(dialog).to_be_visible()
            await dialog.get_by_role("button", name="Edit equipment").click()
            await expect(page).to_have_url(f"{unit}/edit")
            await page.reload()
            await connect(frame, rust_backend)
            editor = frame.get_by_role("dialog", name="Edit equipment")
            await expect(editor).to_be_visible()
            await editor.get_by_role("button", name="Cancel", exact=True).click()
            await expect(page).to_have_url(unit)
            await expect(dialog).to_be_visible()
            await dialog.get_by_role("button", name="Close equipment details").click()
            await expect(page).to_have_url(equipment)
            await expect(dialog).to_be_hidden()
        finally:
            await browser.close()
