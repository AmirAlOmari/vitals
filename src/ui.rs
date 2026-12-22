//! The dashboard window.

mod lm_cards;
mod settings_panel;
mod widgets;

use crate::chart::{self, Area, Ring};
use crate::alerts::{Readings, Watcher};
use crate::lm;
use crate::settings::{Settings, Sort};
use crate::sys::{Proc, Snapshot};
use crate::tray::{Command, Tray};
use crate::{Control, win};
use gpui::prelude::*;
use gpui::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use widgets::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ChartId {
    Cpu,
    Mem,
    Gpu,
    Vram,
    Disk,
    Net,
}

#[derive(Default)]
struct History {
    cpu: Ring,
    mem: Ring,
    gpu: Ring,
    vram: Ring,
    read: Ring,
    write: Ring,
    down: Ring,
    up: Ring,
}

pub struct Vitals {
    control: Arc<Control>,
    lm_shared: lm::Shared,
    lm: lm::State,
    snap: Snapshot,
    hist: History,
    /// Bytes received and sent since the window opened.
    net_total: (f64, f64),
    last_sample: std::time::Instant,
    areas: HashMap<ChartId, Area>,
    hover: Option<(ChartId, usize)>,
    settings: Settings,
    /// What the settings file holds now.
    saved: Settings,
    data_dir: PathBuf,
    settings_open: bool,
    /// Whether the window has been visible yet.
    shown: bool,
    starts_with_windows: bool,
    tray: Option<Tray>,
    watcher: Watcher,
    started: std::time::Instant,
    focus: FocusHandle,
}

/// Everything the window needs from start-up.
pub struct Setup {
    pub control: Arc<Control>,
    pub lm: lm::Shared,
    pub samples: async_channel::Receiver<Snapshot>,
    pub settings: Settings,
    pub data_dir: PathBuf,
    pub tray: Option<(Tray, async_channel::Receiver<Command>)>,
    pub start_hidden: bool,
}

impl Vitals {
    pub fn new(setup: Setup, window: &mut Window, cx: &mut Context<Self>) -> Self {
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
            cx.spawn_in(window, async move |this, cx| {
                while let Ok(c) = commands.recv().await {
                    if this.update_in(cx, |v, window, cx| v.on_command(c, window, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.observe_window_bounds(window, |this, window, _| this.remember_bounds(window)).detach();
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |v, cx| {
                v.remember_bounds(window);
                v.on_close(window, cx)
            })
            .unwrap_or(true)
        });
        if let Some(h) = win::hwnd(window) {
            crate::tray::set_window_icon(h);
        }
        win::restore_placement(window, setup.settings.window);
        // Without a tray icon there would be no way to bring a hidden window back.
        if !setup.start_hidden || tray.is_none() {
            cx.defer_in(window, |this, window, _| this.show(window));
        }
        if setup.settings.pinned {
            win::set_topmost(window, true);
        }
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            control: setup.control,
            lm_shared: setup.lm,
            lm: Default::default(),
            snap: Default::default(),
            hist: Default::default(),
            net_total: (0.0, 0.0),
            last_sample: std::time::Instant::now(),
            areas: HashMap::new(),
            hover: None,
            saved: setup.settings.clone(),
            settings: setup.settings,
            data_dir: setup.data_dir,
            settings_open: false,
            shown: false,
            starts_with_windows: false,
            tray,
            watcher: Watcher::default(),
            started: std::time::Instant::now(),
            focus,
        }
    }

    fn on_sample(&mut self, s: Snapshot, cx: &mut Context<Self>) {
        let dt = self.last_sample.elapsed().as_secs_f64();
        self.last_sample = std::time::Instant::now();
        let h = &mut self.hist;
        h.cpu.push(s.cpu);
        h.mem.push(pct(s.mem_used, s.mem_total));
        if let Some(g) = &s.gpu {
            h.gpu.push(g.util);
            h.vram.push(pct(g.vram_used, g.vram_total));
        }
        h.read.push(s.disks.iter().map(|d| d.read).sum::<f64>() as f32);
        h.write.push(s.disks.iter().map(|d| d.write).sum::<f64>() as f32);
        let (down, up) = s.nets.iter().fold((0.0, 0.0), |a, n| (a.0 + n.down, a.1 + n.up));
        h.down.push(down as f32);
        h.up.push(up as f32);
        self.net_total.0 += down * dt;
        self.net_total.1 += up * dt;
        self.snap = s;
        self.lm = self.lm_shared.lock().unwrap().clone();
        self.check_alerts();
        self.update_tray();
        self.save_settings();
        cx.notify();
    }

    fn check_alerts(&mut self) {
        let s = &self.snap;
        let top = s.procs.iter().max_by_key(|p| p.mem);
        let readings = Readings {
            commit: s.commit,
            commit_limit: s.commit_limit,
            top_memory: top.map(|p| (p.name.clone(), p.mem)).unwrap_or_default(),
            vram_used: s.gpu.as_ref().map_or(0, |g| g.vram_used),
            vram_total: s.gpu.as_ref().map_or(0, |g| g.vram_total),
            spilled: self.lm_usage().shared_gpu,
            gpu_temp: s.gpu.as_ref().map_or(0, |g| g.temp),
            volumes: s.volumes.iter().map(|v| (v.letter, v.free, v.total)).collect(),
        };
        // Checked even when alerts are off, so turning them on doesn't report old news.
        let alerts = self.watcher.check(self.started.elapsed().as_secs_f64(), &readings);
        if let Some(t) = self.tray.as_ref().filter(|_| self.settings.alerts) {
            alerts.into_iter().for_each(|a| t.notify(a.title, a.body));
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
        t.set_status(if paused { "Vitals (paused)".into() } else { tip }, paused);
    }

    fn save_settings(&mut self) {
        if self.settings != self.saved && self.settings.save(&self.data_dir).is_ok() {
            self.saved = self.settings.clone();
        }
    }

    fn remember_bounds(&mut self, window: &Window) {
        // Nothing is worth remembering until the saved placement has been applied and shown.
        if !self.shown {
            return;
        }
        if let Some((rect, maximized)) = win::placement(window) {
            self.settings.window = Some(rect);
            self.settings.maximized = maximized;
        }
    }

    fn show(&mut self, window: &mut Window) {
        let maximize = !self.shown && self.settings.maximized;
        self.shown = true;
        win::reveal(window, maximize);
    }

    fn on_command(&mut self, c: Command, window: &mut Window, cx: &mut Context<Self>) {
        match c {
            Command::Show => self.show(window),
            Command::Pause => self.toggle_pause(cx),
            Command::Quit => self.quit(cx),
        }
    }

    /// Whether the window may really close. In tray mode it only hides.
    fn on_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.tray.as_ref().filter(|_| self.settings.close_to_tray) else {
            self.quit(cx);
            return true;
        };
        if !self.settings.tray_hint_shown {
            self.settings.tray_hint_shown = true;
            t.notify(
                "Vitals is still running",
                "Click its icon next to the clock to open it, or right-click to quit.",
            );
        }
        self.settings_open = false;
        self.save_settings();
        win::hide(window);
        false
    }

    fn quit(&mut self, cx: &mut Context<Self>) {
        self.save_settings();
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
        self.settings.pinned = !self.settings.pinned;
        win::set_topmost(window, self.settings.pinned);
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
            "escape" if self.settings_open => self.toggle_settings(cx),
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
            if matches!(p.name.as_str(), "LM Studio" | "llama-server" | "lms") {
                out.cpu += p.cpu;
                out.vram += p.vram;
                out.shared_gpu += p.shared_gpu;
                out.working_set += p.working_set;
            }
        }
        out
    }

    // ---- pieces ----

    fn plot(
        &mut self,
        id: ChartId,
        series: &[(&'static str, Ring, u32)],
        scale: Scale,
        format: fn(f32) -> String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let area = self.areas.entry(id).or_default().clone();
        let back = self.hover.filter(|h| h.0 == id).map(|h| h.1);
        let refs: Vec<_> = series.iter().map(|(_, r, c)| (r, rgb(*c))).collect();
        let tip = back.and_then(|back| {
            let values: Vec<String> = series
                .iter()
                .filter_map(|(n, r, _)| {
                    let v = format(r.back(back)?);
                    Some(if n.is_empty() { v } else { format!("{n} {v}") })
                })
                .collect();
            let ago = back as f32 * self.interval() as f32 / 1000.0;
            let when = if back == 0 { "now".into() } else { format!("{ago:.0}s ago") };
            (!values.is_empty()).then(|| format!("{}  ·  {when}", values.join("  ")))
        });
        let hit = area.clone();
        let plot = div()
            .id(("plot", id as usize))
            .relative()
            .flex_1()
            .min_w_0()
            .child(chart::lines(&refs, scale.max, back, rgb(GRID), area))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let next = chart::sample_at(&hit, e.position).map(|b| (id, b));
                if next != this.hover {
                    this.hover = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .when_some(tip, |d, tip| {
                d.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .left(px(4.))
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(rgb(0x2b2f38))
                        .text_size(px(11.))
                        .text_color(rgb(INK))
                        .child(tip),
                )
            });
        // Room for the top and bottom labels, which reach past the plot.
        div().flex_1().min_h(px(52.)).py(px(4.)).flex().child(scale.labels()).child(plot)
    }

    fn titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let wide = window.viewport_size().width > px(700.);
        let paused = self.control.paused.load(Ordering::Relaxed);
        let control = |area, glyph: &'static str, hover: u32| {
            div()
                .w(px(44.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .font_family("Segoe Fluent Icons")
                .text_size(px(10.))
                .text_color(rgb(INK2))
                .hover(move |s| s.bg(rgb(hover)).text_color(rgb(INK)))
                .window_control_area(area)
                .child(glyph)
        };
        let max_glyph = if window.is_maximized() { "\u{E923}" } else { "\u{E922}" };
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
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Vitals"))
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
                    .child(
                        button(if paused { "Resume" } else { "Pause" }, paused)
                            .id("pause")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
                    )
                    .child(
                        button("On top", self.settings.pinned)
                            .id("pin")
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_pin(w, cx))),
                    )
                    .child(
                        button("Settings", self.settings_open)
                            .id("settings-button")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_settings(cx))),
                    ),
            )
            .child(control(WindowControlArea::Min, "\u{E921}", 0x2a2e36))
            .child(control(WindowControlArea::Max, max_glyph, 0x2a2e36))
            .child(control(WindowControlArea::Close, "\u{E8BB}", 0xc42b1c))
    }

    fn cpu(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.snap;
        let head = headline(format!("{:.0}", s.cpu), "%", format!("{:.2} GHz", s.ghz));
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
        let series = [("", self.hist.cpu.clone(), BLUE)];
        let plot = self.plot(ChartId::Cpu, &series, Scale::percent(), percent, cx);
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
            (pct(s.commit, s.commit_limit) >= 95.0).then(|| pill(WARN, "Commit nearly full"))
        };
        let foot = facts([
            ("Committed", format!("{} / {}", gb_n(s.commit), gb(s.commit_limit))),
            ("Cached", gb(s.mem_cached)),
        ]);
        let series = [("", self.hist.mem.clone(), BLUE)];
        let plot = self.plot(ChartId::Mem, &series, Scale::percent(), percent, cx);
        card("Memory", alert).child(headline(format!("{p:.0}"), "%", used)).child(plot).child(foot)
    }

    fn gpu(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(g) = self.snap.gpu.clone() else {
            return card("GPU", None).child(empty("No NVIDIA GPU found."));
        };
        let alert = if g.temp >= 85 {
            Some(pill(CRIT, "Hot"))
        } else {
            g.limited_by.map(|why| pill(WARN, why))
        };
        let head = headline(format!("{:.0}", g.util), "%", format!("{}  ·  {} °C", g.name, g.temp));
        let foot = facts([
            ("Power", format!("{:.0} / {:.0} W", g.watts, g.watts_limit)),
            ("Clock", format!("{} MHz", thousands(g.core_mhz as u64))),
            ("Fan", g.fan.map_or("n/a".into(), |f| format!("{f}%"))),
        ]);
        let series = [("", self.hist.gpu.clone(), BLUE)];
        let plot = self.plot(ChartId::Gpu, &series, Scale::percent(), percent, cx);
        card("GPU", alert).child(head).child(plot).child(foot)
    }

    fn vram(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(g) = self.snap.gpu.clone() else {
            return card("VRAM", None).child(empty("No NVIDIA GPU found."));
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
            .child(key(0x6b7280, "Other", gb(g.vram_used - lm)));
        let series = [("", self.hist.vram.clone(), BLUE)];
        let plot = self.plot(ChartId::Vram, &series, Scale::percent(), percent, cx);
        card("VRAM", alert)
            .child(headline(format!("{p:.0}"), "%", used))
            .child(plot)
            .child(bar)
            .child(legend)
    }

    fn disk(&mut self, cx: &mut Context<Self>) -> Div {
        let (r, w) = (self.hist.read.clone(), self.hist.write.clone());
        let scale = Scale::rate(r.max().max(w.max()), 1048576.0);
        let legend = div()
            .flex()
            .flex_wrap()
            .gap_x(px(14.))
            .child(key(BLUE, "Read", rate(r.back(0).unwrap_or(0.0))))
            .child(key(ORANGE, "Write", rate(w.back(0).unwrap_or(0.0))));
        let low = self.snap.volumes.iter().any(|v| ratio(v.free, v.total) < 0.05);
        let disks = self.snap.disks.iter().map(|d| {
            let (n, letters) = d.name.split_once(' ').unwrap_or((&d.name, ""));
            let name = if letters.is_empty() { format!("Disk {n}") } else { letters.to_string() };
            row(format!("{name} activity"), format!("{:.0}% busy  ·  {:.1} ms", d.active, d.latency_ms))
        });
        let volumes = self.snap.volumes.iter().map(|v| {
            let used = 1.0 - ratio(v.free, v.total);
            let color = if used > 0.95 { WARN } else { BLUE };
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(row(format!("{}: space", v.letter), format!("{} free", gb(v.free))))
                .child(meter(used, color))
        });
        let details = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .text_size(px(12.))
            .children(disks)
            .children(volumes);
        let plot =
            self.plot(ChartId::Disk, &[("Read", r, BLUE), ("Write", w, ORANGE)], scale, rate, cx);
        card("Disk", low.then(|| pill(WARN, "Low space")))
            .child(legend)
            .child(plot)
            .child(details)
    }

    fn network(&mut self, cx: &mut Context<Self>) -> Div {
        let (d, u) = (self.hist.down.clone(), self.hist.up.clone());
        let scale = Scale::rate(d.max().max(u.max()), 102400.0);
        let legend = div()
            .flex()
            .flex_wrap()
            .gap_x(px(14.))
            .child(key(BLUE, "Down", rate(d.back(0).unwrap_or(0.0))))
            .child(key(ORANGE, "Up", rate(u.back(0).unwrap_or(0.0))));
        let links = self.snap.nets.iter().map(|n| {
            row(n.name.clone(), format!("{} link", bits(n.link_bps)))
        });
        let details = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .text_size(px(12.))
            .children(links)
            .child(row("Received".into(), bytes(self.net_total.0)))
            .child(row("Sent".into(), bytes(self.net_total.1)));
        let plot = self.plot(ChartId::Net, &[("Down", d, BLUE), ("Up", u, ORANGE)], scale, rate, cx);
        card("Network", None).child(legend).child(plot).child(details)
    }

    fn processes(&self, cx: &mut Context<Self>) -> Div {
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
        let rows = procs.into_iter().take(40).map(|p| {
            let zero = |on: bool, s: String| {
                cell().text_color(rgb(if on { INK } else { INK3 })).child(s)
            };
            table_row()
                .child(
                    name_cell()
                        .flex()
                        .gap(px(6.))
                        .child(div().truncate().child(p.name.clone()))
                        .when(p.count > 1, |d| {
                            d.child(div().text_color(rgb(INK3)).child(format!("×{}", p.count)))
                        }),
                )
                .child(zero(p.cpu >= 0.05, format!("{:.1}%", p.cpu)))
                .child(zero(true, bytes(p.mem as f64)))
                .child(zero(p.gpu >= 0.5, if p.gpu >= 0.5 { format!("{:.0}%", p.gpu) } else { "–".into() }))
                .child(zero(p.vram > 0, if p.vram > 0 { bytes(p.vram as f64) } else { "–".into() }))
        });
        card("Processes", None).child(header).child(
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
            .child(self.cpu(cx).h(px(232.)))
            .child(self.memory(cx).h(px(232.)))
            .child(self.gpu(cx).h(px(232.)))
            .child(self.vram(cx).h(px(232.)));
        let middle = grid()
            .flex_none()
            .child(self.lm_studio(cx).col_span(wide).h(px(290.)))
            .child(self.disk(cx).h(px(290.)))
            .child(self.network(cx).h(px(290.)));
        // On a wide window the tables take whatever height is left.
        let bottom = div()
            .flex()
            .gap(px(10.))
            .when(cols == 4, |d| d.flex_1().min_h(px(200.)))
            .when(cols < 4, |d| d.flex_col().flex_none())
            .child(self.processes(cx).when(cols < 4, |d| d.h(px(320.))).when(cols == 4, |d| d.flex_1()))
            .child(self.requests().when(cols < 4, |d| d.h(px(260.))).when(cols == 4, |d| d.flex_1()));

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(PAGE))
            .text_color(rgb(INK))
            .font_family("Segoe UI")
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
            .when(self.settings_open, |d| d.child(self.settings_panel(cx)))
    }
}
