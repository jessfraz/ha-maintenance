"""Bounded HTTP transport to the configured Maintenance service."""

import json
from dataclasses import dataclass
from typing import Literal

from aiohttp import ClientSession, ClientTimeout

from ._app_kit.origin import InvalidBackendURL as InvalidBackendURL
from ._app_kit.origin import normalize_backend_url as normalize_backend_url
from .const import MAX_REGISTRY_BYTES, MAX_RESPONSE_BYTES, REQUEST_TIMEOUT_SECONDS


class ResponseTooLarge(ValueError):
    """The service exceeded the adapter response limit."""


@dataclass(frozen=True, slots=True)
class Actor:
    """Identity resolved by Home Assistant, never by a request payload."""

    user_id: str | None = None
    name: str = "Home Assistant automation"
    admin: bool = False
    system_actor: Literal["ha:automation", "ha:integration"] = "ha:automation"
    owner: bool = False

    def headers(self) -> dict[str, str]:
        """Carry either an authenticated user or explicit system attribution."""
        if self.user_id is None:
            return {"X-Maintenance-System-Actor": self.system_actor}
        result = {
            "X-Maintenance-Actor-Id": f"ha:{self.user_id}",
            "X-Maintenance-Actor-Name": self.name,
        }
        if self.admin:
            result["X-Maintenance-Admin"] = "true"
            if self.owner:
                result["X-Maintenance-Owner"] = "true"
        return result


@dataclass(frozen=True, slots=True)
class BackendResponse:
    """The status, payload, and public protocol headers from the service."""

    status: int
    body: bytes
    headers: dict[str, str]

    def json(self) -> object:
        """Decode an upstream JSON document."""
        return json.loads(self.body)


class MaintenanceClient:
    """Forward only requests constructed by the adapter."""

    def __init__(self, session: ClientSession, backend_url: str, token: str) -> None:
        self._session = session
        self._backend_url = normalize_backend_url(backend_url)
        self._token = token

    async def request(
        self,
        method: str,
        path: str,
        *,
        body: bytes | None = None,
        actor: Actor | None = None,
        headers: dict[str, str] | None = None,
        content_type: str = "application/json",
        max_response_bytes: int = MAX_RESPONSE_BYTES,
    ) -> BackendResponse:
        """Contact a fixed backend without following redirects or leaking auth."""
        upstream_headers = {
            "Authorization": f"Bearer {self._token}",
            "Accept": "application/json",
        }
        if body:
            upstream_headers["Content-Type"] = content_type
        if headers:
            upstream_headers.update(
                (key, value)
                for key, value in headers.items()
                if key in {"If-Match", "If-None-Match", "Idempotency-Key"}
            )
        if actor is not None:
            upstream_headers.update(actor.headers())

        async with self._session.request(
            method,
            f"{self._backend_url}{path}",
            data=body,
            headers=upstream_headers,
            allow_redirects=False,
            timeout=ClientTimeout(total=REQUEST_TIMEOUT_SECONDS),
        ) as response:
            response_limit = (
                MAX_REGISTRY_BYTES
                if method == "GET" and path == "/v1/home-assistant/registry"
                else max_response_bytes
            )
            payload = bytearray()
            async for chunk in response.content.iter_chunked(16 * 1024):
                payload.extend(chunk)
                if len(payload) > response_limit:
                    raise ResponseTooLarge
            public_headers = {
                header: response.headers[header]
                for header in (
                    "Content-Type",
                    "ETag",
                    "Retry-After",
                    "Cache-Control",
                    "Content-Security-Policy",
                    "X-Content-Type-Options",
                )
                if header in response.headers
            }
            return BackendResponse(response.status, bytes(payload), public_headers)
