import sqlite3
from datetime import UTC, datetime, timedelta

from .conftest import ADMIN, JPEG, OTHER_ORG, P_ARCHIVED, P_BILLING, P_PORTAL, T_API, h


def classify(client, image=JPEG, headers=None, app="Code", title="portal — api.ts"):
    files = {"image": ("s.jpg", image, "image/jpeg")} if image is not None else None
    return client.post("/v1/classify", headers=headers or h(), data={"app": app, "title": title}, files=files)


def test_health_is_public(client):
    assert client.get("/healthz").json() == {
        "ok": True,
        "ai": True,
        "ai_error": None,
        "provider": "anthropic",
    }


def test_requests_need_a_valid_token_and_org(client):
    assert client.get("/v1/config").status_code == 401
    assert (
        client.get("/v1/config", headers={"Authorization": "Bearer x", "X-TimePilot-Org": "nope"}).status_code
        == 400
    )
    assert client.get("/v1/config", headers=h(token="bad")).status_code == 401
    other = "22222222-2222-2222-2222-222222222222"
    assert client.get("/v1/config", headers=h(org=other)).status_code == 403


def test_config_returns_policy(client):
    c = client.get("/v1/config", headers=h()).json()
    assert c["enabled"] is True
    assert c["capture_interval_secs"] == 300
    # No work hours: widgets up to 0.2.2 read these and must track any day, any time.
    assert (c["work_days"], c["work_start"], c["work_end"]) == ([1, 2, 3, 4, 5, 6, 7], "00:00", "23:59")
    assert "1Password" in c["excluded_apps"]
    assert c["keep_screenshots_days"] == 3
    # The widget names the provider on its consent screen.
    assert c["ai_provider"] == "anthropic"


def test_config_names_the_gemini_provider(make_client):
    with make_client(TIMEPILOT_AI_PROVIDER="gemini") as c:
        assert c.get("/v1/config", headers=h()).json()["ai_provider"] == "gemini"


def test_config_reports_disabled_without_api_key(make_client):
    with make_client(ai=False) as c:
        assert c.get("/v1/config", headers=h()).json()["enabled"] is False
        assert classify(c).status_code == 503


def test_auth_is_cached(client, fake_st):
    client.get("/v1/config", headers=h())
    client.get("/v1/config", headers=h())
    assert fake_st.calls.count("/api/v1/users/me/memberships") == 1


def test_solidtime_outage_is_503(client, fake_st):
    fake_st.down = True
    assert client.get("/v1/config", headers=h()).status_code == 503


def test_classify_returns_validated_project(client, claude):
    claude.answer(ref="P2.1", confidence=0.93, activity="Writing API endpoint")
    r = classify(client)
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["project_id"] == P_PORTAL and body["task_id"] == T_API
    assert body["activity"] == "Writing API endpoint"
    prompt = claude.requests[0]["system"][1]["text"]
    assert "Acme Portal" in prompt and "Billing" in prompt
    assert "Old" not in prompt, "archived projects are never offered"


def test_classify_without_image_is_allowed(client, claude):
    claude.answer(ref="P1", confidence=0.9)
    r = classify(client, image=None, title="acme-billing")
    assert r.status_code == 200 and r.json()["project_id"] == P_BILLING


def test_classify_rejects_non_jpeg_and_large_images(client):
    assert classify(client, image=b"\x89PNG....").status_code == 415
    assert classify(client, image=b"\xff\xd8\xff" + b"0" * 950_000).status_code == 413


def test_classify_requires_content_length(client):
    r = client.post("/v1/classify", headers={**h(), "Transfer-Encoding": "chunked"}, content=iter([b"x"]))
    assert r.status_code in (411, 413)


def test_rate_limit(make_client, claude):
    with make_client(TIMEPILOT_RATE_LIMIT_PER_HOUR="2") as c:
        assert classify(c).status_code == 200
        assert classify(c).status_code == 200
        r = classify(c)
        assert r.status_code == 429 and int(r.headers["Retry-After"]) > 0


def test_usage_is_logged_without_any_content(client, claude, tmp_path):
    claude.answer(ref="P1", confidence=0.95)
    classify(client, title="secret-window-title")
    db = sqlite3.connect(tmp_path / "t.db")
    rows = db.execute("SELECT * FROM usage").fetchall()
    assert len(rows) == 1
    dump = repr(rows) + repr(db.execute("SELECT * FROM hint").fetchall())
    assert "secret-window-title" not in dump
    assert "engineer-token" not in dump
    tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
    assert tables == {"hint", "usage", "day_submission", "activity"}
    # Activity is numbers and times only: never keys, text, windows or positions.
    activity_cols = {r[1] for r in db.execute("PRAGMA table_info(activity)")}
    assert activity_cols == {
        "org_id",
        "member_id",
        "block_id",
        "day",
        "start",
        "end",
        "observed_secs",
        "active_secs",
        "updated_at",
    }


def test_hints_flow_from_admin_to_widget(client):
    assert client.get("/v1/hints", headers=h()).json() == {"hints": []}
    r = client.put(
        f"/v1/admin/hints/{P_BILLING}",
        headers=h(token=ADMIN),
        json={
            "description": "Internal billing system",
            "keywords": ["acme-billing", " BILL- ", "acme-billing"],
        },
    )
    assert r.status_code == 200, r.text
    r = client.get("/v1/hints", headers=h())
    assert r.json() == {"hints": [{"project_id": P_BILLING, "keywords": ["acme-billing", "BILL-"]}]}
    etag = r.headers["ETag"]
    assert client.get("/v1/hints", headers={**h(), "If-None-Match": etag}).status_code == 304


def test_hint_description_reaches_the_prompt(client, claude):
    client.put(
        f"/v1/admin/hints/{P_BILLING}",
        headers=h(token=ADMIN),
        json={"description": "Invoices", "keywords": []},
    )
    claude.answer()
    classify(client)
    assert "about: Invoices" in claude.requests[0]["system"][1]["text"]


def test_admin_sees_and_hints_a_project_created_a_moment_ago(client, fake_st):
    # The admin's catalog is cached (e.g. by the widget calls of the same account) ...
    assert client.get("/v1/hints", headers=h(token=ADMIN)).status_code == 200
    new = "aaaaaaaa-0000-0000-0000-000000000009"
    fake_st.extra_projects.append({"id": new, "name": "Fresh", "client_id": None, "is_archived": False})
    # ... but the admin page reads solidtime afresh, so the new project can get keywords now.
    names = [p["name"] for p in client.get("/v1/admin/projects", headers=h(token=ADMIN)).json()["projects"]]
    assert "Fresh" in names
    r = client.put(f"/v1/admin/hints/{new}", headers=h(token=ADMIN), json={"keywords": ["fresh-repo"]})
    assert r.status_code == 200, r.text


def test_admin_endpoints_require_admin_role(client):
    assert client.get("/v1/admin/projects", headers=h()).status_code == 403
    assert client.put(f"/v1/admin/hints/{P_BILLING}", headers=h(), json={}).status_code == 403
    assert client.get("/v1/admin/usage", headers=h()).status_code == 403


def test_admin_cannot_hint_unknown_or_archived_project(client):
    assert client.put(f"/v1/admin/hints/{P_ARCHIVED}", headers=h(token=ADMIN), json={}).status_code == 404
    assert client.put("/v1/admin/hints/not-a-uuid", headers=h(token=ADMIN), json={}).status_code == 400
    too_long = {"keywords": ["x" * 61]}
    assert (
        client.put(f"/v1/admin/hints/{P_BILLING}", headers=h(token=ADMIN), json=too_long).status_code == 422
    )


def test_usage_summary_estimates_cost(client, claude):
    claude.answer(confidence=0.95)
    claude.answer(confidence=0.95)
    classify(client)
    classify(client, image=None)
    u = client.get("/v1/admin/usage", headers=h(token=ADMIN)).json()
    assert u["models"][0]["model"] == "claude-haiku-5-5"
    assert u["models"][0]["calls"] == 2
    assert u["models"][0]["with_screenshot"] == 1, "title-only calls are not counted"
    assert u["estimated_cost_usd"] > 0


def test_day_submission(client):
    day = datetime.now(UTC).date().isoformat()
    r = client.post(f"/v1/days/{day}/submit", headers=h(), json={"total_secs": 28_800, "entries": 7})
    assert r.status_code == 200
    s = client.get(f"/v1/admin/submissions?day={day}", headers=h(token=ADMIN)).json()
    eng = next(m for m in s["members"] if m["member_id"] == "member-eng")
    assert eng["name"] == "Engineer One" and eng["submitted"]["total_secs"] == 28_800
    admin = next(m for m in s["members"] if m["member_id"] == "member-admin")
    assert admin["submitted"] is None


def test_day_submission_validation(client):
    far = (datetime.now(UTC).date() + timedelta(days=10)).isoformat()
    assert (
        client.post(f"/v1/days/{far}/submit", headers=h(), json={"total_secs": 1, "entries": 1}).status_code
        == 400
    )
    assert (
        client.post(
            "/v1/days/2026-13-45/submit", headers=h(), json={"total_secs": 1, "entries": 1}
        ).status_code
        == 400
    )
    day = datetime.now(UTC).date().isoformat()
    assert (
        client.post(f"/v1/days/{day}/submit", headers=h(), json={"total_secs": -1, "entries": 1}).status_code
        == 422
    )


def test_organizations_lists_memberships(client):
    orgs = client.get("/v1/organizations", headers={"Authorization": f"Bearer {ADMIN}"}).json()[
        "organizations"
    ]
    assert {o["org_id"] for o in orgs} == {"11111111-1111-1111-1111-111111111111", OTHER_ORG}


def test_admin_page_has_strict_csp(client):
    r = client.get("/admin")
    assert r.status_code == 200
    assert "script-src 'self'" in r.headers["Content-Security-Policy"]
    assert client.get("/admin/admin.js").status_code == 200
    assert client.get("/admin/../config.py").status_code == 404
    assert client.get("/admin/secret.py").status_code == 404


def test_account_problem_pauses_ai_and_is_visible(client, claude):
    from .conftest import CREDIT_MSG, anthropic_error

    claude.answers.append(anthropic_error("BadRequestError", 400, CREDIT_MSG))
    r = classify(client)
    assert r.status_code == 503
    assert "credit balance" in r.json()["detail"]
    assert int(r.headers["Retry-After"]) >= 500
    # further calls are refused without reaching Claude
    claude.answer()
    r = classify(client)
    assert r.status_code == 503 and len(claude.requests) == 1
    assert "credit balance" in client.get("/healthz").json()["ai_error"]
    usage = client.get("/v1/admin/usage", headers=h(token=ADMIN)).json()
    assert "credit balance" in usage["ai_error"]


def test_account_problem_is_reported_until_a_call_works_again(client, claude, monkeypatch):
    import time

    from .conftest import CREDIT_MSG, anthropic_error

    claude.answers.append(anthropic_error("BadRequestError", 400, CREDIT_MSG))
    assert classify(client).status_code == 503
    # The pause is over, but nobody fixed the billing: still reported.
    later = time.monotonic() + 3600
    monkeypatch.setattr(time, "monotonic", lambda: later)
    assert "credit balance" in client.get("/healthz").json()["ai_error"]
    claude.answer()
    assert classify(client).status_code == 200
    assert client.get("/healthz").json()["ai_error"] is None


def test_client_info_is_public(make_client):
    c = make_client(
        TIMEPILOT_DESKTOP_CLIENT_ID="desk-1",
        TIMEPILOT_ADMIN_CLIENT_ID="adm-2",
        TIMEPILOT_PUBLIC_URL="https://tracker.example.com",
    )
    r = c.get("/v1/client")
    assert r.status_code == 200
    assert r.json() == {
        "desktop_client_id": "desk-1",
        "admin_client_id": "adm-2",
        "server": "https://tracker.example.com",
    }


ADMIN_SIGN_IN = {
    "code": "good-code",
    "code_verifier": "v" * 43,
    "redirect_uri": "http://localhost:8010/admin/",
}


def test_admin_sign_in_exchanges_the_code(make_client, fake_st):
    c = make_client(TIMEPILOT_ADMIN_CLIENT_ID="adm-2")
    r = c.post("/v1/admin/oauth/token", json=ADMIN_SIGN_IN)
    assert r.status_code == 200
    assert r.json() == {"access_token": ADMIN, "expires_in": 43200}  # no refresh token for the page
    sent = fake_st.token_requests[-1]
    assert sent["grant_type"] == "authorization_code"
    assert sent["client_id"] == "adm-2"
    assert sent["code_verifier"] == "v" * 43
    assert sent["redirect_uri"] == ADMIN_SIGN_IN["redirect_uri"]
    assert c.post("/v1/admin/oauth/token", json={**ADMIN_SIGN_IN, "code": "bad"}).status_code == 400
    assert (
        c.post("/v1/admin/oauth/token", json={**ADMIN_SIGN_IN, "code_verifier": "short"}).status_code == 422
    )


def test_admin_sign_in_needs_a_configured_client(client):
    assert client.post("/v1/admin/oauth/token", json=ADMIN_SIGN_IN).status_code == 503


def _block(**over) -> dict:
    now = datetime.now(UTC)
    b = {
        "id": "4f6c1d0e-1b1a-4c4e-9a59-0c1f2d3e4a5b",
        "day": now.date().isoformat(),
        "start": now.strftime("%Y-%m-%dT%H:%M:%SZ"),
        "end": None,
        "observed_secs": 3600,
        "active_secs": 2700,
    }
    return {**b, **over}


def test_activity_level_is_kept_per_block_and_shown_to_admins(client):
    day = datetime.now(UTC).date().isoformat()
    first, second = _block(), _block(id="b2", observed_secs=600, active_secs=300)
    r = client.put("/v1/activity", headers=h(), json={"blocks": [first, second]})
    assert r.status_code == 200 and r.json() == {"ok": True, "saved": 2}
    # Sending a block again replaces its numbers (the app sends running totals).
    r = client.put(
        "/v1/activity", headers=h(), json={"blocks": [{**first, "observed_secs": 4200, "active_secs": 3000}]}
    )
    assert r.status_code == 200
    s = client.get(f"/v1/admin/submissions?day={day}", headers=h(token=ADMIN)).json()
    eng = next(m for m in s["members"] if m["member_id"] == "member-eng")
    assert eng["activity"] == {"observed_secs": 4800, "active_secs": 3300, "blocks": 2}
    admin = next(m for m in s["members"] if m["member_id"] == "member-admin")
    assert admin["activity"] is None
    # Employees cannot see anyone's activity.
    assert client.get(f"/v1/admin/submissions?day={day}", headers=h()).status_code == 403


def test_activity_level_validation(client):
    def put(**over) -> int:
        return client.put("/v1/activity", headers=h(), json={"blocks": [_block(**over)]}).status_code

    assert put(observed_secs=600, active_secs=700) == 422, "more active than observed"
    assert put(id="../etc") == 422
    assert put(start="yesterday") == 422
    assert put(observed_secs=90_000, active_secs=0) == 422
    assert put(day=(datetime.now(UTC).date() + timedelta(days=10)).isoformat()) == 400
    assert client.put("/v1/activity", json={"blocks": []}).status_code == 401
    too_many = [_block(id=f"b{i}") for i in range(501)]
    assert client.put("/v1/activity", headers=h(), json={"blocks": too_many}).status_code == 422


def test_activity_level_can_be_switched_off(make_client):
    with make_client(TIMEPILOT_ACTIVITY_LEVEL="false") as c:
        assert c.get("/v1/config", headers=h()).json()["activity_level"] is False
        assert c.put("/v1/activity", headers=h(), json={"blocks": [_block()]}).json()["saved"] == 0
        day = datetime.now(UTC).date().isoformat()
        eng = next(
            m
            for m in c.get(f"/v1/admin/submissions?day={day}", headers=h(token=ADMIN)).json()["members"]
            if m["member_id"] == "member-eng"
        )
        assert eng["activity"] is None
