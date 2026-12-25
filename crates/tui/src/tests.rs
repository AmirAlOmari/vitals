//! Draws the whole program with made-up readings, at any size.

use crate::app::{App, Tab, Target};
use crate::overlay::Overlay;
use crate::view;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::*;
use std::io;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use vitals_core::alerts::{Alert, PastAlert};
use vitals_core::history::{Grain, NamedCauses, Row};
use vitals_core::lm::{self, Link, Phase};
use vitals_core::model::*;
use vitals_core::ports::*;
use vitals_core::requests::Request;
use vitals_core::sampler::Control;
use vitals_core::session::{Parts, Session};
use vitals_core::settings::{Settings, Sort};
use vitals_core::timeline::Chart;

struct Fake;
impl HistoryReader for Fake {
    fn read(&self, _: Grain, _: u32, _: u32, _: &mut dyn FnMut(Item)) {}
}
impl HistoryLog for Fake {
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
        Box::new(Fake)
    }
}
impl AlertLog for Fake {
    fn load(&self) -> Vec<PastAlert> {
        let alert = |ago: f64, title: &str, key: &str| PastAlert {
            at: vitals_core::now() - ago,
            alert: Alert {
                title: title.into(),
                body: "It is quite a story, too long for one line of a usual terminal.".into(),
                chart: Some(Chart::Disk),
                key: Some(key.into()),
            },
        };
        vec![
            alert(9e6, "Long ago", "free/C:"),
            alert(90_000.0, "A drive is hot", "temp/Drive with a very long name indeed"),
        ]
    }
    fn append(&self, _: &PastAlert) -> io::Result<()> {
        Ok(())
    }
}
impl Releases for Fake {
    fn latest(&self) -> Option<String> {
        None
    }
}
impl SettingsStore for Fake {
    fn save(&self, _: &Settings, _: &Settings) -> io::Result<()> {
        Ok(())
    }
}
impl LocalTime for Fake {
    fn clock(&self, _: f64, seconds: bool) -> String {
        if seconds { "11:59:59 PM" } else { "11:59 PM" }.into()
    }
    fn weekday(&self, _: f64) -> String {
        "Wed 30".into()
    }
    fn date(&self, _: f64) -> String {
        "30 Sep".into()
    }
}
impl Autostart for Fake {
    fn enabled(&self) -> bool {
        false
    }
    fn set(&self, _: bool) {}
}
impl ExtraSensors for Fake {
    fn state(&self) -> Extra {
        Extra::Off(None)
    }
    fn set(&self, _: bool) {}
}
impl Guests for Fake {
    fn is_host_process(&self, name: &str) -> bool {
        name == "vmmemWSL"
    }
    fn watch(&self, _: usize) -> Box<dyn GuestWatch> {
        Box::new(Fake)
    }
}
impl GuestWatch for Fake {
    fn latest(&self) -> GuestReading {
        let cargo =
            LinuxProc { name: "cargo".into(), count: 3, mem: 5 << 30, ..Default::default() };
        let guests =
            LinuxGuests { total: 30 << 30, programs: 9 << 30, cache: 8 << 30, procs: vec![cargo] };
        Some(Ok(guests))
    }
}

/// Remembers what it was asked to do.
#[derive(Default)]
struct Models(Mutex<lm::State>, Mutex<Vec<(String, bool)>>);
impl ModelServer for Models {
    fn state(&self) -> &Mutex<lm::State> {
        &self.0
    }
    fn change(&self, _: String, target: &str, load: bool) {
        self.1.lock().unwrap().push((target.into(), load));
        self.0.lock().unwrap().action = None;
    }
}

fn models() -> lm::State {
    let entry = |key: &str, instances: &[&str]| lm::Entry {
        key: key.into(),
        name: format!("The {key}"),
        quant: "Q4".into(),
        size: 9 << 30,
        instances: instances.iter().map(|s| s.to_string()).collect(),
    };
    let request = |i: u64| Request {
        model: if i.is_multiple_of(3) { "small" } else { "large" }.into(),
        at: 1.0,
        length: 200 << (i % 9),
        prompt_tokens: 200,
        prompt_tps: 900.0,
        prompt_ms: 330.0,
        tokens: 100 + i,
        tps: 20.0 + i as f32,
    };
    let large = lm::Model {
        id: "large".into(),
        name: "The large".into(),
        context: 32768,
        phase: Phase::Generating,
        ..Default::default()
    };
    lm::State {
        link: Link::Online,
        models: vec![large],
        catalog: vec![entry("large", &["large"]), entry("small", &[])],
        requests: Arc::new((0..40).map(request).collect()),
        ..Default::default()
    }
}

fn snapshot(i: usize) -> Snapshot {
    let proc = |name: &str, cpu: f32, mem: u64| Proc {
        name: name.into(),
        count: 2,
        cpu,
        mem,
        vram: mem / 2,
        gpu: cpu,
        io: cpu * 1e6,
        ..Default::default()
    };
    let temp = |name: &str, celsius: f32| Temp {
        name: name.into(),
        celsius,
        limit: Some(80.0),
        ..Default::default()
    };
    Snapshot {
        cpu: (i % 100) as f32,
        cores: (0..16).map(|c| c as f32 * 6.0).collect(),
        ghz: 4.5,
        uptime_s: 90061,
        mem_used: 50 << 30,
        mem_total: 64 << 30,
        commit: 60 << 30,
        commit_limit: 70 << 30,
        disks: vec![Disk { name: "C:".into(), read: 2e6, write: 9e8, ..Default::default() }],
        volumes: vec![Volume { name: "C:".into(), total: 100 << 30, free: 30 << 30 }],
        nets: vec![Net { name: "Ethernet".into(), down: 1e5, up: 3e3, link_bps: 1_000_000_000 }],
        gpu: Some(Gpu {
            name: "Some Long GPU Name 9000".into(),
            util: 40.0,
            vram_used: 9 << 30,
            vram_total: 16 << 30,
            temp: 55,
            ..Default::default()
        }),
        temps: vec![temp("GPU", 55.0), temp("Drive with a very long name indeed", 81.0)],
        procs: vec![
            proc("vmmemWSL", 30.0, 20 << 30),
            proc("a program with quite a long name", 9.0, 3 << 30),
            proc("日本語のプログラム", 0.0, 1 << 20),
        ],
        ..Default::default()
    }
}

fn app() -> (App, Arc<Models>) {
    let models = Arc::new(Models(Mutex::new(models()), Mutex::default()));
    let settings = Settings::default();
    let words = Words {
        start_at_login: "",
        commit: "Committed",
        commit_full: "Commit nearly full",
        commit_over: "Reserved memory over",
    };
    let session = Session::new(Parts {
        control: Control::new(&settings),
        models: models.clone(),
        settings,
        settings_problem: None,
        store: Box::new(Fake),
        history: Box::new(Fake),
        alerts: Box::new(Fake),
        releases: Arc::new(Fake),
        time: Rc::new(Fake),
        words,
    });
    let os = Os {
        time: Rc::new(Fake),
        autostart: Box::new(Fake),
        guests: Some(Box::new(Fake)),
        cpu_temp: Some(Box::new(Fake)),
        words,
    };
    let mut app = App::new(session, os);
    (0..130).for_each(|i| app.on_sample(snapshot(i)));
    (app, models)
}

fn screen(app: &mut App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| view::draw(f, app)).unwrap();
    let b = t.backend().buffer();
    let line = |y| (0..w).map(|x| b[(x, y)].symbol()).collect::<String>().trim_end().to_string();
    let all = (0..h).map(line).collect::<Vec<_>>().join("\n");
    if std::env::var_os("SHOW").is_some() {
        println!("{all}\n");
    }
    all
}

fn press(app: &mut App, code: KeyCode) {
    app.on_event(Event::Key(code.into()));
}

fn click(app: &mut App, column: u16, row: u16) {
    let kind = MouseEventKind::Down(MouseButton::Left);
    app.on_event(Event::Mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE }));
}

#[test]
fn draws_at_any_size() {
    let (mut app, _) = app();
    let sizes = [1, 2, 5, 9, 14, 20, 24, 31, 36, 60, 90];
    for (rich, h) in sizes.iter().flat_map(|h| [(false, *h), (true, *h)]) {
        crate::style::set_rich(Some(rich));
        for w in [1, 3, 10, 21, 40, 60, 72, 80, 120, 150, 260] {
            for tab in Tab::ALL {
                app.open(tab);
                screen(&mut app, w, h);
            }
            for overlay in [Overlay::Keys, Overlay::Settings { row: 99 }] {
                app.overlay = Some(overlay);
                screen(&mut app, w, h);
            }
            app.overlay = None;
            press(&mut app, KeyCode::Left);
            press(&mut app, KeyCode::Char('e'));
            assert!(app.detail.is_some());
            screen(&mut app, w, h);
        }
    }
}

#[test]
fn everything_fits_a_usual_terminal() {
    let (mut app, _) = app();
    let all = screen(&mut app, 80, 24);
    for text in [
        "CPU 29%",
        "Memory 78%",
        "GPU 40%",
        "VRAM 56%",
        "Disk",
        "Network",
        "Live",
        "7d",
        "1y",
        "LM Studio ● Generating",
        "The large",
        "Processes",
        "Speed by length",
        "vmmemWSL",
        "Linux programs",
        "30.0%",
        "20.0 GB",
        "日",
        "quit",
    ] {
        assert!(all.contains(text), "{text} is missing in\n{all}");
    }
    let wide = screen(&mut app, 170, 45);
    for text in ["Committed", "Temperatures", "Requests", "Context", "Received", "now"] {
        assert!(wide.contains(text), "{text} is missing in\n{wide}");
    }
}

#[test]
fn looks_back_with_keys_and_mouse() {
    let (mut app, _) = app();
    screen(&mut app, 80, 24);
    press(&mut app, KeyCode::Left);
    let newest = app.detail.as_ref().unwrap().t;
    let all = screen(&mut app, 80, 24);
    assert!(all.contains("Busiest at 11:59:59 PM") && all.contains("vmmemWSL"), "{all}");
    assert!(all.contains("%  ·  now"), "{all}");
    let of = |app: &App, t: Target| app.targets.iter().find(|x| x.1 == t).unwrap().0;
    let title = of(&app, Target::Tab(Tab::Processes));
    click(&mut app, title.x, title.y);
    assert!(app.detail.is_none());

    screen(&mut app, 80, 24);
    let tab = of(&app, Target::Tab(Tab::Temperatures));
    let net = of(&app, Target::Chart(Chart::Net));
    click(&mut app, net.x, net.y);
    let d = app.detail.as_ref().unwrap();
    assert!(d.chart == Chart::Net && d.t <= newest);
    // Going to a list closes it again.
    click(&mut app, tab.x, tab.y);
    assert!(app.detail.is_none() && app.tab == Tab::Temperatures);
    assert!(screen(&mut app, 80, 24).contains("Highest"));
}

#[test]
fn shows_every_number_over_time() {
    use vitals_core::timeline::Range;
    let (mut app, _) = app();
    for (chart, titles) in [
        (Chart::Cpu, &["CPU: Clock 4.50 GHz", "CPU: Processes", "CPU: Threads", "CPU: Core 1"][..]),
        (Chart::Mem, &["Memory: Committed 60.0 GB", "Memory: Cached"]),
        (Chart::Gpu, &["GPU: Power", "GPU: Clock"]),
        (Chart::Disk, &["Disk: C: activity", "Disk: C: delay 0.0 ms", "Disk: C: free 30.0 GB"]),
    ] {
        app.chart = chart;
        for title in titles {
            press(&mut app, KeyCode::Char('n'));
            let all = screen(&mut app, 170, 45);
            assert!(all.contains(title), "{title} is missing in\n{all}");
        }
        press(&mut app, KeyCode::Char('b'));
        assert!(!screen(&mut app, 170, 45).contains(titles[titles.len() - 1]));
        app.session.charts.reset(chart);
    }
    // Once around, back to the usual line.
    app.chart = Chart::Mem;
    (0..3).for_each(|_| press(&mut app, KeyCode::Char('n')));
    assert!(screen(&mut app, 170, 45).contains("Memory 78%"));

    // LM Studio's are within reach of the keyboard, and keep their place while no model works.
    app.chart = Chart::Net;
    press(&mut app, KeyCode::Char('e'));
    assert_eq!(app.chart, Chart::Lm);
    screen(&mut app, 170, 45);
    app.session.lm.live.tps = Some(42.0);
    let s = app.session.snap.clone();
    app.session.charts.push(&s, &app.session.lm, None);
    app.session.lm.live.tps = None;
    app.session.charts.push(&s, &app.session.lm, None);
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.session.charts.picked(Chart::Lm).unwrap().label, "Speed");
    press(&mut app, KeyCode::Esc);

    app.session.charts.set_range(Range::Day);
    app.open(Tab::Temperatures);
    screen(&mut app, 170, 60);
    press(&mut app, KeyCode::Down);
    let all = screen(&mut app, 170, 60);
    assert!(all.contains("100 °C") && all.contains("last 24 hours"), "{all}");
    let drive = "Drive with a very long name indeed temperature";
    assert_eq!(app.session.charts.picked(Chart::Temps).unwrap().label, drive);
    app.session.charts.set_range(Range::Live);
    screen(&mut app, 170, 60);
    let at = app.targets.iter().find(|t| t.1 == Target::Chart(Chart::Temps)).unwrap().0;
    click(&mut app, at.right() - 1, at.y);
    let all = screen(&mut app, 170, 60);
    assert!(all.contains("81 °C  ·  now"), "{all}");
}

#[test]
fn zooms_with_keys_and_mouse() {
    use vitals_core::timeline::Range;
    let (mut app, _) = app();
    let mouse = |app: &mut App, kind, column, row| {
        app.on_event(Event::Mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE }))
    };
    let of = |app: &App, t: Target| app.targets.iter().find(|x| x.1 == t).unwrap().0;
    let left = MouseButton::Left;
    let drag = |app: &mut App| {
        screen(app, 80, 24);
        let cpu = of(app, Target::Chart(Chart::Cpu));
        mouse(app, MouseEventKind::Down(left), cpu.x + 4, cpu.y);
        // Left of the chart counts as its edge.
        let moved = mouse(app, MouseEventKind::Drag(left), 0, cpu.y);
        screen(app, 80, 24);
        mouse(app, MouseEventKind::Up(left), 0, cpu.y);
        moved
    };
    assert!(!drag(&mut app) && !app.session.charts.zoomed(), "not in the live chart");

    for (key, range) in [('o', Range::Month), ('y', Range::Year), ('d', Range::Day)] {
        press(&mut app, KeyCode::Char(key));
        assert_eq!(app.session.charts.range, range);
    }
    assert!(drag(&mut app) && app.session.charts.zoomed() && app.detail.is_none());
    let all = screen(&mut app, 80, 24);
    assert!(all.contains("‹  Wed 30, 11:59 PM – 11:59 PM  ›  −  ×"), "{all}");
    let shown = |app: &App| {
        let t = &app.session.charts;
        t.time_at(0, 1000) - t.time_at(t.slots() - 1, 1000)
    };
    let before = shown(&app);
    press(&mut app, KeyCode::Char('+'));
    assert!((shown(&app) / before - 0.5).abs() < 0.05);
    for target in [Target::Move(false), Target::Move(true), Target::ZoomOut] {
        let at = of(&app, target);
        click(&mut app, at.x + 1, at.y);
        assert!(app.session.charts.zoomed());
        screen(&mut app, 80, 24);
    }
    for h in [1, 5, 24, 60] {
        for w in [1, 30, 50, 80, 170] {
            screen(&mut app, w, h);
        }
    }
    app.open(Tab::Temperatures);
    assert!(screen(&mut app, 170, 60).contains("Highest in the time shown"));
    press(&mut app, KeyCode::Esc);
    assert!(!app.session.charts.zoomed() && app.session.charts.range == Range::Day);
    press(&mut app, KeyCode::Char(','));
    assert!(app.session.charts.zoomed());
}

#[test]
fn finds_programs() {
    let (mut app, _) = app();
    let type_in = |app: &mut App, text: &str| {
        text.chars().for_each(|c| press(app, KeyCode::Char(c)));
    };
    type_in(&mut app, "fquite");
    let all = screen(&mut app, 80, 24);
    assert!(all.contains("Find: quite▏") && all.contains("a program with"), "{all}");
    assert!(!all.contains("vmmemWSL") && !app.quit, "{all}");
    // Letters are shortcuts again, and what was found stays.
    press(&mut app, KeyCode::Enter);
    type_in(&mut app, "m");
    assert!(app.session.settings.sort == Sort::Mem);
    assert!(!screen(&mut app, 80, 24).contains("vmmemWSL"));
    type_in(&mut app, "fx");
    assert!(screen(&mut app, 80, 24).contains("No program of that name"));
    press(&mut app, KeyCode::Backspace);
    assert!(screen(&mut app, 80, 24).contains("Find: quite▏"));
    press(&mut app, KeyCode::Esc);
    assert!(app.session.find.is_none() && screen(&mut app, 80, 24).contains("vmmemWSL"));
    type_in(&mut app, "f");
    press(&mut app, KeyCode::Enter);
    assert!(app.session.find.is_none(), "nothing to look for");

    // The programs of a moment take the place of the list, and then keys mean what they always do.
    type_in(&mut app, "fquite");
    press(&mut app, KeyCode::Left);
    assert!(app.detail.is_some());
    type_in(&mut app, "m");
    assert!(app.session.find.as_deref() == Some("quite") && app.detail.is_none());
    type_in(&mut app, "f");
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Esc);
    assert!(app.session.find.is_some() && app.detail.is_none(), "only closes the moment");
}

#[test]
fn shows_who_reads_and_writes() {
    let (mut app, _) = app();
    let all = screen(&mut app, 80, 24);
    assert!(all.contains("VRAM") && !all.contains("I/O"), "{all}");
    press(&mut app, KeyCode::Char('i'));
    let all = screen(&mut app, 80, 24);
    assert!(
        all.contains("I/O ↓") && all.contains("28.6 MB/s") && !all.contains("10.0 GB"),
        "{all}"
    );
    let all = screen(&mut app, 100, 24);
    assert!(all.contains("28.6 MB/s") && all.contains("10.0 GB"), "{all}");
}

#[test]
fn looks_at_past_alerts() {
    let (mut app, _) = app();
    let hot = |s: &str| s.matches('▼').count();
    press(&mut app, KeyCode::Char('w'));
    let all = screen(&mut app, 80, 24);
    assert_eq!(hot(&all), 1, "one was this week\n{all}");
    app.session.new_alerts = 2;
    assert!(screen(&mut app, 80, 24).contains(" Alerts 2 "));
    press(&mut app, KeyCode::Char('a'));
    let all = screen(&mut app, 80, 24);
    assert!(all.contains("A drive is hot  It is quite") && app.session.new_alerts == 0, "{all}");
    assert!(all.contains("Wed 30, 11:59 PM") && all.contains("30 Sep, 11:59 PM"), "{all}");
    press(&mut app, KeyCode::Char('l'));
    press(&mut app, KeyCode::Enter);
    assert!(app.session.charts.zoomed() && app.chart == Chart::Disk);
    let all = screen(&mut app, 170, 45);
    assert!(all.contains("Disk: Drive with a very") && hot(&all) == 1, "{all}");
    press(&mut app, KeyCode::Esc);
    assert!(!app.session.charts.zoomed() && app.tab == Tab::Alerts);
    app.session.past_alerts.clear();
    assert!(screen(&mut app, 80, 24).contains("No alerts so far"));
}

#[test]
fn opens_wsl() {
    let (mut app, _) = app();
    screen(&mut app, 80, 24);
    press(&mut app, KeyCode::Enter);
    let all = screen(&mut app, 80, 24);
    assert!(all.contains("cargo ×3") && all.contains("9.0 GB programs"), "{all}");
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert!(!screen(&mut app, 80, 24).contains("cargo"));
}

#[test]
fn loads_and_unloads_models() {
    let (mut app, models) = app();
    let asked = || models.1.lock().unwrap().clone();
    let settle = |app: &mut App| {
        for _ in 0..200 {
            if app.on_wake() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never finished");
    };
    app.open(Tab::Models);
    let all = screen(&mut app, 80, 24);
    assert!(all.contains("The large ●") && all.contains("Unload"), "{all}");
    // The first one is answering someone, so it takes a second press.
    press(&mut app, KeyCode::Enter);
    assert!(asked().is_empty());
    assert!(screen(&mut app, 80, 24).contains("Stop reply?"));
    press(&mut app, KeyCode::Enter);
    settle(&mut app);
    assert_eq!(asked(), [("large".to_string(), false)]);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    settle(&mut app);
    assert_eq!(asked()[1], ("small".to_string(), true));
}

#[test]
fn changes_settings() {
    let (mut app, _) = app();
    press(&mut app, KeyCode::Char('s'));
    press(&mut app, KeyCode::Right);
    assert_eq!(app.session.interval(), 2000);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    let before = app.session.settings.limits.0[0].at;
    press(&mut app, KeyCode::Left);
    press(&mut app, KeyCode::Char(' '));
    let limit = app.session.settings.limits.0[0];
    assert!(limit.at == before - 1.0 && !limit.on);
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Enter);
    assert!(!screen(&mut app, 80, 24).contains("Reserved memory"));
    press(&mut app, KeyCode::Esc);
    assert!(app.overlay.is_none() && !app.quit);
    press(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
}
