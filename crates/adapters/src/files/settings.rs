//! The settings file, `settings.json`.

use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::PathBuf;
use std::time::Duration;
use vitals_core::alerts::RULES;
use vitals_core::ports::SettingsStore;
use vitals_core::settings::{Settings, Sort};

pub struct SettingsFile(pub PathBuf);

const SORTS: [(Sort, &str); 5] = [
    (Sort::Cpu, "cpu"),
    (Sort::Mem, "memory"),
    (Sort::Gpu, "gpu"),
    (Sort::Vram, "vram"),
    (Sort::Io, "io"),
];

const NAME: &str = "settings.json";
const DAMAGED: &str = "settings.damaged.json";

/// Why there is a file but no settings.
enum Problem {
    Damaged,
    Unreadable(io::Error),
}

impl SettingsFile {
    /// Anything missing gives the default. Also returns what to tell the user when the whole file
    /// was of no use.
    pub fn load(&self) -> (Settings, Option<String>) {
        let problem = match self.read() {
            Ok(s) => return (s.unwrap_or_default(), None),
            Err(Problem::Damaged) => match self.set_aside() {
                Ok(()) => format!("The file was damaged. It is kept as {DAMAGED}."),
                Err(_) => "The file was damaged.".into(),
            },
            Err(Problem::Unreadable(e)) => format!("The file can't be read: {e}"),
        };
        (Settings::default(), Some(problem))
    }

    /// `None` without a file.
    fn read(&self) -> Result<Option<Settings>, Problem> {
        let bytes = match fs::read(self.0.join(NAME)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other.map_err(Problem::Unreadable)?,
        };
        match serde_json::from_slice(&bytes) {
            Ok(v @ Value::Object(_)) => Ok(Some(from_json(&v))),
            _ => Err(Problem::Damaged),
        }
    }

    /// Keeps a damaged file from being overwritten, as someone may have edited it by hand.
    fn set_aside(&self) -> io::Result<()> {
        fs::rename(self.0.join(NAME), self.0.join(DAMAGED))
    }

    /// Held while saving, so that the window and the terminal version don't do it at once.
    fn lock(&self) -> io::Result<Option<File>> {
        let path = self.0.join("settings.lock");
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
        for _ in 0..20 {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                // Some network drives have no locks.
                Err(TryLockError::Error(_)) => return Ok(None),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        // It is tried again with the next reading.
        Err(io::ErrorKind::ResourceBusy.into())
    }
}

impl SettingsStore for SettingsFile {
    fn save(&self, s: &Settings, was: &Settings) -> io::Result<()> {
        let dir = &self.0;
        fs::create_dir_all(dir)?;
        let _lock = self.lock()?;
        let all = match self.read() {
            Ok(Some(theirs)) => s.onto(was, &theirs),
            Ok(None) => s.clone(),
            Err(Problem::Damaged) => {
                let _ = self.set_aside();
                s.clone()
            }
            Err(Problem::Unreadable(e)) => return Err(e),
        };
        // Written beside the real file and renamed, so a crash can't leave half a file.
        let temp = dir.join("settings.json.new");
        fs::write(&temp, format!("{:#}\n", to_json(&all)))?;
        fs::rename(temp, dir.join(NAME))
    }
}

fn from_json(v: &Value) -> Settings {
    let d = Settings::default();
    let flag = |k: &str, default: bool| v[k].as_bool().unwrap_or(default);
    let window = v["window"].as_array().and_then(|a| {
        let n: Vec<i32> =
            a.iter().filter_map(|x| i16::try_from(x.as_i64()?).ok()).map(i32::from).collect();
        let w: [i32; 4] = n.try_into().ok()?;
        (w[2] - w[0] >= 100 && w[3] - w[1] >= 40).then_some(w)
    });
    let mut limits = d.limits;
    for (info, l) in RULES.iter().zip(&mut limits.0) {
        let v = &v["alert_limits"][info.key];
        l.on = v["on"].as_bool().unwrap_or(l.on);
        l.at = v["at"].as_f64().map_or(l.at, |at| info.clamp(at));
    }
    Settings {
        window,
        maximized: flag("maximized", d.maximized),
        compact: flag("compact", d.compact),
        strip_at: serde_json::from_value::<[i16; 2]>(v["strip_at"].clone())
            .ok()
            .map(|p| p.map(i32::from)),
        interval_ms: v["interval_ms"]
            .as_u64()
            .filter(|ms| [500, 1000, 2000].contains(ms))
            .unwrap_or(d.interval_ms),
        sort: SORTS.iter().find(|(_, n)| v["sort"] == *n).map_or(d.sort, |s| s.0),
        pinned: flag("on_top", d.pinned),
        token_stats: flag("token_stats", d.token_stats),
        alerts: flag("alerts", d.alerts),
        limits,
        close_to_tray: flag("close_to_tray", d.close_to_tray),
        tray_hint_shown: flag("tray_hint_shown", d.tray_hint_shown),
        icons: v["terminal_icons"].as_bool(),
        updates: flag("look_for_updates", d.updates),
    }
}

fn to_json(s: &Settings) -> Value {
    let limits: serde_json::Map<String, Value> = RULES
        .iter()
        .zip(s.limits.0)
        .map(|(info, l)| (info.key.into(), json!({ "on": l.on, "at": l.at })))
        .collect();
    json!({
        "window": s.window,
        "maximized": s.maximized,
        "compact": s.compact,
        "strip_at": s.strip_at,
        "interval_ms": s.interval_ms,
        "sort": SORTS.iter().find(|x| x.0 == s.sort).map(|x| x.1),
        "on_top": s.pinned,
        "token_stats": s.token_stats,
        "alerts": s.alerts,
        "alert_limits": limits,
        "close_to_tray": s.close_to_tray,
        "tray_hint_shown": s.tray_hint_shown,
        "terminal_icons": s.icons,
        "look_for_updates": s.updates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::testing::Dir;
    use vitals_core::alerts::Limits;

    #[test]
    fn survives_a_round_trip_and_bad_files() {
        let dir = std::env::temp_dir().join(format!("vitals-test-settings-{}", std::process::id()));
        let file = SettingsFile(dir.clone());
        assert_eq!(file.load(), (Settings::default(), None));
        let mut limits = Limits::default();
        limits.0[1].on = true;
        limits.0[4].at = 2.5;
        let s = Settings {
            limits,
            window: Some([-1200, 40, -300, 740]),
            maximized: true,
            compact: true,
            strip_at: Some([-50, 1200]),
            interval_ms: 2000,
            sort: Sort::Io,
            pinned: true,
            token_stats: false,
            alerts: false,
            close_to_tray: false,
            tray_hint_shown: true,
            icons: Some(true),
            updates: true,
        };
        file.save(&s, &Settings::default()).unwrap();
        assert_eq!(file.load(), (s, None));
        for bad in ["{ not json", "", "[]"] {
            fs::write(dir.join(NAME), bad).unwrap();
            let (settings, problem) = file.load();
            assert_eq!(settings, Settings::default());
            assert!(problem.is_some_and(|p| p.contains(DAMAGED)));
            assert_eq!(fs::read_to_string(dir.join(DAMAGED)).unwrap(), bad);
        }
        let odd = json!({"interval_ms": 1, "window": [0, 0, 5, 5], "sort": "x", "alerts": "yes",
            "alert_limits": {"commit": 5, "ram": {"on": 1, "at": "x"}}});
        assert_eq!(from_json(&odd), Settings::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn two_copies_keep_each_others_changes() {
        let d = Dir::new("settings-two");
        let file = SettingsFile(d.0.clone());
        let start = Settings::default();
        // The terminal version started first and knows nothing of what the window does.
        let mut window = start.clone();
        window.alerts = false;
        window.interval_ms = 2000;
        window.limits.0[1].at = 77.0;
        file.save(&window, &start).unwrap();
        let mut terminal = start.clone();
        terminal.sort = Sort::Mem;
        terminal.limits.0[2].on ^= true;
        file.save(&terminal, &start).unwrap();
        let both = file.load().0;
        assert_eq!((both.alerts, both.interval_ms, both.sort), (false, 2000, Sort::Mem));
        assert_eq!(both.limits.0[1], window.limits.0[1]);
        assert_eq!(both.limits.0[2], terminal.limits.0[2]);
        // The same setting changed in both: the later one counts.
        let before = terminal.clone();
        terminal.interval_ms = 500;
        file.save(&terminal, &before).unwrap();
        assert_eq!(file.load().0.interval_ms, 500);
        // Someone deleted the file meanwhile.
        fs::remove_file(d.0.join(NAME)).unwrap();
        file.save(&window, &window).unwrap();
        assert_eq!(file.load().0, window);
        // Only while the other one is saving.
        let lock = file.lock().unwrap();
        assert!(file.save(&terminal, &window).is_err());
        drop(lock);
        file.save(&terminal, &window).unwrap();
    }
}
