# Requirements compliance

Source of truth: *Time Tracking Widget – Requirements & Solution Approach* (Arvind, 31 Oct 2026).
Scope rule: build what the document asks for; anything extra is checked against it first.
**Agreed change (19 Nov 2026, with Arvind):** AI auto-tracking from window context and screenshots (AT1–AT8 below). It replaces the doc's "no screenshots / window titles" privacy constraint; Arvind should update the document so it stays the source of truth.

**Fully automatic (24 Dec 2026, project owner):** tracking runs by itself after install, consent and Screen Recording: no manual start/stop in the desktop app (tray, quick switcher, hotkey) or on the website, tracking resumes by itself after time away, and admins see the away time per day. This changes W3, W4, W5 and W6 of the original document (manual switching and the away prompt); Arvind should update it.

Legend: ✅ done · 🟡 partial · ⬜ not started · ⏭ later phase

## Time Pilot product (TP1–TP13, brief of 25 Nov 2026)

The widget and platform became **Time Pilot**, a commercial SaaS. The web platform is now a fork of solidtime (server/web, AGPL-3.0; source link on every page), which replaces the earlier "never fork solidtime" rule.

| ID | Requirement | Status | Where / notes |
|----|-------------|--------|---------------|
| TP1 | Deploy with only one Super Admin | ✅ | `install.sh` creates the Super Admin (`ADMIN_EMAIL`, `SUPER_ADMINS`); nothing else |
| TP2 | Platform empty at the start | ✅ | Fresh Compose project `timepilot` and data dir; the old Ira Tracker data was backed up and left offline |
| TP3 | Super Admin creates organizations and assigns an admin | ✅ | `/admin` → **New organization**; the admin becomes the owner; the Super Admin is not a member; the admin's set-password link opens to copy and send (**Admin link** later) |
| TP4 | Admin gets an invitation email and joins by setting a password | ✅ | Email off for now (team decision, 25 Nov 2026): the Super Admin copies the signed, 7-day, single-use link and sends it; tested end to end (e2e steps 2–3) |
| TP5 | Admin adds employees and creates projects | ✅ | solidtime Projects and Members; new projects visible to the organization by default (e2e step 4) |
| TP6 | Employees get an invitation email and join by setting a password | ✅ | Email off for now: the admin copies the invite link (after inviting, or **Copy invite link**) → `/join/…` set-password page; account verified by the link; only that organization (e2e step 5) |
| TP7 | Desktop: no token login; sign-in in the browser | ✅ | OAuth 2.0 + PKCE, loopback redirect, 12 h / 90 d tokens with automatic renewal (0.3.8, 30 Dec 2026: one renewal and one keychain save at a time, read back; renews at once on a 401; after a refused refresh token no retries, local tracking goes on, and a reminder asks to sign in again) (`oauth.rs`; e2e steps 6–7) |
| TP8 | Welcome screen with one Sign In button and the brand | ✅ | Welcome window (mark, promise, three points, Sign in, waiting/cancel state, organization choice) |
| TP9 | Modern, professional UI across the platform | ✅ | Brand system (teal, navy dark mode, Inter), sign-in pages, emails, admin panel, settings page, download page, desktop windows and icons |
| TP10 | Complete workflow end to end | ✅ | `tests/e2e/onboarding.spec.ts`, 10 steps (incl. forgotten password), passing locally and on production |
| TP11 | Mailinator for email testing | ⏸ | Deferred with email (team decision, 25 Nov 2026): links are shared by hand. Mailinator drops mail sent straight from the server, and the production network blocks outgoing SMTP, so real email needs a relay over HTTPS or an opened port |
| TP12 | Tests, bug fixes, security, production readiness | ✅ | Unit tests (Rust, TS, Python), e2e, web build in CI; signed expiring links, PKCE, first-party consent skip by id only, invite-only sign-up, security headers, secrets on stdin only |
| TP13 | Deploy the tested application to production | see DEPLOY_LINUX.md | |

## Widget — functional (W1–W15)

| ID | Requirement | Pri | Status | Where / notes |
|----|-------------|-----|--------|---------------|
| W1 | Sign in once with personal API token; token in OS keychain | Must | ✅ | `lib.rs` `sign_in`; keychain service `com.timepilot.desktop`. HTTPS enforced except localhost (`input.rs`) |
| W2 | Tray icon shows running/stopped; project short name + elapsed on hover | Must | ✅ | `tray_icon`, `update_tooltip`; the tray status also says "Away since …", "Paused until …" or "finish setting up" |
| W3 | Tray lists 5 most recent project/task pairs; one click switches | Must | ⏭ replaced | Removed 24 Dec 2026 (fully automatic): auto-tracking switches by itself; corrections in the day review |
| W4 | Global hotkey (Cmd/Ctrl+Shift+T) opens fuzzy quick switcher over assigned projects/tasks | Must | ⏭ replaced | Removed 24 Dec 2026 with manual switching (also ends the clash with "reopen closed tab"); the review's project picker keeps the fuzzy search |
| W5 | Optional one-line description, editable while running | Must | ✅ | In the day review (single line, max 500 chars, `input::description`); the running-timer field went with the switcher |
| W6 | Idle 10 min (configurable) → Keep / Discard / Assign | Must | ✅ | `idle.rs`. Changed 5 Dec 2026: the timer **stops** at the last input once 10 min pass (an hour with a video call in front). Changed 24 Dec 2026 (fully automatic): no prompt; tracking **resumes by itself** when the person is back (Discard is the default), and the away time is a gap in the review with **Add as work…** (Keep / Assign, `review::fill_gap`). Admins see it as Away in Reporting → Team. Needs manual test on device |
| W7 | Screen lock and sleep treated as idle; same prompt | Must | ✅ | Lock = no input; sleep = wall-clock jump; stops at the last input before. Fixed 28 Dec 2026 (0.3.7): after waking, auto-tracking could switch the timer before the away check ran, ending it at the wake-up so the whole sleep counted (a 48 h entry, laptop closed over a weekend). Now both checking loops share the sleep check (`idle::Watch`), whichever runs first stops the timer at the last input before the sleep, and the database never ends an entry more than 15 min after the app last saw it running (`db::capped_end`). Quit stops the timer; after a crash/power loss the next start ends it when the app was last alive. Server safety net (5 Dec 2026): the app reports a running timer every 5 min (`timepilot-seen`), the web app ends timers silent for 20 min at the last report (`timepilot:stop-stale-timers`) and continues them if the app was only offline. Needs manual test on device |
| W8 | End-of-day review at 18:30: blocks, gaps, edit, Submit | Must | ✅ | `review.rs`: day view (blocks + gaps ≥ 5 min, screenshots), reassign/describe/delete, edit times, split, Submit (blocked while "Needs review" blocks remain) stored on the Autotrack service; reminder toast at `review_at` (non-focus, 8 s). Needs manual test on device |
| W9 | Offline queue; no loss on crash/reboot | Must | ✅ | SQLite WAL + `synchronous=FULL`; duplicate-safe creates (`create_attempted` + lookup) |
| W10 | Start/stop/switch instant locally; async sync | Must | ✅ | Every automatic switch and review edit writes SQLite first. Timers run only in the desktop app: the website shows a read-only card and the server refuses a running timer from a web session (`TimePilotTimers`, 24 Dec 2026) |
| W11 | Reminder if no timer for 30 min in work hours (max 3/day) | Should | ⬜ | After W8 |
| W12 | Repo/branch → project suggestion toast | Should | 🟡 | Superseded by AT3: repo names and ticket prefixes in window titles are matched against admin keywords and switch automatically (no toast) |
| W13 | Ticket keys from branch into description | Should | ⏭ | Phase 2 (AI notes already describe the activity) |
| W14 | Calendar pre-fill | Could | ⏭ | Phase 2 |
| W15 | Auto-start with OS; auto-update via signed releases | Must | 🟡 | Auto-start in release builds. Signing + updater need certificates (open question) |

## AI auto-tracking (agreed change, 19 Nov 2026)

| ID | Requirement | Status | Where / notes |
|----|-------------|--------|---------------|
| AT1 | Opt-in with a consent screen explaining what is captured, when, where it goes and what is kept | ✅ | `auto` window, `CONSENT_VERSION` (v3: names the server's AI provider, shows the server's live policy); consent and learned data are cleared on sign-out |
| AT2 | Timer follows the work without manual switching; hysteresis, backdated switches; unsure time → "Needs review" | ✅ | `auto.rs` `Engine` (unit-tested). Defaults: switch after 2 min, review below 0.6 confidence. Since 0.3.6 "Needs review" blocks relabel themselves from their screenshots when keywords (or catalog changes) now explain them (`plan_relabel`, unit-tested) |
| AT3 | Cheap signals first: front window → learned cache → admin keywords → AI | ✅ | Window checked every 20 s while active. Order since 0.3.6: the person's corrections → keywords in the title → AI answer of the last 4 h → keywords in the **screen text** (read on the Mac with Apple Vision, `ocr.rs`; never kept or sent; Windows: not yet) → AI, at most once per capture interval (default 5 min). Keywords match regardless of separators and case (`ira_tracker` = "Ira Tracker"); a web address matches its site name. Keywords and projects created on the website reach the app within 5 minutes while someone works (keywords: ETag check) |
| AT4 | Screenshots: visible to the engineer, never stored on the server | ✅ | Changed 19 Nov 2026 (consent v2): one per capture interval while tracking, kept only on the engineer's computer for 3 days (`TIMEPILOT_KEEP_SCREENSHOTS_DAYS`, 0 = none) and shown in the day review; sent to the service only for AI classification; the service stores no image, title or token |
| AT9 | Review shows the screen and the project; fix project and times | ✅ | Thumbnails per block (orange border = screenshot points to another project), full viewer with how the project was decided, split at a screenshot, edit start/end with the neighbouring block following |
| AT5 | Cheap but accurate, configurable model | ✅ | Claude Haiku 5.5, re-checked by Claude Opus 5.5 below 0.7 confidence; models, thresholds, effort via env (`server/autotrack/.env.example`) |
| AT6 | Private time: pause, excluded apps | ✅ | Tray: Pause 30 min / 1 h / until midnight (stops the timer); excluded apps (password managers, personal messengers) never captured. Work hours removed 24 Nov 2026 (people track whenever they work; consent v4) |
| AT7 | Manual override always wins; corrections teach the system | ✅ | Since 0.3.6 the override is the day review (no manual timers): review corrections teach the cache (30 days) and win over keywords and the AI; AI answers are reused for 4 h, both only for specific window titles (generic ones like "Zoom Meeting" are re-checked) |
| AT8 | Admin: project descriptions/keywords, AI usage and cost, day submissions | ✅ | `/admin` on the Autotrack service (owner/admin role in solidtime) |
| AT10 | Production on Google Cloud, Gemini, logs, easy distribution | 🟡 | Deploy kit `deploy/gcp/` (one VM, HTTPS, Vertex AI Gemini via service account, Cloud Logging, daily snapshots). Structured service logs with request ids; app log file. Installers: `scripts/release-mac.sh`, Windows via Actions. Pending: running it (needs project, domain), Apple Developer ID for warning-free Mac install, auto-update (W15) |

Measured/verified (24 Dec 2026): Python service 91 tests; Rust 94 unit tests (+ live checks: window, capture, screen text on a made-up editor screen); UI 29 tests; e2e 14 steps; live macOS window read and capture path (permission-denied path returns cleanly); Windows capture/context code type-checked and clippy-clean for `x86_64-pc-windows-msvc`; end-to-end against local solidtime (auth, org isolation, role checks, project visibility, hints + ETag, classify, day submission). Live Anthropic API reached with the configured key (19 Nov): the account has no credit yet, so the service reports "credit balance too low" and pauses AI calls (verified). Live Gemini on production (24 Nov): `gemini-3.5-flash-lite` classified a test screenshot and a title-only request through `https://<domain>/autotrack/v1/classify` to the right projects (1–3 s per call). 30 Nov: the production Gemini project's prepaid credit ran out, so AI calls fail until it is topped up; the screenshot check (synthetic screens with uninformative titles, plus title-only controls) is ready to re-run. Not yet: the accuracy check on labelled screenshots, Windows device run.

Platforms: the document requires **macOS and Windows** (acceptance criteria) and lists Linux as an open question. One Tauri codebase; CI builds and tests on macOS and Windows. Windows has not yet been run by hand.

## Widget — performance and privacy constraints

| Constraint | Target | Status |
|------------|--------|--------|
| Memory, idle | < 50 MB | To measure on release build (see below) |
| CPU, idle | < 0.5 % over 10 min | Design: no polling while stopped; 30 s checks while running |
| CPU, switch/sync | brief spike, idle within 1 s | Design: single SQLite write + small JSON call |
| Installer size | < 15 MB | To measure |
| Startup | < 2 s to tray | To measure |
| Network | batched, ≤ 1 sync/min while running; nothing while stopped | ✅ `sync_loop` enforces the 60 s minimum interval; no calls when nothing is queued. Auto-tracking adds at most one classify call (≈ 100 KB) per capture interval, only when cache and keywords (title and screen) cannot decide, a keyword check (ETag, usually 304) and a projects check every 5 min while someone works, and an hourly policy refresh |
| Disk | SQLite < 10 MB | ✅ synced entries older than 7 days are pruned |
| Context polling (W12) | event-driven or ≤ 30 s, only while running | ✅ auto-tracking reads the front window every 20 s, only while enabled, not paused and not idle |
| UI | no focus stealing; toasts non-modal, auto-dismiss 8 s | ✅ idle prompt opens without focus; only user-invoked windows take focus |
| Privacy | changed 19 Nov 2026: no keystrokes or mouse tracking; window titles and screenshots only for opted-in auto-tracking. Changed 5 Dec 2026 (project owner): **activity level** per block (share of 30-s checks with any input), seen by the person and their admins | ✅ see AT1, AT4, AT6. Idle detection and activity read only "seconds since last input": never keys, text or positions. Consent v5; `TIMEPILOT_ACTIVITY_LEVEL=false` turns it off |

## Server side

| Item | Status |
|------|--------|
| solidtime self-hosted in Docker (Phase 0) | ✅ local; bound to 127.0.0.1. Azure VM + HTTPS (Caddy/Nginx) + nightly backup ⬜ |
| Master data: customers → projects → tasks, billable flags, rates, internal projects | ✅ demo data via `server/seed/seed_demo.py`; real data ⬜ |
| Phase 0 pilot with official solidtime desktop app | ⬜ needs the desktop OAuth client (see server/README.md) |
| Autotrack service (FastAPI, `server/autotrack`): auto-tracking classify, policy, hints admin page, usage/cost log, day submissions | ✅ local (port 8010, bound to 127.0.0.1 in Docker). Azure + HTTPS ⬜ |
| Team report for HR/admins (asked by the project owner, 8 Dec 2026): per person and per day, tracked hours (timesheets), active and idle time (activity level), activity %, days submitted; CSV per person / per day | ✅ Web app **Reporting → Team** (`ReportingTeam.vue`) over Autotrack `GET /v1/admin/team` (`team.py`, session or token); pytest + e2e. HR testing list fixes (24 Dec 2026): hours split at midnight, a day counts as worked from 5 min, entries over 8 h flagged, coverage % and "Not enough data" under 50 %, "No data" for missing measurements; dashboard Team Activity lists everyone with today's hours at every width. **Away** (24 Dec 2026, project owner: "tell the idle time if not worked"): untracked time between the day's first and last tracked minute, per person and day, last CSV column |
| Reconciliation jobs R1–R6, period lock, reports, notifications (to be added to the Autotrack service) | ⬜ |

## Reconciliation rules

| ID | Check | Status |
|----|-------|--------|
| R1 | Entry has no project | ⬜ |
| R2 | Daily total < 85 % or > 110 % of expected | ⬜ |
| R3 | Time on a project the person is not allocated to | ⬜ |
| R4 | Overlapping entries | ⬜ (solidtime `prevent_overlapping_time_entries` on; widget never overlaps) |
| R5 | Edits after period lock | ⬜ see open point below |
| R6 | Actual vs planned allocation > 20 % | ⬜ |

## Acceptance criteria (MVP)

| Criterion | Status |
|-----------|--------|
| Switch projects in one click/hotkey, < 5 s | ✅ manual check done on macOS dev build |
| Every performance target met on Windows and macOS | ⬜ macOS measurement pending; Windows pending |
| 8 h offline then reconnect: no loss or duplicates | 🟡 logic + unit tests done; long offline run not yet performed |
| Idle and lock trigger Keep / Discard / Assign | 🟡 implemented + unit tests; device test pending |
| Nightly job raises R1–R6 on seeded data | ⬜ |
| Billing export matches hand-calculated total | ⬜ |
| ≥ 90 % of working days submitted after 2 weeks | ⬜ rollout |

## Open questions (from the document)

- Notification channel for leads: email, Slack or Teams?
- Is Linux needed in v1, or only Windows and macOS?
- Does Ira already hold Windows and Apple code-signing certificates?

## Points to confirm with Arvind (found while building)

- **Activity level and auto-stop (5 Dec 2026, project owner):** each person's share of tracked time with keyboard or mouse use is shown to them and their admins (never keys or content; consent v5), and timers stop after 10 minutes away. Employees should get a written notice (and HR/legal sign-off, e.g. under India's DPDP Act) before rollout; the download page, install guide and consent screen describe it.

- **Auto-tracking consent and data protection:** engineers see a consent screen, but employees should also get a written notice (and HR/legal sign-off) before rollout. Screenshots and window titles are sent to the server's AI provider for classification (production: Google Gemini API; or Anthropic), and the consent screen names it. Check the provider's data-use and retention terms (e.g. paid Gemini API tier, Anthropic zero-data-retention) before rollout.
- **No email yet (25 Nov 2026):** invitations, admin links and password resets are shared by hand (copy buttons); the "forgot password" email is replaced by a Super Admin **Password link**. Decide when to add real email.
- **Auto entries in solidtime are not tagged:** solidtime tags would need tag-create permission for employees. The widget records `source=auto` locally and the service logs AI usage; tag syncing can follow if admins need it in solidtime.

- **R5 vs "reconciliation never edits entries":** solidtime has no period lock, so edits in its web UI cannot be blocked. Proposal: snapshot entries at lock time, bill from the snapshot, flag later changes.
- **"Submit" (W8) and the compliance report** need a `day_submission` table in the reconciliation service (not in the data model table).
- **Code signing (3 Dec 2026):** Windows 11 Smart App Control blocks the unsigned installer with no way to run it anyway; SmartScreen also warns. Needs a code-signing certificate from a trusted CA: Azure Artifact Signing is not available in India, so an OV certificate with cloud signing (about $150–300/year) is the option; the Mac equivalent is an Apple Developer ID ($99/year). Decision and purchase by the company.
- **Hotkey:** Cmd+Shift+T is also "reopen closed tab" in browsers; the document makes it the default, so it stays, but it should become configurable.

## Security review (2 Nov 2026)

- Token only in OS keychain; never in SQLite, logs or the repo. HTTPS required for non-local servers.
- Webview: strict Content-Security-Policy; all server text HTML-escaped; colours validated.
- SQL: parameterised queries only.
- Input validation at command boundary: project/task must exist; descriptions single-line and capped.
- Local server bound to 127.0.0.1; secrets files git-ignored (repo is public).
- Dependencies: `npm audit` 0 vulnerabilities; `cargo audit` 0 vulnerabilities, 5 warnings (unmaintained/unsound crates in Linux-only GTK/D-Bus dependencies of Tauri; not shipped in macOS/Windows builds).

## Security review — auto-tracking (19 Nov 2026)

- Anthropic key only on the Autotrack service; widgets authenticate with their own solidtime token, verified against solidtime (cached 10 min by token hash; never stored or logged).
- Every request is scoped to the caller's organization membership; project lists come from solidtime with the caller's token, so an engineer can only be classified onto projects they can see. Admin endpoints require `owner`/`admin`.
- Model output is untrusted: only project references we offered are accepted (prompt injection via on-screen text cannot pick another project); confidence clamped; activity notes sanitized; non-work results never carry details.
- Screenshots: grayscale, one display, ≤ 900 KB, JPEG magic checked; requests that could spill to a temp file are rejected (411/413); per-user rate limit (429). No image, title or token in any table (tested).
- Widget: new commands validate URLs (`input::server_url`), project/task ids against the catalog and descriptions (`input::description`); new windows build HTML only with `esc()`/`safeColor()`; CSP unchanged.
- Dependencies: `pip-audit` 0 known vulnerabilities; `npm audit` 0; `cargo audit` 0 vulnerabilities, 7 warnings: the 5 Linux-only GTK/D-Bus ones above, plus two advisories published since: `chrono` marked unmaintained (direct dependency, no vulnerability; candidate replacement `jiff`) and `async-executor` yanked (Linux D-Bus path). None come from the new auto-tracking dependencies.
