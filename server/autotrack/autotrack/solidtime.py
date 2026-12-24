"""Minimal async client for the solidtime REST API, called with the engineer's own token.

We never store tokens: they arrive with each widget request and are only used to ask
solidtime who the caller is and which projects they can see.
"""

from __future__ import annotations

import httpx2


class SolidtimeError(Exception):
    pass


class Unauthorized(SolidtimeError):
    """The token was rejected by solidtime."""


class Unavailable(SolidtimeError):
    """solidtime could not be reached or answered with a server error."""


MAX_PAGES = 20

# Time entries for the team report: solidtime's largest page, and enough pages for a big
# organization's 93 days.
ENTRY_PAGE = 500
MAX_ENTRY_PAGES = 200

# A signed-in web app session used like a token (the Reporting page of the web app calls
# the team report with it). solidtime checks it as for its own pages: the API cookie and
# the anti-forgery header must belong together.
SESSION = "session:"


def session_credential(cookie: str, xsrf: str) -> str:
    return f"{SESSION}{cookie}\n{xsrf}"


def _auth_headers(token: str) -> dict[str, str]:
    if token.startswith(SESSION):
        cookie, _, xsrf = token[len(SESSION) :].partition("\n")
        return {
            "Cookie": f"laravel_token={cookie}",
            "X-XSRF-TOKEN": xsrf,
            "X-Requested-With": "XMLHttpRequest",
        }
    return {"Authorization": f"Bearer {token}"}


class Solidtime:
    def __init__(self, base_url: str, transport: httpx2.AsyncBaseTransport | None = None):
        self._base = base_url.rstrip("/")
        self._api = f"{self._base}/api/v1"
        self._http = httpx2.AsyncClient(timeout=10.0, transport=transport)

    async def aclose(self) -> None:
        await self._http.aclose()

    async def exchange_code(self, client_id: str, code: str, verifier: str, redirect_uri: str) -> dict:
        """OAuth code exchange for the admin page (PKCE, public client). The browser cannot
        call /oauth/token across origins in development, so the service does it."""
        try:
            r = await self._http.post(
                f"{self._base}/oauth/token",
                data={
                    "grant_type": "authorization_code",
                    "client_id": client_id,
                    "code": code,
                    "code_verifier": verifier,
                    "redirect_uri": redirect_uri,
                },
                headers={"Accept": "application/json"},
            )
        except httpx2.HTTPError as e:
            raise Unavailable(type(e).__name__) from e
        if r.status_code >= 500:
            raise Unavailable(f"HTTP {r.status_code}")
        if r.status_code >= 400:
            raise Unauthorized()
        try:
            return r.json()
        except ValueError as e:
            raise Unavailable("invalid JSON") from e

    async def _get(self, token: str, url: str, params: dict | None = None) -> dict:
        try:
            r = await self._http.get(
                url,
                params=params,
                headers={**_auth_headers(token), "Accept": "application/json"},
            )
        except httpx2.HTTPError as e:
            raise Unavailable(type(e).__name__) from e
        if r.status_code == 401:
            raise Unauthorized()
        if r.status_code >= 500:
            raise Unavailable(f"HTTP {r.status_code}")
        if r.status_code == 403:
            raise Unauthorized()
        if r.status_code >= 400:
            raise SolidtimeError(f"HTTP {r.status_code}")
        try:
            return r.json()
        except ValueError as e:
            raise Unavailable("invalid JSON") from e

    async def _list(self, token: str, path: str, params: dict | None = None) -> list[dict]:
        out: list[dict] = []
        url: str | None = f"{self._api}{path}"
        for _ in range(MAX_PAGES):
            if url is None:
                break
            body = await self._get(token, url, params)
            out.extend(body.get("data") or [])
            nxt = (body.get("links") or {}).get("next")
            # Only follow pagination links that stay on the same API.
            url = nxt if isinstance(nxt, str) and nxt.startswith(self._api) else None
            params = None  # the next link already carries the query
        return out

    async def memberships(self, token: str) -> list[dict]:
        return await self._list(token, "/users/me/memberships")

    async def projects(self, token: str, org: str) -> list[dict]:
        return await self._list(token, f"/organizations/{org}/projects")

    async def tasks(self, token: str, org: str) -> list[dict]:
        return await self._list(token, f"/organizations/{org}/tasks", {"done": "false"})

    async def clients(self, token: str, org: str) -> list[dict]:
        return await self._list(token, f"/organizations/{org}/clients")

    async def members(self, token: str, org: str) -> list[dict]:
        return await self._list(token, f"/organizations/{org}/members")

    async def me(self, token: str) -> dict:
        return (await self._get(token, f"{self._api}/users/me")).get("data") or {}

    async def time_entries(self, token: str, org: str, start: str, end: str) -> list[dict]:
        """Every time entry of the organization that starts at or after `start` and before
        `end` (UTC, solidtime format), running timers included. Needs the caller to see
        everyone's time (admins).

        The entries themselves rather than solidtime's aggregate report: that report puts an
        entry's whole duration on the day it started, so a timer left running overnight made
        one day 21 hours long. solidtime pages by offset, at most ENTRY_PAGE a page, newest
        first. Too many entries is an error, never a silently shorter report."""
        url = f"{self._api}/organizations/{org}/time-entries"
        found: dict[str, dict] = {}
        offset = 0
        for _ in range(MAX_ENTRY_PAGES):
            body = await self._get(
                token, url, {"start": start, "end": end, "limit": ENTRY_PAGE, "offset": offset}
            )
            page = body.get("data") or []
            for entry in page:
                if entry.get("id"):
                    found[str(entry["id"])] = entry  # an entry added meanwhile can shift a page
            offset += len(page)
            total = int((body.get("meta") or {}).get("total") or 0)
            if not page or offset >= total:
                return list(found.values())
        raise Unavailable(f"more than {MAX_ENTRY_PAGES * ENTRY_PAGE} time entries")
