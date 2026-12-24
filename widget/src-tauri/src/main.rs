// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // A short-lived helper that reads a screenshot's text (see ocr.rs), before anything of
    // the app starts: no window, no tray, no single-instance check.
    if std::env::args().nth(1).as_deref() == Some(time_pilot_lib::OCR_HELPER_ARG) {
        std::process::exit(time_pilot_lib::ocr_helper_main());
    }
    time_pilot_lib::run()
}
