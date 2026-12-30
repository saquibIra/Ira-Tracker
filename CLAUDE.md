# CLAUDE.md

Working notes for Claude Code on **Time Pilot**, a commercial time-tracking SaaS: a web platform (organizations, projects, members, reports) plus a desktop app that tracks time automatically. Read README.md for the overview and docs/STATUS.md for the compliance matrix: W1–W15 and R1–R6 come from the original requirements doc (Arvind, 31 Oct 2026); AT1–AT8 are the AI auto-tracking change (19 Nov 2026); TP1–TP13 are the Time Pilot product requirements (25 Nov 2026).

**Scope rule:** build what the requirements ask for (the original doc, the AI auto-tracking change, and the Time Pilot product brief of 25 Nov 2026); before adding anything else, check it against them and say so. Engineering quality (tests, security, CI, performance, migrations) is always in scope.

## What this is

- `widget/` — Time Pilot desktop app, Tauri 2 tray app. Rust core (`src-tauri/src`) owns all state; the TypeScript UI (`src/main.ts`) only renders windows and calls commands. Identifier `com.timepilot.desktop`.
- `server/web/` — the **Time Pilot web app: a fork of solidtime (AGPL-3.0)**, built as the official `solidtime/solidtime:<version>` image plus `overlay/` (added or replaced files) and `patches.mjs` (small text edits that must match exactly, or the build fails). `upstream/` holds build configs the published image leaves out, copied from the same tag. Updating solidtime = change `SOLIDTIME_VERSION` in the Dockerfile, build, fix what the build reports. See server/web/README.md.
- `server/autotrack/` — FastAPI service for AI auto-tracking (AI provider `TIMEPILOT_AI_PROVIDER`: `gemini` in production, or `anthropic`; structured logs with request ids): auth via the caller's token, policy, project keyword hints (settings page at `/admin`, browser sign-in), `POST /v1/classify`, usage/cost log, day submissions (W8), `GET /v1/client` (OAuth client ids for the desktop app and the settings page). Holds the only AI key. Reconciliation (R1–R6) goes here too.
- `server/local/` — local stack: the fork, Postgres and Autotrack; email off (`MAIL_MAILER=log`) as in production. `TRUSTED_HOSTS="app"` lets Autotrack call the web app inside Docker.
- `deploy/linux/` — **production** (https://tracker.aasnatech.com): `deploy.sh` (Mac → rsync over SSH; the server cannot reach GitHub but can reach Docker Hub and npm, so the web image is built there) runs `install.sh`: settings and secrets in `/opt/timepilot-data`, Compose project `timepilot`, migrations, the Super Admin (`ADMIN_EMAIL`), the OAuth clients (`timepilot:oauth-clients`), `SOURCE_URL` (AGPL source link; `deploy.sh` derives it from the git remote), email off (`MAIL_MAILER=log`), nightly `backup.sh`. Guide: `docs/DEPLOY_LINUX.md`.
- `tests/e2e/` — Playwright test of the whole onboarding in a real browser against the local stack.
- `scripts/brand/make_brand.py` — generates every logo, favicon and app/tray icon from one drawing.

## Platform flows (Time Pilot)

- **Super Admin** (`SUPER_ADMINS`, the installer's `ADMIN_EMAIL`): `/admin` (Filament) → Organizations → **New organization** (`TimePilotOnboardingService`): creates the organization with its admin as **owner** (new user without password, or an existing account), then shows the admin's set-password link to copy and send (`TimePilotJoinController::welcomeUrl`: signed, 7 days, single use because its check value covers the password hash; `TimePilotPasswordLink`). **Admin link** shows a new one later; **Password link** on Users is the same link for anyone who forgot their password (no email reset while email is off). The Super Admin never becomes a member of customer organizations.
- **Email is off** (`MAIL_MAILER=log`; `TimePilotOnboardingService::mailEnabled()`, shared to the frontend as `timepilot.mail`): nothing depends on email; email-only buttons (Resend admin email, Resend Invitation, Forgot password) are hidden. Real SMTP comes later; note the production network blocks outgoing SMTP ports (587/465/2525), so it will need the hosting provider to open them or an HTTPS email API.
- **Invitations:** the admin invites under Members (solidtime); the invite link opens right away to copy and send, and **Copy invite link** on a pending invitation shows it again (`GET /api/v1/organizations/{org}/invitations/{id}/link`, permission `invitations:resend`). The link (`organization-invitations.accept`, signed, 90 days) sends a person without an account to `/join/{invitation}` (signed, 2 h): they choose a name and password and the account is created **verified** (the link proves the address) with only that organization. Existing accounts sign in and are added.
- **Sign-up is invite-only** (`APP_ENABLE_REGISTRATION=off`; `/register` redirects to sign-in; the sign-in page says to ask the admin).
- **Desktop sign-in:** OAuth 2.0 authorization code + PKCE (`widget/src-tauri/src/oauth.rs`) with a loopback redirect `http://127.0.0.1:<random port>/callback` (RFC 8252; Passport ignores the port for loopback). Client id from `GET <server>/autotrack/v1/client`. First-party clients (`TIMEPILOT_FIRST_PARTY_CLIENTS`) skip the consent screen; any other client still sees it. Access tokens 12 h, refresh tokens 90 days (patched in `AuthServiceProvider`); the app renews an hour before expiry and asks to sign in again only when the refresh token stops working (nothing local is deleted). The session (JSON) lives only in the OS keychain (service `com.timepilot.desktop`, account `session`; on Windows split into parts by `secret.rs`, see below).
- **Settings page** (`/autotrack/admin/`): same browser sign-in with its own public client; the code exchange runs on the service (`POST /v1/admin/oauth/token`), only the access token reaches the tab (sessionStorage).
- **Fully automatic (24 Dec 2026, project owner):** after install, sign-in, consent (v6) and Screen Recording the desktop app tracks by itself: no Start/Stop, recent list, quick switcher or hotkey; tracking resumes by itself after time away (no prompt); the away time is a gap the person can **Add as work…** in the review. The website cannot start timers either: overlay `Components/TimeTracker.vue` replaces the timer bar with a read-only card, patches hide the play/stop buttons, "Continue" and the timer commands, and `TimePilotTimers::assertMayStart` (patched into `TimeEntryController::store`) refuses a running timer from a web session (Passport `TransientToken`) with 403; the desktop app's OAuth token may (`TIMEPILOT_DESKTOP_ONLY_TIMERS=false` turns it off). Finished entries can still be added and edited on the website (corrections).
- **Runaway timers (safety net):** the desktop app reports its running timer every 5 min (`TimePilotTimeEntrySeenController`, columns `time_entries.timepilot_seen_at` / `timepilot_stale_stopped_at`, overlay migration). `timepilot:stop-stale-timers` (scheduler, every 5 min) ends timers silent for `TIMEPILOT_STALE_TIMER_MINUTES` (20) at the last report; if the app reports again and nobody changed the entry, it continues (offline work is kept). Timers started on the website are never touched.
- **Activity level** (Autotrack `activity` table, `PUT /v1/activity`): per time block seconds observed / with input. `TIMEPILOT_ACTIVITY_LEVEL=false` turns it off.
- **Team report** (for HR/admins): web app **Reporting → Team** (`/reporting/team`, overlay `Pages/TimePilot/ReportingTeam.vue`, patched into the Reporting tabs and the sidebar; owners and admins). The page calls the Autotrack service's `GET /autotrack/v1/admin/team` (`autotrack/team.py`) with the signed-in session: the service accepts the web app's `laravel_token` cookie plus `X-XSRF-TOKEN` for this one endpoint and forwards both to solidtime, which checks them as for its own pages. It joins tracked hours from solidtime's time entries (`GET /time-entries`, paged by `limit`/`offset`, from 3 days before the range; each entry is **split at local midnight** in the admin's solidtime time zone, so the service needs `tzdata`; not the `/time-entries/aggregate` report, which puts an overnight timer's whole length on its start day) with the activity table: per person and per day tracked, measured, active, idle (= measured − active), activity %, coverage % (= measured / tracked), days submitted; CSV per person / per day (UTF-8 BOM, decimal hours, formula-safe names, columns added later come last; the last is **Away (h)**: untracked time between the day's first and last tracked minute). Rules (`team.py`, returned as `rules`): a day counts as worked from **5 minutes** of tracked time; entries over **8 h** are flagged on every day they touch; below **50 %** coverage the activity reads "Not enough data"; a missing measurement reads "No data". The local stack has a Caddy (`server/local/Caddyfile`) so `/autotrack` works on localhost:8000 as in production.
- **Team Activity** (dashboard, admins): everyone in the organization (solidtime shows only the 4 most recently active), working first, each with the time tracked today in the viewer's time zone (`app/Service/TimePilotTeamActivity.php`, patched into `ChartController::latestTeamActivity`; the card is shown at every width, solidtime hid it between `lg` and `xl`).
- New projects are **visible to the organization by default** (patched), so employees and auto-tracking can use them; admins can still make one private.

## Commands

```bash
# local stack (web fork + Postgres + Autotrack)
cd server/local && docker compose up -d --build              # http://localhost:8000
docker compose exec app php artisan migrate --force
docker compose exec app php artisan timepilot:oauth-clients --admin-redirect=http://localhost:8010/admin/
docker compose exec scheduler php artisan tinker --execute='...'   # inspect data

# end-to-end onboarding test (needs the local stack and its Super Admin)
cd tests/e2e && npm ci && npx playwright install chromium
TP_SUPERADMIN_EMAIL=... TP_SUPERADMIN_PASSWORD=... npx playwright test

# web fork only
docker build -t time-pilot/web:dev server/web                 # applies overlay + patches, type-checks, builds

# desktop app
cd widget && npm run tauri dev        # run (tray app; no Dock icon); signs in against http://localhost:8000
TIMEPILOT_IDLE_SECS=30 npm run tauri dev    # tracking stops after 30 s away instead of 10 min (testing W6/W7)
TIMEPILOT_AUTO_TICK_SECS=5 TIMEPILOT_CAPTURE_SECS=30 npm run tauri dev   # faster auto-tracking checks / AI calls (testing)
cd widget && npm run build            # typecheck + build UI
cd widget && npm test                 # UI unit tests (vitest, src/*.test.ts)
cd widget/src-tauri && cargo test     # Rust unit tests
cd widget/src-tauri && cargo clippy --all-targets -- -D warnings
cd widget/src-tauri && cargo fmt      # format before committing
cd widget/src-tauri && cargo audit; cd widget && npm audit   # dependency vulnerabilities

# Autotrack service (needs server/autotrack/.env; see .env.example)
cd server/autotrack && .venv/bin/python -m pytest -q && .venv/bin/ruff check . && .venv/bin/ruff format --check .

# brand assets
python3 scripts/brand/make_brand.py   # then: cd widget && npx tauri icon src-tauri/icons/app-icon-source.png

# local desktop database
sqlite3 ~/Library/Application\ Support/com.timepilot.desktop/tracker.db
```

Rust is installed via rustup; run `source ~/.cargo/env` in a fresh shell if `cargo` is missing. Node is under nvm (`~/.nvm/versions/node/v22.14.0/bin`).

## Desktop app architecture

- `db.rs` — SQLite (WAL, synchronous=FULL). Schema changes go through `MIGRATIONS` (tracked in `PRAGMA user_version`): append a step, never edit a released one. Table `entry` is the offline queue and local source of truth. Every local change sets `dirty=1` and bumps `rev`; sync clears `dirty` only if `rev` is unchanged. Rows rejected by the server (4xx) get `error`/`error_rev` and are skipped until edited again. `merge_remote` with a complete pull (fewer than `api::PULL_LIMIT` entries) also removes local rows the server no longer has, unless they have changes to send (0.3.8). Starting a timer closes the running one in the same transaction (no overlaps); zero-length entries are dropped. Closing the running entry never ends it more than 15 min after `alive_at` (the away check's last look at it; `capped_end`, safety net for sleeps nobody noticed, a frozen app, or a quit right after waking).
- Creates are duplicate-safe: `create_attempted` is set before POST; on retry the sync looks the entry up by exact start time before creating again.
- Migration 5 adds `entry.observed_secs`, `entry.active_secs`, `entry.activity_dirty` (activity level; a deleted entry keeps a hidden row until its zeroed activity is sent).
- Migration 3 adds `entry.source` (`manual`/`auto`), `entry.context` (window fingerprint of an auto entry, local only) and `context_cache` (window fingerprint → project learned from the AI or the user's corrections; AI answers reused 4 h, user corrections 30 days; cleared on sign-out). An entry without a project is a "Needs review" block.
- `secret.rs` — the session in the OS keychain. Windows Credential Manager holds at most 2560 bytes per entry (UTF-16), less than an access + refresh token, so longer values are split: parts `session.a1…` / `session.b1…` (alternating generations, written first), then a header `tp-split:v1:<gen>:<parts>:<len>` in `session`. macOS keeps one entry. Saves, loads and deletes take turns (a process-wide lock) and a save is read back before it counts (two saves at once mixed two sessions' parts, 30 Dec 2026). Unit-tested, including two saves at once; one test uses the real Credential Manager on the Windows CI runner.
- `oauth.rs` — browser sign-in (see Platform flows). Pure parts (PKCE incl. the RFC 7636 vector, URLs, callback parsing, renewal timing) and the loopback listener are unit-tested.
- `auto.rs` — automatic tracking (the only way time is tracked since 0.3.6). Every 20 s while enabled and not paused/idle/away (any day, any time; no work hours since 24 Nov 2026): front window → the person's corrections → admin keywords in the title → AI answer of the last 4 h → (at most once per capture interval) keywords in the screenshot's text (`ocr.rs`) → screenshot + title to the Autotrack service. Keywords match without separators or case (`keyword_forms`: "ira_tracker" = "Ira Tracker"; a web address matches its site name); they and the projects (`refresh_catalog`, so a project added on the website is tracked within minutes) are re-checked every 5 min while someone works (keywords with an ETag), the policy hourly; opening the review refreshes projects older than a minute. "Needs review" blocks are relabelled from their captures when keywords or the catalog change (`plan_relabel`, pure; `relabel_review`). `Engine` is a pure state machine (unit-tested): hysteresis (`min_switch_secs`), switches backdated to when the work started (never before the running entry), unresolved/private windows become review blocks after `unresolved_review_secs`. A manual start/stop pins auto-switching for `pin_secs` and teaches nothing. AI answers and review corrections are remembered only for specific window titles (`auto::specific`). Policy comes from the server (`GET /v1/config`), cached in `kv`.
- `ocr.rs` — the text of a screenshot, read on the Mac (Apple Vision, accurate level; "fast" missed small text) for keyword matching only: never stored, logged or sent. Vision keeps ~40 MB of model in memory after a read, so the app runs it in a short-lived helper: its own binary with `--timepilot-read-screen-text` (handled in `main.rs` before Tauri starts), JPEG on stdin, text on stdout, 20 s timeout. Windows: none yet. Checks: `cargo test live_screen_text -- --ignored --nocapture` with `TIMEPILOT_OCR_IMAGE=<made-up screen JPEG>` and `TIMEPILOT_OCR_KEYWORD=…`; the helper: `target/debug/time-pilot --timepilot-read-screen-text < made-up.jpg`.
- `context.rs` / `capture.rs` — front app + window title (CoreGraphics window list on macOS, foreground window on Windows) and the screenshot (ScreenCaptureKit on macOS 14+, GDI on Windows): one display, downscaled by the OS, grayscale JPEG in memory only. Pure helpers are unit-tested; `cargo test live_ -- --ignored --nocapture` checks a real machine.
- `ai.rs` — Autotrack service client (policy, hints with ETag, multipart classify, day submit). The service address is derived from the signed-in server (`ai::service_url`: `<server>/autotrack`, or `http://localhost:8010` for a local server); settings of another server's service are dropped (`db::forget_other_service`).
- `review.rs` — W8 end-of-day review (blocks with screenshots, reassign/describe/delete, edit times, split, **Add as work** on a gap (`fill_gap`), Submit); reminder at `review_at` on days with tracked time.
- `shots.rs` — kept screenshots: files + `capture` table, ids validated, retention pruning, deleted on sign-out.
- `applog.rs` — app log file `<app data>/logs/time-pilot.log` (1 MB rotation); tray "Open logs folder". Never log titles, screenshots, descriptions or tokens.
- `idle.rs` — W6/W7 and activity level. Every 30 s while a timer runs: `gone_since` (pure) reports when the person left (no input for `idle_minutes`, 60 min with a video call in front (`is_meeting`, only with auto-tracking consent)). Sleep: both checking loops (this one and `auto.rs`) call `check_sleep` first on every round; `Watch` (shared, pure, unit-tested) holds the last look of either loop and the last input, so whichever wakes first after a gap longer than the away threshold stops the timer at the last input before it, before auto-tracking can switch (and so extend) it; the other loop then forgets what it saw before (`Watch::sleeps`). The timer then **stops at the last input** (`db::stop_running_at`) and `Away` waits; on return tracking **resumes by itself** from that moment (`came_back` → `resume`, only with auto-tracking consent and not paused); no prompt. Writes `alive_at` (kv) each check; `recover_after_restart` ends a timer left by a crash at that time. Adds the activity counters (`db::add_activity`: observed 30 s, active 30 s if any input in that interval).
- Uploads and downloads take turns (`pushing`): Quit's last upload ran next to the sync loop's and created entries twice (30 Dec 2026). The tray shows the running block's start ("since 13:14"), not its elapsed time, because the menu is rebuilt only on changes; the tooltip ticks. Auto-tracking's first check comes 3 s after start (`FIRST_CHECK`).
- Quit (tray) stops the timer and pushes it before exiting; `RunEvent::Exit` (logout/shutdown) stops it locally. `ticker` (30 s): every 5 min `report_running_timer` (`POST …/time-entries/{id}/timepilot-seen`; answer "not running" → pull, so a stop on the website reaches the app), every 10 min `send_activity` (`PUT <autotrack>/v1/activity`).
- `input.rs` — validation at the command boundary (server URL HTTPS unless localhost; descriptions single-line, ≤ 500 chars).
- `src/lib.ts` — pure UI helpers (escaping, colour validation, fuzzy search, `aiName`, `afterTurnOn`, `MARK_SVG`), unit-tested; `src/main.ts` renders windows (welcome/sign-in, automatic tracking consent, review, nudge).
- `api.rs` — web app REST client. `ApiError::Offline` (network/5xx → retry), `Auth` (401), `Rejected` (other 4xx).
- `lib.rs` — app state, tray menu (status, review, pause, setup; no timer controls), commands (`sign_in`, `choose_organization`, `cancel_sign_in`, `sign_out`, `auto::*`, `review::*`; no start/stop), sync loop (≤ 1 sync/min, renews the session first), `session_keeper` (checks renewal every minute, no network otherwise). Renewal is one at a time (`renewing`, also taken by sign-in) and re-reads the session after waiting; a 401 from the web app renews at once (`renew_now`); after the server refuses the refresh token (`session_ended`) nothing is retried or synced until the person signs in again, tracking goes on locally, and a small reminder (`review::toast`, `#signin`, no focus) asks to sign in again at most once an hour, window management. Requests carry `User-Agent: TimePilot/<version> (<os>)`.
- Windows are created on demand and destroyed on close/blur. After any state change call `changed(app)`.

## Web app API facts (solidtime v0.23)

- Auth: `Authorization: Bearer <token>` (OAuth access token or personal access token). Base path `/api/v1`. Scopes: `create read update delete`.
- `GET /users/me/memberships` → organization id and **member id** (time entries need `member_id`).
- `GET /organizations/{org}/projects|tasks|clients` (paginated, 500 per page).
- `POST /organizations/{org}/time-entries` requires `member_id`, `start`, `billable`; running timer = `end: null`. Datetimes UTC `YYYY-MM-DDTHH:MM:SSZ`.
- The web app accepts only its own host (`APP_URL`) plus `TRUSTED_HOSTS`.
- `config/app.php` name comes from `APP_NAME` (patched).

## Rules that must hold

- **AGPL:** the web app is a modified solidtime. Its source must stay available to everyone who uses it: the `/source` link (sign-in pages and sidebar) points to `TIMEPILOT_SOURCE_URL`. Keep the overlay small and documented; never remove the source link or the AGPL notice.
- **Privacy (auto-tracking):** never capture what is typed, which keys are pressed or where the mouse is. The only input signal is the OS counter "seconds since the last input" (away detection and the **activity level**: per 30-second check, was there any input; decided by the project owner on 5 Dec 2026, shown to the person and their admins, behind consent v5). Window titles and screenshots are used only for auto-tracking, only after the user accepted the consent screen (`CONSENT_VERSION`, now v6: fully automatic, resumes after away, away time seen by admins, keywords read in the screenshot's text on the computer), and never while paused, away, locked or in an excluded app. The screenshot's text (`ocr.rs`) is read on the computer for keyword matching only and never stored, logged or sent. Screenshots: once per capture interval while tracking, one display, downscaled grayscale JPEG, kept **only on the person's computer** (`<app data>/captures/`, files 0600, folder 0700) for `keep_screenshots_days`; sent to the Autotrack service only when the AI must classify; the service never stores them. The AI key (Gemini or Anthropic) lives only on the Autotrack service.
- **Performance budget:** idle RSS < 50 MB, idle CPU < 0.5 %, startup < 2 s to tray, installer < 15 MB, at most one batched sync per minute while running and nothing while stopped, no focus stealing (only user-invoked windows take focus).
- **Offline-first:** user actions write to SQLite first and return instantly; never block UI on the network.
- **Security:** strict CSP in `tauri.conf.json` and on the settings page; HTML only with `esc()`/`safeColor()` (desktop) or `textContent` (settings page); SQL only with bound parameters; validate every command argument; secrets reach the server only on stdin (`deploy.sh`), never on a command line; signed, expiring links for onboarding; PKCE for every browser sign-in.
- **Testing:** pure logic gets unit tests (Rust `#[cfg(test)]`, `src/*.test.ts`, pytest); user-facing flows get a step in `tests/e2e/onboarding.spec.ts`. CI runs fmt, clippy, tests, audits (macOS and Windows) and builds the web fork.
- **Secrets:** this repo is public. Never commit `.env`, `laravel.env`, credentials, tokens or keys. Desktop tokens live only in the OS keychain.

## Gotchas

- solidtime `APP_ENV` must stay `production`; `local` crashes on missing Telescope.
- Email (for later): Mailinator only receives mail and drops mail sent straight from the server (no SPF/reverse DNS), and the production network blocks outgoing SMTP; a relay reachable over HTTPS (e.g. Brevo's API) or an unblocked port is needed.
- Browsers may report legacy time zones (`Asia/Calcutta`); the join pages map them like solidtime's sign-up (`TimezoneService`).
- In dev, every rebuild changes the binary signature, so macOS asks for keychain access again ("Always Allow").
- Auto-start registers only in release builds.
- Local release builds: sign with the local self-signed identity "Ira Tracker Local Signing" (its name predates the rename; it lives only in this Mac's login keychain): `APPLE_SIGNING_IDENTITY="Ira Tracker Local Signing" npm run tauri build -- --bundles app`. macOS ties Screen Recording to the signature; real releases need Apple Developer ID signing (W15).
- Screen Recording (macOS) is granted per binary and identifier; the rename to `com.timepilot.desktop` means everyone allows it once more.
- Only one desktop instance runs (single-instance plugin). Stop dev before testing a release build.
- The API answers 403 "Your email address is not verified" for an account that never opened its set-password link (`email_verified_at` is null), including its personal access tokens.
- Projects created through the API are private unless the request sends `is_public: true`; the visible-by-default patch only changes the web form.
- zsh's `echo` turns `\U`, `\n` and similar sequences in PHP class names (`\App\Models\User`) into other characters: write tinker snippets with a quoted heredoc (`<<'PHP'`).
- `deploy.sh` sends the Autotrack image through one SSH pipe (`docker save | gzip | ssh … docker load`). On a flaky network it can stall (0 % CPU on both ends, the server's `docker load` waiting). Stop it, `docker save` the image to a file, `scp` it with `-o ServerAliveInterval=10`, `gunzip -c … | sudo docker load` on the server and run `deploy.sh` again. It sends the image only when the server's image ID differs, but a rebuild can change the ID and send it once more.
- Right after Docker Desktop starts, its keychain helper (`docker-credential-desktop get`) can hang, and `deploy.sh` then waits forever at "building the Autotrack image" (`load metadata for docker.io/library/python…`). The base image is public, so run the deploy with `DOCKER_CONFIG` set to a folder whose `config.json` is `{"currentContext":"desktop-linux"}` (no `credsStore`), with symlinks to `~/.docker/cli-plugins`, `contexts` and `buildx`.

## Decisions and history (not in the code)

- **31 Oct 2026:** Arvind's requirements document (W1–W15, R1–R6) is the source of truth for features.
- **2 Nov:** working rules from the project owner. Build only what the requirements ask; when asked for something extra, check it against them and say so. Do engineering quality (tests, security, CI, performance, docs/STATUS.md) without waiting to be asked.
- **19 Nov:** Arvind approved AI auto-tracking from screenshots (AT1–AT8), replacing the document's "no screenshots" rule. Engineers see their own screenshots in the review; screenshots stay on their computer (3 days) and are never stored on the server. Not built, **ask first:** showing screenshots on the web, which would mean storing them on the server.
- **20–24 Nov:** the Google Cloud plan was dropped because billing could not be linked. Production runs on the client's Ubuntu server at tracker.aasnatech.com (DNS at GoDaddy; Caddy gets and renews the Let's Encrypt certificate).
- **24 Nov:**
  - AI provider Gemini (AI Studio key, Developer API). It is not cheaper than Claude Haiku, but both cost cents per engineer per month, and Claude stays selectable.
  - **No work hours:** people track whenever they work (consent v4). This replaces the 19 Nov "work hours only" privacy term; Arvind still has to be told.
- **25 Nov:** pivot to **Time Pilot**, a commercial SaaS (TP1–TP13).
  - A solidtime fork with the AGPL source link; the platform was empty at launch.
  - No "IRA" names anywhere; only the local signing identity keeps the old name.
  - The old Ira Tracker stack was deleted on 26 Nov. Its final backup is on the server in `/opt/timepilot-data/legacy-ira-tracker/`.
- **26 Nov:**
  - **Email off** by the project owner's decision: admins copy and send links. The server's network blocks outgoing SMTP.
  - A Brevo account exists. The project owner holds its keys; its IP allow-list is on and does not yet include the server.
  - Real email later means an HTTPS email API (Brevo) or the hosting provider opening port 587.
  - The Gemini key was rotated (the old one is revoked), and desktop 0.3.1 was released for Mac and Windows.
- **30 Nov:** the Gemini project's prepaid credit ran out ("Your prepayment credits are depleted"), and the billing admin is topping it up.
  - Until then every AI call fails and the service pauses AI for 10 minutes at a time.
  - Desktop apps still use learned windows and keywords; anything else becomes "Needs review".
  - No organization had keywords set up yet.
  - Screenshot classification has not been checked live since 24 Nov (see the check below).
  - Desktop 0.3.2 released: the app shows its version (tray menu above Quit, sign-in window).
  - Updating a Mac with 0.3.2 went wrong: the copy in Applications stayed 0.3.1. Two Time Pilot disk images were open at once, and both held 0.3.1, which a browser reusing an old copy of the fixed-name installer would explain. Fix in 0.3.3: the version at the bottom of every window, `Cache-Control: no-cache` on `/download/`, "Latest version" on the download page (from `version.txt`), and update steps on the page and in docs/INSTALL.md.
  - Then 0.3.3 came out as 0.3.1 again: Chrome handed out its saved copy of `TimePilot-mac.dmg` (the download was byte-identical to 0.3.1, 5 minutes after the server switched to 0.3.3). A copy saved before `no-cache` existed is still "fresh" for hours. Fix: the download links carry the version (`TimePilot-mac.dmg?v=0.3.3`, from `version.txt`), so every release has new addresses.
- **3 Dec:** Windows 11 **Smart App Control** blocked the 0.3.3 installer outright ("could not verify its publisher"). It has no "Run anyway", unlike SmartScreen, because the Windows build is not code-signed. It accepts only apps signed with a certificate from a trusted provider; self-signed does not count.
  - Azure Artifact Signing (about $10/month) is open only to organizations in the USA, Canada, the EU and the UK (individuals: USA and Canada), so the practical option from India is an **OV code-signing certificate** from a commercial CA (about $150–300/year, cloud signing so CI can use it).
  - Once the project owner buys one, sign both the app exe and the NSIS installer in the Release (Windows) workflow (Tauri `bundle.windows.signCommand`).
  - Until then, a PC with Smart App Control on must turn it off. Windows Security → App & browser control → Smart App Control settings; with the April 2026 update it can be turned back on without reinstalling.
- **3 Dec:** the first Windows sign-in failed with "Could not save the sign-in to the keychain: … longer than platform limit of 2560 chars". The session JSON is too long for one Windows credential; nobody had run the app on a Windows device before. Fixed in 0.3.4 by splitting it (`secret.rs`).
- **5 Dec:** timers ran for hours (24 h, 67 h) while nobody worked: away detection only *asked* on return and kept counting meanwhile (and stopped checking while the question waited); sleep, shutdown and quit left the server timer running. The project owner asked for a 10-minute auto-stop and "smart" handling, and for an **activity level** (share of time with keyboard/mouse use, visible to employee and admins; never keys or content). Built in desktop 0.3.5 + web/Autotrack (see W6/W7, Privacy, and the safety net above). Two runaway timers (Chetna, Anurag) were ended by hand at their last Autotrack request (evidence of activity: the app only calls classify while someone is active).
- **8 Dec:** HR asked for a per-person, per-day export of hours, active and idle time. Built the Team report (above); the same day the project owner asked for it inside Reporting rather than on the separate settings page, so it moved to Reporting → Team. "Idle" = time inside tracked blocks without keyboard/mouse use; away time after the auto-stop is not recorded on the server (adding it would need the desktop app to report away periods). Activity exists only for people on 0.3.5+ who accepted consent v5.
- **24 Dec (later):** the project owner asked for fully automatic tracking ("as soon as the software is installed and permission given it always runs in the background and counts the working time and tells the idle time"; remove manual start/stop in the app and on the website), the right hours per day, and keywords that work. Found: the keywords (`survey-port`, `ira_tracker`) were saved after the app started, and the app re-read them only hourly; keywords matched only the window title; Gemini still had no credit, so everything else became "Activity not recognized yet". Ridhi's 16 h 46 m on 23 Dec was one timer from an app older than 0.3.5 (no auto-stop, no reports), 23 Dec 12:43 to 24 Dec 14:45 IST, ended when she updated; no record shows her real hours (her app made no AI calls), so HR confirms them. Built desktop 0.3.6 (fully automatic, consent v6, keywords every 5 min with flexible matching, screen-text keywords on the Mac, self-relabelling review blocks, Add as work on gaps), web (no timers on the website, refused by the server) and the Team report's Away column. This changes W3–W6 of the requirements; Arvind should update the document.
- **24 Dec:** HR's testing list (report 7–22 Dec) found seven bugs, fixed on the server only (no desktop release): days with a few seconds of time counted as worked (a 2-second entry made "1 day worked"); overnight timers of 16–17 h from a desktop app older than 0.3.5 (no `timepilot_seen_at`, so the safety net never saw them) are now flagged; a day showed 21 h because the aggregate report counts an entry on its start day (now split at midnight); activity % was shown on 18 % measured time (now coverage + "Not enough data"); "No data" vs 0.00/blank; Team Activity showed only 4 people, no hours, and hid at 1024–1279 px; on a phone the CSV buttons covered the Reporting tabs (fixed header height). The overnight entries themselves are still in the data: HR confirms the real hours with the person before anyone edits them. The other items on HR's list are new requirements or settings, answered separately; the project owner said to use what is implemented first.
- **27 Dec:** the project owner still saw "You were away for 343 min … Keep / Discard / Assign to…": their Mac ran **0.3.1**, which asked on return (0.3.6 asks nothing and resumes by itself). A project created on the website reached the app only with the hourly refresh or a keyword change; now the projects are checked every 5 min while someone works (`refresh_catalog`), and opening the review refreshes them. Released desktop **0.3.6** (tag `v0.3.6` at `ab7a982`; the Mac installer was built from `0cda846`, which differs only in Windows-only code) and deployed web + Autotrack (website timers off, Team report Away). Production e2e 14/14, test data deleted. Gemini answered again on 26 Dec (two screenshot calls, `ok`), so the credit was topped up. For a clean test the owner's Mac lost 0.3.1 with all its local data, keychain items and Screen Recording permission. Everything had synced; its running timer was ended on the server at the moment the app quit, because 0.3.1 cannot stop it itself.

- **28 Dec:** the Team report showed an employee with 24 h on a Sunday and a 48 h entry: their Windows app (0.3.5) had a timer running when the laptop was closed on Saturday afternoon; when it woke on Monday the timer ended at the wake-up, so the whole weekend counted (0.3.5's "Keep" on the away prompt, or the race below, does that). 0.3.6 still had the race: after waking, auto-tracking (every 20 s) could switch the timer before the away check (every 30 s) noticed the sleep, ending it at the wake-up, and its window memory could backdate a switch into the sleep. Fixed in desktop **0.3.7** (shared `Watch`, `db::capped_end`), released the same night (tag `v0.3.7` at `9c85e47`, Mac and Windows installers published) with the Autotrack health fix deployed. On that day four of six people still ran 0.3.5 or older (no `User-Agent`), so everyone has to update.
  - Another employee's 23 Dec entry was a **website** timer (started in the browser, ran until the desktop app was installed the next afternoon); website timers have been refused since 27 Dec.
  - **Data corrected on the project owner's decision** ("count no time that can't be proven"), backup `20261228-1711` first. Evidence came from Caddy's access log (kept about 10 days; the desktop app's last request before a sleep, a screenshot request (only sent within a minute of input), or the person's last activity on the website) and from when an entry first reached the server (an entry sent only after a wake-up was asleep the whole time). Trimmed: 3 entries to their last evidence, 1 to the time after the wake-up. Deleted: 2 entries that were sleep from start to end, and 5 overnight timers from apps older than 0.3.5 (30 Nov–12 Dec) with no surviving record of when work stopped; HR adds back any evening hours a person confirms, on the website. Details (ids, before/after) are kept outside this repository. Other long daytime entries from old apps were left as they are.
  - Gemini's prepaid credit was **depleted again**: every screenshot call since 26 Dec failed ("Your prepayment credits are depleted"), and Autotrack's `usage` table (successful calls only) holds 3 calls in total, so screenshot classification has hardly ever worked for users; everything without a keyword became "Activity not recognized". `/healthz` said `ai_error: null` between the 10-minute pauses, which hid this on 27 Dec; it now reports the account problem until a call works again.

- **30 Dec:** an employee's Windows app said "Token rejected; please sign in again" and the dashboard showed "no time yet" all morning, although the app tracked locally. The sync loop and the session keeper both renewed the session at the same moment (several times since 19 Dec: two token pairs created in the same second), and the two keychain saves wrote the same split parts, so the session loaded after the next app start (the update to 0.3.7) held a refresh token stitched from two (`"bbbb…aaaa…"`); the server refused it (400), and the app retried twice a minute. Fixed in desktop **0.3.8** (one renewal and one keychain save at a time, read back; renew at once on a 401; no retries after a refused refresh token; sign-in reminder). The person must choose **Sign in again** once; everything tracked meanwhile is sent then. HR also asked why the dashboard card's clock (current block) differed from Team Activity's "Today" (day total): the card now says "this block, since HH:MM" and where the day's total is.
  - The same day, after signing in again and restarting the app, two of that person's blocks were on the server twice: Quit's upload ran at the same moment as the sync loop's. The two copies were deleted (backup `20261230-0747`; no other duplicates in the data). Also in 0.3.8: uploads take turns, server deletions reach the app, the tray shows "since HH:MM" (the elapsed time in the menu never ticked, so it looked stopped), and tracking starts 3 s after the app starts instead of 20 s. Released **0.3.8** the same day (tag `v0.3.8` at `18ce75e`, Mac and Windows installers published, web deployed after backup `20261230-0800`, production e2e 14/14, test data deleted), with zbus 5.19.2 / zvariant 5.15.2 for two new Linux-only advisories (the zbus audit exception is gone).

## Production operations (not in the code)

- **Access:** SSH to the server's admin user with a key the project owner holds. Never write the server IP, user or key file name into this repository (it is public).
- **Network:**
  - Outbound HTTPS works, but GitHub, ghcr.io and PyPI are unreachable (Docker Hub and npm work), and SMTP is blocked.
  - Hence: code is rsynced and the web image is built on the server.
  - The Autotrack image is built on the Mac (linux/amd64) and shipped.
  - Windows installers are downloaded on the Mac and copied up.
- **Layout:**
  - Code: `/opt/time-pilot`.
  - Data: `/opt/timepilot-data`. It is root only, so use `sudo` with absolute paths and never `cd` into it as the normal user.
  - Compose project `timepilot`; installers in `/opt/timepilot-data/downloads/`; nightly backups in `/opt/timepilot-data/backups/`.
  - The Super Admin's first password is in `/opt/timepilot-data/admin-credentials.txt`.
- **Before every deploy:** run `sudo /opt/time-pilot/deploy/linux/backup.sh` on the server.
- **Look at or fix data:** pipe a PHP snippet into tinker. Write it with a quoted heredoc and run:
  ```bash
  ssh … 'cd /opt/time-pilot/deploy/linux && sudo docker compose -p timepilot exec -T scheduler sh -c '"'"'php artisan tinker --execute="$(cat)"'"'"'' < snippet.php
  ```
- **Production e2e:**
  - Run with `TP_BASE_URL=https://tracker.aasnatech.com TP_AUTOTRACK_URL=https://tracker.aasnatech.com/autotrack` and the Super Admin login.
  - Afterwards delete the run's test organization (`Acme <tag>`, owned by `tp-admin-<tag>@example.com`) with `DeletionService::deleteOrganization`, then the `tp-*-<tag>@example.com` users with `DeletionService::deleteUser`. In that order: `deleteUser` refuses an owner whose organization still has other members, and a deleted employee stays in it as a placeholder member. Then delete the Autotrack rows of that organization id (`activity`, `day_submission`, `hint`, `usage`).
- **AI health:**
  - `/autotrack/healthz` shows `ai_error` only after a real call has failed; it never calls the AI itself.
  - The Autotrack database (`/data/autotrack.db` in the container, table `usage`) records every AI call: time, model, outcome, `has_image`, tokens and latency.
- **AI billing:** AI Studio uses prepaid credit, and when it runs out all AI stops (see 30 Nov). Keep auto-reload on or watch the balance. `server/autotrack/README.md` lists the provider errors.
- **Checking screenshot classification live:**
  1. Create a temporary organization (`TimePilotOnboardingService::createOrganizationWithAdmin`) and set its admin's `email_verified_at`.
  2. Create a token for that admin with `createToken('…', ['*'])`, and add clients and projects through the API.
  3. Render made-up app screens (never a real screen). Convert them to the app's format (grayscale JPEG, 1568 px, quality 60) with `sips -s format jpeg -s formatOptions 60 --matchTo '/System/Library/ColorSync/Profiles/Generic Gray Profile.icc'`.
  4. POST each one to `/autotrack/v1/classify` with `X-TimePilot-Org`, the app name, a title that does not name the project, and the image.
  5. Send the same titles without the image as a control.
  6. Delete the test user afterwards.

## Releasing the desktop app

1. Bump the version in `widget/package.json`, `widget/package-lock.json` (the top two entries), `widget/src-tauri/Cargo.toml`, `Cargo.lock` and `tauri.conf.json`. Commit `widget: release x.y.z` and merge up to `main`.
2. Push the tag `vx.y.z`. The "Release (Windows)" workflow builds `TimePilot-windows.exe` and attaches it to the GitHub release. It needs the repository variable `TIMEPILOT_SERVER_URL` (the production URL) and fails without it.
3. **Mac:** run `TIMEPILOT_SERVER_URL=https://tracker.aasnatech.com scripts/release-mac.sh` on the Mac that holds the "Ira Tracker Local Signing" identity; with `PUBLISH_HOST`/`PUBLISH_KEY` it also uploads.
   - Only that identity keeps people's Screen Recording permission across updates, and it exists only in that Mac's login keychain. If it is lost, everyone allows Screen Recording again.
   - An Apple Developer ID fixes this (W15).
4. Copy the Windows installer from the GitHub release to `/opt/timepilot-data/downloads/`, and write the version (one line, `x.y.z`) to `/opt/timepilot-data/downloads/version.txt`; the download page shows it as "Latest version". Check that the sha256 of both files served at `https://tracker.aasnatech.com/download/` matches what was built.
5. People update as the download page and docs/INSTALL.md describe: quit the app, eject older Time Pilot disks (Mac), replace the app, then check the version at the bottom of its windows.

On the build Mac `gh` is not installed. The git credential (an OAuth token with repo and workflow scopes) works for the GitHub REST API.

## Open items (30 Dec 2026)

- **Gemini:** the prepaid credit is depleted again (every call fails since 26 Dec); the billing admin must top it up and turn on auto-reload, then run the screenshot check and record the result in docs/STATUS.md. Until then only keywords and learned windows place time.
- **Everyone on 0.3.8:** check the Caddy log for `TimePilot/0.3.8` (desktop requests carry the version since 0.3.6; older ones send no User-Agent). A Windows app whose sign-in renewed twice at once (two token pairs in the same second, `oauth_access_tokens`) may hold a broken refresh token after its next restart; the fix is choosing **Sign in again** once. the Caddy log (desktop requests carry `TimePilot/<version>` since 0.3.6; older ones send no User-Agent) shows who still runs an older app.
- **Keywords:** organization admins should add project keywords on the settings page (`/autotrack/admin/`). They classify without the AI and also help it.
- **Super Admin:** change the first password and delete any copy of it.
- **Tell Arvind:** no work hours, the Time Pilot pivot and email off. He should update the requirements document with the AT change.
- **Email:** see 26 Nov.
- **Windows code signing (W15):** buy an OV certificate (see 3 Dec), then add signing to the release workflow. A Mac Apple Developer ID ($99/year) removes "Open Anyway" the same way.
- **Next features:** W15 (signed auto-update), W11 (reminders), R1–R6 (reconciliation).
- **Known gaps:** R5 cannot block edits in the web UI; screen-text keywords only on macOS (Windows still needs the AI for what the title does not say).

## Git workflow

- Branches: `main` (released) ← `staging` (pilot/release candidate) ← `develop` (integration) ← `feature/<name>`.
- Work on a `feature/*` branch from `develop`; merge into `develop`. Never commit directly to `main` or `staging`.
- CI runs once per commit: on `develop` pushes and pull requests (and by hand). Wait for it to pass on `develop`, then fast-forward `staging` and `main` to that same commit; they are not tested again. Release tags `v*` run only the Windows installer build.
- Commit messages: imperative, prefixed with the area, e.g. `widget: ...`, `web: ...`, `autotrack: ...`, `deploy: ...`, `docs: ...`. Reference requirement IDs where relevant.
- Before committing: `npm run build`, `npm test`, `cargo fmt`, `cargo clippy -- -D warnings`, `cargo test`, the Autotrack tests, and for web changes `docker build server/web` plus the e2e test; update docs/STATUS.md when a requirement changes state.
