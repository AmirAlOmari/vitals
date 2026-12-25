//! Everything a running Vitals knows, whichever user interface shows it.
//!
//! A user interface owns one [`Session`], hands it every reading, draws what it holds, and calls its
//! methods when the user wants something.
//!
//! PERF: in a purist model a user interface would get view models made for it. Here it reads the
//! [`Snapshot`] and [`lm::State`] as they are. Copying every process and request once a second would
//! only end up with the same data twice.

use crate::alerts::{self, Alert, PastAlert, RULES, Readings, Rule, Watcher};
use crate::format::{pct, ratio};
use crate::insight::Tone;
use crate::lm;
use crate::metrics;
use crate::model::{Part, Proc, Snapshot, Temp};
use crate::ports::*;
use crate::sampler::Control;
use crate::settings::{Settings, Sort};
use crate::timeline::{Chart, Detail, Range, Timeline};
use crate::updates::Updates;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub struct Session {
    pub control: Arc<Control>,
    pub models: Arc<dyn ModelServer>,
    pub time: Rc<dyn LocalTime>,
    pub words: Words,
    pub lm: lm::State,
    pub snap: Snapshot,
    pub charts: Timeline,
    /// The highest temperature of each part since the start.
    pub hottest: HashMap<String, f32>,
    /// Bytes received and sent since the start.
    pub net_total: (f64, f64),
    pub settings: Settings,
    /// What the settings file holds now.
    saved: Settings,
    store: Box<dyn SettingsStore>,
    watcher: Watcher,
    /// Oldest first.
    pub past_alerts: Vec<PastAlert>,
    /// How many of those the user hasn't seen in the list. Only counts since the start.
    pub new_alerts: usize,
    alert_log: Box<dyn AlertLog>,
    updates: Updates,
    /// What the names in the process list have to contain, while the user looks for something.
    pub find: Option<String>,
    /// To be told with the next reading.
    settings_problem: Option<String>,
    last_sample: Instant,
    started: Instant,
}

/// What a session is made of.
pub struct Parts {
    pub control: Arc<Control>,
    pub models: Arc<dyn ModelServer>,
    pub settings: Settings,
    /// Why some of them aren't the user's own, if so.
    pub settings_problem: Option<String>,
    pub store: Box<dyn SettingsStore>,
    pub history: Box<dyn HistoryLog>,
    pub alerts: Box<dyn AlertLog>,
    pub releases: Arc<dyn Releases>,
    pub time: Rc<dyn LocalTime>,
    pub words: Words,
}

impl Session {
    pub fn new(p: Parts) -> Self {
        Self {
            control: p.control,
            models: p.models,
            time: p.time,
            words: p.words,
            lm: Default::default(),
            snap: Default::default(),
            charts: Timeline::new(p.history, p.words.commit),
            hottest: HashMap::new(),
            net_total: (0.0, 0.0),
            saved: p.settings.clone(),
            settings: p.settings,
            store: p.store,
            watcher: Watcher::default(),
            past_alerts: p.alerts.load(),
            new_alerts: 0,
            alert_log: p.alerts,
            updates: Updates::new(p.releases, crate::VERSION),
            find: None,
            settings_problem: p.settings_problem,
            last_sample: Instant::now(),
            started: Instant::now(),
        }
    }

    /// Takes in a new reading, and returns what the user should be told about.
    pub fn on_sample(&mut self, s: Snapshot) -> Vec<Alert> {
        let dt = self.last_sample.elapsed().as_secs_f64();
        self.last_sample = Instant::now();
        let (down, up) = s.nets.iter().fold((0.0, 0.0), |a, n| (a.0 + n.down, a.1 + n.up));
        self.net_total.0 += down * dt;
        self.net_total.1 += up * dt;
        for t in &s.temps {
            let top = self.hottest.entry(t.name.clone()).or_insert(t.celsius);
            *top = top.max(t.celsius);
        }
        self.snap = s;
        self.refresh_models();
        let usage = self.snap.procs.iter().any(is_lm_studio).then(|| self.lm_usage());
        self.charts.push(&self.snap, &self.lm, usage.as_ref());
        self.save_settings();
        self.updates.check(self.settings.updates);
        let alerts = self.alerts();
        self.remember(&alerts);
        let problem = self.settings_problem.take().map(|body| Alert {
            title: "Settings were reset".into(),
            body,
            chart: None,
            key: None,
        });
        problem.into_iter().chain(alerts).collect()
    }

    fn remember(&mut self, alerts: &[Alert]) {
        for alert in alerts {
            let past = PastAlert { at: self.charts.latest(), alert: alert.clone() };
            // If the drive is full, it is at least in the list until Vitals ends.
            let _ = self.alert_log.append(&past);
            self.past_alerts.push(past);
        }
        self.new_alerts += alerts.len();
        let extra = self.past_alerts.len().saturating_sub(alerts::KEEP);
        self.past_alerts.drain(..extra);
    }

    /// Looks at the language models again. Also happens with every reading.
    pub fn refresh_models(&mut self) {
        self.lm = self.models.state().lock().unwrap().clone();
    }

    fn alerts(&mut self) -> Vec<Alert> {
        if !self.settings.alerts {
            // Turning alerts back on starts afresh.
            self.watcher = Watcher::default();
            return Vec::new();
        }
        let s = &self.snap;
        let top = s.procs.iter().max_by_key(|p| p.mem);
        let busiest = s.procs.iter().max_by(|a, b| a.cpu.total_cmp(&b.cpu));
        let readings = Readings {
            cpu: s.cpu,
            top_cpu: busiest.map(|p| (p.name.clone(), p.cpu)).unwrap_or_default(),
            mem_used: s.mem_used,
            mem_total: s.mem_total,
            commit: s.commit,
            commit_limit: s.commit_limit,
            top_memory: top.map(|p| (p.name.clone(), p.mem)).unwrap_or_default(),
            vram_used: s.gpu.as_ref().map_or(0, |g| g.vram_used),
            vram_total: s.gpu.as_ref().map_or(0, |g| g.vram_total),
            spilled: self.lm_usage().shared_gpu,
            temps: s.temps.clone(),
            volumes: s.volumes.iter().map(|v| (v.name.clone(), v.free, v.total)).collect(),
        };
        let now = self.started.elapsed().as_secs_f64();
        self.watcher.check(now, &readings, &self.settings.limits)
    }

    pub fn save_settings(&mut self) {
        if self.settings != self.saved && self.store.save(&self.settings, &self.saved).is_ok() {
            self.saved = self.settings.clone();
        }
    }

    /// Writes what isn't on disk yet. For the very end.
    pub fn finish(&mut self) {
        self.save_settings();
        self.charts.finish();
    }

    /// Seconds since the start.
    pub fn age(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    // ---- what the user can change ----

    pub fn interval(&self) -> u64 {
        self.control.interval_ms.load(Ordering::Relaxed)
    }

    pub fn set_interval(&mut self, ms: u64) {
        self.settings.interval_ms = ms;
        self.control.interval_ms.store(ms, Ordering::Relaxed);
        self.control.wake();
    }

    pub fn paused(&self) -> bool {
        self.control.paused.load(Ordering::Relaxed)
    }

    pub fn toggle_pause(&mut self) {
        self.control.paused.fetch_xor(true, Ordering::Relaxed);
        self.last_sample = Instant::now();
        self.control.wake();
    }

    pub fn token_stats(&self) -> bool {
        self.control.token_stats.load(Ordering::Relaxed)
    }

    pub fn toggle_token_stats(&mut self) {
        self.settings.token_stats = !self.control.token_stats.fetch_xor(true, Ordering::Relaxed);
    }

    /// The alert rules that make sense here, as positions in [`RULES`].
    pub fn rules(&self) -> Vec<usize> {
        let fits = |i: &usize| match RULES[*i].rule {
            // Not for parts that don't say how warm they are.
            Rule::Heat(part) => self.snap.temps.iter().any(|t| t.part == part),
            _ => true,
        };
        (0..RULES.len()).filter(fits).collect()
    }

    pub fn rule_title(&self, rule: usize) -> &'static str {
        match RULES[rule].rule {
            Rule::Commit => self.words.commit_over,
            _ => RULES[rule].title,
        }
    }

    /// Moves a limit by whole steps, and onto one after an odd typed value.
    pub fn nudge_limit(&mut self, rule: usize, by: f64) {
        let (info, l) = (&RULES[rule], &mut self.settings.limits.0[rule]);
        let steps = l.at / info.step;
        let next = if by > 0.0 { (steps + 0.01).floor() } else { (steps - 0.01).ceil() };
        l.at = info.clamp((next + by) * info.step);
    }

    /// Unloads `instance`, or loads the model if there is none. `done` runs on another thread.
    pub fn change_model(
        &mut self,
        key: String,
        instance: Option<String>,
        done: impl FnOnce() + Send + 'static,
    ) {
        // Shown at once, before the thread gets going.
        self.lm.action = Some((key.clone(), instance.is_none()));
        let models = self.models.clone();
        models.state().lock().unwrap().action = self.lm.action.clone();
        std::thread::spawn(move || {
            let load = instance.is_none();
            let target = instance.unwrap_or_else(|| key.clone());
            models.change(key, &target, load);
            done();
        });
    }

    /// Shows the time around a past alert, with what it was about in its chart. Returns what was busy
    /// then, if that is known.
    pub fn look_at(&mut self, alert: &PastAlert) -> Option<Detail> {
        self.charts.look_at(alert.at);
        let chart = alert.alert.chart?;
        match &alert.alert.key {
            Some(key) if self.charts.has(key) => self.charts.show(chart, key),
            // Better the usual lines than a number that has nothing to do with it.
            _ => self.charts.reset(chart),
        }
        let back = self.charts.back_of(alert.at, self.interval())?;
        self.charts.explain(chart, back)
    }

    /// Why the list of past alerts is empty.
    pub fn no_alerts(&self) -> &'static str {
        if self.settings.alerts {
            "No alerts so far. Set their limits in the settings."
        } else {
            "Alerts are off. Turn them on in the settings."
        }
    }

    /// What alerted around a slot from the right edge of a chart.
    pub fn alerts_at(&self, chart: Chart, back: usize) -> Vec<&str> {
        // Their marks are wider than a slot, and pointing at one has to be enough.
        let near = self.charts.slots() / 60;
        let mut alerts: Vec<&str> = self
            .alerts_in(chart)
            .into_iter()
            .filter(|a| a.0.abs_diff(back) <= near)
            .map(|a| a.1)
            .collect();
        alerts.dedup();
        alerts
    }

    /// The version that could be downloaded, if the user wants to know and there is a newer one.
    pub fn newer_version(&self) -> Option<String> {
        self.updates.newer().filter(|_| self.settings.updates)
    }

    /// What the switch for looking for new versions says about itself.
    pub fn updates_note(&self) -> &'static str {
        "Asks GitHub at the start and once a day. Sends nothing else."
    }

    // ---- what there is to see ----

    /// The alerts that belong to a chart and to the time it shows, as slots from the right edge.
    pub fn alerts_in(&self, chart: Chart) -> Vec<(usize, &str)> {
        let shown = self.charts.picked(chart).map(|m| m.key.as_str());
        let fits = |a: &&PastAlert| {
            a.alert.chart == Some(chart)
                || chart == Chart::Temps && shown.is_some() && a.alert.key.as_deref() == shown
        };
        let place = |a: &'_ PastAlert| self.charts.back_of(a.at, self.interval());
        let all = self.past_alerts.iter().filter(fits);
        all.filter_map(|a| Some((place(a)?, a.alert.title.as_str()))).collect()
    }

    /// LM Studio's processes, summed.
    pub fn lm_usage(&self) -> Proc {
        let mut out = Proc::default();
        for p in &self.snap.procs {
            if is_lm_studio(p) {
                out.cpu += p.cpu;
                out.vram += p.vram;
                out.shared_gpu += p.shared_gpu;
                out.working_set += p.working_set;
            }
        }
        out
    }

    pub fn cpu_temp(&self) -> Option<&Temp> {
        self.snap.temps.iter().find(|t| t.part == Part::Cpu)
    }

    pub fn gpu_temp(&self) -> Option<&Temp> {
        self.snap.temps.iter().find(|t| t.part == Part::Gpu)
    }

    /// The highest temperature of a part, in the time the charts show, if it was known then.
    pub fn highest_temp(&self, t: &Temp) -> Option<f32> {
        let highest = match self.charts.range {
            Range::Live => self.hottest.get(&t.name).copied(),
            _ => self.charts.highest_of(&metrics::temp_key(&t.name)),
        };
        if self.charts.zoomed() {
            return highest;
        }
        Some(highest.unwrap_or(t.celsius).max(t.celsius))
    }

    /// What the highest temperatures and the limits mean.
    pub fn temps_note(&self) -> &'static str {
        match self.charts.range {
            _ if self.charts.zoomed() => {
                "Highest in the time shown. Limit is where the maker warns."
            }
            Range::Live => "Highest since Vitals started. Limit is where the maker warns.",
            Range::Hour => "Highest in the last hour. Limit is where the maker warns.",
            Range::Day => "Highest in the last 24 hours. Limit is where the maker warns.",
            Range::Week => "Highest in the last 7 days. Limit is where the maker warns.",
            Range::Month => "Highest in the last 30 days. Limit is where the maker warns.",
            Range::Year => "Highest in the last year. Limit is where the maker warns.",
        }
    }

    /// All programs in the chosen order, or those the user looks for.
    pub fn sorted_procs(&self) -> Vec<&Proc> {
        let value = |p: &Proc| match self.settings.sort {
            Sort::Cpu => p.cpu as f64,
            Sort::Mem => p.mem as f64,
            Sort::Gpu => p.gpu as f64,
            Sort::Vram => p.vram as f64,
            Sort::Io => p.io as f64,
        };
        let find = self.find.as_ref().map(|f| f.trim().to_lowercase()).unwrap_or_default();
        let fits = |p: &&Proc| find.is_empty() || p.name.to_lowercase().contains(&find);
        let mut procs: Vec<&Proc> = self.snap.procs.iter().filter(fits).collect();
        procs.sort_by(|a, b| value(b).total_cmp(&value(a)).then(b.mem.cmp(&a.mem)));
        procs
    }

    /// Why a card deserves a look right now.
    pub fn warning(&self, chart: Chart) -> Option<(Tone, &'static str)> {
        let s = &self.snap;
        let text = match chart {
            Chart::Mem if pct(s.mem_used, s.mem_total) >= 90.0 => "Nearly full",
            // Programs fail to allocate once commit hits its limit, even with RAM to spare.
            Chart::Mem if pct(s.commit, s.commit_limit) >= 95.0 => self.words.commit_full,
            Chart::Gpu => match s.gpu.as_ref()? {
                g if g.temp >= 85 => return Some((Tone::Bad, "Hot")),
                g => g.limited_by?,
            },
            Chart::Vram => {
                let g = s.gpu.as_ref()?;
                (pct(g.vram_used, g.vram_total) >= 95.0).then_some("Nearly full")?
            }
            Chart::Disk if s.volumes.iter().any(|v| ratio(v.free, v.total) < 0.05) => "Low space",
            _ => return None,
        };
        Some((Tone::Warn, text))
    }
}

fn is_lm_studio(p: &Proc) -> bool {
    matches!(p.name.as_str(), "LM Studio" | "lm-studio" | "llmster" | "llama-server" | "lms")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{Grain, NamedCauses, Row};
    use crate::model::{Net, Volume};
    use std::io;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Models(Mutex<lm::State>);
    impl ModelServer for Models {
        fn state(&self) -> &Mutex<lm::State> {
            &self.0
        }
        fn change(&self, _: String, _: &str, _: bool) {
            self.0.lock().unwrap().action = None;
        }
    }
    struct Nothing;
    impl HistoryReader for Nothing {
        fn read(&self, _: Grain, _: u32, _: u32, _: &mut dyn FnMut(Item)) {}
    }
    impl HistoryLog for Nothing {
        fn names(&self) -> Vec<String> {
            Vec::new()
        }
        fn append(
            &mut self,
            _: Grain,
            _: &[Row],
            _: &[String],
            _: &[String],
            _: u32,
        ) -> io::Result<()> {
            Ok(())
        }
        fn causes(&self, _: Grain, _: u32) -> Option<NamedCauses> {
            None
        }
        fn reader(&self) -> Box<dyn HistoryReader> {
            Box::new(Nothing)
        }
    }
    struct Saved(Rc<std::cell::Cell<u32>>);
    impl SettingsStore for Saved {
        fn save(&self, _: &Settings, _: &Settings) -> io::Result<()> {
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }
    impl AlertLog for Nothing {
        fn load(&self) -> Vec<PastAlert> {
            Vec::new()
        }
        fn append(&self, _: &PastAlert) -> io::Result<()> {
            Err(io::ErrorKind::StorageFull.into())
        }
    }
    impl Releases for Nothing {
        fn latest(&self) -> Option<String> {
            None
        }
    }
    impl LocalTime for Nothing {
        fn clock(&self, _: f64, _: bool) -> String {
            "noon".into()
        }
        fn weekday(&self, _: f64) -> String {
            "Tue 22".into()
        }
        fn date(&self, _: f64) -> String {
            "22 Dec".into()
        }
    }

    fn session() -> (Session, Rc<std::cell::Cell<u32>>) {
        let saves = Rc::<std::cell::Cell<u32>>::default();
        let settings = Settings::default();
        let words =
            Words { start_at_login: "", commit: "", commit_full: "full", commit_over: "over" };
        let s = Session::new(Parts {
            control: Control::new(&settings),
            models: Arc::new(Models::default()),
            settings,
            settings_problem: None,
            store: Box::new(Saved(saves.clone())),
            history: Box::new(Nothing),
            alerts: Box::new(Nothing),
            releases: Arc::new(Nothing),
            time: Rc::new(Nothing),
            words,
        });
        (s, saves)
    }

    fn proc(name: &str, cpu: f32, mem: u64) -> Proc {
        Proc { name: name.into(), cpu, mem, vram: mem / 2, ..Default::default() }
    }

    #[test]
    fn keeps_what_any_user_interface_shows() {
        let (mut s, saves) = session();
        let heat = |celsius| Temp { name: "CPU".into(), part: Part::Cpu, celsius, limit: None };
        for t in [60.0, 80.0, 70.0] {
            s.on_sample(Snapshot {
                procs: vec![proc("a", 1.0, 9), proc("lms", 5.0, 2), proc("llama-server", 0.0, 4)],
                temps: vec![heat(t)],
                nets: vec![Net { down: 1000.0, ..Default::default() }],
                volumes: vec![Volume { name: "/".into(), total: 100, free: 4 }],
                ..Default::default()
            });
        }
        assert_eq!(s.cpu_temp().map(|t| (t.celsius, s.highest_temp(t))), Some((70.0, Some(80.0))));
        assert_eq!(s.lm_usage().vram, 3);
        assert!(s.net_total.0 > 0.0);
        assert_eq!(s.warning(Chart::Disk), Some((Tone::Warn, "Low space")));
        assert_eq!(s.warning(Chart::Vram), None);
        assert_eq!(s.sorted_procs()[0].name, "lms");
        s.settings.sort = Sort::Mem;
        assert_eq!(s.sorted_procs()[0].name, "a");
        s.find = Some(" LL ".into());
        assert_eq!(
            s.sorted_procs().iter().map(|p| &p.name[..]).collect::<Vec<_>>(),
            ["llama-server"]
        );
        s.find = Some(String::new());
        assert_eq!(s.sorted_procs().len(), 3, "nothing typed yet");
        assert_eq!(saves.get(), 0, "nothing changed yet");
        s.on_sample(Snapshot::default());
        s.on_sample(Snapshot::default());
        assert_eq!(saves.get(), 1, "saved once, with the next reading");
    }

    #[test]
    fn past_alerts_are_kept_and_can_be_looked_at() {
        let (mut s, _) = session();
        let alert = |chart, key: Option<&str>| Alert {
            title: "Hot".into(),
            body: String::new(),
            chart,
            key: key.map(String::from),
        };
        let heat = Temp { name: "SSD".into(), celsius: 50.0, ..Default::default() };
        s.on_sample(Snapshot { temps: vec![heat], ..Default::default() });
        s.remember(&[alert(Some(Chart::Disk), Some("temp/SSD")), alert(Some(Chart::Cpu), None)]);
        assert_eq!((s.past_alerts.len(), s.new_alerts), (2, 2), "even if it can't be saved");
        s.on_sample(Snapshot::default());
        assert_eq!(s.alerts_in(Chart::Disk), [(1, "Hot")], "at the reading that caused it");
        assert_eq!(s.alerts_at(Chart::Disk, 0), ["Hot"], "close enough");
        (0..5).for_each(|_| _ = s.on_sample(Snapshot::default()));
        assert_eq!(s.alerts_at(Chart::Disk, 6), ["Hot"]);
        assert!(s.alerts_at(Chart::Disk, 0).is_empty());
        assert!(s.alerts_in(Chart::Net).is_empty());
        s.charts.show(Chart::Temps, "temp/SSD");
        assert_eq!(s.alerts_in(Chart::Temps).len(), 1, "wherever that number is shown");

        let past = s.past_alerts[0].clone();
        s.look_at(&past);
        assert!(s.charts.zoomed() && s.charts.range != Range::Live);
        assert_eq!(s.charts.picked(Chart::Disk).map(|m| m.key.as_str()), Some("temp/SSD"));
        assert_eq!(s.alerts_in(Chart::Disk).len(), 1, "it is on screen");

        s.charts.unzoom();
        assert_eq!(s.charts.range, Range::Live, "back to where it was");
        let gone = PastAlert { at: past.at, alert: alert(Some(Chart::Disk), Some("temp/Gone")) };
        s.look_at(&gone);
        assert!(s.charts.picked(Chart::Disk).is_none(), "not the number from before");

        s.remember(&vec![alert(None, None); 2 * alerts::KEEP]);
        assert_eq!(s.past_alerts.len(), alerts::KEEP);
    }

    #[test]
    fn limits_move_in_whole_steps() {
        let (mut s, _) = session();
        let ram = 1;
        s.settings.limits.0[ram].at = 90.4;
        s.nudge_limit(ram, 1.0);
        assert_eq!(s.settings.limits.0[ram].at, 91.0);
        s.nudge_limit(ram, -1.0);
        assert_eq!(s.settings.limits.0[ram].at, 90.0);
        (0..20).for_each(|_| s.nudge_limit(ram, 1.0));
        assert_eq!(s.settings.limits.0[ram].at, RULES[ram].max);
        assert!(s.rules().iter().all(|i| !matches!(RULES[*i].rule, Rule::Heat(_))));
        assert_eq!(s.rule_title(0), "over");
    }
}
