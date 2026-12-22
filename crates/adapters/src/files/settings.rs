//! The settings file, `settings.json`.

use serde_json::{Value, json};
use std::path::PathBuf;
use vitals_core::alerts::RULES;
use vitals_core::ports::SettingsStore;
use vitals_core::settings::{Settings, Sort};

pub struct SettingsFile(pub PathBuf);

const SORTS: [(Sort, &str); 4] =
    [(Sort::Cpu, "cpu"), (Sort::Mem, "memory"), (Sort::Gpu, "gpu"), (Sort::Vram, "vram")];

impl SettingsStore for SettingsFile {
    fn load(&self) -> Settings {
        let text = std::fs::read_to_string(self.0.join("settings.json")).unwrap_or_default();
        from_json(&serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    fn save(&self, s: &Settings) -> std::io::Result<()> {
        let dir = &self.0;
        std::fs::create_dir_all(dir)?;
        // Written beside the real file and renamed, so a crash can't leave half a file.
        let temp = dir.join("settings.json.new");
        std::fs::write(&temp, format!("{:#}\n", to_json(s)))?;
        std::fs::rename(temp, dir.join("settings.json"))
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vitals_core::alerts::Limits;

    #[test]
    fn survives_a_round_trip_and_bad_files() {
        let dir = std::env::temp_dir().join(format!("vitals-test-settings-{}", std::process::id()));
        let file = SettingsFile(dir.clone());
        assert_eq!(file.load(), Settings::default());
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
            icons: Some(true),
        };
        file.save(&s).unwrap();
        assert_eq!(file.load(), s);
        std::fs::write(dir.join("settings.json"), "{ not json").unwrap();
        assert_eq!(file.load(), Settings::default());
        let odd = json!({"interval_ms": 1, "window": [0, 0, 5, 5], "sort": "x", "alerts": "yes",
            "alert_limits": {"commit": 5, "ram": {"on": 1, "at": "x"}}});
        assert_eq!(from_json(&odd), Settings::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
