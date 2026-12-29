"""The shipped app restores routes in a standalone browser and in HA's panel."""

from datetime import UTC, datetime, timedelta

from homeassistant.core import HomeAssistant
from homeassistant.helpers.aiohttp_client import async_get_clientsession
from playwright.async_api import FrameLocator, Page, Route, async_playwright, expect

from tests_ha.test_rust_backend import RustBackend
from tests_ha.test_rust_backend import rust_backend as rust_backend

TASK = "example-clean-filter"
EQUIPMENT = "example-filter"
PANEL_PREFIX = "/app/example-maintenance"
INGRESS_PREFIX = "/api/hassio_ingress/example-session/"


async def seed(
    hass: HomeAssistant,
    backend: RustBackend,
    *,
    equipment_details: dict[str, object] | None = None,
    task_details: dict[str, object] | None = None,
) -> None:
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
                **(task_details or {}),
            },
        ),
        (
            "equipment",
            EQUIPMENT,
            {"name": "Filter housing", "item_ids": [TASK], **(equipment_details or {})},
        ),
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
            await page.get_by_role("link", name="Filter housing").click()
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

            await equipment_dialog.get_by_role("link", name="Clean the filter").click()
            await expect(task_dialog).to_be_visible()
            await expect(page).to_have_url(task)
            await expect(tasks_tab).to_have_attribute("aria-current", "page")
            await page.go_back()
            await expect(equipment_dialog).to_be_visible()
            await expect(page).to_have_url(unit)
            await page.go_forward()
            await expect(task_dialog).to_be_visible()
            await task_dialog.get_by_role("link", name="Filter housing").click()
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
            edit_item = page.get_by_role("dialog", name="Edit task")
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
            await page.get_by_role("button", name="Add task", exact=True).click()
            await expect(page).to_have_url(f"{base}#tasks/new")
            await page.reload()
            await connect(page, rust_backend)
            add_item = page.get_by_role("dialog", name="Add task")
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
            search = frame.get_by_role("searchbox", name="Search maintenance items")
            await expect(search).to_be_hidden()
            await frame.get_by_role("button", name="Search and filter tasks").click()
            await expect(search).to_be_focused()
            await search.press("Escape")
            await expect(search).to_be_hidden()
            await equipment_tab.click()
            await expect(page).to_have_url(equipment)
            housing = frame.get_by_role("link", name="Filter housing")
            await expect(housing).to_have_attribute("href", unit)
            await housing.click()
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


async def test_filtered_equipment_can_clear_search_and_facets(
    hass: HomeAssistant, rust_backend: RustBackend
) -> None:
    await seed(hass, rust_backend, equipment_details={"location": "Example workshop"})
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch()
        try:
            page = await browser.new_page(viewport={"width": 390, "height": 844})
            await page.goto(f"{rust_backend.origin}/#equipment")
            await connect(page, rust_backend)
            search = page.get_by_role("searchbox", name="Search")
            await page.get_by_text("Filters", exact=True).click()
            location = page.get_by_role("combobox", name="Location", exact=True)
            await location.select_option(label="Example workshop")
            await search.fill("no fictional equipment matches this")
            await expect(
                page.get_by_text("No equipment matches these filters.")
            ).to_be_visible()
            await page.get_by_role("button", name="Clear search and filters").click(
                timeout=3500
            )
            await expect(search).to_have_value("")
            await expect(location).to_have_value("")
            await expect(search).to_be_focused()
            await expect(page.locator(".equipment-card")).to_have_count(1)
            assert "no fictional equipment" not in page.url
        finally:
            await browser.close()


async def test_catalog_equipment_links_to_its_bookmark(
    hass: HomeAssistant, rust_backend: RustBackend
) -> None:
    await seed(hass, rust_backend)
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch()
        try:
            page = await browser.new_page()
            route = f"{rust_backend.origin}/#equipment/unit/{EQUIPMENT}"
            await page.goto(f"{rust_backend.origin}/#equipment")
            await connect(page, rust_backend)
            card = page.get_by_role("link", name="Filter housing", exact=True)
            await expect(card).to_have_attribute("href", route, timeout=3500)
            await expect(card).to_contain_text("Due ")
            await expect(card.locator("img")).to_have_count(0)
            await card.click()
            await expect(page).to_have_url(route)
            await expect(
                page.get_by_role("dialog", name="Filter housing")
            ).to_be_visible()
        finally:
            await browser.close()


async def test_long_equipment_dialog_keeps_close_visible(
    hass: HomeAssistant, rust_backend: RustBackend
) -> None:
    await seed(
        hass,
        rust_backend,
        equipment_details={
            "resources": [
                {
                    "kind": "manual",
                    "label": f"Example manual {index}",
                    "url": f"https://example.invalid/manual/{index}",
                }
                for index in range(16)
            ]
        },
    )
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch()
        try:
            page = await browser.new_page(viewport={"width": 390, "height": 600})
            await page.goto(f"{rust_backend.origin}/#equipment/unit/{EQUIPMENT}")
            await connect(page, rust_backend)
            dialog = page.get_by_role("dialog", name="Filter housing")
            close = dialog.get_by_role("button", name="Close equipment details")
            await dialog.get_by_role(
                "link", name="Example manual 15 (opens in a new tab)"
            ).scroll_into_view_if_needed()
            await expect(close).to_be_in_viewport(timeout=3500)
            await close.click()
            await expect(dialog).to_be_hidden()
            await expect(page).to_have_url(f"{rust_backend.origin}/#equipment")
        finally:
            await browser.close()


async def test_task_queue_links_restore_the_search_and_return_focus(
    hass: HomeAssistant, rust_backend: RustBackend, browser_page: Page
) -> None:
    due = (datetime.now(UTC).date() + timedelta(days=8)).isoformat()
    await seed(hass, rust_backend, task_details={"due": due})
    page = browser_page
    await page.goto(rust_backend.origin)
    await connect(page, rust_backend)
    search = page.get_by_role("searchbox", name="Search maintenance items")
    await search.fill("filter")
    filtered = f"{rust_backend.origin}/#tasks/active/q=filter"
    await expect(page).to_have_url(filtered)
    task = page.get_by_role("link", name="Clean the filter")
    await expect(page.locator("#list h2")).to_have_text(["Coming up"])
    await expect(task.locator("time")).to_have_attribute("datetime", due)
    await expect(task).to_contain_text("Example filter")
    await task.click()
    await expect(page).to_have_url(f"{filtered}/items/{TASK}")
    await page.reload()
    await connect(page, rust_backend)
    dialog = page.get_by_role("dialog", name="Clean the filter")
    await expect(dialog).to_be_visible()
    await dialog.get_by_role("button", name="Close item").click()
    await expect(page).to_have_url(filtered)
    await expect(search).to_have_value("filter")
    await expect(task).to_be_focused()

    view = page.get_by_role("combobox", name="View", exact=True)
    await view.select_option("archived")
    await expect(view).to_have_value("archived")
    await expect(page).to_have_url(f"{rust_backend.origin}/#tasks/archived/q=filter")
    await expect(task).to_have_count(0)
    await page.go_back()
    await expect(task).to_be_visible()
    await expect(page).to_have_url(filtered)
    await search.fill("fixture / + %")
    await page.reload()
    await connect(page, rust_backend)
    await expect(search).to_have_value("fixture / + %")


async def test_secondary_task_actions_open_on_demand(
    hass: HomeAssistant, rust_backend: RustBackend, browser_page: Page
) -> None:
    await seed(hass, rust_backend)
    await browser_page.goto(f"{rust_backend.origin}/items/{TASK}")
    await connect(browser_page, rust_backend)
    detail = browser_page.get_by_role("dialog", name="Clean the filter")
    await expect(detail.get_by_role("button", name="Edit", exact=True)).to_be_visible()
    copy = detail.get_by_role("button", name="Copy link")
    archive = detail.get_by_role("button", name="Archive", exact=True)
    await expect(copy).to_be_hidden()
    await expect(archive).to_be_hidden()
    more = detail.get_by_text("More actions", exact=True)
    await more.focus()
    await more.press("Enter")
    await expect(copy).to_be_visible()
    await expect(archive).to_be_visible()
    await more.press("Enter")
    await expect(archive).to_be_hidden()
    await expect(more).to_be_focused()


async def test_phone_task_actions_stay_with_their_headings(
    hass: HomeAssistant, rust_backend: RustBackend, browser_page: Page
) -> None:
    page = browser_page
    await page.set_viewport_size({"width": 390, "height": 844})
    await page.goto(rust_backend.origin)
    await connect(page, rust_backend)
    add = page.get_by_role("button", name="Add task", exact=True)
    refresh = page.get_by_role("button", name="Refresh maintenance")
    await expect(add).to_be_visible()
    await expect(refresh).to_be_visible()
    for title, action in (
        (page.locator("#home"), add),
        (page.locator("#queue-title"), refresh),
    ):
        heading = await title.bounding_box()
        button = await action.bounding_box()
        assert heading and button
        assert heading["y"] < button["y"] + button["height"]
        assert button["y"] < heading["y"] + heading["height"]
        assert button["x"] >= heading["x"] + heading["width"]


async def test_recurring_completions_count_events_but_history_lists_tasks_once(
    hass: HomeAssistant, rust_backend: RustBackend, browser_page: Page
) -> None:
    await seed(
        hass,
        rust_backend,
        task_details={
            "schedule": {
                "kind": "recurring",
                "interval": {"days": 1, "months": 0, "years": 0},
            }
        },
    )
    page = browser_page
    await page.goto(rust_backend.origin)
    await connect(page, rust_backend)
    task = page.get_by_role("link", name="Clean the filter")
    await task.click()
    dialog = page.get_by_role("dialog", name="Clean the filter")
    for count in (1, 2):
        await dialog.get_by_role("button", name="Mark maintenance done").click()
        await expect(dialog.locator("#events > li time")).to_have_count(count)
        if count == 1:
            await dialog.get_by_role("button", name="Close item").click()
            await expect(
                page.get_by_text("Completion recorded", exact=True)
            ).to_be_visible()
            await task.click()
    await dialog.get_by_role("button", name="Close item").click()
    await expect(page.get_by_text("Completions recorded")).to_be_visible()
    count = page.locator("#completion-metrics .kit-metric-value")
    await expect(count).to_have_text("2")
    for width in (320, 1440):
        await page.set_viewport_size({"width": width, "height": 844})
        filters = await page.get_by_role("group", name="Task queue").bounding_box()
        activity = await count.bounding_box()
        assert filters and activity
        assert activity["y"] >= filters["y"] + filters["height"]
    view = page.get_by_role("combobox", name="View", exact=True)
    await view.select_option("history")
    await expect(task).to_be_visible()
    await expect(task).to_contain_text("Last completed")
    await expect(task).to_contain_text("Due ")
    await expect(page.locator("#list h2")).to_have_text(["Latest completions"])
    await expect(page.locator("#list-status")).to_have_text(
        "1 task · most recent completion first"
    )
    await view.select_option("completed")
    await expect(task).to_have_count(0)
