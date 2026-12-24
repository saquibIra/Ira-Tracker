# Manual test plan

What a person checks by hand before a release, on the local stack (`server/local`). The onboarding itself (Super Admin, admin, invitations, browser sign-in) is covered automatically by the end-to-end test; run it first:

```bash
cd tests/e2e && TP_SUPERADMIN_EMAIL=superadmin@timepilot.local TP_SUPERADMIN_PASSWORD=... npx playwright test
```

## Part A — Set up a test organization (browser)

| # | Who | Do this | Expect |
|---|-----|---------|--------|
| A1 | Super Admin | http://localhost:8000 → sign in → http://localhost:8000/admin → **Organizations → New organization**: "Acme Studio", admin "Ada Admin", `ada@example.com` | "Organization created" and the admin's password link with a copy button; you are **not** a member of Acme Studio |
| A2 | — | Open the copied link in a private window | Welcome page; set a password → dashboard with "Your organization is ready" |
| A3 | Admin | **Projects → Create Project**: "Acme – POS Revamp" (tasks Backend, Frontend), "Acme – Mobile App", "Internal" (tasks Meetings, non-billable) | Projects listed, visible to the organization |
| A4 | Admin | **Members → Invite member**: `eng@example.com`, Employee | The invite link opens with **Copy link**; the invitation is listed as pending; its menu has **Copy invite link** |
| A5 | Engineer | Open the copied invite link (in a private window) | "Join Acme Studio" page; choose name and password → dashboard; the engineer belongs only to Acme Studio |
| A6 | Engineer | Open the same invitation link again | Signs in or says the account exists; no second account |

## Part B — Desktop app as the engineer

### B0. Start clean

1. Quit any running Time Pilot (tray menu → **Quit Time Pilot**), including the copy in `/Applications`; only one instance can run.
2. Start the dev build with a short idle threshold:
   ```bash
   cd widget
   TIMEPILOT_IDLE_SECS=30 npm run tauri dev
   ```
3. If a previous account is signed in: tray → **Sign out**.

### B1. Browser sign-in (TP7, TP8)

| # | Do this | Expect |
|---|---------|--------|
| 1 | Look at the welcome window | Time Pilot mark, name, one-line promise, three points, one **Sign in** button, "Time Pilot x.y.z" at the bottom (dev builds also show a Server field with `http://localhost:8000`) |
| 2 | **Sign in** | The default browser opens the Time Pilot sign-in page; the app shows "Waiting for your browser…" with **Cancel** |
| 3 | **Cancel** in the app | Back to **Sign in**; nothing saved |
| 4 | **Sign in** again; sign in as the engineer in the browser | The browser shows "You're signed in"; the app window closes and the auto-tracking window opens (no consent screen in the browser: Time Pilot's own app) |
| 5 | Quit and restart the app | Still signed in (session in the macOS keychain; allow keychain access if asked) |
| 6 | Sign in as an account that belongs to two organizations | The app asks which organization to track in |
| 7 | Server field `http://192.168.1.10:8000` (dev build) → **Sign in** | Refused: the server must use https:// (only localhost may use http) |

### B2. Fully automatic tracking and the tray (W2, W10, AT2; since 0.3.6)

There is nothing to start or stop: no quick switcher, no hotkey, no Start/Stop in the tray, and none on the website.

| # | Do this | Expect |
|---|---------|--------|
| 6 | After sign-in, read the **Automatic time tracking** window | It explains the window title, screenshots, keywords read on screen (on this computer only), the AI, what reaches the timesheet, away time (seen by admins), the activity level, what is never captured, pause, review, "sign out to stop"; one button **I agree, start automatic tracking**; no "Turn off" |
| 7 | Click it; allow Screen Recording when macOS asks (System Settings → Privacy & Security → Screen & System Audio Recording → Time Pilot on), quit and reopen the app | The window says "allowed"; within ~20 s the tray icon turns **teal**: tracking started by itself |
| 8 | Click the tray icon | Menu: status "● Needs review (0:00)" or a project, **Review today…**, **Activity & screenshots…**, **Pause tracking ▸**, **How tracking works…**, Open logs folder, Sign out, the version, Quit. No Stop timer, no recent projects, no Quick switch |
| 9 | Press **⌘⇧T** | Nothing happens (the hotkey is gone; browsers keep "reopen closed tab") |
| 10 | Hover the tray icon | Tooltip: project short name, elapsed time, "Auto-tracking: On" |
| 11 | Look at the bottom of the setup window and the review | "Time Pilot 0.3.6", the same version as the tray menu |
| 12 | Quit Time Pilot, open it again from Applications | Tracking starts again by itself; opening the app while it runs shows the day review |

### B3. Server sync and the website (W10; desktop-only timers)

| # | Do this | Expect |
|---|---------|--------|
| 13 | Wait up to 1 minute, refresh **Time** in the engineer's browser | The automatic entries appear with project, times and a short note |
| 14 | Website **Dashboard** and **Time** | The top card says "Time is tracked automatically by the Time Pilot desktop app" and shows "Tracking now: <project>" with a ticking clock; no play/stop buttons anywhere (top card, sidebar "Current Timer", recent entries, entry rows), no "Continue" in an entry's right-click menu, no "Start/Stop Timer" in the command palette (⌘K) |
| 15 | Website: edit an entry's project or times, or add a past entry with start and end | Works (corrections stay possible) |
| 16 | Admin browser → **Time** / **Reports**, filter the engineer | Admin sees the engineer's entries; entries carry only project, task, description, start, end, billable (no titles, URLs or screenshots) |

### B4. Offline, crash and reboot (W9)

| # | Do this | Expect |
|---|---------|--------|
| 17 | `cd server/local && docker compose stop app` | Server down |
| 18 | Keep working, switch between windows of two projects (keywords, see B6) | Tracking goes on; tooltip shows "Offline · N waiting to sync" |
| 19 | Quit the app, start it again | Entries intact; tracking continues |
| 20 | Tray → **Sign out** | Refused: "N entries not synced yet" |
| 21 | `docker compose start app`, wait ~1–2 min | All offline entries appear **once**: no gaps, no duplicates |

### B5. Away, screen lock and sleep (W6, W7)

Start the app with `TIMEPILOT_IDLE_SECS=30` (default 10 min).

| # | Do this | Expect |
|---|---------|--------|
| 22 | Don't touch keyboard or mouse for 40 s | Tracking stops by itself (icon grey; tray "Away since HH:MM: tracking resumes when you're back"); the entry ends at your last input |
| 23 | Move the mouse | Within ~3 s tracking resumes by itself on the same project, from the moment you came back. **No prompt, no window** |
| 24 | **Review today…** | The away time is a gap: "HH:MM–HH:MM · N min not tracked (away) **Add as work…**" |
| 25 | Click **Add as work…**, pick a project (it was a meeting at someone's desk) | The gap becomes a block of that project, ending where the next block starts; it syncs (W6 Keep/Assign) |
| 26 | Lock the screen (**Ctrl+Cmd+Q**) 40 s, unlock; sleep the Mac 1 min, wake | Tracking stopped when you left and resumes right after you are back |
| 27 | Put a Zoom/Teams/Meet window in front and stay idle 40 s | Tracking keeps running (video calls get an hour) |
| 28 | **Quit Time Pilot** while tracking | The entry stops at once, also on the website within a few seconds |
| 29 | Force-quit Time Pilot (Activity Monitor), wait > the idle threshold, start it again | The entry ended when the app was last alive; tracking resumes once you touch the mouse |
| 30 | Close the laptop for 30 min while tracking | On the website the entry ends within ~25 min at the app's last report; after waking, tracking resumes |
| 31 | Work 30 min, open **Review today…** | Each block shows "NN% active" |

### B6. Recognising the project (AT2–AT8): title → keywords → screen text → AI

The app decides in this order: the person's own corrections, the admin's **keywords in the window title**, an earlier AI answer (4 h), then, at most once per capture interval, **the same keywords in the screenshot's text** (read on the Mac, never kept or sent), and only then the AI with the screenshot. Without AI (no key or no credit), keywords in title and screen still work; anything else becomes "Needs review".

**Setup**

1. As admin, open the settings page (`http://localhost:8010/admin/`, production `https://tracker.aasnatech.com/autotrack/admin/`), **Sign in with Time Pilot**, and add keywords:
   - **Acme – POS Revamp:** `acme-pos, POS-`
   - **Acme – Mobile App:** `acme-mobile, https://mobile.acme.example`
2. Start the app with fast timings: `TIMEPILOT_AUTO_TICK_SECS=5 TIMEPILOT_CAPTURE_SECS=30 npm run tauri dev` (or use the installed app with the default 20 s / 5 min).

| # | Do this | Expect |
|---|---------|--------|
| 40 | Add a keyword on the settings page while the app runs | The app picks it up within 5 minutes (log: "keyword hints changed"); no restart |
| 41 | Open an editor or Finder window whose title contains `acme_pos` or `Acme POS` (any separator, any case) | Within ~20 s the project is POS Revamp ("· auto" in the tray); the review's Activity tab says "decided by project keywords" |
| 42 | Open a window whose **title** says nothing (e.g. VS Code on `index.ts`) but whose **screen** shows `acme-mobile` (the folder name in the sidebar) | At the next capture the project is Mobile App, "decided by project keywords on screen", without an AI call (settings page → AI usage unchanged) |
| 43 | A browser tab titled "Builder · Mobile Acme" with keyword `https://mobile.acme.example` | Matches the site name (browsers show titles, not addresses) |
| 44 | Stay on a Mobile App window > 2 min after POS work | Switches to Mobile App, backdated to when you switched; a 30 s visit does **not** switch (hysteresis) |
| 45 | Work 15 min on windows no keyword explains, with the AI unavailable | A "Needs review" block ("Activity not recognized yet") |
| 46 | Now add a keyword that appears in those windows' titles; wait ≤ 5 min | The "Needs review" block relabels itself from its screenshots: split where the screenshots change project, each part with its project, the placeholder note removed (log: "relabelled N review block(s)") |
| 47 | With a working AI key: a page about a project without any keyword | After the next allowed AI call, that project (or "Needs review" if unsure); AI usage shows the call |
| 48 | Slack or Mail for 3 min | Stays on the current project (communication is neutral), unless the screen shows exactly one project's keyword |
| 49 | 1Password (or another excluded app) | No screenshot, no AI call; after 15 min a "Private app" review block |
| 50 | Tray → **Pause tracking ▸ Pause 30 minutes** | Tracking stops; nothing is captured; status "Paused until …"; **Resume tracking now** restarts it |
| 51 | Stop the Autotrack service and keep working 15 min on unknown windows | Status "Autotrack service unreachable"; keywords still work from the cached list; unknown time becomes "Needs review"; no crash |
| 52 | Sign out, sign in as another user | Automatic tracking asks for consent again (consent and learned windows are per person) |

### B7. End-of-day review (W8)

| # | Do this | Expect |
|---|---------|--------|
| 53 | Tray → **Review today…** | Blocks with times, project, description, duration, activity; gaps ≥ 5 min with **Add as work…**; "Needs review" highlighted |
| 54 | Click a "Needs review" block's name, pick a project | The block gets the project and syncs; the same specific window is recognised next time without AI |
| 55 | ✂ split a block at a screenshot ("From here on: choose project…") | Two blocks, the second with the chosen project |
| 56 | Change a block's times | The neighbouring block moves with the boundary; overlaps are refused |
| 57 | × then **Delete?** | Block removed (and on the platform) |
| 58 | **Submit day** with a review block left | Disabled with a hint; after fixing all: "Submitted at HH:MM" |
| 59 | At 18:30 (or `TIMEPILOT_REVIEW_AT`) on a day with tracked time | A small reminder top-right, no focus, gone after 8 s |
| 60 | ‹ / › | Previous days (up to 6 back) |

## Part C — Admin checks on the platform

| # | Do this | Expect |
|---|---------|--------|
| 61 | **Reports**, this week, group by member then project | The engineer's hours split by project; billable vs non-billable |
| 62 | **Reporting → Team**, the same range | Per person and per day: Tracked, Active, Idle, **Away** (untracked time between the first and last tracked minute of the day), Activity, Coverage, Submitted; an entry over 8 h is marked "check" (hover for what to do) |
| 63 | **Per person (CSV)** / **Per day (CSV)** | Open in Excel; the last column is "Away (h)" |
| 64 | Dashboard **Team Activity** | Everyone, working first, with today's hours |

## Part D — Production check on real computers (after a release)

1. Download the latest app from `https://tracker.aasnatech.com/download/` (the page shows "Latest version"); quit the old app, eject old disks, replace it in Applications; check "Time Pilot 0.3.6" in the tray menu.
2. Sign in, accept **Automatic time tracking**, allow Screen Recording, reopen the app.
3. As admin, add keywords for 2 real projects on `https://tracker.aasnatech.com/autotrack/admin/` (repository names work best: `survey-port`, `ira_tracker`).
4. Work 20 minutes in each repository. Then open **Activity & screenshots**: each record should say "decided by project keywords" (title) or "project keywords on screen".
5. Leave the computer for 15 minutes, come back: tracking resumes by itself; the review shows the gap.
6. Next day, as HR: **Reporting → Team** for yesterday; tracked hours, away time and activity per person.

## Not testable yet

Reminders (W11), ticket keys and calendar suggestions (W13–W14), auto-tracking on Windows devices (screen text is read on macOS only for now), signed auto-update (W15), and the reconciliation service (R1–R6, billing and utilization exports). See [STATUS.md](STATUS.md).

## Reporting a problem

Note the step number, the app version (bottom of any window, or the tray menu above **Quit**), what you expected and what happened. Useful extra detail:

```bash
# desktop app's local queue (unsynced rows have dirty=1; rejected rows have an error)
sqlite3 ~/Library/Application\ Support/com.timepilot.desktop/tracker.db \
  "select start, end, description, dirty, error from entry order by start desc limit 10;"
# server logs
cd server/local && docker compose logs --tail 50 app
```
