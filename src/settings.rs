//! Choices that survive a restart, kept in `%LOCALAPPDATA%\Vitals\settings.json`.

use crate::alerts::{Limits, RULES};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Where Vitals keeps its files. `VITALS_DATA_DIR` moves them, which also lets a second copy run.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("VITALS_DATA_DIR").filter(|d| !d.is_empty()) {
        return dir.into();
    }
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Vitals")
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    Cpu,
    Mem,
    Gpu,
    Vram,
}

const SORTS: [(Sort, &str); 4] =
    [(Sort::Cpu, "cpu"), (Sort::Mem, "memory"), (Sort::Gpu, "gpu"), (Sort::Vram, "vram")];

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    /// Left, top, right and bottom of the window when it isn't maximized, in screen pixels.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    /// Whether the compact strip is open, and its top left corner in screen pixels.
    pub compact: bool,
    pub strip_at: Option<[i32; 2]>,
    pub interval_ms: u64,
    pub sort: Sort,
    pub pinned: bool,
    pub token_stats: bool,
    pub alerts: bool,
    pub limits: Limits,
    pub close_to_tray: bool,
    /// Whether the user has been told that closing keeps Vitals in the tray.
    pub tray_hint_shown: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window: None,
            maximized: false,
            compact: false,
            strip_at: None,
            interval_ms: 1000,
            sort: Sort::Cpu,
            pinned: false,
            token_stats: true,
            alerts: true,
            limits: Limits::default(),
            close_to_tray: true,
            tray_hint_shown: false,
        }
    }
}

impl Settings {
    /// A missing or damaged file gives the defaults, never an error.
    pub fn load(dir: &Path) -> Self {
        let text = std::fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
        Self::from_json(&serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        // Written beside the real file and renamed, so a crash can't leave half a file.
        let temp = dir.join("settings.json.new");
        std::fs::write(&temp, format!("{:#}\n", self.to_json()))?;
        std::fs::rename(temp, dir.join("settings.json"))
    }

    fn from_json(v: &Value) -> Self {
        let d = Self::default();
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
        Self {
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
        }
    }

    fn to_json(&self) -> Value {
        let limits: serde_json::Map<String, Value> = RULES
            .iter()
            .zip(self.limits.0)
            .map(|(info, l)| (info.key.into(), json!({ "on": l.on, "at": l.at })))
            .collect();
        json!({
            "window": self.window,
            "maximized": self.maximized,
            "compact": self.compact,
            "strip_at": self.strip_at,
            "interval_ms": self.interval_ms,
            "sort": SORTS.iter().find(|s| s.0 == self.sort).map(|s| s.1),
            "on_top": self.pinned,
            "token_stats": self.token_stats,
            "alerts": self.alerts,
            "alert_limits": limits,
            "close_to_tray": self.close_to_tray,
            "tray_hint_shown": self.tray_hint_shown,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_and_bad_files() {
        let dir = std::env::temp_dir().join(format!("vitals-test-settings-{}", std::process::id()));
        assert_eq!(Settings::load(&dir), Settings::default());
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
            sort: Sort::Vram,
            pinned: true,
            token_stats: false,
            alerts: false,
            close_to_tray: false,
            tray_hint_shown: true,
        };
        s.save(&dir).unwrap();
        assert_eq!(Settings::load(&dir), s);
        std::fs::write(dir.join("settings.json"), "{ not json").unwrap();
        assert_eq!(Settings::load(&dir), Settings::default());
        let odd = json!({"interval_ms": 1, "window": [0, 0, 5, 5], "sort": "x", "alerts": "yes",
            "alert_limits": {"commit": 5, "ram": {"on": 1, "at": "x"}}});
        assert_eq!(Settings::from_json(&odd), Settings::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
