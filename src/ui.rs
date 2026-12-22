//! The dashboard window.

mod chart;
pub mod desktop;
mod lm_cards;
mod lm_tabs;
mod settings_panel;
mod strip;
mod timeline;
mod widgets;

use crate::Control;
use crate::core::alerts::{Readings, Watcher};
use crate::core::lm;
use crate::core::model::{Part, Proc, Snapshot};
use crate::core::ports::*;
use crate::core::settings::{Settings, Sort};
use chart::Area;
use desktop::{Desktop, Frame};
use gpui::prelude::*;
use gpui::*;
use lm_tabs::LmTab;
use settings_panel::LimitEdit;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use timeline::*;
use widgets::*;

/// How long a start in the tray waits for the icon to appear before opening the window instead.
const TRAY_WAIT_S: f64 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ChartId {
    Cpu,
    Mem,
    Gpu,
    Vram,
    Disk,
    Net,
}

pub struct Vitals {
    control: Arc<Control>,
    os: Os,
    models: Arc<dyn ModelServer>,
    lm: lm::State,
    snap: Snapshot,
    time: Timeline,
    /// The highest temperature of each part since the start.
    hottest: HashMap<String, f32>,
    /// Whether the process card shows temperatures instead.
    show_temps: bool,
    detail: Option<Detail>,
    /// Bytes received and sent since the window opened.
    net_total: (f64, f64),
    last_sample: std::time::Instant,
    areas: HashMap<ChartId, Area>,
    hover: Option<(ChartId, usize)>,
    settings: Settings,
    /// What the settings file holds now.
    saved: Settings,
    store: Box<dyn SettingsStore>,
    settings_open: bool,
    editing: Option<LimitEdit>,
    lm_tab: LmTab,
    /// The model picked out in the speed chart. The latest one unless chosen.
    lm_focus: Option<String>,
    dot_hover: Option<usize>,
    dot_area: Area,
    /// A busy copy whose unload button was clicked once.
    confirm_unload: Option<String>,
    /// `None` while closed to the tray or swapped for the strip, where windows can't be hidden.
    main: Option<AnyWindowHandle>,
    strip: Option<AnyWindowHandle>,
    /// The Linux side of the process list, while it is open.
    guests: Option<Box<dyn GuestWatch>>,
    /// Whether the window has been visible yet.
    shown: bool,
    /// Started in the tray, and not opened since.
    waiting_in_tray: bool,
    starts_with_windows: bool,
    tray: Option<Box<dyn Tray>>,
    watcher: Watcher,
    started: std::time::Instant,
    focus: FocusHandle,
}

/// The operating system's side of the UI.
pub struct Os {
    pub desktop: Rc<dyn Desktop>,
    pub time: Rc<dyn LocalTime>,
    pub autostart: Box<dyn Autostart>,
    /// `None` where there is no such thing as WSL.
    pub guests: Option<Box<dyn Guests>>,
    /// `None` where the CPU's temperature needs no admin rights, or can't be read at all.
    pub cpu_temp: Option<Box<dyn ExtraSensors>>,
    pub words: Words,
}

/// Texts that differ between systems.
pub struct Words {
    pub start_at_login: &'static str,
    /// What [`Snapshot::commit`] measures: a short name, and a warning when it runs out.
    pub commit: &'static str,
    pub commit_full: &'static str,
    /// The same as the title of its alert.
    pub commit_over: &'static str,
}

/// Everything the window needs from start-up.
///
/// PERF: the UI is meant to be one more adapter, but it reads [`Snapshot`] and [`lm::State`] as they
/// are. Separate view models would copy every process and request once a second to end up the same.
pub struct Setup {
    pub control: Arc<Control>,
    pub os: Os,
    pub models: Arc<dyn ModelServer>,
    pub samples: async_channel::Receiver<Snapshot>,
    pub settings: Settings,
    pub store: Box<dyn SettingsStore>,
    pub history: Box<dyn HistoryLog>,
    pub tray: Option<TrayHandle>,
    pub start_hidden: bool,
}

impl Vitals {
    /// Starts without a window. [`Vitals::begin`] opens what the settings ask for.
    pub fn new(setup: Setup, cx: &mut Context<Self>) -> Self {
        let rx = setup.samples;
        cx.spawn(async move |this, cx| {
            while let Ok(snap) = rx.recv().await {
                if this.update(cx, |v, cx| v.on_sample(snap, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (tray, commands) = setup.tray.unzip();
        if let Some(commands) = commands {
            cx.spawn(async move |this, cx| {
                while let Ok(c) = commands.recv().await {
                    if this.update(cx, |v, cx| v.on_command(c, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        let this = cx.weak_entity();
        cx.on_window_closed(move |cx, id| {
            let _ = this.update(cx, |v, cx| {
                // Closed by the system rather than by us. The strip comes and goes by itself.
                if v.main.is_some_and(|m| m.window_id() == id) {
                    v.quit(cx);
                }
            });
        })
        .detach();
        Self {
            control: setup.control,
            os: setup.os,
            models: setup.models,
            lm: Default::default(),
            snap: Default::default(),
            time: Timeline::new(setup.history),
            hottest: HashMap::new(),
            show_temps: false,
            detail: None,
            net_total: (0.0, 0.0),
            last_sample: std::time::Instant::now(),
            areas: HashMap::new(),
            hover: None,
            saved: setup.settings.clone(),
            settings: setup.settings,
            store: setup.store,
            settings_open: false,
            editing: None,
            lm_tab: LmTab::Requests,
            lm_focus: None,
            dot_hover: None,
            dot_area: Default::default(),
            confirm_unload: None,
            main: None,
            strip: None,
            guests: None,
            shown: false,
            waiting_in_tray: setup.start_hidden,
            starts_with_windows: false,
            tray,
            watcher: Watcher::default(),
            started: std::time::Instant::now(),
            focus: cx.focus_handle(),
        }
    }

    /// Opens the first window, or none when starting in the tray.
    pub fn begin(&mut self, cx: &mut Context<Self>) {
        self.waiting_in_tray &= self.tray.is_some() && !self.settings.compact;
        // Where windows can be hidden, the main one always exists and `attach` decides what shows.
        if self.os.desktop.can_hide() || !(self.settings.compact || self.waiting_in_tray) {
            self.open_main(cx);
        } else if self.settings.compact {
            self.open_strip(cx);
        }
    }

    fn open_main(&mut self, cx: &mut Context<Self>) {
        let desktop = self.os.desktop.clone();
        let screens: Vec<_> = cx.displays().iter().map(|d| d.bounds().size).collect();
        let options = WindowOptions {
            // Where it can be hidden, the view moves it to its last position first, then shows it.
            show: !desktop.can_hide(),
            window_bounds: desktop.opening_bounds(
                self.settings.window,
                self.settings.maximized,
                &screens,
            ),
            window_min_size: Some(size(px(440.), px(360.))),
            app_id: Some("vitals".into()),
            titlebar: Some(TitlebarOptions {
                title: Some("Vitals".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            ..Default::default()
        };
        let vitals = cx.entity();
        let opening = cx.open_window(options, move |window, cx| {
            vitals.update(cx, |v, cx| v.attach(window, cx));
            vitals
        });
        cx.spawn(async move |_, _| {
            opening.await.expect("open window");
        })
        .detach();
    }

    /// Connects this view to a main window that has just been made.
    fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Asked for twice in a row. The first one stays.
        if self.main.is_some() {
            window.defer(cx, |window, _| window.remove_window());
            return;
        }
        self.main = Some(window.window_handle());
        cx.observe_window_bounds(window, |this, window, _| this.remember_bounds(window)).detach();
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |v, cx| {
                v.remember_bounds(window);
                v.on_close(window, cx)
            })
            .unwrap_or(true)
        });
        let desktop = self.os.desktop.clone();
        desktop.prepare(window);
        desktop.restore_placement(window, self.settings.window);
        if !desktop.can_hide() {
            self.shown = true;
        } else if self.settings.compact {
            cx.spawn(async |this, cx| this.update(cx, |v, cx| v.open_strip(cx))).detach();
        } else if !self.waiting_in_tray {
            cx.spawn(async |this, cx| this.update(cx, |v, cx| v.show_main(cx))).detach();
        }
        if self.settings.pinned {
            desktop.set_topmost(window, true);
        }
        window.focus(&self.focus, cx);
    }

    fn on_sample(&mut self, s: Snapshot, cx: &mut Context<Self>) {
        let dt = self.last_sample.elapsed().as_secs_f64();
        self.last_sample = std::time::Instant::now();
        self.time.push(&s);
        let (down, up) = s.nets.iter().fold((0.0, 0.0), |a, n| (a.0 + n.down, a.1 + n.up));
        self.net_total.0 += down * dt;
        self.net_total.1 += up * dt;
        for t in &s.temps {
            let top = self.hottest.entry(t.name.clone()).or_insert(t.celsius);
            *top = top.max(t.celsius);
        }
        self.snap = s;
        self.lm = self.models.state().lock().unwrap().clone();
        self.check_alerts();
        self.update_tray();
        self.save_settings();
        // The icon can take a while after signing in. Without one, only the window is left.
        if self.waiting_in_tray && self.started.elapsed().as_secs_f64() > TRAY_WAIT_S {
            self.waiting_in_tray = false;
            if !self.has_icon() {
                self.show_main(cx);
            }
        }
        cx.notify();
    }

    /// Whether there is an icon to come back from once no window is open.
    fn has_icon(&self) -> bool {
        self.tray.as_ref().is_some_and(|t| t.visible())
    }

    fn check_alerts(&mut self) {
        if !self.settings.alerts {
            // Turning alerts back on starts afresh.
            self.watcher = Watcher::default();
            return;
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
        let alerts = self.watcher.check(now, &readings, &self.settings.limits);
        if let Some(t) = &self.tray {
            alerts.into_iter().for_each(|a| t.notify(&a.title, &a.body));
        }
    }

    fn update_tray(&self) {
        let Some(t) = &self.tray else { return };
        let paused = self.control.paused.load(Ordering::Relaxed);
        let s = &self.snap;
        let mut tip = format!("CPU {:.0}%  ·  Memory {:.0}%", s.cpu, pct(s.mem_used, s.mem_total));
        if let Some(g) = &s.gpu {
            let vram = pct(g.vram_used, g.vram_total);
            tip += &format!("\nGPU {:.0}%  ·  VRAM {vram:.0}%  ·  {} °C", g.util, g.temp);
        }
        let tip = if paused { "Vitals (paused)".into() } else { tip };
        t.set_status(tip, paused, self.settings.compact);
    }

    fn save_settings(&mut self) {
        if self.settings != self.saved && self.store.save(&self.settings).is_ok() {
            self.saved = self.settings.clone();
        }
    }

    fn remember_bounds(&mut self, window: &Window) {
        // Nothing is worth remembering until the saved placement has been applied and shown.
        if !self.shown {
            return;
        }
        if let Some((rect, maximized)) = self.os.desktop.placement(window) {
            self.settings.window = Some(rect);
            self.settings.maximized = maximized;
        }
    }

    /// Brings up the main window, opening it if necessary.
    fn show_main(&mut self, cx: &mut Context<Self>) {
        self.waiting_in_tray = false;
        let Some(main) = self.main else { return self.open_main(cx) };
        let maximize = !self.shown && self.settings.maximized;
        self.shown = true;
        let desktop = self.os.desktop.clone();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, _| desktop.reveal(window, maximize));
        });
    }

    /// Hides the main window, or closes it where hiding isn't possible.
    fn put_away(&mut self, cx: &mut Context<Self>) {
        let desktop = self.os.desktop.clone();
        let hide = desktop.can_hide();
        let main = if hide { self.main } else { self.main.take() };
        let Some(main) = main else { return };
        // Deferred, because this may be running inside one of that window's own events.
        cx.defer(move |cx| {
            let _ =
                main.update(
                    cx,
                    |_, window, _| {
                        if hide { desktop.hide(window) } else { window.remove_window() }
                    },
                );
        });
    }

    fn on_command(&mut self, c: TrayCommand, cx: &mut Context<Self>) {
        match c {
            TrayCommand::Show => {
                self.close_strip(cx);
                self.show_main(cx);
            }
            TrayCommand::Compact if self.settings.compact => self.close_strip(cx),
            TrayCommand::Compact => self.open_strip(cx),
            TrayCommand::Pause => self.toggle_pause(cx),
            TrayCommand::Quit => self.quit(cx),
        }
    }

    /// Whether the window may really close. In tray mode it only hides.
    fn on_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.settings.close_to_tray || !self.has_icon() {
            self.quit(cx);
            return true;
        }
        if !self.settings.tray_hint_shown {
            self.settings.tray_hint_shown = true;
            if let Some(t) = &self.tray {
                t.notify(
                    "Vitals is still running",
                    "Click its icon next to the clock to open it, or right-click to quit.",
                );
            }
        }
        self.settings_open = false;
        self.guests = None;
        self.save_settings();
        if self.os.desktop.can_hide() {
            self.os.desktop.hide(window);
            return false;
        }
        // Forgotten first, so that its closing doesn't end the program.
        self.main = None;
        true
    }

    fn quit(&mut self, cx: &mut Context<Self>) {
        self.save_settings();
        self.time.finish();
        if let Some(t) = self.tray.take() {
            t.remove();
        }
        cx.quit();
    }

    fn interval(&self) -> u64 {
        self.control.interval_ms.load(Ordering::Relaxed)
    }

    fn set_interval(&mut self, ms: u64, cx: &mut Context<Self>) {
        self.settings.interval_ms = ms;
        self.control.interval_ms.store(ms, Ordering::Relaxed);
        self.control.wake();
        cx.notify();
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        self.control.paused.fetch_xor(true, Ordering::Relaxed);
        self.last_sample = std::time::Instant::now();
        self.control.wake();
        self.update_tray();
        cx.notify();
    }

    fn toggle_pin(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.os.desktop.can_pin() {
            return;
        }
        self.settings.pinned = !self.settings.pinned;
        self.os.desktop.set_topmost(window, self.settings.pinned);
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit_key(&e.keystroke.key) {
            return cx.notify();
        }
        match e.keystroke.key.as_str() {
            "space" => self.toggle_pause(cx),
            "1" => self.set_interval(500, cx),
            "2" => self.set_interval(1000, cx),
            "3" => self.set_interval(2000, cx),
            "t" => self.toggle_pin(window, cx),
            "c" => self.set_sort(Sort::Cpu, cx),
            "m" => self.set_sort(Sort::Mem, cx),
            "g" => self.set_sort(Sort::Gpu, cx),
            "v" => self.set_sort(Sort::Vram, cx),
            "s" => self.toggle_settings(cx),
            "k" => self.open_strip(cx),
            "l" => self.set_range(Range::Live, cx),
            "h" => self.set_range(Range::Hour, cx),
            "d" => self.set_range(Range::Day, cx),
            "w" => self.set_range(Range::Week, cx),
            "escape" if self.settings_open => self.toggle_settings(cx),
            "escape" => {
                self.detail = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.settings.sort = sort;
        cx.notify();
    }

    /// LM Studio's processes, summed.
    fn lm_usage(&self) -> Proc {
        let mut out = Proc::default();
        for p in &self.snap.procs {
            if matches!(
                p.name.as_str(),
                "LM Studio" | "lm-studio" | "llmster" | "llama-server" | "lms"
            ) {
                out.cpu += p.cpu;
                out.vram += p.vram;
                out.shared_gpu += p.shared_gpu;
                out.working_set += p.working_set;
            }
        }
        out
    }

    // ---- pieces ----

    fn titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let width = window.viewport_size().width;
        let (wide, roomy) = (width > px(820.), width >= px(680.));
        let ranges = Range::ALL.map(|(range, label)| {
            button(label, self.time.range == range)
                .id(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_range(range, cx)))
        });
        let paused = self.control.paused.load(Ordering::Relaxed);
        let frame = self.os.desktop.frame(window);
        let control = |area, shape: Shape, hover: u32| {
            div()
                .id(("window-control", shape as usize))
                .w(px(44.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(rgb(hover)))
                .window_control_area(area)
                .child(icon(shape, INK))
                .when(frame == Frame::Own, |d| {
                    d.on_click(cx.listener(move |this, _, window, cx| match area {
                        WindowControlArea::Min => window.minimize_window(),
                        WindowControlArea::Max => window.zoom_window(),
                        _ => {
                            this.remember_bounds(window);
                            if this.on_close(window, cx) {
                                window.remove_window();
                            }
                        }
                    }))
                })
        };
        let max = if window.is_maximized() { Shape::Restore } else { Shape::Maximize };
        div()
            .h(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .window_control_area(WindowControlArea::Drag)
                    .when(frame == Frame::Own, |d| {
                        d.on_mouse_down(MouseButton::Left, |e, window, _| {
                            if e.click_count == 2 {
                                window.zoom_window()
                            } else {
                                window.start_window_move()
                            }
                        })
                    })
                    // The system's own title bar already says it.
                    .when(frame != Frame::System, |d| {
                        d.child(div().font_weight(FontWeight::SEMIBOLD).child("Vitals"))
                    })
                    .when(wide, |d| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(INK3))
                                .child(format!("Up {}", duration(self.snap.uptime_s))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pr(px(8.))
                    .children(ranges)
                    .child(div().w(px(6.)))
                    // Still reachable in a narrow window: Space, and the settings.
                    .when(roomy || paused, |d| {
                        d.child(
                            button(if paused { "Resume" } else { "Pause" }, paused)
                                .id("pause")
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
                        )
                    })
                    .when(roomy, |d| {
                        d.child(
                            button("Compact", false)
                                .id("compact")
                                .on_click(cx.listener(|this, _, _, cx| this.open_strip(cx))),
                        )
                        .when(self.os.desktop.can_pin(), |d| {
                            d.child(
                                button("On top", self.settings.pinned)
                                    .id("pin")
                                    .on_click(cx.listener(|this, _, w, cx| this.toggle_pin(w, cx))),
                            )
                        })
                    })
                    .child(
                        button("Settings", self.settings_open)
                            .id("settings-button")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_settings(cx))),
                    ),
            )
            .when(frame != Frame::System, |d| {
                d.child(control(WindowControlArea::Min, Shape::Minimize, 0x2a2e36))
                    .child(control(WindowControlArea::Max, max, 0x2a2e36))
                    .child(control(WindowControlArea::Close, Shape::Close, 0xc42b1c))
            })
    }

    fn cpu(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snap;
        let mut about = format!("{:.2} GHz", s.ghz);
        if let Some(t) = s.temps.iter().find(|t| t.part == Part::Cpu) {
            about += &format!("  ·  {:.0} °C", t.celsius);
        }
        let head = headline(format!("{:.0}", s.cpu), "%", about);
        let foot = facts([
            ("Processes", s.processes.to_string()),
            ("Threads", thousands(s.threads as u64)),
        ]);
        let cores = div().h(px(26.)).flex().gap(px(2.)).children(s.cores.iter().map(|&c| {
            div()
                .flex_1()
                .h_full()
                .rounded(px(2.))
                .bg(rgb(TRACK))
                .flex()
                .flex_col()
                .justify_end()
                .child(
                    div().w_full().h(relative((c / 100.0).max(0.03))).rounded(px(2.)).bg(rgb(BLUE)),
                )
        }));
        let plot = self.plot(ChartId::Cpu, &[("", CPU, BLUE)], Scale::percent(), percent, cx);
        card("CPU", None).child(head).child(plot).child(cores).child(foot)
    }

    fn memory(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snap;
        let p = pct(s.mem_used, s.mem_total);
        let used = format!("{} of {}", gb(s.mem_used), gb(s.mem_total));
        // Programs fail to allocate once commit hits its limit, even with RAM to spare.
        let alert = if p >= 90.0 {
            Some(pill(WARN, "Nearly full"))
        } else {
            (pct(s.commit, s.commit_limit) >= 95.0).then(|| pill(WARN, self.os.words.commit_full))
        };
        let foot = facts([
            (self.os.words.commit, format!("{} / {}", gb_n(s.commit), gb(s.commit_limit))),
            ("Cached", gb(s.mem_cached)),
        ]);
        let plot = self.plot(ChartId::Mem, &[("", MEM, BLUE)], Scale::percent(), percent, cx);
        card("Memory", alert).child(headline(format!("{p:.0}"), "%", used)).child(plot).child(foot)
    }

    fn gpu(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(g) = self.snap.gpu.clone() else {
            return card("GPU", None).child(empty("No supported GPU found."));
        };
        let alert = if g.temp >= 85 {
            Some(pill(CRIT, "Hot"))
        } else {
            g.limited_by.map(|why| pill(WARN, why))
        };
        // A card that is asleep doesn't say how warm it is.
        let about =
            if g.temp > 0 { format!("{}  ·  {} °C", g.name, g.temp) } else { g.name.clone() };
        let head = headline(format!("{:.0}", g.util), "%", about);
        // Built-in GPUs have no limit of their own.
        let power = if g.watts_limit > 0.0 {
            format!("{:.0} / {:.0} W", g.watts, g.watts_limit)
        } else {
            format!("{:.0} W", g.watts)
        };
        let foot = facts([
            ("Power", power),
            ("Clock", format!("{} MHz", thousands(g.core_mhz as u64))),
            ("Fan", g.fan.map_or("n/a".into(), |f| format!("{f}%"))),
        ]);
        let plot = self.plot(ChartId::Gpu, &[("", GPU, BLUE)], Scale::percent(), percent, cx);
        card("GPU", alert).child(head).child(plot).child(foot)
    }

    fn vram(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(g) = self.snap.gpu.clone() else {
            return card("VRAM", None).child(empty("No supported GPU found."));
        };
        let p = pct(g.vram_used, g.vram_total);
        let lm = self.lm_usage().vram.min(g.vram_used);
        let alert = (p >= 95.0).then(|| pill(WARN, "Nearly full"));
        let used = format!("{} of {}", gb(g.vram_used), gb(g.vram_total));
        let part = |bytes: u64, color: u32| {
            div().h_full().rounded(px(3.)).bg(rgb(color)).w(relative(ratio(bytes, g.vram_total)))
        };
        let bar = div()
            .h(px(8.))
            .flex()
            .gap(px(2.))
            .rounded(px(3.))
            .bg(rgb(TRACK))
            .child(part(lm, BLUE))
            .child(part(g.vram_used - lm, 0x6b7280));
        let legend = div()
            .flex()
            .flex_wrap()
            .gap_x(px(12.))
            .text_size(px(12.))
            .child(key(BLUE, "LM Studio", gb(lm)))
            .child(key(0x6b7280, "Other", gb(g.vram_used - lm)))
            .when_some(g.reserved, |d, r| {
                d.child(
                    div().text_color(rgb(INK2)).child(format!("{} set aside, rest is RAM", gb(r))),
                )
            });
        let plot = self.plot(ChartId::Vram, &[("", VRAM, BLUE)], Scale::percent(), percent, cx);
        card(if g.reserved.is_some() { "GPU memory" } else { "VRAM" }, alert)
            .child(headline(format!("{p:.0}"), "%", used))
            .child(plot)
            .child(bar)
            .child(legend)
    }

    fn disk(&mut self, cx: &mut Context<Self>) -> Div {
        let t = &self.time;
        let scale = Scale::rate(t.highest(READ).max(t.highest(WRITE)), 1048576.0);
        let legend = div()
            .flex()
            .flex_wrap()
            .gap_x(px(14.))
            .child(key(BLUE, "Read", rate(t.last(READ))))
            .child(key(ORANGE, "Write", rate(t.last(WRITE))));
        let low = self.snap.volumes.iter().any(|v| ratio(v.free, v.total) < 0.05);
        let disks = self.snap.disks.iter().map(|d| {
            row(
                format!("{} activity", d.name),
                format!("{:.0}% busy  ·  {:.1} ms", d.active, d.latency_ms),
            )
        });
        let volumes = self.snap.volumes.iter().map(|v| {
            let used = 1.0 - ratio(v.free, v.total);
            let color = if used > 0.95 { WARN } else { BLUE };
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(row(format!("{} space", v.name), format!("{} free", gb(v.free))))
                .child(meter(used, color))
        });
        let details = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .text_size(px(12.))
            .children(disks)
            .children(volumes);
        let lines = [("Read", READ, BLUE), ("Write", WRITE, ORANGE)];
        let plot = self.plot(ChartId::Disk, &lines, scale, rate, cx);
        card("Disk", low.then(|| pill(WARN, "Low space"))).child(legend).child(plot).child(details)
    }

    fn network(&mut self, cx: &mut Context<Self>) -> Div {
        let t = &self.time;
        let scale = Scale::rate(t.highest(DOWN).max(t.highest(UP)), 102400.0);
        let legend = div()
            .flex()
            .flex_wrap()
            .gap_x(px(14.))
            .child(key(BLUE, "Down", rate(t.last(DOWN))))
            .child(key(ORANGE, "Up", rate(t.last(UP))));
        let links = self.snap.nets.iter().map(|n| {
            // Linux doesn't know the speed of Wi-Fi.
            let known = n.link_bps > 0;
            let link =
                if known { format!("{} link", bits(n.link_bps)) } else { "connected".into() };
            row(n.name.clone(), link)
        });
        let details = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .text_size(px(12.))
            .children(links)
            .child(row("Received".into(), bytes(self.net_total.0)))
            .child(row("Sent".into(), bytes(self.net_total.1)));
        let lines = [("Down", DOWN, BLUE), ("Up", UP, ORANGE)];
        let plot = self.plot(ChartId::Net, &lines, scale, rate, cx);
        card("Network", None).child(legend).child(plot).child(details)
    }

    fn processes(&self, cx: &mut Context<Self>) -> Div {
        if let Some(d) = &self.detail {
            return self.busy_card(d, cx);
        }
        let tabs = [(false, "Processes"), (true, "Temperatures")].map(|(temps, label)| {
            button(label, self.show_temps == temps).id(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.show_temps = temps;
                    cx.notify();
                },
            ))
        });
        let card = card("Details", Some(div().flex().gap(px(2.)).children(tabs)));
        if self.show_temps {
            return self.temperatures(card);
        }
        let mut procs: Vec<&Proc> = self.snap.procs.iter().collect();
        let value = |p: &Proc| match self.settings.sort {
            Sort::Cpu => p.cpu as f64,
            Sort::Mem => p.mem as f64,
            Sort::Gpu => p.gpu as f64,
            Sort::Vram => p.vram as f64,
        };
        procs.sort_by(|a, b| value(b).total_cmp(&value(a)).then(b.mem.cmp(&a.mem)));
        let head = |label: &'static str, sort: Sort| {
            let on = self.settings.sort == sort;
            cell()
                .id(label)
                .cursor_pointer()
                .text_color(rgb(if on { INK } else { INK3 }))
                .hover(|s| s.text_color(rgb(INK)))
                .child(if on { format!("{label} ↓") } else { label.to_string() })
                .on_click(cx.listener(move |this, _, _, cx| this.set_sort(sort, cx)))
        };
        let header = table_row()
            .text_color(rgb(INK3))
            .child(name_cell().child("Name"))
            .child(head("CPU", Sort::Cpu))
            .child(head("Memory", Sort::Mem))
            .child(head("GPU", Sort::Gpu))
            .child(head("VRAM", Sort::Vram));
        let rows = procs.into_iter().take(40).flat_map(|p| {
            let zero =
                |on: bool, s: String| cell().text_color(rgb(if on { INK } else { INK3 })).child(s);
            // All of WSL is this one process, so it can be opened up.
            let linux = self.os.guests.as_ref().is_some_and(|g| g.is_host_process(&p.name));
            let open = linux && self.guests.is_some();
            let row = table_row()
                .id(SharedString::from(format!("process-{}", p.name)))
                .when(linux, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(rgb(TRACK)))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_guests(cx)))
                })
                .child(
                    name_cell()
                        .flex()
                        .gap(px(6.))
                        .child(div().truncate().child(p.name.clone()))
                        .when(p.count > 1, |d| {
                            d.child(div().text_color(rgb(INK3)).child(format!("×{}", p.count)))
                        })
                        .when(linux, |d| {
                            let label =
                                if open { "Linux programs ▴" } else { "Linux programs ▾" };
                            d.child(div().text_color(rgb(INK3)).child(label))
                        }),
                )
                .child(zero(p.cpu >= 0.05, format!("{:.1}%", p.cpu)))
                .child(zero(true, bytes(p.mem as f64)))
                .child(zero(
                    p.gpu >= 0.5,
                    if p.gpu >= 0.5 { format!("{:.0}%", p.gpu) } else { "–".into() },
                ))
                .child(zero(
                    p.vram > 0,
                    if p.vram > 0 { bytes(p.vram as f64) } else { "–".into() },
                ));
            [row.into_any_element()]
                .into_iter()
                .chain(open.then(|| self.guest_rows().into_any_element()))
        });
        card.child(header).child(
            div()
                .id("process-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows),
        )
    }

    fn temperatures(&self, card: Div) -> Div {
        let cpu_off = self.os.cpu_temp.as_ref().is_some_and(|x| matches!(x.state(), Extra::Off(_)));
        if self.snap.temps.is_empty() {
            return card.child(empty("No temperature sensors found."));
        }
        let header = table_row()
            .text_color(rgb(INK3))
            .child(name_cell().child("Part"))
            .children(["Now", "Highest", "Limit"].map(|label| cell().child(label)));
        let degrees = |t: f32| format!("{t:.0} °C");
        let rows = self.snap.temps.iter().map(|t| {
            let color = |v: f32| rgb(if t.limit.is_some_and(|l| v >= l) { WARN } else { INK });
            let top = self.hottest.get(&t.name).copied().unwrap_or(t.celsius);
            table_row()
                .child(name_cell().truncate().child(t.name.clone()))
                .child(cell().text_color(color(t.celsius)).child(degrees(t.celsius)))
                .child(cell().text_color(color(top)).child(degrees(top)))
                .child(cell().text_color(rgb(INK3)).child(t.limit.map_or("–".into(), degrees)))
        });
        card.child(header).child(
            div()
                .id("temperature-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows)
                .child(list_note(
                    "Highest since Vitals started. Limit is where the maker warns.".into(),
                ))
                .when(cpu_off, |d| {
                    d.child(list_note("The CPU's is optional. Turn it on in the settings.".into()))
                }),
        )
    }

    fn toggle_guests(&mut self, cx: &mut Context<Self>) {
        self.guests = match self.guests.take() {
            Some(_) => None,
            None => self.os.guests.as_ref().map(|g| g.watch(self.snap.cores.len())),
        };
        cx.notify();
    }

    fn guest_rows(&self) -> Div {
        let list = div()
            .flex_none()
            .ml(px(4.))
            .pl(px(12.))
            .mb(px(6.))
            .border_l_1()
            .border_color(rgb(0x363b45))
            .flex()
            .flex_col();
        let line = |name: Div, cpu: Option<f32>, mem: u64| {
            table_row()
                .child(name)
                .child(cell().child(cpu.map_or("–".into(), |c| format!("{c:.1}%"))))
                .child(cell().child(bytes(mem as f64)))
                // Keeps the columns above in line.
                .child(cell())
                .child(cell())
        };
        let note = |text: String| list_note(text);
        let state = self.guests.as_ref().and_then(|w| w.latest());
        let b = match state {
            None => return list.child(note("Asking WSL…".into())),
            Some(Err(e)) => return list.child(note(e)),
            Some(Ok(b)) => b,
        };
        let several = b.procs.iter().any(|p| p.distro != b.procs[0].distro);
        let rows = b.procs.iter().take(8).map(|p| {
            let mut extra = if p.count > 1 { format!("×{}", p.count) } else { String::new() };
            if several {
                extra = format!("{extra}  {}", p.distro).trim().into();
            }
            let name = name_cell()
                .flex()
                .gap(px(6.))
                .child(div().truncate().child(p.name.clone()))
                .child(div().flex_none().text_color(rgb(INK3)).child(extra));
            line(name, p.cpu, p.mem)
        });
        list.child(note(format!(
            "{} in programs, {} in file cache, of {} that WSL may use",
            bytes(b.programs as f64),
            bytes(b.cache as f64),
            bytes(b.total as f64)
        )))
        .children(rows)
    }
}

/// Invisible handles along the edges, for a window the system doesn't resize by itself.
fn resize_edges() -> Vec<Div> {
    use ResizeEdge::*;
    let (thin, long) = (px(5.), px(14.));
    let edge = |edge: ResizeEdge, cursor: CursorStyle| {
        div()
            .absolute()
            .cursor(cursor)
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, window, _| window.start_window_resize(edge))
    };
    let (ns, ew) = (CursorStyle::ResizeUpDown, CursorStyle::ResizeLeftRight);
    let (down, up) = (CursorStyle::ResizeUpLeftDownRight, CursorStyle::ResizeUpRightDownLeft);
    vec![
        edge(Top, ns).top_0().left(long).right(long).h(thin),
        edge(Bottom, ns).bottom_0().left(long).right(long).h(thin),
        edge(Left, ew).left_0().top(long).bottom(long).w(thin),
        edge(Right, ew).right_0().top(long).bottom(long).w(thin),
        // Last, so the corners win where they overlap the title bar.
        edge(TopLeft, down).top_0().left_0().size(thin * 2.),
        edge(TopRight, up).top_0().right_0().size(thin * 2.),
        edge(BottomLeft, up).bottom_0().left_0().size(thin * 2.),
        edge(BottomRight, down).bottom_0().right_0().size(thin * 2.),
    ]
}

fn list_note(text: String) -> Div {
    div().py(px(3.)).text_size(px(12.)).text_color(rgb(INK2)).child(text)
}

impl Render for Vitals {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width;
        let cols: u16 = if width >= px(1080.) {
            4
        } else if width >= px(620.) {
            2
        } else {
            1
        };
        let wide = cols.min(2);
        let grid = || div().grid().grid_cols(cols).gap(px(10.));
        let top = grid()
            .flex_none()
            .child(self.cpu(cx).h(px(246.)))
            .child(self.memory(cx).h(px(246.)))
            .child(self.gpu(cx).h(px(246.)))
            .child(self.vram(cx).h(px(246.)));
        let middle = grid()
            .flex_none()
            .child(self.lm_studio(cx).col_span(wide).h(px(304.)))
            .child(self.disk(cx).h(px(304.)))
            .child(self.network(cx).h(px(304.)));
        // On a wide window the tables take whatever height is left.
        let bottom = div()
            .flex()
            .gap(px(10.))
            .when(cols == 4, |d| d.flex_1().min_h(px(200.)))
            .when(cols < 4, |d| d.flex_col().flex_none())
            .child(
                self.processes(cx)
                    .when(cols < 4, |d| d.h(px(320.)))
                    .when(cols == 4, |d| d.flex_1()),
            )
            .child(
                self.lm_history(cols > 1, cx)
                    .when(cols < 4, |d| d.h(px(260.)))
                    .when(cols == 4, |d| d.flex_1()),
            );

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(PAGE))
            .text_color(rgb(INK))
            .font_family(self.os.desktop.font())
            .text_size(px(13.))
            .line_height(relative(1.35))
            .child(self.titlebar(window, cx))
            .child(
                div()
                    .id("body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(12.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(top)
                    .child(middle)
                    .child(bottom),
            )
            .when(self.settings_open, |d| d.child(self.settings_panel(window, cx)))
            .when(self.os.desktop.frame(window) == Frame::Own && !window.is_maximized(), |d| {
                d.children(resize_edges())
            })
    }
}
