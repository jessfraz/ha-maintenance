"""Shipped UI tests can run in a hidden target on the installed browser."""

import asyncio
import os
from collections.abc import AsyncGenerator, AsyncIterator
from contextlib import asynccontextmanager

import pytest
from playwright.async_api import Browser, Page, async_playwright


@pytest.fixture
async def browser_page(monkeypatch: pytest.MonkeyPatch) -> AsyncIterator[Page]:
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
