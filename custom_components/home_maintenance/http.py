"""Authenticated, fixed-destination REST bridge for Home Assistant clients."""

import re
from urllib.parse import urlencode

from aiohttp import ClientError, web
from homeassistant.config_entries import ConfigEntryState
from homeassistant.core import HomeAssistant
from homeassistant.helpers.http import HomeAssistantView

from .client import Actor, ResponseTooLarge
from .const import DOMAIN, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES
from .coordinator import MaintenanceCoordinator
from .models import ITEM_ID

_UUID = r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"
_CHECKLIST_ROUTE = re.compile(rf"items/{ITEM_ID.pattern}/checklist/{_UUID}")
_REORDER_ROUTE = re.compile(rf"items/{ITEM_ID.pattern}/reorders")
_TASK_EQUIPMENT_ROUTE = re.compile(rf"items/{ITEM_ID.pattern}/equipment")
_EQUIPMENT_ROUTE = re.compile(rf"equipment/{ITEM_ID.pattern}")
_EQUIPMENT_PHOTO_ROUTE = re.compile(rf"equipment/{ITEM_ID.pattern}/photo")
_PRODUCT_PHOTO_ROUTE = re.compile(rf"equipment-products/{ITEM_ID.pattern}/photo")
_CATALOG_PHOTO_ROUTE = re.compile(r"equipment-photos/[0-9a-f]{64}")
_MAX_PHOTO_BYTES = 5 * 1024 * 1024
_MAX_CATALOG_BYTES = 512 * 1024
_ROUTES = (
    (re.compile(r"items"), frozenset({"GET", "POST"})),
    (re.compile(r"summary|system|health"), frozenset({"GET"})),
    (re.compile(r"home-assistant/registry"), frozenset({"GET"})),
    (re.compile(r"equipment"), frozenset({"GET", "POST"})),
    (_EQUIPMENT_ROUTE, frozenset({"GET", "PUT"})),
    (re.compile(rf"equipment/{ITEM_ID.pattern}/tasks"), frozenset({"GET"})),
    (_EQUIPMENT_PHOTO_ROUTE, frozenset({"GET", "PUT", "DELETE"})),
    (_PRODUCT_PHOTO_ROUTE, frozenset({"GET"})),
    (_CATALOG_PHOTO_ROUTE, frozenset({"PUT"})),
    (_TASK_EQUIPMENT_ROUTE, frozenset({"GET"})),
    (re.compile(r"equipment-imports(?:/preview)?"), frozenset({"POST"})),
    (re.compile(rf"items/{ITEM_ID.pattern}"), frozenset({"GET", "PATCH", "DELETE"})),
    (re.compile(rf"items/{ITEM_ID.pattern}/events"), frozenset({"GET"})),
    (re.compile(rf"items/{ITEM_ID.pattern}/completions"), frozenset({"POST"})),
    (_REORDER_ROUTE, frozenset({"POST"})),
    (re.compile(r"reorders"), frozenset({"GET"})),
    (re.compile(rf"reorders/{_UUID}"), frozenset({"GET"})),
    (re.compile(rf"reorders/{_UUID}/resolution"), frozenset({"PUT"})),
    (_CHECKLIST_ROUTE, frozenset({"PUT"})),
    (
        re.compile(rf"items/{ITEM_ID.pattern}/archive"),
        frozenset({"PUT", "DELETE"}),
    ),
)
_LIST_QUERY = {"archived", "limit", "page_token"}
_EVENT_QUERY = {"limit", "page_token"}
_EQUIPMENT_QUERY = _EVENT_QUERY | {"include_product"}
_REORDER_QUERY = {"status", "limit", "page_token"}


def loaded_coordinator(hass: HomeAssistant) -> MaintenanceCoordinator | None:
    """Return the sole loaded backend without retaining an unloaded entry."""
    for entry in hass.config_entries.async_entries(DOMAIN):
        if entry.state is ConfigEntryState.LOADED:
            return entry.runtime_data
    return None


class MaintenanceView(HomeAssistantView):
    """Expose only the service's documented routes through HA authentication."""

    url = "/api/home_maintenance/v1/{path:.*}"
    name = "api:home_maintenance:v1"
    requires_auth = True

    def __init__(self, hass: HomeAssistant) -> None:
        self._hass = hass

    async def _proxy(self, request: web.Request, path: str) -> web.Response:
        route = next((route for route in _ROUTES if route[0].fullmatch(path)), None)
        if route is None:
            raise web.HTTPNotFound
        if request.method not in route[1]:
            raise web.HTTPMethodNotAllowed(request.method, route[1])
        allowed_query: set[str] = set()
        if request.method == "GET":
            if path == "items":
                allowed_query = _LIST_QUERY
            elif path.endswith("/events"):
                allowed_query = _EVENT_QUERY
            elif path == "equipment" or _TASK_EQUIPMENT_ROUTE.fullmatch(path):
                allowed_query = _EQUIPMENT_QUERY
            elif _EQUIPMENT_ROUTE.fullmatch(path):
                allowed_query = {"include_product"}
            elif path == "reorders":
                allowed_query = _REORDER_QUERY
        if len(request.query_string) > 4096 or request.query.keys() - allowed_query:
            raise web.HTTPBadRequest(reason="Unsupported query parameters")
        user = request["hass_user"]
        if not user.is_active:
            raise web.HTTPForbidden
        equipment = path.startswith("equipment") or bool(
            _TASK_EQUIPMENT_ROUTE.fullmatch(path)
        )
        if (path == "home-assistant/registry" or equipment) and not user.is_admin:
            raise web.HTTPForbidden
        admin_only = request.method != "GET" and not (
            path.endswith("/completions")
            or _CHECKLIST_ROUTE.fullmatch(path)
            or _REORDER_ROUTE.fullmatch(path)
        )
        if admin_only and not user.is_admin:
            raise web.HTTPForbidden
        coordinator = loaded_coordinator(self._hass)
        if coordinator is None:
            raise web.HTTPServiceUnavailable
        photo_put = request.method == "PUT" and bool(
            _EQUIPMENT_PHOTO_ROUTE.fullmatch(path)
            or _CATALOG_PHOTO_ROUTE.fullmatch(path)
        )
        photo_get = request.method == "GET" and bool(
            _EQUIPMENT_PHOTO_ROUTE.fullmatch(path)
            or _PRODUCT_PHOTO_ROUTE.fullmatch(path)
        )
        if photo_put and request.headers.get("Content-Type") != "image/png":
            raise web.HTTPUnsupportedMediaType
        request_limit = MAX_REQUEST_BYTES
        if photo_put:
            request_limit = _MAX_PHOTO_BYTES
        elif path.startswith("equipment-imports"):
            request_limit = _MAX_CATALOG_BYTES
        content_length = request.content_length or 0
        if content_length > request_limit:
            raise web.HTTPRequestEntityTooLarge(
                max_size=request_limit, actual_size=content_length
            )
        payload = bytearray()
        async for chunk in request.content.iter_chunked(16 * 1024):
            payload.extend(chunk)
            if len(payload) > request_limit:
                raise web.HTTPRequestEntityTooLarge(
                    max_size=request_limit, actual_size=len(payload)
                )
        headers = {
            key: request.headers[key]
            for key in ("If-Match", "If-None-Match", "Idempotency-Key")
            if key in request.headers
        }
        try:
            backend_path = "/health" if path == "health" else f"/v1/{path}"
            response = await coordinator.client.request(
                request.method,
                backend_path
                + (
                    f"?{urlencode(list(request.query.items()))}"
                    if request.query
                    else ""
                ),
                body=bytes(payload) or None,
                actor=Actor(
                    user.id,
                    user.name or "Home Assistant user",
                    user.is_admin,
                    owner=user.is_owner and user.is_admin,
                ),
                headers=headers,
                content_type="image/png" if photo_put else "application/json",
                max_response_bytes=_MAX_PHOTO_BYTES
                if photo_get
                else MAX_RESPONSE_BYTES,
            )
        except TimeoutError:
            raise web.HTTPGatewayTimeout from None
        except ClientError, ResponseTooLarge:
            raise web.HTTPBadGateway from None
        if (
            request.method != "GET"
            and response.status < 300
            and not equipment
            and not _REORDER_ROUTE.fullmatch(path)
            and not path.startswith("reorders/")
        ):
            # Equipment and reorders do not change native task entities.
            entry = coordinator.config_entry
            if entry is not None:
                entry.async_create_background_task(
                    self._hass,
                    coordinator.async_request_refresh(),
                    "Maintenance refresh after action",
                )
        return web.Response(
            status=response.status, body=response.body, headers=response.headers
        )

    get = _proxy
    post = _proxy
    patch = _proxy
    put = _proxy
    delete = _proxy
