//! On-device text recognition of a screenshot, so the admin's project keywords are matched
//! against what is on screen (a repository in the editor's sidebar, a site in the address
//! bar), not only the window title, before anything goes to the AI.
//!
//! macOS: Apple's Vision framework, on this computer. Privacy: the text lives in memory for
//! the keyword match only; it is never stored, logged or sent. Other systems: no text yet
//! (the AI still reads the screenshot when the title is not enough).
//!
//! Vision keeps its text model in memory (about 40 MB) after a read, more than the app's
//! whole budget, so the app reads the text in a short-lived helper process: itself, started
//! with `HELPER_ARG`, the JPEG on stdin and the text on stdout (pipes only, nothing on disk).
//! When the helper exits, all of that memory is returned.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// Most text kept from one screenshot: plenty for keywords, bounded memory.
const MAX_CHARS: usize = 20_000;
/// The first argument that turns the app binary into the text-reading helper.
pub const HELPER_ARG: &str = "--timepilot-read-screen-text";
/// Largest screenshot the helper accepts (the app sends ≈ 100–300 KB).
const MAX_JPEG: u64 = 4 * 1024 * 1024;
/// A helper that takes longer is stopped.
const HELPER_TIMEOUT: Duration = Duration::from_secs(20);

/// The helper process: a JPEG on stdin, its text on stdout. Exit code 0 when text was read.
pub fn helper_main() -> i32 {
    let mut jpeg = Vec::new();
    if std::io::stdin()
        .take(MAX_JPEG)
        .read_to_end(&mut jpeg)
        .is_err()
        || jpeg.is_empty()
    {
        return 2;
    }
    match screen_text(&jpeg) {
        Some(text) => match std::io::stdout().write_all(text.as_bytes()) {
            Ok(()) => 0,
            Err(_) => 3,
        },
        None => 1,
    }
}

/// The text on a screenshot, read in a helper process (see above). None if it could not be
/// read, took too long, or this system has no text recognition.
pub fn screen_text_isolated(jpeg: &[u8]) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().ok()?;
    let mut child = Command::new(exe)
        .arg(HELPER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| log::warn!("screen text helper did not start: {e}"))
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // Read while the helper writes, so a full pipe can never block it.
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = (&mut stdout)
            .take((MAX_CHARS * 4) as u64)
            .read_to_end(&mut out);
        out
    });
    let sent = child
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(jpeg).is_ok()) // dropped here: end of input
        .unwrap_or(false);
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < HELPER_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(50))
            }
            _ => {
                log::warn!("screen text helper stopped: too slow");
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    if !sent || !status.is_some_and(|s| s.success()) {
        return None;
    }
    let text = String::from_utf8_lossy(&out).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

/// The text on a screenshot (one line per recognised piece), or None if nothing could be read.
#[cfg(target_os = "macos")]
pub fn screen_text(jpeg: &[u8]) -> Option<String> {
    use objc2::AnyThread;
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSArray, NSData, NSDictionary};
    use objc2_vision::{
        VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel,
    };

    autoreleasepool(|_| {
        let data = NSData::with_bytes(jpeg);
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &NSDictionary::new(),
        );
        let request = VNRecognizeTextRequest::new();
        // Accurate reads the small text of a downscaled screen; once per capture interval.
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        // Names such as "survey-port" are not words: no spelling correction.
        request.setUsesLanguageCorrection(false);
        let requests = NSArray::from_slice(&[AsRef::<VNRequest>::as_ref(&*request)]);
        if let Err(e) = handler.performRequests_error(&requests) {
            log::warn!("screen text not read: {}", e.localizedDescription());
            return None;
        }
        let mut out = String::new();
        for observation in request.results()?.iter() {
            if let Some(best) = observation.topCandidates(1).firstObject() {
                out.push_str(&best.string().to_string());
                out.push('\n');
                if out.len() >= MAX_CHARS {
                    break;
                }
            }
        }
        (!out.trim().is_empty()).then_some(out)
    })
}

#[cfg(not(target_os = "macos"))]
pub fn screen_text(_jpeg: &[u8]) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    /// On a real Mac with Screen Recording allowed, or with `TIMEPILOT_OCR_IMAGE` set:
    /// `cargo test live_screen_text -- --ignored --nocapture` (prints only sizes and timing,
    /// never the text, so nothing private lands in a terminal log).
    #[test]
    #[ignore]
    fn live_screen_text() {
        // TIMEPILOT_OCR_IMAGE=<made-up screen as JPEG> instead of the real screen.
        let jpeg = match std::env::var("TIMEPILOT_OCR_IMAGE") {
            Ok(path) => std::fs::read(path).expect("image"),
            Err(_) => {
                crate::capture::capture(1568, 60, None)
                    .expect("screenshot")
                    .jpeg
            }
        };
        let started = std::time::Instant::now();
        let text = super::screen_text(&jpeg).unwrap_or_default();
        println!(
            "read {} lines, {} characters from a {} KB screenshot in {} ms",
            text.lines().count(),
            text.chars().count(),
            jpeg.len() / 1024,
            started.elapsed().as_millis()
        );
        // What stays in memory afterwards (Vision should give its model back).
        let rss = |label: &str| {
            let out = std::process::Command::new("ps")
                .args(["-o", "rss=", "-p", &std::process::id().to_string()])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            println!("{label}: {out} KB resident");
        };
        rss("right after");
        std::thread::sleep(std::time::Duration::from_secs(3));
        rss("3 s later");
        if let Ok(k) = std::env::var("TIMEPILOT_OCR_KEYWORD") {
            let hint = crate::ai::Hint {
                project_id: "p".into(),
                keywords: vec![k.clone()],
            };
            let found = crate::auto::match_hints(&text, &[hint]).is_some();
            println!("keyword {k:?} found on screen: {found}");
        }
    }
}
