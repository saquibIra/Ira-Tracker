//! W6/W7: away detection. After `idle_minutes` (default 10) without keyboard or mouse use,
//! or when the computer slept, the running timer stops at the moment the person left, so
//! nothing counts while nobody works. Fully automatic since 0.3.6 (project owner, 24 Dec
//! 2026): when they are back, tracking resumes by itself from that moment, with no prompt.
//! The away time is a gap in the day; if it was work after all (a meeting away from the
//! desk), the person adds it in the day review ("Add as work", W6 Keep/Assign). After a
//! crash, power loss or forced shutdown the next start ends the timer when the app was last
//! seen alive.
//!
//! Sleep (laptop closed, hibernate) is noticed by whichever of the two checking loops
//! (this one and auto-tracking) runs first after waking (`Watch`, shared): the timer ends
//! at the last input before the sleep before auto-tracking can switch it, which would
//! otherwise end it at the wake-up and count the whole sleep as work (28 Dec 2026).
//!
//! The same check measures the activity level: whether there was any keyboard or mouse
//! input during each interval. Nothing else: never which keys, what was typed or where.
//!
//! Privacy: the signal is the OS counter "seconds since the last input event". With
//! auto-tracking consent, the front app's name is also looked at once a person seems gone,
//! to keep timing during video calls (people listen without touching the keyboard).

use crate::{AppState, changed, context, db, fmt_time};
use chrono::{DateTime, Duration as Span, Utc};
use rusqlite::Connection;
use std::time::Duration;
use tauri::{AppHandle, Manager};

/// Default idle threshold (W6: 10 minutes, configurable).
const DEFAULT_IDLE_MINUTES: i64 = 10;
/// With a video call in front, no input for this long before the person counts as gone.
const MEETING_IDLE_SECS: i64 = 60 * 60;
/// Check interval while a timer runs (matches the 30 s polling budget).
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// Faster checks while the person is away, so tracking resumes soon after they are back.
const CHECK_AWAY: Duration = Duration::from_secs(3);
/// Input within this many seconds means the person is back.
const BACK_SECS: i64 = 5;
/// The app's last sign of life while a timer ran (for the restart after a crash, and the
/// database's own cap on how far an entry may end after it).
const ALIVE_KEY: &str = db::ALIVE_KEY;

/// What to restart when the person is back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resume {
    pub project_id: Option<String>,
    pub task_id: Option<String>,
    pub description: String,
    pub billable: bool,
    pub auto: bool,
    pub context: Option<String>,
}

impl Resume {
    fn of(e: &db::Entry) -> Self {
        Resume {
            project_id: e.project_id.clone(),
            task_id: e.task_id.clone(),
            description: e.description.clone(),
            billable: e.billable,
            auto: e.source == "auto",
            context: e.context.clone(),
        }
    }

    fn entry(&self) -> db::NewEntry<'_> {
        db::NewEntry {
            project_id: self.project_id.as_deref(),
            task_id: self.task_id.as_deref(),
            description: &self.description,
            billable: self.billable,
            auto: self.auto,
            context: self.context.as_deref(),
        }
    }
}

/// A timer stopped because the person left; it resumes when they are back.
#[derive(Clone)]
pub struct Away {
    /// When they left: the stopped timer's end.
    pub start: String,
    /// What to restart.
    pub resume: Resume,
}

/// For the consent screen: minutes without input after which the timer stops.
pub fn away_minutes(st: &AppState) -> i64 {
    (threshold_secs(st) / 60).max(1)
}

/// Threshold in seconds: `TIMEPILOT_IDLE_SECS` (testing) overrides the `idle_minutes` setting.
fn threshold_secs(st: &AppState) -> i64 {
    if let Some(s) = std::env::var("TIMEPILOT_IDLE_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
    {
        return s;
    }
    db::kv_get(&st.db.lock().unwrap(), "idle_minutes")
        .and_then(|m| m.parse::<i64>().ok())
        .unwrap_or(DEFAULT_IDLE_MINUTES)
        * 60
}

#[cfg(target_os = "macos")]
pub(crate) fn system_idle_secs() -> Option<i64> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    }
    // kCGEventSourceStateCombinedSessionState = 0, kCGAnyInputEventType = ~0
    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    secs.is_finite().then_some(secs as i64)
}

#[cfg(windows)]
pub(crate) fn system_idle_secs() -> Option<i64> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    Some((unsafe { GetTickCount() }.wrapping_sub(info.dwTime) / 1000) as i64)
}

/// Other platforms: only sleep is detected (via the wall-clock jump).
#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) fn system_idle_secs() -> Option<i64> {
    None
}

/// A video call in front (an app, or a call tab in a browser).
pub fn is_meeting(app: &str, title: &str) -> bool {
    const APPS: [&str; 7] = [
        "zoom",
        "teams",
        "webex",
        "facetime",
        "skype",
        "gotomeeting",
        "bluejeans",
    ];
    const TITLES: [&str; 5] = [
        "google meet",
        "meet - ",
        "meet – ",
        "zoom meeting",
        "microsoft teams",
    ];
    let (app, title) = (app.to_lowercase(), title.to_lowercase());
    APPS.iter().any(|a| app.contains(a)) || TITLES.iter().any(|t| title.contains(t))
}

/// When the person left, if the OS counter shows no input for `idle_threshold` seconds:
/// the last input.
pub fn gone_since(
    now: DateTime<Utc>,
    idle: Option<i64>,
    idle_threshold: i64,
) -> Option<DateTime<Utc>> {
    idle.filter(|i| *i >= idle_threshold)
        .map(|i| now - Span::seconds(i))
}

/// A sleep noticed by `Watch::look`.
#[derive(Debug, PartialEq)]
pub struct Slept {
    /// When the person left: the last input seen before the sleep.
    pub left: DateTime<Utc>,
    /// The last look before the sleep.
    pub before: DateTime<Utc>,
}

/// The last look of either checking loop (away check every 30 s, or 3 s while away;
/// auto-tracking every 20 s) and the last input it saw. No look for a while means the
/// computer slept or the app was frozen. Shared by both loops, so a sleep is handled once.
#[derive(Default)]
pub struct Watch {
    last_look: Option<DateTime<Utc>>,
    last_input: Option<DateTime<Utc>>,
    /// Sleeps noticed so far; a loop that sees this change forgets what it saw before.
    pub sleeps: u64,
}

impl Watch {
    /// One look at `now` with the OS idle counter. After `gap` seconds or more without a
    /// look, returns when the person left: the last input seen before the gap (at the
    /// latest the last look; the OS counter after waking may or may not include the sleep).
    pub fn look(&mut self, now: DateTime<Utc>, idle: Option<i64>, gap: i64) -> Option<Slept> {
        let slept = self
            .last_look
            .filter(|t| (now - *t).num_seconds() >= gap)
            .map(|before| Slept {
                left: self.last_input.map_or(before, |i| i.min(before)),
                before,
            });
        if slept.is_some() {
            self.sleeps += 1;
        }
        self.last_look = Some(now);
        if let Some(i) = idle {
            self.last_input = Some(now - Span::seconds(i));
        }
        slept
    }
}

/// Both checking loops call this first on every round, before they look at the timer.
/// If the computer slept for longer than the away threshold with a timer running, the
/// timer stops at the last input before the sleep (and resumes now if the person is
/// already back). A shorter sleep counts like a short break. Returns the number of sleeps
/// noticed so far.
pub fn check_sleep(app: &AppHandle, now: DateTime<Utc>, idle: Option<i64>) -> u64 {
    let st = app.state::<AppState>();
    let gap = threshold_secs(&st) + CHECK_EVERY.as_secs() as i64;
    // Held until the timer is stopped, so the other loop cannot switch it meanwhile. Only
    // taken here, before any other lock (lock order).
    let mut watch = st.watch.lock().unwrap();
    if let Some(s) = watch.look(now, idle, gap) {
        log::info!(
            "no check for {} min: the computer slept",
            (now - s.before).num_minutes()
        );
        let running = db::running(&st.db.lock().unwrap()).ok().flatten();
        let started = running.as_ref().and_then(|e| {
            DateTime::parse_from_rfc3339(&e.start)
                .ok()
                .map(|t| t.with_timezone(&Utc))
        });
        if let (Some(entry), Some(started)) = (running, started)
            && started <= s.before
        {
            stop_for_away(app, &entry, s.left.max(started), now, idle);
        }
    }
    watch.sleeps
}

/// Activity level is measured with auto-tracking consent (which explains it) when the
/// server's policy asks for it.
fn activity_on(st: &AppState) -> bool {
    st.auto.lock().unwrap().enabled && st.policy.lock().unwrap().activity_level
}

async fn meeting_in_front(app: &AppHandle) -> bool {
    // Window names are only read with auto-tracking consent.
    if !app.state::<AppState>().auto.lock().unwrap().enabled {
        return false;
    }
    tokio::task::spawn_blocking(context::active)
        .await
        .ok()
        .flatten()
        .is_some_and(|a| is_meeting(&a.app, &a.title))
}

pub async fn monitor(app: AppHandle) {
    let mut sleeps = 0;
    loop {
        let waiting = app.state::<AppState>().away.lock().unwrap().is_some();
        let interval = if waiting { CHECK_AWAY } else { CHECK_EVERY };
        tokio::time::sleep(interval).await;
        let st = app.state::<AppState>();
        let now = Utc::now();
        let idle = system_idle_secs();
        let seen = check_sleep(&app, now, idle);
        if seen != sleeps {
            sleeps = seen; // handled there (stopped, and resumed if the person is back)
            continue;
        }

        if waiting {
            if idle.is_none_or(|i| i < BACK_SECS) {
                came_back(&app, now - Span::seconds(idle.unwrap_or(0)));
            }
            continue;
        }
        let running = db::running(&st.db.lock().unwrap()).ok().flatten();
        let Some((entry, started)) = running.and_then(|e| {
            let s = DateTime::parse_from_rfc3339(&e.start).ok()?;
            Some((e, s.with_timezone(&Utc)))
        }) else {
            continue;
        };
        let secs = interval.as_secs() as i64;
        let base = threshold_secs(&st);
        let mut idle_threshold = base;
        if idle.is_some_and(|i| i >= base) && meeting_in_front(&app).await {
            idle_threshold = base.max(MEETING_IDLE_SECS);
        }
        if let Some(left) = gone_since(now, idle, idle_threshold) {
            stop_for_away(&app, &entry, left.max(started), now, idle);
            continue;
        }
        let measure = activity_on(&st); // before the database lock (lock order)
        let db = st.db.lock().unwrap();
        let _ = db::kv_set(&db, ALIVE_KEY, &fmt_time(now));
        if measure {
            let active = if idle.is_some_and(|i| i < secs) {
                secs
            } else {
                0
            };
            let _ = db::add_activity(&db, &entry.local_id, secs, active);
        }
    }
}

/// After a crash, power loss or forced shutdown the timer is still running here: it ends
/// when the app was last seen alive, and tracking resumes once the person is back.
pub fn recover_after_restart(app: &AppHandle) {
    let st = app.state::<AppState>();
    let now = Utc::now();
    let (running, alive) = {
        let db = st.db.lock().unwrap();
        (db::running(&db).ok().flatten(), db::kv_get(&db, ALIVE_KEY))
    };
    let Some(entry) = running else {
        return;
    };
    let alive = alive
        .and_then(|a| DateTime::parse_from_rfc3339(&a).ok())
        .map(|a| a.with_timezone(&Utc));
    let started = DateTime::parse_from_rfc3339(&entry.start)
        .map(|s| s.with_timezone(&Utc))
        .ok();
    let (Some(alive), Some(started)) = (alive, started) else {
        return; // no sign of life recorded yet (older version): the idle check takes over
    };
    if (now - alive).num_seconds() < threshold_secs(&st) {
        return; // a quick restart: the timer simply goes on
    }
    log::info!("restarted after the app was gone; stopping the timer when it was last alive");
    stop_for_away(app, &entry, alive.max(started), now, None);
}

/// Stops the running `entry` at `left` and remembers it. With `idle` below BACK_SECS the
/// person is already back (woke the computer): tracking resumes right away.
fn stop_for_away(
    app: &AppHandle,
    entry: &db::Entry,
    left: DateTime<Utc>,
    now: DateTime<Utc>,
    idle: Option<i64>,
) {
    let st = app.state::<AppState>();
    let at = fmt_time(left);
    {
        let mut db = st.db.lock().unwrap();
        match db::stop_running_at(&mut db, &entry.local_id, &at) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                log::error!("could not stop the timer: {e}");
                return;
            }
        }
        // Nobody was there after `left`: those checks were no activity.
        let gone = (now - left).num_seconds().max(0);
        let _ = db::add_activity(&db, &entry.local_id, -gone, 0);
    }
    let back = idle
        .filter(|i| *i < BACK_SECS)
        .map(|i| now - Span::seconds(i));
    log::info!("away since {at}: timer stopped");
    *st.away.lock().unwrap() = Some(Away {
        start: at,
        resume: Resume::of(entry),
    });
    changed(app);
    if let Some(back) = back {
        came_back(app, back);
    }
}

/// The person is back at `back`: tracking resumes from then (auto-tracking switches
/// project if the work changed), without asking. Without auto-tracking consent nothing is
/// restarted: nothing is tracked automatically without it.
fn came_back(app: &AppHandle, back: DateTime<Utc>) {
    let st = app.state::<AppState>();
    let Some(away) = st.away.lock().unwrap().take() else {
        return;
    };
    let left = DateTime::parse_from_rfc3339(&away.start)
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or(back);
    let back = back.max(left);
    let automatic = {
        let a = st.auto.lock().unwrap();
        a.enabled && a.paused_until.is_none_or(|p| p <= Utc::now())
    };
    if automatic {
        let r = Resume {
            auto: true, // restarted by the app, so auto-tracking may switch it at once
            ..away.resume
        };
        if let Err(e) = resume(&mut st.db.lock().unwrap(), &r, &fmt_time(back)) {
            log::error!("could not resume tracking: {e}");
        } else {
            log::info!(
                "back after {} min: tracking resumed",
                (back - left).num_minutes()
            );
        }
    }
    changed(app);
}

/// Restarts the stopped timer at `from` (never before the latest entry), unless a timer
/// already runs.
fn resume(db: &mut Connection, r: &Resume, from: &str) -> Result<(), String> {
    let err = |e: rusqlite::Error| e.to_string();
    if db::running(db).map_err(err)?.is_some() {
        return Ok(());
    }
    let at = match db::latest_end(db).map_err(err)? {
        Some(latest) if latest.as_str() > from => latest,
        _ => from.to_string(),
    };
    db::start(db, &r.entry(), &at).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN10: i64 = 600;

    fn t(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + secs, 0).unwrap()
    }

    #[test]
    fn ten_minutes_without_input_stops_at_the_last_input() {
        assert_eq!(gone_since(t(300), Some(300), MIN10), None);
        assert_eq!(gone_since(t(630), Some(630), MIN10), Some(t(0)));
        assert_eq!(
            gone_since(t(630), None, MIN10),
            None,
            "no counter: no guess"
        );
    }

    #[test]
    fn short_breaks_are_work_time() {
        assert_eq!(gone_since(t(330), Some(1), MIN10), None);
        assert_eq!(gone_since(t(900), Some(560), MIN10), None);
    }

    #[test]
    fn a_longer_threshold_keeps_a_quiet_meeting_running() {
        for s in (30..3600).step_by(30) {
            assert_eq!(gone_since(t(s), Some(s), 3600), None, "at {s} s");
        }
        assert_eq!(gone_since(t(3600), Some(3600), 3600), Some(t(0)));
    }

    const GAP: i64 = MIN10 + 30;

    #[test]
    fn sleep_stops_at_the_last_input_before_it() {
        // Woke after an hour; the OS idle counter may or may not include the sleep.
        for after in [2, 3640] {
            let mut w = Watch::default();
            assert_eq!(w.look(t(0), Some(10), GAP), None);
            assert_eq!(
                w.look(t(3630), Some(after), GAP),
                Some(Slept {
                    left: t(-10),
                    before: t(0)
                })
            );
            assert_eq!(w.sleeps, 1);
        }
    }

    #[test]
    fn the_person_left_at_the_latest_when_last_looked() {
        let mut w = Watch::default();
        w.look(t(0), None, GAP); // no idle counter on this platform
        assert_eq!(w.look(t(7200), None, GAP).map(|s| s.left), Some(t(0)));
    }

    #[test]
    fn short_sleep_is_ignored() {
        let mut w = Watch::default();
        w.look(t(0), Some(0), GAP);
        assert_eq!(w.look(t(300), Some(1), GAP), None);
        assert_eq!(w.sleeps, 0);
    }

    #[test]
    fn looks_of_both_loops_keep_it_fresh_and_the_first_after_waking_notices() {
        let mut w = Watch::default();
        assert_eq!(
            w.look(t(0), Some(0), GAP),
            None,
            "the first look never reports"
        );
        // Away check every 30 s, auto-tracking every 20 s, interleaved: no false sleep.
        let mut looks: Vec<i64> = (30..3000)
            .step_by(30)
            .chain((20..3000).step_by(20))
            .collect();
        looks.sort();
        for s in looks {
            assert_eq!(w.look(t(s), Some(5), GAP), None, "at {s} s");
        }
        // Two days asleep after the last look (2980 s, last input 5 s before): whichever
        // loop looks first gets it, the other one does not.
        let first = w.look(t(3000 + 172_800), Some(1), GAP);
        assert_eq!(first.map(|s| s.left), Some(t(2975)));
        assert_eq!(w.look(t(3000 + 172_801), Some(2), GAP), None);
        assert_eq!(w.sleeps, 1);
    }

    #[test]
    fn video_calls_are_recognised() {
        assert!(is_meeting("zoom.us", "Zoom Meeting"));
        assert!(is_meeting("Microsoft Teams", "Daily stand-up"));
        assert!(is_meeting("Google Chrome", "Meet - abc-defg-hij"));
        assert!(is_meeting("Safari", "Google Meet"));
        assert!(is_meeting("FaceTime", ""));
        assert!(!is_meeting("Code", "meeting-notes.md — Visual Studio Code"));
        assert!(!is_meeting(
            "Google Chrome",
            "How to meet deadlines - Google Search"
        ));
        assert!(!is_meeting("Steam", "Library"));
    }

    #[test]
    fn tracking_resumes_from_the_return_and_never_overlaps() {
        let mut c = db::test_conn();
        let r = Resume {
            project_id: Some("p".into()),
            auto: true,
            ..Default::default()
        };
        resume(&mut c, &r, "2026-12-24T10:40:00Z").unwrap();
        let e = db::running(&c).unwrap().unwrap();
        assert_eq!(
            (e.start.as_str(), e.project_id.as_deref(), e.source.as_str()),
            ("2026-12-24T10:40:00Z", Some("p"), "auto")
        );
        // A timer already runs (auto-tracking started one): nothing is added.
        resume(&mut c, &r, "2026-12-24T10:45:00Z").unwrap();
        assert_eq!(db::running(&c).unwrap().unwrap().local_id, e.local_id);
        // Never before the end of the latest entry.
        db::stop(&mut c, "2026-12-24T11:00:00Z").unwrap();
        resume(&mut c, &r, "2026-12-24T10:50:00Z").unwrap();
        assert_eq!(
            db::running(&c).unwrap().unwrap().start,
            "2026-12-24T11:00:00Z"
        );
    }

    #[test]
    fn resume_copies_the_stopped_timer() {
        let e = db::Entry {
            local_id: "x".into(),
            remote_id: None,
            project_id: Some("p".into()),
            task_id: Some("t".into()),
            description: "ABC-12".into(),
            start: "2026-12-05T09:00:00Z".into(),
            end: None,
            billable: true,
            deleted: false,
            rev: 1,
            create_attempted: false,
            source: "auto".into(),
            context: Some("code|x".into()),
            error: None,
            observed_secs: 0,
            active_secs: 0,
        };
        let r = Resume::of(&e);
        let n = r.entry();
        assert_eq!(
            (n.project_id, n.task_id, n.description, n.billable, n.auto),
            (Some("p"), Some("t"), "ABC-12", true, true)
        );
    }
}
