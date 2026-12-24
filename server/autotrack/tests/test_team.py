from datetime import UTC, date, datetime
from zoneinfo import ZoneInfo

from autotrack import solidtime, team

from .conftest import ADMIN, ADMIN_SESSION, ENGINEER_SESSION, ORG, h

MEMBERS = [
    {"id": "m-a", "user_id": "u-a", "name": "Asha", "email": "asha@example.com", "role": "employee"},
    {"id": "m-b", "user_id": "u-b", "name": "bilal", "email": "bilal@example.com", "role": "employee"},
    {"id": "m-p", "user_id": "u-p", "name": "Imported", "role": "placeholder"},
]
DAYS = ["2026-12-07", "2026-12-08"]
IST = "Asia/Kolkata"
NOW = datetime(2026, 12, 24, 12, 0, tzinfo=UTC)


def entry(id: str, user: str, start: str, end: str | None) -> dict:
    """A solidtime time entry; times in UTC."""
    return {"id": id, "user_id": user, "start": start, "end": end}


def test_entries_are_fetched_from_before_the_range_to_the_midnight_after_it():
    assert team.fetch_bounds(date(2026, 12, 8), date(2026, 12, 8), IST) == (
        "2026-12-04T18:30:00Z",
        "2026-12-08T18:30:00Z",
    )
    assert team.zone("Asia/Calcutta").key == "Asia/Calcutta"
    assert team.zone("Nowhere/Else").key == "UTC" and team.zone(None).key == "UTC"


def test_a_timer_left_running_overnight_counts_on_each_day_it_ran():
    # HR's list: 11 Dec 17:54 to 12 Dec 10:13 put 21h 02m on 11 Dec, because the whole entry
    # counted on the day it started.
    days = ["2026-12-11", "2026-12-12"]
    tracked = team.tracked_from_entries(
        [entry("e1", "u-a", "2026-12-11T12:24:59Z", "2026-12-12T04:43:00Z")], IST, days, NOW
    )
    assert tracked.by_user["u-a"] == {"2026-12-11": 6 * 3600 + 5 * 60 + 1, "2026-12-12": 10 * 3600 + 13 * 60}


def test_a_day_with_a_daylight_saving_change_keeps_its_real_length():
    # New York, 1 Nov 2026: clocks go back, the day has 25 hours.
    tracked = team.tracked_from_entries(
        [entry("e1", "u-a", "2026-11-01T04:00:00Z", "2026-11-02T05:00:00Z")],
        "America/New_York",
        ["2026-11-01"],
        NOW,
    )
    assert tracked.by_user["u-a"] == {"2026-11-01": 25 * 3600}
    assert team.split_by_day(
        datetime(2026, 11, 1, 4, tzinfo=UTC),
        datetime(2026, 11, 2, 5, tzinfo=UTC),
        ZoneInfo("America/New_York"),
    ) == {"2026-11-01": 25 * 3600}


def test_only_the_part_inside_the_range_counts_and_a_running_timer_counts_until_now():
    days = ["2026-12-08"]
    tracked = team.tracked_from_entries(
        [
            # Started the evening before the range: only the 8 Dec part counts.
            entry("e1", "u-a", "2026-12-07T16:30:00Z", "2026-12-07T19:30:00Z"),
            # Running since 08:30 IST on 24 Dec; outside the range here.
            entry("e2", "u-a", "2026-12-24T03:00:00Z", None),
            # Broken entries are skipped, not counted.
            entry("e3", "u-a", "2026-12-08T05:00:00Z", "2026-12-08T04:00:00Z"),
            entry("e4", "", "2026-12-08T05:00:00Z", "2026-12-08T06:00:00Z"),
            entry("e5", "u-a", "not a time", "2026-12-08T06:00:00Z"),
        ],
        IST,
        days,
        NOW,
    )
    assert tracked.by_user == {"u-a": {"2026-12-08": 3600}}
    running = team.tracked_from_entries(
        [entry("e2", "u-a", "2026-12-24T03:00:00Z", None)], IST, ["2026-12-24"], NOW
    )
    assert running.by_user == {"u-a": {"2026-12-24": 9 * 3600}}
    assert running.long_entries == {"u-a": 1}, "a timer running for 9 hours is flagged too"


def test_an_entry_over_eight_hours_is_flagged_on_every_day_it_touches():
    days = ["2026-12-09", "2026-12-10", "2026-12-11"]
    tracked = team.tracked_from_entries(
        [
            entry("long", "u-a", "2026-12-09T11:50:28Z", "2026-12-10T05:23:21Z"),  # 17h 33m
            entry("day", "u-a", "2026-12-11T03:30:00Z", "2026-12-11T11:30:00Z"),  # exactly 8 h: fine
        ],
        IST,
        days,
        NOW,
    )
    report = team.build(MEMBERS, tracked.by_user, {}, {}, days, tracked.long_entries, tracked.long_days)
    asha = next(p for p in report["people"] if p["name"] == "Asha")
    assert asha["long_entries"] == 1
    flagged = {r["day"] for r in report["days"] if r["name"] == "Asha" and r["long_entry"]}
    assert flagged == {"2026-12-09", "2026-12-10"}


def test_a_day_with_a_few_seconds_of_tracked_time_is_not_a_day_worked():
    # HR's list: a 2-second entry made "1 day worked, 0.00 hours"; 52 seconds and 1m 26s
    # counted as days worked too.
    report = team.build(
        MEMBERS,
        {
            "u-a": {"2026-12-07": 2, "2026-12-08": 8 * 3600},
            "u-b": {"2026-12-07": team.MIN_WORKED_SECS - 1, "2026-12-08": team.MIN_WORKED_SECS},
        },
        {},
        {},
        DAYS,
    )
    asha = next(p for p in report["people"] if p["name"] == "Asha")
    assert asha["days_worked"] == 1 and asha["average_secs"] == 8 * 3600, "the 2 seconds are not a day"
    assert asha["tracked_secs"] == 8 * 3600 + 2, "but the time itself still counts"
    short = next(r for r in report["days"] if r["name"] == "Asha" and r["day"] == "2026-12-07")
    assert short["worked"] is False and short["tracked_secs"] == 2, "listed, marked as not counted"
    bilal = next(p for p in report["people"] if p["name"] == "bilal")
    assert bilal["days_worked"] == 1, "the minimum itself counts"


def test_activity_needs_enough_of_the_tracked_time_measured():
    # HR's list: 94h tracked with 17h measured (18%) showed an activity of 42%.
    low = team.Totals(tracked_secs=100 * 3600, measured_secs=18 * 3600, active_secs=8 * 3600)
    assert (low.coverage_pct, low.activity_pct, low.enough_data) == (18, 44, False)
    ok = team.Totals(tracked_secs=10 * 3600, measured_secs=5 * 3600, active_secs=4 * 3600)
    assert (ok.coverage_pct, ok.enough_data) == (50, True)
    assert team.Totals().coverage_pct is None and team.Totals().enough_data is False
    assert team.Totals(measured_secs=3600, active_secs=1800).enough_data, "no timesheet time: shown as is"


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
    assert people.startswith(
        "﻿Person,Email,Days worked,Tracked (h),Average per day (h),Measured (h),Active (h),Idle (h),"
        "Activity (%),Days submitted,Coverage (%),Entries over 8 h,Away (h)\r\n"
    ), "new columns come after the ones a sheet may already read by position"
    assert "\r\n'=HYPERLINK(1),'+x@example.com,1,1.50,1.50,1.00,0.75,0.25,75,0,67,0,0.00\r\n" in people
    days = team.to_csv(report, "days")
    assert days.startswith(
        "﻿Date,Person,Email,Tracked (h),Measured (h),Active (h),Idle (h),Activity (%),Day submitted,"
        "Coverage (%),Entry over 8 h,Counted as worked day,Away (h)\r\n"
    )
    assert (
        "\r\n2026-12-08,'=HYPERLINK(1),'+x@example.com,1.50,1.00,0.75,0.25,75,no,67,no,yes,0.00\r\n" in days
    )


def test_missing_measurements_read_no_data_everywhere_in_the_csv():
    # HR's list: no data showed as 0.00 in some columns and blank in others.
    report = team.build(
        MEMBERS,
        {"u-a": {"2026-12-08": 3 * 3600}},  # Asha: tracked, but no desktop measurement
        {("m-b", "2026-12-08"): (10 * 3600, 4 * 3600)},  # bilal: measured, nothing in the timesheet
        {},
        DAYS,
    )
    people = team.to_csv(report, "people").splitlines()
    assert people[1] == "Asha,asha@example.com,1,3.00,3.00,No data,No data,No data,No data,0,0,0,0.00"
    assert people[2] == "bilal,bilal@example.com,0,0.00,No data,10.00,4.00,6.00,40,0,No data,0,0.00"
    days = team.to_csv(report, "days").splitlines()
    assert "2026-12-08,Asha,asha@example.com,3.00,No data,No data,No data,No data,no,0,no,yes,0.00" in days
    low = team.build(
        MEMBERS, {"u-a": {"2026-12-08": 10 * 3600}}, {("m-a", "2026-12-08"): (3600, 1800)}, {}, DAYS
    )
    assert "Not enough data" in team.to_csv(low, "people").splitlines()[1], "10% measured is too little"


def test_admins_get_the_team_report(client, fake_st):
    # 09:00 to 16:00 IST on 8 Dec.
    fake_st.entries = [entry("t1", "user-eng", "2026-12-08T03:30:00Z", "2026-12-08T10:30:00Z")]
    day = "2026-12-08"
    r = client.get(f"/v1/admin/team?start={day}&end={day}", headers=h(token=ADMIN))
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["timezone"] == "Asia/Kolkata"
    assert body["rules"] == {"min_worked_secs": 300, "long_entry_secs": 28800, "low_coverage_pct": 50}
    assert fake_st.entry_params[-1] == {
        "start": "2026-12-04T18:30:00Z",
        "end": "2026-12-08T18:30:00Z",
        "limit": "500",
        "offset": "0",
    }
    eng = next(p for p in body["people"] if p["member_id"] == "member-eng")
    assert eng["tracked_secs"] == 7 * 3600 and eng["days_worked"] == 1
    assert {p["member_id"] for p in body["people"]} == {"member-eng", "member-admin", "member-idle"}


def test_the_report_reads_every_page_of_time_entries(client, fake_st, monkeypatch):
    monkeypatch.setattr(solidtime, "ENTRY_PAGE", 2)
    fake_st.entries = [
        entry(f"t{i}", "user-eng", f"2026-12-08T0{i}:00:00Z", f"2026-12-08T0{i}:30:00Z") for i in range(5)
    ]
    r = client.get("/v1/admin/team?start=2026-12-08&end=2026-12-08", headers=h(token=ADMIN))
    assert r.status_code == 200, r.text
    eng = next(p for p in r.json()["people"] if p["member_id"] == "member-eng")
    assert eng["tracked_secs"] == 5 * 1800, "all five entries, over three pages"
    assert [p["offset"] for p in fake_st.entry_params] == ["0", "2", "4"]


def test_too_many_time_entries_fail_rather_than_give_a_short_report(client, fake_st, monkeypatch):
    monkeypatch.setattr(solidtime, "ENTRY_PAGE", 2)
    monkeypatch.setattr(solidtime, "MAX_ENTRY_PAGES", 2)
    fake_st.entries = [
        entry(f"t{i}", "user-eng", f"2026-12-08T0{i}:00:00Z", f"2026-12-08T0{i}:30:00Z") for i in range(5)
    ]
    r = client.get("/v1/admin/team?start=2026-12-08&end=2026-12-08", headers=h(token=ADMIN))
    assert r.status_code == 502


def test_team_report_counts_activity_sent_by_the_app(client, fake_st):
    today = datetime.now(UTC).date().isoformat()
    fake_st.entries = [entry("t1", "user-eng", f"{today}T04:00:00Z", f"{today}T06:00:00Z")]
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


def test_away_is_the_untracked_time_inside_the_working_day():
    # 24 Dec 2026, owner: the app tracks by itself, and the report says how long the person was
    # not working. IST: 09:00-13:00, lunch, 14:00-17:30, a short break, 17:45-18:30; then the
    # evening does not count.
    day = ["2026-12-08"]
    entries = [
        entry("e1", "u-a", "2026-12-08T03:30:00Z", "2026-12-08T07:30:00Z"),
        entry("e2", "u-a", "2026-12-08T08:30:00Z", "2026-12-08T12:00:00Z"),
        entry("e3", "u-a", "2026-12-08T12:15:00Z", "2026-12-08T13:00:00Z"),
        entry("e4", "u-b", "2026-12-08T04:00:00Z", "2026-12-08T05:00:00Z"),  # one block: no away
    ]
    tracked = team.tracked_from_entries(entries, IST, day, NOW)
    assert tracked.away == {"u-a": {"2026-12-08": 75 * 60}}
    report = team.build(MEMBERS, tracked.by_user, {}, {}, day, away_by_user=tracked.away)
    asha = next(r for r in report["days"] if r["name"] == "Asha")
    assert (asha["tracked_secs"], asha["away_secs"]) == ((4 * 60 + 210 + 45) * 60, 75 * 60)
    assert next(p for p in report["people"] if p["name"] == "Asha")["away_secs"] == 75 * 60
    assert next(r for r in report["days"] if r["name"] == "bilal")["away_secs"] == 0
    assert team.to_csv(report, "days").splitlines()[1].endswith(",1.25")


def test_away_is_per_day_and_never_counts_overlaps_or_the_night():
    days = ["2026-12-07", "2026-12-08"]
    entries = [
        # 7 Dec 22:00 to 8 Dec 01:00 IST, then 8 Dec 09:00-10:00 IST: the night is not away time
        entry("n1", "u-a", "2026-12-07T16:30:00Z", "2026-12-07T19:30:00Z"),
        entry("n2", "u-a", "2026-12-08T03:30:00Z", "2026-12-08T04:30:00Z"),
        # overlapping entries (imported data) count once
        entry("o1", "u-b", "2026-12-08T03:30:00Z", "2026-12-08T05:30:00Z"),
        entry("o2", "u-b", "2026-12-08T04:30:00Z", "2026-12-08T05:00:00Z"),
        entry("o3", "u-b", "2026-12-08T06:00:00Z", None),  # running: counts until now
    ]
    tracked = team.tracked_from_entries(entries, IST, days, datetime(2026, 12, 8, 7, 0, tzinfo=UTC))
    # u-a on 8 Dec: 00:00-01:00 and 09:00-10:00 IST, so 8 h between them
    assert tracked.away["u-a"] == {"2026-12-08": 8 * 3600}
    assert tracked.away["u-b"] == {"2026-12-08": 30 * 60}
    assert team.away_secs([]) == 0
