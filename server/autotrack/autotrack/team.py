"""Team report: per person and per day, hours tracked, active and idle, for HR and admins.

- Tracked: the timesheet (solidtime time entries), so it covers everyone and every kind of
  entry. Each entry is split at local midnight, so every day gets the hours worked on it.
- Measured / active / idle: the desktop app's activity level (0.3.5 or later, with the
  person's consent): seconds the app watched a timer run, and of those the seconds with
  keyboard or mouse use. Idle = measured minus active. Never keys, text or positions.
- Away: the time between the day's first and last tracked minute that is not tracked:
  breaks, time away from the computer (the desktop app stops the timer after 10 minutes
  without keyboard or mouse use and starts again when the person is back), private pauses.
  Since desktop 0.3.6 tracking is fully automatic, so that is the time not worked within the
  working day. Before the first and after the last tracked minute nothing counts (evenings).
- Days are in the admin's solidtime time zone (tracked, away) and the person's local day
  (activity); for a team in one time zone they are the same.

Rules from HR's testing list (22 Dec 2026):
- A day counts as worked from MIN_WORKED_SECS of tracked time. A shorter day is a timer
  started by mistake (the list had 2-second and 1-minute "days worked"); it stays in the
  per-day list, marked as not counted.
- An entry longer than LONG_ENTRY_SECS is flagged on every day it touches. Since desktop
  0.3.5 a timer stops when the person is away, so such an entry is most likely a timer left
  running (an older app, or a timer started on the website) and needs checking.
- Coverage = measured / tracked. Below LOW_COVERAGE_PCT the activity % describes too little
  of the time to be fair, so it reads "Not enough data".
- A missing measurement reads "No data", never 0.00 or blank: zero and missing differ.
"""

from __future__ import annotations

import csv
import io
from dataclasses import dataclass, field
from datetime import UTC, date, datetime, time, timedelta
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

MAX_DAYS = 93
MIN_WORKED_SECS = 5 * 60
LONG_ENTRY_SECS = 8 * 3600
LOW_COVERAGE_PCT = 50
# Entries are fetched from this many days before the first day, so a timer that started
# earlier still counts for the hours it ran inside the range.
LOOKBACK_DAYS = 3

NO_DATA = "No data"
NOT_ENOUGH_DATA = "Not enough data"

RULES = {
    "min_worked_secs": MIN_WORKED_SECS,
    "long_entry_secs": LONG_ENTRY_SECS,
    "low_coverage_pct": LOW_COVERAGE_PCT,
}

_SOLIDTIME_TIME = "%Y-%m-%dT%H:%M:%SZ"


@dataclass
class Totals:
    tracked_secs: int = 0
    measured_secs: int = 0
    active_secs: int = 0
    away_secs: int = 0

    @property
    def idle_secs(self) -> int:
        return max(0, self.measured_secs - self.active_secs)

    @property
    def activity_pct(self) -> int | None:
        """Share of measured time with input; None for under a minute measured."""
        if self.measured_secs < 60:
            return None
        return round(100 * min(self.active_secs, self.measured_secs) / self.measured_secs)

    @property
    def coverage_pct(self) -> int | None:
        """Share of the tracked time the desktop app measured; None without tracked time."""
        if self.tracked_secs <= 0:
            return None
        return round(100 * min(self.measured_secs, self.tracked_secs) / self.tracked_secs)

    @property
    def enough_data(self) -> bool:
        """Whether the activity % describes enough of the tracked time to be fair."""
        if self.activity_pct is None:
            return False
        coverage = self.coverage_pct
        return coverage is None or coverage >= LOW_COVERAGE_PCT

    def add(self, other: Totals) -> None:
        self.tracked_secs += other.tracked_secs
        self.measured_secs += other.measured_secs
        self.active_secs += other.active_secs
        self.away_secs += other.away_secs

    def public(self) -> dict:
        return {
            "tracked_secs": self.tracked_secs,
            "measured_secs": self.measured_secs,
            "active_secs": self.active_secs,
            "idle_secs": self.idle_secs,
            "activity_pct": self.activity_pct,
            "coverage_pct": self.coverage_pct,
            "enough_data": self.enough_data,
            "away_secs": self.away_secs,
        }


@dataclass
class Person:
    member_id: str
    name: str
    email: str
    days: dict[str, Totals] = field(default_factory=dict)
    submitted: dict[str, str] = field(default_factory=dict)  # day -> submitted_at
    long_entries: int = 0
    long_days: set[str] = field(default_factory=set)


@dataclass
class Tracked:
    """Tracked time from the timesheet, per user id (solidtime's ids, not member ids)."""

    by_user: dict[str, dict[str, int]] = field(default_factory=dict)  # user -> day -> seconds
    long_entries: dict[str, int] = field(default_factory=dict)  # user -> entries over the limit
    long_days: dict[str, set[str]] = field(default_factory=dict)  # user -> days they touch
    away: dict[str, dict[str, int]] = field(default_factory=dict)  # user -> day -> seconds


def day_range(start: date, end: date) -> list[str]:
    return [(start + timedelta(days=i)).isoformat() for i in range((end - start).days + 1)]


def zone(tz_name: str | None) -> ZoneInfo:
    try:
        return ZoneInfo(tz_name or "UTC")
    except (ZoneInfoNotFoundError, ValueError):
        return ZoneInfo("UTC")


def fetch_bounds(start: date, end: date, tz_name: str | None) -> tuple[str, str]:
    """UTC window (solidtime format) of the entries to fetch for the local days start..end:
    from LOOKBACK_DAYS before the first day to the midnight after the last (exclusive)."""
    tz = zone(tz_name)
    first = datetime.combine(start - timedelta(days=LOOKBACK_DAYS), time.min, tz)
    after = datetime.combine(end + timedelta(days=1), time.min, tz)
    return first.astimezone(UTC).strftime(_SOLIDTIME_TIME), after.astimezone(UTC).strftime(_SOLIDTIME_TIME)


def _parse_time(value: object) -> datetime | None:
    if not isinstance(value, str) or not value:
        return None
    try:
        parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError:
        return None
    return parsed if parsed.tzinfo else parsed.replace(tzinfo=UTC)


def pieces_by_day(start: datetime, end: datetime, tz: ZoneInfo) -> list[tuple[str, datetime, datetime]]:
    """[start, end) cut at each local midnight of `tz`: (day, piece start, piece end) in UTC."""
    out: list[tuple[str, datetime, datetime]] = []
    current, end = start.astimezone(UTC), end.astimezone(UTC)
    while current < end:
        day = current.astimezone(tz).date()
        midnight = datetime.combine(day + timedelta(days=1), time.min, tz).astimezone(UTC)
        if midnight <= current:  # a zone whose clocks skip midnight itself
            midnight = current + timedelta(hours=1)
        piece_end = min(midnight, end)
        out.append((day.isoformat(), current, piece_end))
        current = piece_end
    return out


def split_by_day(start: datetime, end: datetime, tz: ZoneInfo) -> dict[str, int]:
    """Seconds of [start, end) on each local day of `tz`. Lengths are taken in UTC, so a day
    with a daylight-saving change has its real 23 or 25 hours."""
    out: dict[str, int] = {}
    for day, a, b in pieces_by_day(start, end, tz):
        out[day] = out.get(day, 0) + int((b - a).total_seconds())
    return out


def away_secs(pieces: list[tuple[datetime, datetime]]) -> int:
    """Untracked seconds between the first start and the last end of one day's pieces
    (overlapping pieces count once)."""
    if not pieces:
        return 0
    ordered = sorted(pieces)
    gaps, reach = 0.0, ordered[0][1]
    for a, b in ordered[1:]:
        if a > reach:
            gaps += (a - reach).total_seconds()
        reach = max(reach, b)
    return int(gaps)


def tracked_from_entries(entries: list[dict], tz_name: str | None, days: list[str], now: datetime) -> Tracked:
    """Tracked seconds per user and local day from solidtime time entries (a running timer
    counts until `now`), the entries longer than LONG_ENTRY_SECS, and the away time between
    the day's first and last tracked minute."""
    tz, wanted, out = zone(tz_name), set(days), Tracked()
    spans: dict[str, dict[str, list[tuple[datetime, datetime]]]] = {}
    for entry in entries:
        user = str(entry.get("user_id") or "")
        start = _parse_time(entry.get("start"))
        end = _parse_time(entry.get("end")) if entry.get("end") is not None else now
        if not user or start is None or end is None or end <= start:
            continue
        pieces = [(d, a, b) for d, a, b in pieces_by_day(start, end, tz) if d in wanted and b > a]
        per_day: dict[str, int] = {}
        for d, a, b in pieces:
            per_day[d] = per_day.get(d, 0) + int((b - a).total_seconds())
            spans.setdefault(user, {}).setdefault(d, []).append((a, b))
        per_day = {d: s for d, s in per_day.items() if s > 0}
        if not per_day:
            continue
        user_days = out.by_user.setdefault(user, {})
        for day, secs in per_day.items():
            user_days[day] = user_days.get(day, 0) + secs
        if (end - start).total_seconds() > LONG_ENTRY_SECS:
            out.long_entries[user] = out.long_entries.get(user, 0) + 1
            out.long_days.setdefault(user, set()).update(per_day)
    for user, by_day in spans.items():
        for day, pieces in by_day.items():
            gap = away_secs(pieces)
            if gap > 0:
                out.away.setdefault(user, {})[day] = gap
    return out


def build(
    members: list[dict],
    tracked_by_user: dict[str, dict[str, int]],
    activity: dict[tuple[str, str], tuple[int, int]],
    submissions: dict[tuple[str, str], str],
    days: list[str],
    long_entries: dict[str, int] | None = None,
    long_days: dict[str, set[str]] | None = None,
    away_by_user: dict[str, dict[str, int]] | None = None,
) -> dict:
    """members: solidtime members (id, user_id, name, email, role); tracked_by_user: user id ->
    day -> seconds; activity: (member id, day) -> (measured, active); submissions: (member id,
    day) -> submitted_at; long_entries / long_days: user id -> entries over LONG_ENTRY_SECS and
    the days they touch; away_by_user: user id -> day -> untracked seconds within the working
    day. Everyone in the organization is listed, also without time."""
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
    for user_id, per_day in (away_by_user or {}).items():
        mid = user_to_member.get(user_id)
        if mid is None:
            continue
        for day, secs in per_day.items():
            if day in wanted and secs > 0:
                person(mid).days.setdefault(day, Totals()).away_secs += int(secs)
    for (mid, day), (measured, active) in activity.items():
        if day in wanted and measured > 0:
            t = person(mid).days.setdefault(day, Totals())
            t.measured_secs += int(measured)
            t.active_secs += int(active)
    for (mid, day), at in submissions.items():
        if day in wanted:
            person(mid).submitted[day] = at
    for user_id, count in (long_entries or {}).items():
        mid = user_to_member.get(user_id)
        if mid is not None:
            person(mid).long_entries += count
    for user_id, flagged in (long_days or {}).items():
        mid = user_to_member.get(user_id)
        if mid is not None:
            person(mid).long_days |= flagged & wanted

    out_people, out_days = [], []
    for p in sorted(people.values(), key=lambda p: (p.name.lower() or "~", p.member_id)):
        total = Totals()
        for t in p.days.values():
            total.add(t)
        worked_days = [t for t in p.days.values() if t.tracked_secs >= MIN_WORKED_SECS]
        worked = len(worked_days)
        out_people.append(
            {
                "member_id": p.member_id,
                "name": p.name,
                "email": p.email,
                "days_worked": worked,
                "average_secs": sum(t.tracked_secs for t in worked_days) // worked if worked else 0,
                "days_submitted": len(p.submitted),
                "long_entries": p.long_entries,
                **total.public(),
            }
        )
        for day in sorted(set(p.days) | set(p.submitted) | p.long_days, reverse=True):
            totals = p.days.get(day, Totals())
            out_days.append(
                {
                    "day": day,
                    "member_id": p.member_id,
                    "name": p.name,
                    "email": p.email,
                    "submitted_at": p.submitted.get(day),
                    "worked": totals.tracked_secs >= MIN_WORKED_SECS,
                    "long_entry": day in p.long_days,
                    **totals.public(),
                }
            )
    # Newest day first; within a day, by name (sorts are stable).
    out_days.sort(key=lambda r: r["name"].lower())
    out_days.sort(key=lambda r: r["day"], reverse=True)
    return {"people": out_people, "days": out_days, "rules": RULES}


def _hours(secs: int) -> str:
    return f"{secs / 3600:.2f}"


def _measured(row: dict, secs: int) -> str:
    """Active, idle and measured hours exist only where the desktop app measured."""
    return _hours(secs) if row["measured_secs"] > 0 else NO_DATA


def _activity(row: dict) -> str:
    if row["activity_pct"] is None:
        return NO_DATA
    return str(row["activity_pct"]) if row["enough_data"] else NOT_ENOUGH_DATA


def _coverage(row: dict) -> str:
    return NO_DATA if row["coverage_pct"] is None else str(row["coverage_pct"])


def _safe(text: str) -> str:
    """Spreadsheets run cells starting with = + - @ as formulas: keep them as text."""
    return "'" + text if text[:1] in ("=", "+", "-", "@", "\t", "\r") else text


def to_csv(report: dict, view: str) -> str:
    """Excel-friendly CSV (UTF-8 with BOM, CRLF), hours as decimals. Columns added since the
    first version come last, so a sheet that reads the earlier ones by position still works."""
    long_hours = f"{LONG_ENTRY_SECS // 3600} h"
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
                "Coverage (%)",
                f"Entries over {long_hours}",
                "Away (h)",
            ]
        )
        for p in report["people"]:
            w.writerow(
                [
                    _safe(p["name"]),
                    _safe(p["email"]),
                    p["days_worked"],
                    _hours(p["tracked_secs"]),
                    _hours(p["average_secs"]) if p["days_worked"] else NO_DATA,
                    _measured(p, p["measured_secs"]),
                    _measured(p, p["active_secs"]),
                    _measured(p, p["idle_secs"]),
                    _activity(p),
                    p["days_submitted"],
                    _coverage(p),
                    p["long_entries"],
                    _hours(p["away_secs"]),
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
                "Coverage (%)",
                f"Entry over {long_hours}",
                "Counted as worked day",
                "Away (h)",
            ]
        )
        for d in report["days"]:
            w.writerow(
                [
                    d["day"],
                    _safe(d["name"]),
                    _safe(d["email"]),
                    _hours(d["tracked_secs"]),
                    _measured(d, d["measured_secs"]),
                    _measured(d, d["active_secs"]),
                    _measured(d, d["idle_secs"]),
                    _activity(d),
                    "yes" if d["submitted_at"] else "no",
                    _coverage(d),
                    "yes" if d["long_entry"] else "no",
                    "yes" if d["worked"] else "no",
                    _hours(d["away_secs"]),
                ]
            )
    return "﻿" + buf.getvalue()
