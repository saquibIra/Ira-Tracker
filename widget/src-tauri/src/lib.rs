mod ai;
mod api;
mod applog;
mod auto;
mod capture;
mod context;
mod db;
mod idle;
mod input;
mod oauth;
mod review;
mod secret;
mod shots;

use api::{Api, ApiError, Catalog, Config};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;
use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tokio::sync::Notify;

const TRAY_ID: &str = "main";
const SWITCHER: &str = "switcher";
const LOGIN: &str = "login";
const AUTO: &str = "auto";
/// Days of server history pulled into the local store (recent list, later the day review).
const PULL_DAYS: i64 = 7;
/// Background sync interval; user actions trigger an earlier sync.
const SYNC_EVERY: Duration = Duration::from_secs(60);
/// Catalog (projects/tasks) is refreshed when the switcher opens if older than this.
const CATALOG_MAX_AGE_SECS: i64 = 10 * 60;

struct AppState {
    db: Mutex<Connection>,
    http: reqwest::Client,
    cfg: Mutex<Option<Config>>,
    catalog: Mutex<Catalog>,
    kick: Notify,
    want_refresh: AtomicBool,
    offline: AtomicBool,
    last_error: Mutex<Option<String>>,
    away: Mutex<Option<idle::Away>>,
    auto: Mutex<auto::AutoState>,
    policy: Mutex<ai::Policy>,
    hints: Mutex<Vec<ai::Hint>>,
    auto_kick: Notify,
    /// App data folder (database, kept screenshots).
    data_dir: std::path::PathBuf,
    /// The signed-in session (access and refresh token); also kept in the keychain.
    session: Mutex<Option<oauth::Session>>,
    /// Set by "Cancel" while the browser sign-in is open.
    signin_cancel: std::sync::Arc<AtomicBool>,
    /// Signed in in the browser, waiting for the person to choose an organization.
    pending_signin: Mutex<Option<PendingSignIn>>,
    /// The refresh token stopped working: the tray offers "Sign in again".
    session_expired: AtomicBool,
}

struct PendingSignIn {
    base: String,
    session: oauth::Session,
    memberships: Vec<api::Membership>,
}

/// solidtime requires UTC without fractional seconds.
fn fmt_time(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn now() -> String {
    fmt_time(chrono::Utc::now())
}

/// "14:05" in local time, for the tray.
fn fmt_local_hm(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// The person's local date of a UTC time ("2026-12-05").
fn local_day(iso: &str) -> Option<chrono::NaiveDate> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|t| t.with_timezone(&chrono::Local).date_naive())
}

/// Quit: the timer stops now (nothing is tracked while the app is closed), and the stop is
/// sent to the server first, for at most a few seconds, so the website stops too.
fn quit(app: &AppHandle) {
    let st = app.state::<AppState>();
    if let Err(e) = db::stop(&mut st.db.lock().unwrap(), &now()) {
        log::error!("could not stop the timer on quit: {e}");
    }
    *st.away.lock().unwrap() = None;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let st = app.state::<AppState>();
        let cfg = st.cfg.lock().unwrap().clone();
        if let Some(cfg) = cfg {
            let api = Api::from_config(&st.http, &cfg);
            let _ = tokio::time::timeout(Duration::from_secs(4), push(&app, &api, &cfg)).await;
        }
        app.exit(0);
    });
}

// ---------- view model ----------

#[derive(Serialize, Clone)]
struct Item {
    project_id: String,
    task_id: Option<String>,
    project: String,
    task: Option<String>,
    client: Option<String>,
    color: String,
}

impl Catalog {
    fn item(&self, project_id: &str, task_id: Option<&str>) -> Option<Item> {
        let p = self.projects.iter().find(|p| p.id == project_id)?;
        let task = task_id.and_then(|t| self.tasks.iter().find(|x| x.id == t));
        Some(Item {
            project_id: p.id.clone(),
            task_id: task.map(|t| t.id.clone()),
            project: p.name.clone(),
            task: task.map(|t| t.name.clone()),
            client: p
                .client_id
                .as_ref()
                .and_then(|c| self.clients.iter().find(|x| &x.id == c))
                .map(|c| c.name.clone()),
            color: p.color.clone(),
        })
    }

    fn items(&self) -> Vec<Item> {
        let mut out = Vec::new();
        for p in self.projects.iter().filter(|p| !p.is_archived) {
            out.extend(self.item(&p.id, None));
            for t in self
                .tasks
                .iter()
                .filter(|t| t.project_id == p.id && !t.is_done)
            {
                out.extend(self.item(&p.id, Some(&t.id)));
            }
        }
        out
    }
}

#[derive(Serialize)]
struct Running {
    item: Option<Item>,
    description: String,
    start: String,
    auto: bool,
}

#[derive(Serialize)]
struct UiState {
    signed_in: bool,
    base_url: Option<String>,
    running: Option<Running>,
    recent: Vec<Item>,
    items: Vec<Item>,
    pending: i64,
    offline: bool,
    error: Option<String>,
    auto: String,
}

fn running(st: &AppState) -> Option<Running> {
    let e = db::running(&st.db.lock().unwrap()).ok()??;
    let cat = st.catalog.lock().unwrap();
    Some(Running {
        item: e
            .project_id
            .as_deref()
            .and_then(|p| cat.item(p, e.task_id.as_deref())),
        description: e.description,
        start: e.start,
        auto: e.source == "auto",
    })
}

fn recent(st: &AppState) -> Vec<Item> {
    let pairs = db::recent(&st.db.lock().unwrap(), 5).unwrap_or_default();
    let cat = st.catalog.lock().unwrap();
    pairs
        .iter()
        .filter_map(|(p, t)| cat.item(p, t.as_deref()))
        .collect()
}

fn ui_state(st: &AppState, with_items: bool) -> UiState {
    let cfg = st.cfg.lock().unwrap().clone();
    UiState {
        signed_in: cfg.is_some(),
        base_url: cfg.map(|c| c.base),
        running: running(st),
        recent: recent(st),
        items: if with_items {
            st.catalog.lock().unwrap().items()
        } else {
            vec![]
        },
        pending: db::pending_count(&st.db.lock().unwrap()),
        offline: st.offline.load(SeqCst),
        error: st.last_error.lock().unwrap().clone(),
        auto: auto::status(st),
    }
}

// ---------- tray ----------

fn short_name(name: &str) -> String {
    let s = name.rsplit(" – ").next().unwrap_or(name);
    if s.chars().count() > 18 {
        format!("{}…", s.chars().take(17).collect::<String>())
    } else {
        s.to_string()
    }
}

fn elapsed(start: &str) -> String {
    let mins = chrono::DateTime::parse_from_rfc3339(start)
        .map(|s| {
            (chrono::Utc::now() - s.with_timezone(&chrono::Utc))
                .num_minutes()
                .max(0)
        })
        .unwrap_or(0);
    format!("{}:{:02}", mins / 60, mins % 60)
}

fn label(item: &Item) -> String {
    match &item.task {
        Some(t) => format!("{} · {}", item.project, t),
        None => item.project.clone(),
    }
}

/// W2: hover text shows project short name and elapsed time while running.
fn update_tooltip(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let st = app.state::<AppState>();
    let pending = db::pending_count(&st.db.lock().unwrap());
    let sync_note = match (st.offline.load(SeqCst), pending) {
        (true, n) => format!("\nOffline · {n} waiting to sync"),
        (false, n) if n > 0 => format!("\n{n} waiting to sync"),
        _ => String::new(),
    };
    let text = match running(&st) {
        Some(r) => {
            let short = r
                .item
                .as_ref()
                .map(|i| short_name(&i.project))
                .unwrap_or_else(|| "No project".into());
            let how = if r.auto { " (auto)" } else { "" };
            format!("{short} — {}{how}{sync_note}", elapsed(&r.start))
        }
        None => format!("Time Pilot — stopped{sync_note}"),
    };
    let auto_on = st.auto.lock().unwrap().enabled; // guard dropped before status() locks again
    let text = if auto_on {
        format!("{text}\nAuto-tracking: {}", auto::status(&st))
    } else {
        text
    };
    let _ = tray.set_tooltip(Some(text));
}

/// W2: the tray icon itself shows running vs stopped.
fn tray_icon(running: bool) -> tauri::image::Image<'static> {
    let bytes: &[u8] = if running {
        include_bytes!("../icons/tray-running.png")
    } else {
        include_bytes!("../icons/tray-stopped.png")
    };
    tauri::image::Image::from_bytes(bytes).expect("bundled tray icon")
}

fn refresh_tray(app: &AppHandle) -> tauri::Result<()> {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return Ok(());
    };
    let st = app.state::<AppState>();
    let s = ui_state(&st, false);

    let status = match &s.running {
        Some(r) => format!(
            "● {} ({}){}",
            r.item
                .as_ref()
                .map(label)
                .unwrap_or_else(|| "Needs review".into()),
            elapsed(&r.start),
            if r.auto { " · auto" } else { "" }
        ),
        None => "Not tracking".into(),
    };
    let mut menu = MenuBuilder::new(app)
        .item(
            &MenuItemBuilder::with_id("status", status)
                .enabled(false)
                .build(app)?,
        )
        .item(
            &MenuItemBuilder::with_id("stop", "Stop timer")
                .enabled(s.running.is_some())
                .build(app)?,
        )
        .separator();
    if s.signed_in {
        for (i, it) in s.recent.iter().enumerate() {
            menu = menu.text(format!("recent:{i}"), label(it));
        }
        if !s.recent.is_empty() {
            menu = menu.separator();
        }
        menu = menu.item(
            &MenuItemBuilder::with_id("switch", "Quick switch…")
                .accelerator("CmdOrCtrl+Shift+T")
                .build(app)?,
        );
        menu = menu
            .text("review", "Review today…")
            .text("activity", "Activity & screenshots…");
        let (enabled, paused) = {
            let a = st.auto.lock().unwrap();
            (
                a.enabled,
                a.paused_until.is_some_and(|t| t > chrono::Utc::now()),
            )
        };
        let mut sub = SubmenuBuilder::new(app, "Auto-tracking");
        sub = sub.item(
            &MenuItemBuilder::with_id("auto-status", auto::status(&st))
                .enabled(false)
                .build(app)?,
        );
        if enabled && paused {
            sub = sub.text("auto-resume", "Resume auto-tracking");
        } else if enabled {
            sub = sub
                .text("pause:30", "Pause 30 minutes (private)")
                .text("pause:60", "Pause 1 hour (private)")
                .text("pause:day", "Pause until midnight (private)");
        }
        sub = sub.separator().text(
            "auto-settings",
            if enabled {
                "Settings…"
            } else {
                "Set up auto-tracking…"
            },
        );
        menu = menu.item(&sub.build()?);
    }
    if let Some(a) = st.away.lock().unwrap().as_ref() {
        let left = fmt_local_hm(&a.start);
        menu = match a.end {
            None => menu.item(
                &MenuItemBuilder::with_id("away", format!("Stopped at {left}: you were away"))
                    .enabled(false)
                    .build(app)?,
            ),
            Some(_) => menu.text(
                "away",
                format!(
                    "Away since {left} ({} min) — Resume / Count / Assign…",
                    a.minutes
                ),
            ),
        };
    }
    if let Some(err) = &s.error {
        menu = menu.item(
            &MenuItemBuilder::with_id("error", format!("⚠ {err}"))
                .enabled(false)
                .build(app)?,
        );
    }
    menu = menu.separator().text("logs", "Open logs folder");
    if st.session_expired.load(SeqCst) {
        menu = menu.text("signin", "Sign in again…");
    }
    menu = if s.signed_in {
        menu.text("signout", "Sign out")
    } else {
        menu.text("signin", "Sign in…")
    };
    // The installed version, for support ("which version do you have?").
    let version = MenuItemBuilder::with_id(
        "version",
        format!("Time Pilot {}", app.package_info().version),
    )
    .enabled(false)
    .build(app)?;
    let menu = menu.separator().item(&version);
    tray.set_menu(Some(menu.text("quit", "Quit Time Pilot").build()?))?;
    tray.set_icon(Some(tray_icon(s.running.is_some())))?;
    update_tooltip(app);
    Ok(())
}

fn handle_menu(app: &AppHandle, id: &str) {
    match id {
        "stop" => {
            let _ = stop_timer(app.clone());
        }
        "switch" => open_window(app, SWITCHER),
        "signin" => open_window(app, LOGIN),
        "away" => idle::show_prompt(app),
        "review" => open_review_tab(app, "log"),
        "activity" => open_review_tab(app, "activity"),
        "auto-settings" => open_window(app, AUTO),
        "auto-resume" => auto::resume(app),
        "pause:30" => auto::pause(app, Some(30)),
        "pause:60" => auto::pause(app, Some(60)),
        "pause:day" => auto::pause(app, None),
        "signout" => {
            if let Err(e) = sign_out(app.clone()) {
                *app.state::<AppState>().last_error.lock().unwrap() = Some(e);
                let _ = refresh_tray(app);
            }
        }
        "logs" => {
            let d = applog::dir(&app.state::<AppState>().data_dir);
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("open").arg(&d).spawn();
            #[cfg(windows)]
            let _ = std::process::Command::new("explorer").arg(&d).spawn();
        }
        "quit" => quit(app),
        id => {
            if let Some(i) = id
                .strip_prefix("recent:")
                .and_then(|i| i.parse::<usize>().ok())
            {
                let st = app.state::<AppState>();
                if let Some(it) = recent(&st).get(i).cloned() {
                    let _ = start_timer(app.clone(), it.project_id, it.task_id, String::new());
                }
            }
        }
    }
}

/// Windows are created on demand and destroyed on close to keep idle memory low.
/// Opens the day review on a tab: "log" (time blocks) or "activity" (screenshots and
/// classifications, one row per check).
fn open_review_tab(app: &AppHandle, tab: &str) {
    if app.get_webview_window(review::REVIEW).is_some() {
        let _ = app.emit("review-tab", tab);
    }
    open_window_at(app, review::REVIEW, tab);
}

fn open_window(app: &AppHandle, label: &str) {
    open_window_at(app, label, "");
}

fn open_window_at(app: &AppHandle, label: &str, hash: &str) {
    if label == SWITCHER {
        let st = app.state::<AppState>();
        let age = chrono::Utc::now().timestamp() - st.catalog.lock().unwrap().fetched_at;
        if age > CATALOG_MAX_AGE_SECS {
            st.want_refresh.store(true, SeqCst);
            st.kick.notify_one();
        }
        if st.cfg.lock().unwrap().is_none() {
            return open_window_at(app, LOGIN, "");
        }
    }
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let (title, w, h, decorated, on_top) = match label {
        LOGIN => ("Time Pilot", 400.0, 560.0, true, true),
        AUTO => ("Time Pilot – Auto-tracking", 520.0, 600.0, true, true),
        review::REVIEW => ("Time Pilot – Review your day", 880.0, 760.0, true, false),
        _ => ("Time Pilot", 560.0, 460.0, false, true),
    };
    if label == review::REVIEW
        && let Some(n) = app.get_webview_window(review::NUDGE)
    {
        let _ = n.close();
    }
    let url = if hash.is_empty() {
        "index.html".to_string()
    } else {
        format!("index.html#{hash}")
    };
    match WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title(title)
        .inner_size(w, h)
        .resizable(label == review::REVIEW)
        .decorations(decorated)
        .always_on_top(on_top)
        .skip_taskbar(true)
        .center()
        .focused(true)
        .build()
    {
        Ok(w) => {
            let _ = w.set_focus();
        }
        Err(e) => log::error!("window {label}: {e}"),
    }
}

/// Local state changed: update tray and windows, and schedule a sync.
fn changed(app: &AppHandle) {
    let _ = refresh_tray(app);
    let _ = app.emit("state-changed", ());
    app.state::<AppState>().kick.notify_one();
}

// ---------- commands ----------

#[tauri::command]
fn get_state(st: State<AppState>) -> UiState {
    ui_state(&st, true)
}

#[tauri::command]
fn start_timer(
    app: AppHandle,
    project_id: String,
    task_id: Option<String>,
    description: String,
) -> Result<(), String> {
    let st = app.state::<AppState>();
    let billable = {
        let cat = st.catalog.lock().unwrap();
        if cat.item(&project_id, task_id.as_deref()).is_none()
            || task_id
                .as_ref()
                .is_some_and(|t| !cat.tasks.iter().any(|x| &x.id == t))
        {
            return Err("Unknown project or task; refresh and try again".into());
        }
        cat.projects
            .iter()
            .find(|p| p.id == project_id)
            .is_some_and(|p| p.is_billable)
    };
    let description = input::description(&description);
    db::start(
        &mut st.db.lock().unwrap(),
        &db::NewEntry::manual(&project_id, task_id.as_deref(), &description, billable),
        &now(),
    )
    .map_err(|e| e.to_string())?;
    auto::manual_action(&st);
    changed(&app);
    Ok(())
}

#[tauri::command]
fn stop_timer(app: AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    db::stop(&mut st.db.lock().unwrap(), &now()).map_err(|e| e.to_string())?;
    auto::manual_action(&st);
    changed(&app);
    Ok(())
}

#[tauri::command]
fn set_description(app: AppHandle, description: String) -> Result<(), String> {
    db::set_running_description(
        &app.state::<AppState>().db.lock().unwrap(),
        &input::description(&description),
    )
    .map_err(|e| e.to_string())?;
    changed(&app);
    Ok(())
}

/// Restarts the app (macOS applies a new Screen Recording permission only after that).
#[tauri::command]
fn restart_app(app: AppHandle) {
    app.restart();
}

/// Opens the end-of-day review (from the reminder or the switcher).
#[tauri::command]
fn open_review(app: AppHandle) {
    open_review_tab(&app, "log");
}

/// Organizations available to this token; the sign-in window shows a picker when
/// there is more than one.
/// What the sign-in window shows after the browser comes back.
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum SignInOutcome {
    Done,
    /// The account belongs to several organizations; the person picks one.
    Choose {
        organizations: Vec<api::Membership>,
    },
}

/// Browser sign-in (see oauth.rs): opens the Time Pilot sign-in page in the default
/// browser and waits for it to return to a loopback address.
#[tauri::command]
async fn sign_in(app: AppHandle, base_url: String) -> Result<SignInOutcome, String> {
    let base = input::server_url(&base_url)?;
    let st = app.state::<AppState>();
    let client_id = oauth::desktop_client_id(&st.http, &ai::service_url(&base)).await?;
    let pkce = oauth::new_pkce();
    let state = oauth::new_state();
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Could not start sign-in: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = oauth::redirect_uri(port);
    let url = oauth::authorize_url(&base, &client_id, &redirect, &pkce.challenge, &state)?;
    st.signin_cancel.store(false, SeqCst);
    oauth::open_browser(&url)?;
    log::info!("sign-in: waiting for the browser");
    let cancel = st.signin_cancel.clone();
    let code = tokio::task::spawn_blocking(move || {
        oauth::wait_for_code(&listener, &state, &cancel, oauth::WAIT)
    })
    .await
    .map_err(|e| e.to_string())??;
    let session = oauth::exchange_code(
        &st.http,
        &base,
        &client_id,
        &code,
        &pkce.verifier,
        &redirect,
    )
    .await?;
    let all = Api::new(&st.http, &base, &session.access_token)
        .memberships()
        .await
        .map_err(|e| e.to_string())?;
    if let Some(w) = app.get_webview_window(LOGIN) {
        let _ = w.set_focus(); // the person started this sign-in
    }
    if all.len() > 1 {
        *st.pending_signin.lock().unwrap() = Some(PendingSignIn {
            base,
            session,
            memberships: all.clone(),
        });
        return Ok(SignInOutcome::Choose { organizations: all });
    }
    let chosen = api::choose_membership(&all, None)?.clone();
    finish_sign_in(&app, base, session, &chosen).await?;
    Ok(SignInOutcome::Done)
}

#[tauri::command]
async fn choose_organization(app: AppHandle, organization_id: String) -> Result<(), String> {
    let pending = app
        .state::<AppState>()
        .pending_signin
        .lock()
        .unwrap()
        .take()
        .ok_or("Sign in again.")?;
    let chosen = api::choose_membership(&pending.memberships, Some(&organization_id))?.clone();
    finish_sign_in(&app, pending.base, pending.session, &chosen).await
}

#[tauri::command]
fn cancel_sign_in(st: State<AppState>) {
    st.signin_cancel.store(true, SeqCst);
    *st.pending_signin.lock().unwrap() = None;
}

fn save_session(s: &oauth::Session) -> Result<(), String> {
    let json = serde_json::to_string(s).map_err(|e| e.to_string())?;
    secret::save(&secret::Keychain(secret::SERVICE), &json, secret::MAX_PART)
        .map_err(|e| format!("Could not save the sign-in to the keychain: {e}"))
}

async fn finish_sign_in(
    app: &AppHandle,
    base: String,
    session: oauth::Session,
    chosen: &api::Membership,
) -> Result<(), String> {
    let st = app.state::<AppState>();
    let (org, member) = (chosen.org_id.clone(), chosen.member_id.clone());
    save_session(&session)?;
    {
        let db = st.db.lock().unwrap();
        for (k, v) in [
            ("base_url", &base),
            ("org_id", &org),
            ("member_id", &member),
        ] {
            db::kv_set(&db, k, v).map_err(|e| e.to_string())?;
        }
        let _ = db::forget_other_service(&db, Some(&ai::service_url(&base)));
    }
    st.auto.lock().unwrap().service = Some(ai::service_url(&base));
    let cfg = Config {
        base,
        token: session.access_token.clone(),
        org,
        member,
    };
    *st.session.lock().unwrap() = Some(session);
    st.session_expired.store(false, SeqCst);
    if pull(app, &Api::from_config(&st.http, &cfg), &cfg)
        .await
        .is_err()
    {
        st.want_refresh.store(true, SeqCst);
    }
    *st.cfg.lock().unwrap() = Some(cfg);
    *st.last_error.lock().unwrap() = None;
    log::info!("signed in");
    changed(app);
    if let Some(w) = app.get_webview_window(LOGIN) {
        let _ = w.close();
    }
    if !st.auto.lock().unwrap().enabled {
        open_window(app, AUTO);
    }
    Ok(())
}

/// Renews the access token shortly before it expires (no network otherwise). If the
/// refresh token no longer works, nothing is deleted: the tray asks to sign in again.
async fn refresh_session(app: &AppHandle) {
    let st = app.state::<AppState>();
    let Some(current) = st.session.lock().unwrap().clone() else {
        return;
    };
    if !current.needs_refresh(chrono::Utc::now().timestamp()) {
        return;
    }
    let Some(base) = st.cfg.lock().unwrap().as_ref().map(|c| c.base.clone()) else {
        return;
    };
    match oauth::refresh(&st.http, &base, &current).await {
        Ok(next) => {
            if let Err(e) = save_session(&next) {
                log::error!("{e}");
            }
            if let Some(c) = st.cfg.lock().unwrap().as_mut() {
                c.token = next.access_token.clone();
            }
            *st.session.lock().unwrap() = Some(next);
            log::info!("session renewed");
        }
        Err(oauth::RefreshError::Expired) => {
            if !st.session_expired.swap(true, SeqCst) {
                log::warn!("session ended; sign-in needed");
                *st.last_error.lock().unwrap() =
                    Some("Your sign-in has ended. Choose Sign in again.".into());
                changed(app);
            }
        }
        Err(oauth::RefreshError::Offline(e)) => {
            log::warn!("session renewal failed, will retry: {e}")
        }
    }
}

async fn session_keeper(app: AppHandle) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        refresh_session(&app).await;
    }
}

#[tauri::command]
fn sign_out(app: AppHandle) -> Result<(), String> {
    let st = app.state::<AppState>();
    {
        let db = st.db.lock().unwrap();
        let pending = db::pending_count(&db);
        if pending > 0 {
            return Err(format!(
                "{pending} entries not synced yet; connect to the server first"
            ));
        }
        // Consent, everything learned about this person's windows and the server's
        // Autotrack service go with them (signing in elsewhere must not use the old service).
        db::forget_account(&db).map_err(|e| e.to_string())?;
    }
    *st.auto.lock().unwrap() = auto::AutoState::default();
    *st.policy.lock().unwrap() = ai::Policy::default();
    *st.hints.lock().unwrap() = Vec::new();
    shots::delete_all(&st);
    secret::delete(&secret::Keychain(secret::SERVICE));
    *st.session.lock().unwrap() = None;
    st.session_expired.store(false, SeqCst);
    *st.cfg.lock().unwrap() = None;
    *st.catalog.lock().unwrap() = Catalog::default();
    *st.last_error.lock().unwrap() = None;
    changed(&app);
    Ok(())
}

// ---------- sync ----------

async fn pull(app: &AppHandle, api: &Api<'_>, cfg: &Config) -> Result<(), ApiError> {
    let st = app.state::<AppState>();
    let catalog = api.catalog(&cfg.org).await?;
    let since = fmt_time(chrono::Utc::now() - chrono::Duration::days(PULL_DAYS));
    let entries = api.entries_since(cfg, &since).await?;
    {
        let mut db = st.db.lock().unwrap();
        if let Ok(s) = serde_json::to_string(&catalog) {
            let _ = db::kv_set(&db, "catalog", &s);
        }
        db::merge_remote(&mut db, &entries).map_err(|e| ApiError::Rejected(e.to_string()))?;
        let _ = db::prune(&db, &since);
    }
    *st.catalog.lock().unwrap() = catalog;
    Ok(())
}

async fn push(app: &AppHandle, api: &Api<'_>, cfg: &Config) -> Result<(), ApiError> {
    let st = app.state::<AppState>();
    let dirty = db::dirty(&st.db.lock().unwrap()).unwrap_or_default();
    // A boundary moved in the review changes two entries; until both are sent the server
    // may see a temporary overlap and refuse the first one. Refused rows get one more try
    // after the rest of the batch before they are marked as rejected.
    let mut retry = Vec::new();
    for e in dirty {
        match push_one(app, api, cfg, e.clone(), false).await? {
            true => {}
            false => retry.push(e),
        }
    }
    // Same snapshot is safe: marking synced/rejected only applies if `rev` is unchanged.
    for e in retry {
        push_one(app, api, cfg, e, true).await?;
    }
    Ok(())
}

/// Sends one entry. Returns false if the server refused it and `final_try` is false.
async fn push_one(
    app: &AppHandle,
    api: &Api<'_>,
    cfg: &Config,
    e: db::Entry,
    final_try: bool,
) -> Result<bool, ApiError> {
    let st = app.state::<AppState>();
    {
        // A create may have reached the server before a crash; adopt it instead of
        // creating a duplicate.
        let mut e = e;
        if e.remote_id.is_none() && e.create_attempted {
            e.remote_id = find_created(api, cfg, &e).await?;
        }
        let res = if e.deleted {
            match &e.remote_id {
                Some(id) => api.delete_entry(&cfg.org, id).await.map(|_| None),
                None => Ok(None),
            }
        } else {
            let body = json!({
                "member_id": cfg.member,
                "project_id": e.project_id,
                "task_id": e.task_id,
                "start": e.start,
                "end": e.end,
                "billable": e.billable,
                "description": e.description,
            });
            match &e.remote_id {
                None => {
                    db::mark_create_attempted(&st.db.lock().unwrap(), &e.local_id)
                        .map_err(|err| ApiError::Rejected(err.to_string()))?;
                    api.create_entry(&cfg.org, &body).await.map(Some)
                }
                Some(id) => api
                    .update_entry(&cfg.org, id, &body)
                    .await
                    .map(|_| Some(id.clone())),
            }
        };
        let db = st.db.lock().unwrap();
        let _ = match res {
            Ok(None) => db::remove(&db, &e.local_id, e.rev),
            Ok(Some(remote)) => db::mark_synced(&db, &e.local_id, &remote, e.rev),
            Err(ApiError::Rejected(_)) if !final_try => return Ok(false),
            Err(ApiError::Rejected(msg)) => {
                *st.last_error.lock().unwrap() = Some(msg.clone());
                db::mark_rejected(&db, &e.local_id, e.rev, &msg)
            }
            Err(other) => return Err(other),
        };
    }
    Ok(true)
}

async fn find_created(
    api: &Api<'_>,
    cfg: &Config,
    e: &db::Entry,
) -> Result<Option<String>, ApiError> {
    let Ok(start) = chrono::DateTime::parse_from_rfc3339(&e.start) else {
        return Ok(None);
    };
    let next = fmt_time(start.with_timezone(&chrono::Utc) + chrono::Duration::seconds(1));
    let found = api.entries_starting_at(cfg, &e.start, &next).await?;
    Ok(found
        .into_iter()
        .find(|r| r.project_id == e.project_id && r.task_id == e.task_id)
        .map(|r| r.id))
}

async fn sync_once(app: &AppHandle) {
    let st = app.state::<AppState>();
    let Some(cfg) = st.cfg.lock().unwrap().clone() else {
        return;
    };
    let api = Api::from_config(&st.http, &cfg);
    let mut result = push(app, &api, &cfg).await;
    if result.is_ok() && st.want_refresh.swap(false, SeqCst) {
        result = pull(app, &api, &cfg).await;
        if result.is_err() {
            st.want_refresh.store(true, SeqCst);
        }
    }
    match result {
        Ok(()) => {
            st.offline.store(false, SeqCst);
        }
        Err(ApiError::Offline(m)) => {
            log::warn!("sync offline: {m}");
            st.offline.store(true, SeqCst);
        }
        Err(e) => {
            log::error!("sync failed: {e}");
            st.offline.store(false, SeqCst);
            *st.last_error.lock().unwrap() = Some(e.to_string());
        }
    }
    let _ = refresh_tray(app);
    let _ = app.emit("state-changed", ());
}

/// Network budget: at most one batched sync per minute, and nothing when there is
/// nothing to send. A local change schedules the next allowed slot.
async fn sync_loop(app: AppHandle) {
    let mut last: Option<std::time::Instant> = None;
    loop {
        let st = app.state::<AppState>();
        tokio::select! {
            _ = st.kick.notified() => {}
            _ = tokio::time::sleep(SYNC_EVERY) => {}
        }
        if let Some(t) = last {
            tokio::time::sleep(SYNC_EVERY.saturating_sub(t.elapsed())).await;
        }
        let busy = st.want_refresh.load(SeqCst) || db::pending_count(&st.db.lock().unwrap()) > 0;
        if busy {
            refresh_session(&app).await;
            sync_once(&app).await;
            last = Some(std::time::Instant::now());
        }
    }
}

async fn ticker(app: AppHandle) {
    let mut n: u64 = 0;
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        update_tooltip(&app);
        review::maybe_nudge(&app);
        n += 1;
        if n.is_multiple_of(10) {
            report_running_timer(&app).await;
        }
        if n.is_multiple_of(20) {
            send_activity(&app).await;
        }
    }
}

/// Every 5 minutes while a timer runs: tells the server it still runs here. Its safety
/// net ends timers whose app went silent (laptop closed, shut down). If the timer was
/// stopped on the website meanwhile, the next pull stops it here too.
async fn report_running_timer(app: &AppHandle) {
    let st = app.state::<AppState>();
    let remote = db::running(&st.db.lock().unwrap())
        .ok()
        .flatten()
        .and_then(|e| e.remote_id);
    let cfg = st.cfg.lock().unwrap().clone();
    let (Some(remote), Some(cfg)) = (remote, cfg) else {
        return;
    };
    let api = Api::from_config(&st.http, &cfg);
    match api.timer_seen(&cfg.org, &remote).await {
        Ok(true) => {}
        Ok(false) => {
            log::info!("timer was stopped on the server; following it");
            st.want_refresh.store(true, SeqCst);
            st.kick.notify_one();
        }
        // Offline, or a server without this endpoint: nothing to do.
        Err(e) => log::debug!("timer report not sent: {e}"),
    }
}

/// Every 10 minutes: the activity levels of changed time blocks, to the Autotrack service.
async fn send_activity(app: &AppHandle) {
    let st = app.state::<AppState>();
    let cfg = st.cfg.lock().unwrap().clone();
    let base = st.auto.lock().unwrap().service.clone();
    let (Some(cfg), Some(base)) = (cfg, base) else {
        return;
    };
    let rows = db::activity_to_send(&st.db.lock().unwrap(), 200).unwrap_or_default();
    if rows.is_empty() {
        return;
    }
    // The service keeps about two months; older numbers are simply dropped.
    let oldest = chrono::Local::now().date_naive() - chrono::Duration::days(60);
    let (send, old): (Vec<_>, Vec<_>) = rows
        .iter()
        .partition(|r| local_day(&r.start).is_some_and(|d| d >= oldest));
    let blocks: Vec<serde_json::Value> = send
        .iter()
        .filter_map(|r| {
            Some(json!({
                "id": r.local_id,
                "day": local_day(&r.start)?.to_string(),
                "start": r.start,
                "end": r.end,
                "observed_secs": r.observed_secs.min(86_400),
                "active_secs": r.active_secs.min(r.observed_secs).min(86_400),
            }))
        })
        .collect();
    let svc = ai::Service::new(&st.http, &base, &cfg.token, &cfg.org);
    let done = match svc.put_activity(&blocks).await {
        Ok(()) => true,
        Err(ApiError::Rejected(e)) => {
            log::warn!("activity refused by the service, dropped: {e}");
            true
        }
        Err(e) => {
            log::debug!("activity not sent: {e}");
            false
        }
    };
    let db = st.db.lock().unwrap();
    for r in old.into_iter().chain(send.into_iter().filter(|_| done)) {
        let _ = db::mark_activity_sent(&db, r);
    }
}

// ---------- app ----------

fn load_session() -> Option<oauth::Session> {
    let json = secret::load(&secret::Keychain(secret::SERVICE))?;
    serde_json::from_str(&json).ok()
}

fn load_config(db: &Connection, session: Option<&oauth::Session>) -> Option<Config> {
    Some(Config {
        base: db::kv_get(db, "base_url")?,
        org: db::kv_get(db, "org_id")?,
        member: db::kv_get(db, "member_id")?,
        token: session?.access_token.clone(),
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mods = if cfg!(target_os = "macos") {
        Modifiers::SUPER
    } else {
        Modifiers::CONTROL
    };
    let hotkey = Shortcut::new(Some(mods | Modifiers::SHIFT), Code::KeyT);

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            // `open -a "Time Pilot" --args --review` (or `--activity`) opens the day review.
            if args.iter().any(|a| a == "--activity") {
                open_review_tab(app, "activity")
            } else if args.iter().any(|a| a == "--review") {
                open_review_tab(app, "log")
            } else {
                open_window(app, SWITCHER)
            }
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _, ev| {
                    if ev.state() == ShortcutState::Pressed {
                        open_window(app, SWITCHER);
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            get_state,
            start_timer,
            stop_timer,
            set_description,
            sign_in,
            choose_organization,
            cancel_sign_in,
            sign_out,
            idle::get_away,
            idle::resolve_away,
            auto::get_auto,
            auto::load_auto,
            auto::set_auto,
            auto::request_screen_permission,
            auto::open_screen_settings,
            auto::pause_auto,
            auto::resume_auto,
            review::get_day,
            review::update_entry,
            review::delete_entry,
            review::submit_day,
            review::set_entry_times,
            review::split_entry,
            review::get_capture,
            review::delete_capture,
            open_review,
            restart_app
        ])
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            applog::init(&dir);
            log::info!(
                "Time Pilot {} starting ({} {})",
                app.package_info().version,
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            let conn = db::open(&dir.join("tracker.db"))?;
            let catalog = db::kv_get(&conn, "catalog")
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let session = load_session();
            let cfg = load_config(&conn, session.as_ref());
            let signed_in = cfg.is_some();
            // Policy and hints of another server's service (left by older versions after
            // a switch from a test server) must not be used.
            let service = db::kv_get(&conn, "base_url").map(|b| ai::service_url(&b));
            if let Ok(true) = db::forget_other_service(&conn, service.as_deref()) {
                log::info!("dropped settings of another server's Autotrack service");
            }
            let auto_state = auto::AutoState::load(&conn);
            let auto_on = auto_state.enabled;
            let policy: ai::Policy = db::kv_get(&conn, "ai_policy")
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            let hints: Vec<ai::Hint> = db::kv_get(&conn, "ai_hints")
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            app.manage(AppState {
                db: Mutex::new(conn),
                http: reqwest::Client::builder()
                    .timeout(Duration::from_secs(20))
                    .build()?,
                cfg: Mutex::new(cfg),
                catalog: Mutex::new(catalog),
                kick: Notify::new(),
                want_refresh: AtomicBool::new(true),
                offline: AtomicBool::new(false),
                last_error: Mutex::new(None),
                away: Mutex::new(None),
                auto: Mutex::new(auto_state),
                policy: Mutex::new(policy),
                hints: Mutex::new(hints),
                auto_kick: Notify::new(),
                data_dir: dir.clone(),
                session: Mutex::new(session),
                signin_cancel: std::sync::Arc::new(AtomicBool::new(false)),
                pending_signin: Mutex::new(None),
                session_expired: AtomicBool::new(false),
            });
            {
                let st = app.state::<AppState>();
                let keep = st.policy.lock().unwrap().keep_screenshots_days;
                shots::prune(&st, keep);
            }

            TrayIconBuilder::with_id(TRAY_ID)
                .icon(tray_icon(false))
                .show_menu_on_left_click(true)
                .on_menu_event(|app, ev| handle_menu(app, ev.id().as_ref()))
                .build(app)?;
            refresh_tray(app.handle())?;
            // A timer left running by a crash, power loss or forced shutdown.
            idle::recover_after_restart(app.handle());

            if let Err(e) = app.global_shortcut().register(hotkey) {
                log::warn!("hotkey not registered: {e}");
            }
            #[cfg(not(debug_assertions))]
            {
                use tauri_plugin_autostart::ManagerExt;
                let _ = app.autolaunch().enable();
            }

            if !signed_in {
                open_window(app.handle(), LOGIN);
            } else {
                app.state::<AppState>().kick.notify_one();
                if !auto_on {
                    open_window(app.handle(), AUTO);
                } else if context::screen_permission() == context::Permission::Denied {
                    // Registers the app with macOS and shows the system prompt (once);
                    // after allowing, the app must restart to see the permission.
                    context::request_screen_permission();
                }
            }
            tauri::async_runtime::spawn(sync_loop(app.handle().clone()));
            tauri::async_runtime::spawn(session_keeper(app.handle().clone()));
            tauri::async_runtime::spawn(ticker(app.handle().clone()));
            tauri::async_runtime::spawn(idle::monitor(app.handle().clone()));
            tauri::async_runtime::spawn(auto::monitor(app.handle().clone()));
            if signed_in && std::env::args().any(|a| a == "--activity") {
                open_review_tab(app.handle(), "activity");
            } else if signed_in && std::env::args().any(|a| a == "--review") {
                open_review_tab(app.handle(), "log");
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Time Pilot")
        .run(|app, event| match event {
            // Closing the last window must not quit a tray app.
            RunEvent::ExitRequested {
                api, code: None, ..
            } => api.prevent_exit(),
            // Quitting, logging out or shutting down: the timer stops now. The stop reaches
            // the server at the next start; its safety net ends the timer there meanwhile.
            RunEvent::Exit => {
                if let Some(st) = app.try_state::<AppState>() {
                    let _ = db::stop(&mut st.db.lock().unwrap(), &now());
                }
            }
            _ => {}
        });
}
