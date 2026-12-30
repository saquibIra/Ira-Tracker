//! The sign-in session in the OS keychain (macOS Keychain, Windows Credential Manager).
//!
//! Windows keeps at most 2560 bytes per credential, and the keyring crate writes text as
//! UTF-16, so an access token plus a refresh token do not fit in one entry. A value longer
//! than `MAX_PART` is therefore split into parts: the parts are written first, then the
//! main entry gets a short header naming them. Parts alternate between two generations
//! (a/b), so an update that stops halfway leaves the previous session intact. Values that
//! fit (always, on macOS) stay in the single main entry, as before.
//!
//! One save at a time, read back after writing: two renewals saved at once both wrote the
//! same generation's parts, and the next start loaded a mix of two sessions whose refresh
//! token the server refused (30 Dec 2026).

pub const SERVICE: &str = "com.timepilot.desktop";
pub const ACCOUNT: &str = "session";

/// Longest part in characters. Windows: 2560 bytes as UTF-16, with room to spare.
#[cfg(windows)]
pub const MAX_PART: usize = 1000;
#[cfg(not(windows))]
pub const MAX_PART: usize = usize::MAX;

const HEADER: &str = "tp-split:v1:";
const MAX_PARTS: usize = 16;
const GENERATIONS: [char; 2] = ['a', 'b'];

/// Where secrets are kept; the OS keychain in the app, a map in tests.
pub trait Store {
    fn get(&self, account: &str) -> Result<Option<String>, String>;
    fn set(&self, account: &str, value: &str) -> Result<(), String>;
    fn delete(&self, account: &str);
}

/// The OS keychain, under one service name.
pub struct Keychain(pub &'static str);

impl Store for Keychain {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        match keyring::Entry::new(self.0, account).and_then(|e| e.get_password()) {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        keyring::Entry::new(self.0, account)
            .and_then(|e| e.set_password(value))
            .map_err(|e| e.to_string())
    }

    fn delete(&self, account: &str) {
        if let Ok(e) = keyring::Entry::new(self.0, account) {
            let _ = e.delete_credential();
        }
    }
}

#[derive(Debug, PartialEq)]
struct Split {
    generation: char,
    parts: usize,
    len: usize,
}

/// "tp-split:v1:<a|b>:<parts>:<length>"
fn parse_header(v: &str) -> Option<Split> {
    let mut fields = v.strip_prefix(HEADER)?.split(':');
    let generation = match fields.next()? {
        "a" => 'a',
        "b" => 'b',
        _ => return None,
    };
    let parts: usize = fields.next()?.parse().ok()?;
    let len: usize = fields.next()?.parse().ok()?;
    if fields.next().is_some() || parts == 0 || parts > MAX_PARTS {
        return None;
    }
    Some(Split {
        generation,
        parts,
        len,
    })
}

fn part_account(generation: char, i: usize) -> String {
    format!("{ACCOUNT}.{generation}{i}")
}

/// Saves, loads and deletes take turns within the app.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn my_turn() -> std::sync::MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Saves `value`, split into parts of at most `max_part` characters when it is longer,
/// and checks that it reads back the same (one more try, then an error).
pub fn save(store: &impl Store, value: &str, max_part: usize) -> Result<(), String> {
    let _turn = my_turn();
    for _ in 0..2 {
        write(store, value, max_part)?;
        if read(store).as_deref() == Some(value) {
            return Ok(());
        }
    }
    Err("the saved sign-in did not read back the same".into())
}

fn write(store: &impl Store, value: &str, max_part: usize) -> Result<(), String> {
    let old = store
        .get(ACCOUNT)
        .ok()
        .flatten()
        .and_then(|v| parse_header(&v));
    if value.chars().count() <= max_part && !value.starts_with(HEADER) {
        store.set(ACCOUNT, value)?;
    } else {
        let generation = match &old {
            Some(o) if o.generation == 'a' => 'b',
            _ => 'a',
        };
        let chars: Vec<char> = value.chars().collect();
        let parts: Vec<String> = chars
            .chunks(max_part.max(1))
            .map(|c| c.iter().collect())
            .collect();
        if parts.len() > MAX_PARTS {
            return Err("the sign-in is too large to keep".into());
        }
        for (i, part) in parts.iter().enumerate() {
            store.set(&part_account(generation, i + 1), part)?;
        }
        store.set(
            ACCOUNT,
            &format!("{HEADER}{generation}:{}:{}", parts.len(), value.len()),
        )?;
    }
    // The parts of the previous value are no longer referenced.
    if let Some(o) = old {
        for i in 1..=o.parts {
            store.delete(&part_account(o.generation, i));
        }
    }
    Ok(())
}

/// The saved value, or None if there is none or it is incomplete.
pub fn load(store: &impl Store) -> Option<String> {
    let _turn = my_turn();
    read(store)
}

fn read(store: &impl Store) -> Option<String> {
    let main = store.get(ACCOUNT).ok().flatten()?;
    let Some(split) = parse_header(&main) else {
        return Some(main);
    };
    let mut value = String::with_capacity(split.len);
    for i in 1..=split.parts {
        value.push_str(
            &store
                .get(&part_account(split.generation, i))
                .ok()
                .flatten()?,
        );
    }
    (value.len() == split.len).then_some(value)
}

/// Removes the value and every part, including leftovers of an interrupted update.
pub fn delete(store: &impl Store) {
    let _turn = my_turn();
    store.delete(ACCOUNT);
    for generation in GENERATIONS {
        for i in 1..=MAX_PARTS {
            store.delete(&part_account(generation, i));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// In-memory keychain; `fail` makes writes to that account fail.
    #[derive(Default)]
    struct Mem {
        items: RefCell<BTreeMap<String, String>>,
        fail: RefCell<Option<String>>,
    }

    impl Store for Mem {
        fn get(&self, account: &str) -> Result<Option<String>, String> {
            Ok(self.items.borrow().get(account).cloned())
        }
        fn set(&self, account: &str, value: &str) -> Result<(), String> {
            if self.fail.borrow().as_deref() == Some(account) {
                return Err("write failed".into());
            }
            self.items
                .borrow_mut()
                .insert(account.to_string(), value.to_string());
            Ok(())
        }
        fn delete(&self, account: &str) {
            self.items.borrow_mut().remove(account);
        }
    }

    impl Mem {
        fn accounts(&self) -> Vec<String> {
            self.items.borrow().keys().cloned().collect()
        }
    }

    const LONG: &str = r#"{"access_token":"0123456789abcdefghij","refresh_token":"klmnop"}"#;

    /// A keychain two threads share; every write takes a moment, so saves that do not take
    /// turns interleave.
    #[derive(Default)]
    struct Slow(std::sync::Mutex<BTreeMap<String, String>>);

    impl Store for Slow {
        fn get(&self, account: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(account).cloned())
        }
        fn set(&self, account: &str, value: &str) -> Result<(), String> {
            std::thread::sleep(std::time::Duration::from_millis(1));
            self.0
                .lock()
                .unwrap()
                .insert(account.to_string(), value.to_string());
            Ok(())
        }
        fn delete(&self, account: &str) {
            self.0.lock().unwrap().remove(account);
        }
    }

    #[test]
    fn two_saves_at_once_never_mix_two_sessions() {
        let store = Slow::default();
        let a = format!(r#"{{"refresh_token":"{}"}}"#, "a".repeat(60));
        let b = format!(r#"{{"refresh_token":"{}"}}"#, "b".repeat(60));
        for _ in 0..20 {
            std::thread::scope(|s| {
                s.spawn(|| save(&store, &a, 10).unwrap());
                s.spawn(|| save(&store, &b, 10).unwrap());
            });
            let got = load(&store).expect("a whole session");
            assert!(got == a || got == b, "mixed: {got}");
        }
    }

    #[test]
    fn short_values_stay_in_one_entry() {
        let m = Mem::default();
        save(&m, "{\"a\":1}", 100).unwrap();
        assert_eq!(m.accounts(), ["session"]);
        assert_eq!(load(&m).as_deref(), Some("{\"a\":1}"));
    }

    #[test]
    fn long_values_are_split_and_joined_again() {
        let m = Mem::default();
        save(&m, LONG, 10).unwrap();
        let parts = LONG.len().div_ceil(10);
        assert_eq!(m.accounts().len(), parts + 1);
        assert_eq!(
            m.get("session").unwrap().unwrap(),
            format!("tp-split:v1:a:{parts}:{}", LONG.len())
        );
        assert!(m.items.borrow().values().all(|v| v.chars().count() <= 30));
        assert_eq!(load(&m).as_deref(), Some(LONG));
    }

    #[test]
    fn each_update_uses_the_other_generation_and_drops_the_old_parts() {
        let m = Mem::default();
        save(&m, LONG, 10).unwrap();
        let renewed = LONG.replace("klmnop", "qrstuvwxyz-renewed");
        save(&m, &renewed, 10).unwrap();
        assert!(
            m.get("session")
                .unwrap()
                .unwrap()
                .starts_with("tp-split:v1:b:")
        );
        assert!(m.accounts().iter().all(|a| !a.starts_with("session.a")));
        assert_eq!(load(&m).as_deref(), Some(renewed.as_str()));
        save(&m, LONG, 10).unwrap();
        assert!(m.accounts().iter().all(|a| !a.starts_with("session.b")));
        assert_eq!(load(&m).as_deref(), Some(LONG));
    }

    #[test]
    fn an_interrupted_update_keeps_the_previous_session() {
        let m = Mem::default();
        save(&m, LONG, 10).unwrap();
        *m.fail.borrow_mut() = Some("session.b3".into());
        assert!(save(&m, &LONG.replace("klmnop", "zzzzzz"), 10).is_err());
        assert_eq!(load(&m).as_deref(), Some(LONG));
    }

    #[test]
    fn a_single_entry_from_older_versions_still_loads() {
        let m = Mem::default();
        m.set("session", LONG).unwrap();
        assert_eq!(load(&m).as_deref(), Some(LONG));
    }

    #[test]
    fn shrinking_back_to_one_entry_removes_the_parts() {
        let m = Mem::default();
        save(&m, LONG, 10).unwrap();
        save(&m, "{}", 10).unwrap();
        assert_eq!(m.accounts(), ["session"]);
        assert_eq!(load(&m).as_deref(), Some("{}"));
    }

    #[test]
    fn missing_or_damaged_parts_load_nothing() {
        let m = Mem::default();
        save(&m, LONG, 10).unwrap();
        m.delete("session.a2");
        assert_eq!(load(&m), None);
        save(&m, LONG, 10).unwrap();
        m.set("session.b1", "x").unwrap();
        assert_eq!(load(&m), None, "length check");
    }

    #[test]
    fn a_value_that_looks_like_a_header_is_split_not_misread() {
        let m = Mem::default();
        save(&m, "tp-split:v1:a:1:5", 100).unwrap();
        assert_eq!(load(&m).as_deref(), Some("tp-split:v1:a:1:5"));
    }

    #[test]
    fn delete_removes_every_part() {
        let m = Mem::default();
        save(&m, LONG, 10).unwrap();
        delete(&m);
        assert!(m.accounts().is_empty());
        assert_eq!(load(&m), None);
    }

    #[test]
    fn headers_are_parsed_strictly() {
        assert_eq!(
            parse_header("tp-split:v1:b:3:2500"),
            Some(Split {
                generation: 'b',
                parts: 3,
                len: 2500
            })
        );
        for bad in [
            "tp-split:v1:c:3:2500",
            "tp-split:v1:a:0:10",
            "tp-split:v1:a:17:10",
            "tp-split:v1:a:x:10",
            "tp-split:v1:a:3:10:extra",
            "tp-split:v2:a:3:10",
            "{\"access_token\":\"t\"}",
        ] {
            assert_eq!(parse_header(bad), None, "{bad}");
        }
    }

    /// The real Windows Credential Manager (CI runs this on Windows): a session longer
    /// than its 2560-byte limit is kept and read back.
    #[cfg(windows)]
    #[test]
    fn windows_credential_manager_keeps_a_long_session() {
        let store = Keychain("com.timepilot.desktop.test");
        let value = format!(
            "{{\"access_token\":\"{}\",\"refresh_token\":\"{}\"}}",
            "a".repeat(1800),
            "r".repeat(1400)
        );
        delete(&store);
        save(&store, &value, MAX_PART).unwrap();
        assert_eq!(load(&store).as_deref(), Some(value.as_str()));
        delete(&store);
        assert_eq!(load(&store), None);
    }
}
