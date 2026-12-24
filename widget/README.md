# Time Pilot desktop app — development guide

## 1. Start the platform

```bash
cd server/local
docker compose up -d
```

Check http://localhost:8000 loads. First run, Super Admin and sign-in clients: [server/local/readme.md](../server/local/readme.md). Create a test organization and an engineer through invitation links (copied in the app), or run the end-to-end test.

## 2. Start the app in dev mode

```bash
cd widget
npm run tauri dev
```

The first run compiles for a few minutes; later runs take seconds. Keep this terminal open: the app runs as long as it does, and logs appear here. `Ctrl+C` stops it.

The app has no main window and no Dock icon. It lives in the **menu bar** (top right). If you can't see it, the menu bar is probably full and it is hidden behind the notch.

## 3. Sign in (first run only)

The welcome window opens. Click **Sign in**: your default browser opens the local sign-in page (http://localhost:8000). Sign in as the engineer and go back to the app; the window closes and the auto-tracking screen opens. If macOS asks to access the keychain, click **Always Allow** (it asks again after code changes in dev mode).

## 4. Test checklist

Tracking is fully automatic (0.3.6): there is nothing to start or stop. The full checklist is [docs/MANUAL_TEST_PLAN.md](../docs/MANUAL_TEST_PLAN.md) (Part B); the quick version:

| # | Do this | Expect |
|---|---------|--------|
| 1 | Accept **Automatic time tracking**, allow Screen Recording, quit and reopen | Within ~20 s the tray icon turns teal: tracking started by itself |
| 2 | Add a keyword (settings page, http://localhost:8010/admin/) that appears in a window title, work in that window | Within 5 min the block has that project ("decided by project keywords") |
| 3 | A window whose title says nothing but whose screen shows the keyword (editor sidebar) | "decided by project keywords on screen" at the next capture |
| 4 | `docker compose stop app` (in `server/local`), keep working, `docker compose start app` | Entries appear once on the platform, no duplicates |
| 5 | Start with `TIMEPILOT_IDLE_SECS=30`, leave keyboard and mouse 40 s, come back | Tracking stopped when you left and resumes by itself; the review shows the gap with **Add as work…** |
| 6 | Lock the screen or sleep the Mac, come back | Same: stops when you left, resumes when you are back |
| 7 | Quit, start again | Still signed in; tracking continues by itself |

## 5. Useful commands

```bash
# Local queue (what the app has stored / not yet synced)
sqlite3 ~/Library/Application\ Support/com.timepilot.desktop/tracker.db \
  "select project_id, description, start, end, dirty, error from entry order by start desc limit 10;"

# Reset the app completely (sign-out + clear local data)
rm -rf ~/Library/Application\ Support/com.timepilot.desktop
security delete-generic-password -s com.timepilot.desktop -a session

# Seed demo customers/projects into an organization (personal access token from Profile → API Tokens)
SOLIDTIME_TOKEN=<token> python3 ../server/seed/seed_demo.py
```

## Automated tests

```bash
npm test                      # UI helpers (escaping, colour validation, fuzzy search)
cd src-tauri && cargo test    # queue, idle detector, input validation
```

## Not in this build yet

End-of-day review (W8), reminders (W11), signed release build and auto-update (W15).

### Installing a local release build (keeps Screen Recording permission)

```bash
APPLE_SIGNING_IDENTITY="Ira Tracker Local Signing" npm run tauri build -- --bundles app
cp -R "src-tauri/target/release/bundle/macos/Time Pilot.app" /Applications/   # quit the old one first
open -a "Time Pilot" --args --activity   # opens Review → Activity & screenshots
```

The signing identity is a self-signed certificate in this Mac's login keychain (create it once with Keychain Access → Certificate Assistant → Create a Certificate, type *Code Signing*). Without it every build has a new ad-hoc signature and macOS silently drops the Screen Recording permission.

### AI auto-tracking and day review

1. Start the Autotrack service (needs `ANTHROPIC_API_KEY` in `server/autotrack/.env`):
   ```bash
   cd server/autotrack
   uv run --env-file .env uvicorn --factory autotrack.main:create_app --port 8010
   ```
2. Start the widget with fast timings (a window check every 5 s, an AI call at most every 30 s):
   ```bash
   TIMEPILOT_AUTO_TICK_SECS=5 TIMEPILOT_CAPTURE_SECS=30 npm run tauri dev
   ```
3. In the auto-tracking window, enter `http://localhost:8010` and turn it on.
4. Allow Screen Recording when macOS asks: System Settings → Privacy & Security → Screen Recording. Then quit and restart the widget. In dev, the permission may be listed under the terminal or VS Code that runs `npm run tauri dev`.

Full checklist: [docs/MANUAL_TEST_PLAN.md](../docs/MANUAL_TEST_PLAN.md), sections B6 (auto-tracking) and B7 (end-of-day review).

Quick checks without the GUI:

```bash
cd src-tauri
cargo test live_ -- --ignored --nocapture    # reads the front window and takes a test screenshot (kept in memory)
TIMEPILOT_E2E_URL=http://localhost:8010 TIMEPILOT_E2E_TOKEN=<token> TIMEPILOT_E2E_ORG=<org id> \
  cargo test e2e_ -- --ignored --nocapture   # widget's client against the running Autotrack service
```
