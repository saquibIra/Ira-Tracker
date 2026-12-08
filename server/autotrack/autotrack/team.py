"""Team report: per person and per day, hours tracked, active and idle, for HR and admins.

- Tracked: the timesheet (solidtime), so it covers everyone and every kind of entry.
- Measured / active / idle: the desktop app's activity level (0.3.5 or later, with the
  person's consent): seconds the app watched a timer run, and of those the seconds with
  keyboard or mouse use. Idle = measured minus active. Never keys, text or positions.
- Days are in the admin's solidtime time zone (tracked) and the person's local day
  (activity); for a team in one time zone they are the same.
"""

from __future__ import annotations

import csv
import io
from dataclasses import dataclass, field
from datetime import date, datetime, time, timedelta
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

MAX_DAYS = 93


@dataclass
class Totals:
    tracked_secs: int = 0
    measured_secs: int = 0
    active_secs: int = 0

    @property
    def idle_secs(self) -> int:
        return max(0, self.measured_secs - self.active_secs)

    @property
    def activity_pct(self) -> int | None:
        """Share of measured time with input; None for under a minute measured."""
        if self.measured_secs < 60:
            return None
        return round(100 * min(self.active_secs, self.measured_secs) / self.measured_secs)

    def add(self, other: Totals) -> None:
        self.tracked_secs += other.tracked_secs
        self.measured_secs += other.measured_secs
        self.active_secs += other.active_secs

    def public(self) -> dict:
        return {
            "tracked_secs": self.tracked_secs,
            "measured_secs": self.measured_secs,
            "active_secs": self.active_secs,
            "idle_secs": self.idle_secs,
            "activity_pct": self.activity_pct,
        }


@dataclass
class Person:
    member_id: str
    name: str
    email: str
    days: dict[str, Totals] = field(default_factory=dict)
    submitted: dict[str, str] = field(default_factory=dict)  # day -> submitted_at


def day_range(start: date, end: date) -> list[str]:
    return [(start + timedelta(days=i)).isoformat() for i in range((end - start).days + 1)]


def utc_bounds(start: date, end: date, tz_name: str | None) -> tuple[str, str, str]:
    """UTC start/end (solidtime format) of whole local days, and the time zone used."""
    try:
        tz = ZoneInfo(tz_name or "UTC")
    except (ZoneInfoNotFoundError, ValueError):
        tz = ZoneInfo("UTC")
    first = datetime.combine(start, time.min, tz)
    last = datetime.combine(end + timedelta(days=1), time.min, tz) - timedelta(seconds=1)
    fmt = "%Y-%m-%dT%H:%M:%SZ"
    return (
        first.astimezone(ZoneInfo("UTC")).strftime(fmt),
        last.astimezone(ZoneInfo("UTC")).strftime(fmt),
        tz.key,
    )


def build(
    members: list[dict],
    tracked_by_user: dict[str, dict[str, int]],
    activity: dict[tuple[str, str], tuple[int, int]],
    submissions: dict[tuple[str, str], str],
    days: list[str],
) -> dict:
    """members: solidtime members (id, user_id, name, email, role); tracked_by_user: user id ->
    day -> seconds; activity: (member id, day) -> (measured, active); submissions: (member id,
    day) -> submitted_at. Everyone in the organization is listed, also without time."""
    wanted = set(days)
    people: dict[str, Person] = {}
    user_to_member: dict[str, str] = {}
    for m in members:
        if m.get("is_placeholder") or m.get("role") == "placeholder":
            continue
        mid = str(m.get("id") or "")
        if not mid:
            continue
        people[mid] = Person(mid, str(m.get("name") or ""), str(m.get("email") or ""))
        if m.get("user_id"):
            user_to_member[str(m["user_id"])] = mid

    def person(mid: str) -> Person:
        return people.setdefault(mid, Person(mid, "", ""))

    for user_id, per_day in tracked_by_user.items():
        mid = user_to_member.get(user_id)
        if mid is None:
            continue  # not (or no longer) a member here
        for day, secs in per_day.items():
            if day in wanted and secs > 0:
                person(mid).days.setdefault(day, Totals()).tracked_secs += int(secs)
    for (mid, day), (measured, active) in activity.items():
        if day in wanted and measured > 0:
            t = person(mid).days.setdefault(day, Totals())
            t.measured_secs += int(measured)
            t.active_secs += int(active)
    for (mid, day), at in submissions.items():
        if day in wanted:
            person(mid).submitted[day] = at

    out_people, out_days = [], []
    for p in sorted(people.values(), key=lambda p: (p.name.lower() or "~", p.member_id)):
        total = Totals()
        for t in p.days.values():
            total.add(t)
        worked = sum(1 for t in p.days.values() if t.tracked_secs > 0)
        out_people.append(
            {
                "member_id": p.member_id,
                "name": p.name,
                "email": p.email,
                "days_worked": worked,
                "average_secs": total.tracked_secs // worked if worked else 0,
                "days_submitted": len(p.submitted),
                **total.public(),
            }
        )
        for day in sorted(set(p.days) | set(p.submitted), reverse=True):
            out_days.append(
                {
                    "day": day,
                    "member_id": p.member_id,
                    "name": p.name,
                    "email": p.email,
                    "submitted_at": p.submitted.get(day),
                    **p.days.get(day, Totals()).public(),
                }
            )
    # Newest day first; within a day, by name (sorts are stable).
    out_days.sort(key=lambda r: r["name"].lower())
    out_days.sort(key=lambda r: r["day"], reverse=True)
    return {"people": out_people, "days": out_days}


def _hours(secs: int) -> str:
    return f"{secs / 3600:.2f}"


def _pct(v: int | None) -> str:
    return "" if v is None else str(v)


def _safe(text: str) -> str:
    """Spreadsheets run cells starting with = + - @ as formulas: keep them as text."""
    return "'" + text if text[:1] in ("=", "+", "-", "@", "\t", "\r") else text


def to_csv(report: dict, view: str) -> str:
    """Excel-friendly CSV (UTF-8 with BOM, CRLF), hours as decimals."""
    buf = io.StringIO()
    w = csv.writer(buf, lineterminator="\r\n")
    if view == "people":
        w.writerow(
            [
                "Person",
                "Email",
                "Days worked",
                "Tracked (h)",
                "Average per day (h)",
                "Measured (h)",
                "Active (h)",
                "Idle (h)",
                "Activity (%)",
                "Days submitted",
            ]
        )
        for p in report["people"]:
            w.writerow(
                [
                    _safe(p["name"]),
                    _safe(p["email"]),
                    p["days_worked"],
                    _hours(p["tracked_secs"]),
                    _hours(p["average_secs"]),
                    _hours(p["measured_secs"]),
                    _hours(p["active_secs"]),
                    _hours(p["idle_secs"]),
                    _pct(p["activity_pct"]),
                    p["days_submitted"],
                ]
            )
    else:
        w.writerow(
            [
                "Date",
                "Person",
                "Email",
                "Tracked (h)",
                "Measured (h)",
                "Active (h)",
                "Idle (h)",
                "Activity (%)",
                "Day submitted",
            ]
        )
        for d in report["days"]:
            w.writerow(
                [
                    d["day"],
                    _safe(d["name"]),
                    _safe(d["email"]),
                    _hours(d["tracked_secs"]),
                    _hours(d["measured_secs"]),
                    _hours(d["active_secs"]),
                    _hours(d["idle_secs"]),
                    _pct(d["activity_pct"]),
                    "yes" if d["submitted_at"] else "no",
                ]
            )
    return "﻿" + buf.getvalue()
