from datetime import date

from autotrack import team

from .conftest import ADMIN, ADMIN_SESSION, ENGINEER_SESSION, ORG, h

MEMBERS = [
    {"id": "m-a", "user_id": "u-a", "name": "Asha", "email": "asha@example.com", "role": "employee"},
    {"id": "m-b", "user_id": "u-b", "name": "bilal", "email": "bilal@example.com", "role": "employee"},
    {"id": "m-p", "user_id": "u-p", "name": "Imported", "role": "placeholder"},
]
DAYS = ["2026-12-07", "2026-12-08"]


def test_whole_local_days_become_utc_bounds():
    assert team.utc_bounds(date(2026, 12, 8), date(2026, 12, 8), "Asia/Kolkata") == (
        "2026-12-07T18:30:00Z",
        "2026-12-08T18:29:59Z",
        "Asia/Kolkata",
    )
    assert team.utc_bounds(date(2026, 12, 7), date(2026, 12, 8), "Asia/Calcutta")[2] == "Asia/Calcutta"
    assert team.utc_bounds(date(2026, 12, 8), date(2026, 12, 8), "Nowhere/Else") == (
        "2026-12-08T00:00:00Z",
        "2026-12-08T23:59:59Z",
        "UTC",
    )


def test_report_per_person_and_day():
    report = team.build(
        MEMBERS,
        {
            "u-a": {"2026-12-07": 8 * 3600, "2026-12-08": 6 * 3600, "2026-12-01": 3600},
            "u-gone": {"2026-12-08": 60},
        },
        {("m-a", "2026-12-08"): (5 * 3600, 4 * 3600), ("m-x", "2026-12-07"): (600, 300)},
        {("m-a", "2026-12-08"): "2026-12-08T13:00:00Z"},
        DAYS,
    )
    names = [p["name"] for p in report["people"]]
    assert names == ["Asha", "bilal", ""], "by name, unknown members last; placeholder left out"
    asha = next(p for p in report["people"] if p["name"] == "Asha")
    assert asha["tracked_secs"] == 14 * 3600, "a day outside the range does not count"
    assert asha["days_worked"] == 2 and asha["average_secs"] == 7 * 3600
    assert (asha["measured_secs"], asha["active_secs"], asha["idle_secs"]) == (5 * 3600, 4 * 3600, 3600)
    assert asha["activity_pct"] == 80 and asha["days_submitted"] == 1
    bilal = next(p for p in report["people"] if p["name"] == "bilal")
    assert bilal["tracked_secs"] == 0 and bilal["days_worked"] == 0 and bilal["activity_pct"] is None
    rows = [(r["day"], r["name"]) for r in report["days"]]
    assert rows[0][0] == "2026-12-08" and ("2026-12-07", "Asha") in rows, "newest day first"
    day8 = next(r for r in report["days"] if r["day"] == "2026-12-08" and r["name"] == "Asha")
    assert day8["submitted_at"] == "2026-12-08T13:00:00Z" and day8["idle_secs"] == 3600
    assert not any(r["member_id"] == "m-p" for r in report["days"])


def test_csv_opens_in_excel_and_keeps_names_as_text():
    report = team.build(
        [{"id": "m", "user_id": "u", "name": "=HYPERLINK(1)", "email": "+x@example.com", "role": "employee"}],
        {"u": {"2026-12-08": 5400}},
        {("m", "2026-12-08"): (3600, 2700)},
        {},
        DAYS,
    )
    people = team.to_csv(report, "people")
    assert people.startswith("﻿Person,Email,Days worked,Tracked (h)")
    assert "\r\n'=HYPERLINK(1),'+x@example.com,1,1.50,1.50,1.00,0.75,0.25,75,0\r\n" in people
    days = team.to_csv(report, "days")
    assert "\r\n2026-12-08,'=HYPERLINK(1),'+x@example.com,1.50,1.00,0.75,0.25,75,no\r\n" in days


def test_admins_get_the_team_report(client, fake_st):
    fake_st.tracked = {"user-eng": {"2026-12-08": 7 * 3600}}
    day = "2026-12-08"
    r = client.get(f"/v1/admin/team?start={day}&end={day}", headers=h(token=ADMIN))
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["timezone"] == "Asia/Kolkata"
    assert fake_st.aggregate_params[-1] == {
        "group": "user",
        "sub_group": "day",
        "start": "2026-12-07T18:30:00Z",
        "end": "2026-12-08T18:29:59Z",
    }
    eng = next(p for p in body["people"] if p["member_id"] == "member-eng")
    assert eng["tracked_secs"] == 7 * 3600 and eng["days_worked"] == 1
    assert {p["member_id"] for p in body["people"]} == {"member-eng", "member-admin", "member-idle"}


def test_team_report_counts_activity_sent_by_the_app(client, fake_st):
    from datetime import UTC, datetime

    today = datetime.now(UTC).date().isoformat()
    fake_st.tracked = {"user-eng": {today: 2 * 3600}}
    block = {"id": "b1", "day": today, "start": f"{today}T04:00:00Z", "end": None}
    client.put(
        "/v1/activity", headers=h(), json={"blocks": [{**block, "observed_secs": 3600, "active_secs": 2700}]}
    )
    eng = next(
        p
        for p in client.get(f"/v1/admin/team?start={today}&end={today}", headers=h(token=ADMIN)).json()[
            "people"
        ]
        if p["member_id"] == "member-eng"
    )
    assert (eng["measured_secs"], eng["active_secs"], eng["idle_secs"], eng["activity_pct"]) == (
        3600,
        2700,
        900,
        75,
    )
    csv = client.get(f"/v1/admin/team?start={today}&end={today}&format=csv-days", headers=h(token=ADMIN))
    assert csv.status_code == 200
    assert csv.headers["content-type"].startswith("text/csv")
    assert f'filename="time-pilot-days-{today}-to-{today}.csv"' in csv.headers["content-disposition"]
    assert f"{today},Engineer One,eng@example.com,2.00,1.00,0.75,0.25,75,no" in csv.text


def test_team_report_is_for_admins_and_checks_its_input(client, fake_st):
    q = "/v1/admin/team?start=2026-12-01&end=2026-12-07"
    assert client.get(q, headers=h()).status_code == 403
    assert client.get(q).status_code == 401
    assert (
        client.get("/v1/admin/team?start=2026-12-07&end=2026-12-01", headers=h(token=ADMIN)).status_code
        == 400
    )
    assert (
        client.get("/v1/admin/team?start=2026-01-01&end=2026-12-31", headers=h(token=ADMIN)).status_code
        == 400
    )
    assert client.get("/v1/admin/team?start=2026-12-01&end=xx", headers=h(token=ADMIN)).status_code == 400
    assert client.get(q + "&format=xlsx", headers=h(token=ADMIN)).status_code == 400
    fake_st.down = True
    assert client.get(q, headers=h(token=ADMIN)).status_code == 502


def web(session=ADMIN_SESSION, xsrf: str | None = "same") -> dict:
    """Headers of a same-origin call from the web app's Reporting page."""
    cookie, token = session
    headers = {
        "Cookie": f"XSRF-TOKEN=abc; laravel_token={cookie}; solidtime_session=xyz",
        "X-TimePilot-Org": ORG,
    }
    if xsrf is not None:
        headers["X-XSRF-TOKEN"] = token if xsrf == "same" else xsrf
    return headers


def test_the_web_apps_reporting_page_opens_the_team_report_with_its_session(client, fake_st):
    q = "/v1/admin/team?start=2026-12-01&end=2026-12-07"
    r = client.get(q, headers=web())
    assert r.status_code == 200, r.text
    assert fake_st.session_calls[-1] == ADMIN_SESSION, "forwarded to solidtime exactly as the browser sent it"
    assert client.get(q + "&format=csv-people", headers=web()).status_code == 200


def test_a_session_needs_its_anti_forgery_header_and_an_admin(client, fake_st):
    q = "/v1/admin/team?start=2026-12-01&end=2026-12-07"
    assert client.get(q, headers=web(xsrf=None)).status_code == 401, "another site cannot add the header"
    assert client.get(q, headers=web(xsrf="eyJpdiI6Indyb25nLXRva2VuLWhlcmUi")).status_code == 401
    assert client.get(q, headers=web(xsrf="not valid, has spaces")).status_code == 401
    assert client.get(q, headers=web(session=("short", "short"))).status_code == 401
    assert client.get(q, headers=web(session=ENGINEER_SESSION)).status_code == 403


def test_only_the_team_report_accepts_a_session(client):
    assert client.get("/v1/config", headers=web()).status_code == 401
    assert client.get("/v1/admin/projects", headers=web()).status_code == 401
    assert client.put("/v1/activity", headers=web(), json={"blocks": []}).status_code == 401
