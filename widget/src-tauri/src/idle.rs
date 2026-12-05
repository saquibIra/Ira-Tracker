//! W6/W7: away detection. After `idle_minutes` (default 10) without keyboard or mouse use,
//! or when the computer slept, the running timer stops at the moment the person left, so
//! nothing counts while nobody works. When they are back, a prompt offers to resume, to
//! count the away time after all, or to assign it to another project (a meeting, say);
//! ignoring it leaves the timer stopped. After a crash, power loss or forced shutdown the
//! next start ends the timer when the app was last seen alive.
//!
//! The same check measures the activity level: whether there was any keyboard or mouse
//! input during each interval. Nothing else: never which keys, what was typed or where.
//!
//! Privacy: the signal is the OS counter "seconds since the last input event". With
//! auto-tracking consent, the front app's name is also looked at once a person seems gone,
//! to keep timing during video calls (people listen without touching the keyboard).

use crate::{AppState, changed, context, db, fmt_time, refresh_tray};
use chrono::{DateTime, Duration as Span, Utc};
use rusqlite::Connection;
use serde::Serialize;
use std::time::Duration;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

pub const IDLE_WINDOW: &str = "idle";
/// Default idle threshold (W6: 10 minutes, configurable).
const DEFAULT_IDLE_MINUTES: i64 = 10;
/// With a video call in front, no input for this long before the person counts as gone.
const MEETING_IDLE_SECS: i64 = 60 * 60;
/// Check interval while a timer runs (matches the 30 s polling budget).
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// Faster checks while the person is away, so the prompt appears soon after return.
const CHECK_AWAY: Duration = Duration::from_secs(3);
/// Input within this many seconds means the person is back.
const BACK_SECS: i64 = 5;
/// The app's last sign of life while a timer ran (for the restart after a crash).
const ALIVE_KEY: &str = "alive_at";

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

/// A timer stopped because the person left, waiting for their decision.
#[derive(Clone, Serialize)]
pub struct Away {
    /// When they left: the stopped timer's end.
    pub start: String,
    /// When they came back; None while they are still away.
    pub end: Option<String>,
    pub minutes: i64,
    /// The stopped entry (local id).
    pub entry: String,
    pub label: String,
    #[serde(skip)]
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

/// Decides when the person left, from the checks made while a timer runs.
#[derive(Default)]
pub struct Detector {
    last_tick: Option<DateTime<Utc>>,
    last_input: Option<DateTime<Utc>>,
}

impl Detector {
    /// Starts over (no timer running, or a decision is pending).
    pub fn reset(&mut self, now: DateTime<Utc>) {
        *self = Detector {
            last_tick: Some(now),
            last_input: None,
        };
    }

    /// One check. Returns when the person left, as soon as there was no input for
    /// `idle_threshold` seconds or the computer slept for `sleep_threshold` seconds.
    pub fn tick(
        &mut self,
        now: DateTime<Utc>,
        interval: i64,
        idle: Option<i64>,
        idle_threshold: i64,
        sleep_threshold: i64,
    ) -> Option<DateTime<Utc>> {
        let gap = self.last_tick.map_or(interval, |t| (now - t).num_seconds());
        self.last_tick = Some(now);
        let before_gap = now - Span::seconds(gap);
        let left = if gap - interval >= sleep_threshold {
            Some(self.last_input.map_or(before_gap, |i| i.min(before_gap)))
        } else {
            idle.filter(|i| *i >= idle_threshold)
                .map(|i| now - Span::seconds(i))
        };
        if let Some(i) = idle {
            self.last_input = Some(now - Span::seconds(i));
        }
        left
    }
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
    let mut det = Detector::default();
    loop {
        let waiting = app
            .state::<AppState>()
            .away
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|a| a.end.is_none());
        let interval = if waiting { CHECK_AWAY } else { CHECK_EVERY };
        tokio::time::sleep(interval).await;
        let st = app.state::<AppState>();
        let now = Utc::now();
        let idle = system_idle_secs();

        if waiting {
            if idle.is_none_or(|i| i < BACK_SECS) {
                came_back(&app, now - Span::seconds(idle.unwrap_or(0)));
            }
            det.reset(now);
            continue;
        }
        let running = db::running(&st.db.lock().unwrap()).ok().flatten();
        let Some((entry, started)) = running.and_then(|e| {
            let s = DateTime::parse_from_rfc3339(&e.start).ok()?;
            Some((e, s.with_timezone(&Utc)))
        }) else {
            det.reset(now);
            continue;
        };
        let secs = interval.as_secs() as i64;
        let base = threshold_secs(&st);
        let mut idle_threshold = base;
        if idle.is_some_and(|i| i >= base) && meeting_in_front(&app).await {
            idle_threshold = base.max(MEETING_IDLE_SECS);
        }
        if let Some(left) = det.tick(now, secs, idle, idle_threshold, base) {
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
/// when the app was last seen alive, and the prompt appears once the person is back.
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

fn label_of(st: &AppState, entry: &db::Entry) -> String {
    let cat = st.catalog.lock().unwrap();
    entry
        .project_id
        .as_deref()
        .and_then(|p| cat.item(p, entry.task_id.as_deref()))
        .map(|i| crate::label(&i))
        .unwrap_or_else(|| "No project".into())
}

/// Stops the running `entry` at `left` and remembers it for the prompt. With `idle`
/// below BACK_SECS the person is already back (woke the computer): the prompt shows now.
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
        end: back.map(fmt_time),
        minutes: back.map_or(0, |b| (b - left).num_minutes().max(0)),
        entry: entry.local_id.clone(),
        label: label_of(&st, entry),
        resume: Resume::of(entry),
    });
    changed(app);
    if back.is_some() {
        show_prompt(app);
    }
}

fn came_back(app: &AppHandle, back: DateTime<Utc>) {
    let st = app.state::<AppState>();
    {
        let mut away = st.away.lock().unwrap();
        let Some(a) = away.as_mut().filter(|a| a.end.is_none()) else {
            return;
        };
        let left = DateTime::parse_from_rfc3339(&a.start)
            .map(|t| t.with_timezone(&Utc))
            .unwrap_or(back);
        let back = back.max(left);
        a.end = Some(fmt_time(back));
        a.minutes = (back - left).num_minutes();
    }
    let _ = refresh_tray(app);
    show_prompt(app);
}

pub fn show_prompt(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(IDLE_WINDOW) {
        let _ = w.show();
        return;
    }
    let (w, h) = (420.0, 176.0);
    let mut builder =
        WebviewWindowBuilder::new(app, IDLE_WINDOW, WebviewUrl::App("index.html".into()))
            .title("Time Pilot – Away")
            .inner_size(w, h)
            .resizable(false)
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false);
    if let Ok(Some(m)) = app.primary_monitor() {
        let size = m.size().to_logical::<f64>(m.scale_factor());
        let pos = m.position().to_logical::<f64>(m.scale_factor());
        builder = builder.position(pos.x + size.width - w - 16.0, pos.y + 40.0);
    }
    if let Err(e) = builder.build() {
        log::error!("idle prompt: {e}");
    }
}

#[tauri::command]
pub fn get_away(st: State<AppState>) -> Option<Away> {
    st.away.lock().unwrap().clone()
}

/// Restarts the stopped timer at `from` (never before the latest entry), unless a timer
/// already runs (auto-tracking or a manual pick since the person came back).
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

/// The person's decision: `resume` (the away time does not count), `count` (it counts
/// for the stopped timer), `assign` (it goes to another project), `dismiss` (stay
/// stopped). Except for `dismiss`, the timer then continues from when they came back.
#[tauri::command]
pub fn resolve_away(
    app: AppHandle,
    action: String,
    project_id: Option<String>,
    task_id: Option<String>,
) -> Result<(), String> {
    let st = app.state::<AppState>();
    let Some(away) = st.away.lock().unwrap().clone() else {
        return Ok(());
    };
    let back = away.end.clone().unwrap_or_else(|| fmt_time(Utc::now()));
    let assign = if action == "assign" {
        let p = project_id.ok_or("Pick a project")?;
        let cat = st.catalog.lock().unwrap();
        let Some(project) = cat.projects.iter().find(|x| x.id == p) else {
            return Err("Unknown project; refresh and try again".into());
        };
        if task_id
            .as_ref()
            .is_some_and(|t| !cat.tasks.iter().any(|x| &x.id == t && x.project_id == p))
        {
            return Err("Unknown task for this project".into());
        }
        Some((p.clone(), project.is_billable))
    } else {
        None
    };
    {
        let err = |e: rusqlite::Error| e.to_string();
        let mut db = st.db.lock().unwrap();
        let r = &away.resume;
        match action.as_str() {
            "dismiss" => {}
            "resume" => resume(&mut db, r, &back)?,
            "count" => {
                let until = match db::extend_until(&mut db, &away.entry, &back).map_err(err)? {
                    Some(end) => end,
                    // The stopped entry was too short to keep: the away time becomes its own.
                    None => db::add_finished(&mut db, &r.entry(), &away.start, &back)
                        .map_err(err)?
                        .unwrap_or_else(|| back.clone()),
                };
                resume(&mut db, r, &until)?;
            }
            "assign" => {
                let (p, billable) = assign.as_ref().ok_or("Pick a project")?;
                let target = db::NewEntry {
                    project_id: Some(p),
                    task_id: task_id.as_deref(),
                    description: "",
                    billable: *billable,
                    auto: false,
                    context: None,
                };
                let until = db::add_finished(&mut db, &target, &away.start, &back)
                    .map_err(err)?
                    .unwrap_or_else(|| back.clone());
                resume(&mut db, r, &until)?;
            }
            other => return Err(format!("Unknown action {other}")),
        }
    }
    *st.away.lock().unwrap() = None;
    if let Some(w) = app.get_webview_window(IDLE_WINDOW) {
        let _ = w.close();
    }
    changed(&app);
    Ok(())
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
        let mut d = Detector::default();
        assert_eq!(d.tick(t(0), 30, Some(0), MIN10, MIN10), None);
        assert_eq!(d.tick(t(300), 30, Some(300), MIN10, MIN10), None);
        assert_eq!(d.tick(t(630), 30, Some(630), MIN10, MIN10), Some(t(0)));
    }

    #[test]
    fn short_breaks_are_work_time() {
        let mut d = Detector::default();
        assert_eq!(d.tick(t(300), 30, Some(300), MIN10, MIN10), None);
        assert_eq!(d.tick(t(330), 30, Some(1), MIN10, MIN10), None);
        assert_eq!(d.tick(t(900), 30, Some(560), MIN10, MIN10), None);
    }

    #[test]
    fn sleep_stops_at_the_last_input_before_it() {
        let mut d = Detector::default();
        d.tick(t(0), 30, Some(10), MIN10, MIN10);
        // Woke after an hour; the OS idle counter may or may not include the sleep.
        assert_eq!(d.tick(t(3630), 30, Some(2), MIN10, MIN10), Some(t(-10)));
        let mut d = Detector::default();
        d.tick(t(0), 30, Some(10), MIN10, MIN10);
        assert_eq!(d.tick(t(3630), 30, Some(3640), MIN10, MIN10), Some(t(-10)));
    }

    #[test]
    fn short_sleep_is_ignored() {
        let mut d = Detector::default();
        d.tick(t(0), 30, Some(0), MIN10, MIN10);
        assert_eq!(d.tick(t(300), 30, Some(1), MIN10, MIN10), None);
    }

    #[test]
    fn a_longer_threshold_keeps_a_quiet_meeting_running() {
        let mut d = Detector::default();
        assert_eq!(d.tick(t(0), 30, Some(0), 3600, MIN10), None);
        // Checks every 30 s, no input for almost an hour: still in the meeting.
        for s in (30..3600).step_by(30) {
            assert_eq!(d.tick(t(s), 30, Some(s), 3600, MIN10), None, "at {s} s");
        }
        assert_eq!(d.tick(t(3600), 30, Some(3600), 3600, MIN10), Some(t(0)));
    }

    #[test]
    fn reset_forgets_the_last_check() {
        let mut d = Detector::default();
        d.tick(t(0), 30, Some(0), MIN10, MIN10);
        d.reset(t(5000));
        assert_eq!(
            d.tick(t(5030), 30, Some(5), MIN10, MIN10),
            None,
            "no false sleep"
        );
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
