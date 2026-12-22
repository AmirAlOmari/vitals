//! The dashboard window.

use crate::chart::{self, Area, Ring};
use crate::lm::{self, Link, Phase};
use crate::sys::{Proc, Snapshot};
use crate::Control;
use gpui::prelude::*;
use gpui::*;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const PAGE: u32 = 0x0e0f12;
const CARD: u32 = 0x16181d;
const EDGE: u32 = 0x24272e;
const GRID: u32 = 0x23262d;
const TRACK: u32 = 0x262a32;
const INK: u32 = 0xeceef2;
const INK2: u32 = 0x9aa0ab;
const INK3: u32 = 0x7b818c;
// Series colours, checked for colour-blind separation and contrast on CARD.
const BLUE: u32 = 0x3987e5;
const ORANGE: u32 = 0xd95926;
// Status colours. Always shown next to words, never alone.
const GOOD: u32 = 0x0aac23;
const WARN: u32 = 0xfbb315;
const CRIT: u32 = 0xdc3c3d;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ChartId {
    Cpu,
    Mem,
    Gpu,
    Vram,
    Disk,
    Net,
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Cpu,
    Mem,
    Gpu,
    Vram,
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
    sort: Sort,
    pinned: bool,
    focus: FocusHandle,
}

impl Vitals {
    pub fn new(
        control: Arc<Control>,
        lm_shared: lm::Shared,
        rx: async_channel::Receiver<Snapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            while let Ok(snap) = rx.recv().await {
                if this.update(cx, |v, cx| v.on_sample(snap, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            control,
            lm_shared,
            lm: Default::default(),
            snap: Default::default(),
            hist: Default::default(),
            net_total: (0.0, 0.0),
            last_sample: std::time::Instant::now(),
            areas: HashMap::new(),
            hover: None,
            sort: Sort::Cpu,
            pinned: false,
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
        cx.notify();
    }

    fn interval(&self) -> u64 {
        self.control.interval_ms.load(Ordering::Relaxed)
    }

    fn set_interval(&mut self, ms: u64, cx: &mut Context<Self>) {
        self.control.interval_ms.store(ms, Ordering::Relaxed);
        self.control.wake();
        cx.notify();
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        self.control.paused.fetch_xor(true, Ordering::Relaxed);
        self.last_sample = std::time::Instant::now();
        self.control.wake();
        cx.notify();
    }

    fn toggle_pin(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.pinned = !self.pinned;
        set_topmost(window, self.pinned);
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
            _ => {}
        }
    }

    fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.sort = sort;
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
        let speeds = [(500, "0.5s"), (1000, "1s"), (2000, "2s")].map(|(ms, label)| {
            button(label, self.interval() == ms)
                .id(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_interval(ms, cx)))
        });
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
                    .children(speeds)
                    .child(div().w(px(6.)))
                    .child(
                        button(if paused { "Resume" } else { "Pause" }, paused)
                            .id("pause")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
                    )
                    .child(
                        button("On top", self.pinned)
                            .id("pin")
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_pin(w, cx))),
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

    fn lm_studio(&self, cx: &mut Context<Self>) -> Div {
        let lm = &self.lm;
        let main = lm.models.iter().find(|m| m.phase != Phase::Idle).or(lm.models.first());
        let status = match (&lm.link, main.map(|m| &m.phase)) {
            (Link::Connecting, _) => pill(INK3, "Connecting"),
            (Link::Offline, _) => pill(INK3, "Offline"),
            (_, None) => pill(INK3, "No model loaded"),
            (_, Some(Phase::Idle)) => pill(INK3, "Idle"),
            (_, Some(Phase::Prompt)) => match lm.live.progress {
                Some(p) if p > 0.0 => pill(BLUE, format!("Reading prompt {:.0}%", p * 100.0)),
                _ => pill(BLUE, "Reading prompt"),
            },
            (_, Some(Phase::Generating)) => pill(GOOD, "Generating"),
        };
        let on = self.control.token_stats.load(Ordering::Relaxed);
        let toggle = button("Token stats", on).id("token-stats").on_click(cx.listener(
            |this, _, _, cx| {
                this.control.token_stats.fetch_xor(true, Ordering::Relaxed);
                cx.notify();
            },
        ));
        let right = div().flex().items_center().gap(px(8.)).child(status).child(toggle);
        let card = card("LM Studio", Some(right));
        if lm.link == Link::Offline {
            return card.child(empty(
                "The local server isn't running. Start it in LM Studio under Developer, or run: lms server start",
            ));
        }
        let Some(m) = main else {
            let (n, size) = lm.library;
            return card.child(empty(format!("{n} models on disk, using {}.", gb(size))));
        };

        let unload = m.unload_at.map(|t| {
            format!("unloads in {}", duration(t.saturating_sub(lm::now_ms()) / 1000))
        });
        let mut about: Vec<String> = [&m.params, &m.quant]
            .into_iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect();
        about.push(gb(m.size));
        if m.phase == Phase::Idle {
            about.extend(unload);
        }
        if m.queued > 0 {
            about.push(format!("{} queued", m.queued));
        }
        if lm.models.len() > 1 {
            about.push(format!("+{} more loaded", lm.models.len() - 1));
        }
        let title = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .truncate()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if m.name.is_empty() { m.id.clone() } else { m.name.clone() }),
            )
            .child(
                div().truncate().text_size(px(12.)).text_color(rgb(INK2)).child(about.join("  ·  ")),
            );

        let last = lm.requests.iter().rev().find(|r| r.model == m.id);
        let dash = || "–".to_string();
        let speed = lm.live.tps.or(last.map(|r| r.tps)).map_or_else(dash, |t| format!("{t:.1}"));
        let read = lm.live.prompt_tps.or(last.map(|r| r.prompt_tps));
        // One line high: stats that don't fit a narrow window drop off whole, not clipped.
        let stats = div()
            .flex()
            .flex_wrap()
            .h(px(44.))
            .flex_none()
            .overflow_hidden()
            .gap_x(px(24.))
            .gap_y(px(8.))
            .child(stat("Speed", speed, "tok/s"))
            .child(stat("Prompt speed", read.map_or_else(dash, |t| thousands(t as u64)), "tok/s"))
            .child(stat(
                "First token",
                last.map_or_else(dash, |r| format!("{:.2}", r.prompt_ms / 1000.0)),
                "s",
            ))
            .child(stat("Requests", lm.total_requests.to_string(), ""))
            .child(stat("Tokens written", thousands(lm.total_tokens), ""));

        let speeds: Vec<f32> = lm.requests.iter().map(|r| r.tps).collect();
        let best = speeds.iter().copied().fold(0.0, f32::max);
        let scale = Scale::count(best);
        let history = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(row("Speed by request".into(), if best > 0.0 { format!("best {best:.0} tok/s") } else { String::new() }))
            .child(
                div().flex_1().min_h(px(38.)).py(px(4.)).flex().child(scale.labels()).child(
                    div().flex_1().min_w_0().child(chart::columns(
                        speeds,
                        40,
                        scale.max,
                        rgb(BLUE),
                        rgb(GRID),
                    )),
                ),
            );

        let used = lm.context_used.get(&m.id).copied();
        let usage = self.lm_usage();
        let context = used.map_or(format!("{} max", thousands(m.context)), |u| {
            format!("{} / {}", thousands(u), thousands(m.context))
        });
        let fill = used.map_or(0.0, |u| ratio(u, m.context));
        let resources = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(row("Context".into(), context))
            .child(meter(fill, if fill > 0.85 { WARN } else { BLUE }))
            .child(row("VRAM".into(), gb(usage.vram)))
            .child(row("System RAM".into(), gb(usage.working_set)))
            .child(row("CPU".into(), format!("{:.0}%", usage.cpu)));

        card.child(title)
            .child(stats)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(24.))
                    .text_size(px(12.))
                    .child(history)
                    .child(resources),
            )
            .children(self.lm_note(m, &usage, best, last).map(|(color, text)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.))
                    .text_color(rgb(INK2))
                    .child(dot(color))
                    .child(div().flex_1().min_w_0().child(text))
            }))
    }

    /// The one thing most worth knowing about the model right now.
    fn lm_note(
        &self,
        m: &lm::Model,
        usage: &Proc,
        best: f32,
        last: Option<&lm::Request>,
    ) -> Option<(u32, String)> {
        if let Some(e) = &self.lm.stream_error {
            return Some((WARN, format!("Token stats unavailable: {e}")));
        }
        let fill = ratio(self.lm.context_used.get(&m.id).copied().unwrap_or(0), m.context);
        if fill > 0.85 {
            return Some((WARN, format!("Context is {:.0}% full.", fill * 100.0)));
        }
        // Windows moves GPU allocations here when VRAM runs out.
        if usage.shared_gpu > 512 * 1024 * 1024 {
            return Some((
                WARN,
                format!(
                    "{} of LM Studio's GPU memory is in system RAM instead of VRAM, which is slower.",
                    gb(usage.shared_gpu)
                ),
            ));
        }
        if let Some(r) = last.filter(|r| r.tps > 0.0 && r.tps < best * 0.5) {
            return Some((
                WARN,
                format!("The last reply ran at {:.0} tok/s; the best so far is {best:.0}.", r.tps),
            ));
        }
        (!self.lm.engine.is_empty()).then(|| (INK3, format!("Engine: {}", self.lm.engine)))
    }

    fn processes(&self, cx: &mut Context<Self>) -> Div {
        let mut procs: Vec<&Proc> = self.snap.procs.iter().collect();
        let value = |p: &Proc| match self.sort {
            Sort::Cpu => p.cpu as f64,
            Sort::Mem => p.mem as f64,
            Sort::Gpu => p.gpu as f64,
            Sort::Vram => p.vram as f64,
        };
        procs.sort_by(|a, b| value(b).total_cmp(&value(a)).then(b.mem.cmp(&a.mem)));
        let head = |label: &'static str, sort: Sort| {
            let on = self.sort == sort;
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

    fn requests(&self) -> Div {
        let card = card("LM Studio requests", None);
        if self.lm.requests.is_empty() {
            let on = self.control.token_stats.load(Ordering::Relaxed);
            return card.child(empty(if on {
                "Each request shows up here once a model answers it."
            } else {
                "Token stats are off."
            }));
        }
        let header = table_row()
            .text_color(rgb(INK3))
            .child(name_cell().child("Model"))
            .child(cell().child("When"))
            .child(cell().child("Prompt tok"))
            .child(cell().child("Reply tok"))
            .child(cell().child("First token"))
            .child(cell().child("tok/s"));
        let rows = self.lm.requests.iter().rev().map(|r| {
            table_row()
                .child(name_cell().truncate().child(r.model.clone()))
                .child(cell().text_color(rgb(INK2)).child(ago(r.at.elapsed().as_secs())))
                .child(cell().child(thousands(r.prompt_tokens)))
                .child(cell().child(thousands(r.tokens)))
                .child(cell().child(format!("{:.2} s", r.prompt_ms / 1000.0)))
                .child(cell().child(format!("{:.1}", r.tps)))
        });
        card.child(header).child(
            div()
                .id("request-list")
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
    }
}

// ---- small building blocks ----

fn card(title: &'static str, right: Option<Div>) -> Div {
    div()
        .min_w_0()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .overflow_hidden()
        .rounded(px(10.))
        .bg(rgb(CARD))
        .border_1()
        .border_color(rgb(EDGE))
        .child(
            div()
                .h(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_color(rgb(INK2)).font_weight(FontWeight::MEDIUM).child(title))
                .children(right),
        )
}

fn headline(value: String, unit: &'static str, aside: String) -> Div {
    div()
        .flex()
        .items_end()
        .justify_between()
        .line_height(relative(1.1))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(2.))
                .child(div().text_size(px(30.)).font_weight(FontWeight::SEMIBOLD).child(value))
                .child(div().pb(px(3.)).text_size(px(15.)).text_color(rgb(INK2)).child(unit)),
        )
        .child(div().pb(px(3.)).text_color(rgb(INK2)).child(aside))
}

fn stat(label: &'static str, value: String, unit: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .child(div().text_size(px(12.)).text_color(rgb(INK3)).child(label))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(4.))
                .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(value))
                .child(div().pb(px(3.)).text_size(px(12.)).text_color(rgb(INK2)).child(unit)),
        )
}

fn facts<const N: usize>(items: [(&'static str, String); N]) -> Div {
    div().flex().flex_wrap().gap_x(px(14.)).text_size(px(12.)).children(items.map(|(k, v)| {
        div().flex().gap(px(5.)).child(div().text_color(rgb(INK3)).child(k)).child(v)
    }))
}

fn row(label: String, value: String) -> Div {
    div()
        .flex()
        .justify_between()
        .gap(px(8.))
        .child(div().text_color(rgb(INK3)).truncate().child(label))
        .child(div().flex_none().child(value))
}

fn key(color: u32, label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(dot(color))
        .child(div().text_color(rgb(INK2)).child(label))
        .child(value)
}

fn dot(color: u32) -> Div {
    div().size(px(8.)).flex_none().rounded_full().bg(rgb(color))
}

fn pill(color: u32, label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(1.))
        .rounded(px(9.))
        .bg(rgb(TRACK))
        .text_size(px(12.))
        .child(dot(color))
        .child(label.into())
}

fn meter(fraction: f32, color: u32) -> Div {
    div().h(px(5.)).w_full().rounded(px(3.)).bg(rgb(TRACK)).child(
        div().h_full().rounded(px(3.)).bg(rgb(color)).w(relative(fraction.clamp(0.0, 1.0))),
    )
}

fn button(label: &'static str, on: bool) -> Div {
    div()
        .px(px(9.))
        .py(px(3.))
        .rounded(px(6.))
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(if on { INK } else { INK2 }))
        .when(on, |d| d.bg(rgb(0x2b2f38)))
        .hover(|s| s.bg(rgb(0x2b2f38)).text_color(rgb(INK)))
        .child(label)
}

fn empty(text: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_center()
        .text_color(rgb(INK3))
        .child(text.into())
}

/// A chart's vertical scale, from 0 to a round top value.
struct Scale {
    max: f32,
    /// Top, middle and bottom labels.
    ticks: [String; 3],
    /// Fixed, so the plot doesn't shift sideways when the scale changes.
    width: Pixels,
}

impl Scale {
    fn percent() -> Self {
        Self { max: 100.0, ticks: ["100%", "50%", "0%"].map(String::from), width: px(34.) }
    }

    /// Bytes per second, with all labels in the same unit.
    fn rate(v: f32, floor: f32) -> Self {
        let v = v.max(floor);
        let (unit, name) = [(1024.0, "KB/s"), (1048576.0, "MB/s"), (1073741824.0, "GB/s")]
            .into_iter()
            .find(|(unit, _)| v / unit <= 1000.0)
            .unwrap_or((1073741824.0, "GB/s"));
        let top = round_top(v / unit);
        let ticks = [format!("{} {name}", tick(top)), format!("{} {name}", tick(top / 2.0)), "0".into()];
        Self { max: top * unit, ticks, width: px(60.) }
    }

    fn count(v: f32) -> Self {
        let max = round_top(v.max(1.0));
        Self { max, ticks: [tick(max), tick(max / 2.0), "0".into()], width: px(30.) }
    }

    /// The labels, each centred on its grid line.
    fn labels(&self) -> Div {
        div().w(self.width).flex_none().relative().child(
            div()
                .absolute()
                .top(px(-6.))
                .bottom(px(-6.))
                .right(px(7.))
                .flex()
                .flex_col()
                .items_end()
                .justify_between()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(rgb(INK2))
                .children(self.ticks.clone().map(|t| div().whitespace_nowrap().child(t))),
        )
    }
}

fn table_row() -> Div {
    div().h(px(24.)).flex_none().flex().items_center().text_size(px(12.))
}

fn name_cell() -> Div {
    div().flex_1().min_w_0()
}

fn cell() -> Div {
    div().w(px(76.)).flex_none().flex().justify_end()
}

fn set_topmost(window: &Window, on: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    let _ = unsafe { SetWindowPos(HWND(h.hwnd.get() as *mut _), Some(after), 0, 0, 0, 0, flags) };
}

// ---- formatting ----

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

fn ratio(a: u64, b: u64) -> f32 {
    if b == 0 { 0.0 } else { (a as f64 / b as f64) as f32 }
}

fn pct(a: u64, b: u64) -> f32 {
    ratio(a, b) * 100.0
}

fn percent(v: f32) -> String {
    format!("{v:.0}%")
}

fn gb_n(b: u64) -> String {
    format!("{:.1}", b as f64 / GIB)
}

fn gb(b: u64) -> String {
    format!("{} GB", gb_n(b))
}

fn bytes(b: f64) -> String {
    match b {
        b if b >= GIB => format!("{:.1} GB", b / GIB),
        b if b >= 1048576.0 => format!("{:.0} MB", b / 1048576.0),
        b => format!("{:.0} KB", b / 1024.0),
    }
}

fn rate(b: f32) -> String {
    let b = b as f64;
    match b {
        b if b >= GIB => format!("{:.2} GB/s", b / GIB),
        b if b >= 1048576.0 => format!("{:.1} MB/s", b / 1048576.0),
        b => format!("{:.0} KB/s", b / 1024.0),
    }
}

fn bits(bps: u64) -> String {
    match bps as f64 {
        b if b >= 1e9 => format!("{} Gbps", b / 1e9),
        b => format!("{:.0} Mbps", b / 1e6),
    }
}

/// A round number at or just above `v` whose half is round too.
fn round_top(v: f32) -> f32 {
    let p = 10f32.powi(v.log10().floor() as i32);
    [1.0, 2.0, 4.0, 6.0, 8.0].into_iter().map(|m| m * p).find(|t| *t >= v).unwrap_or(10.0 * p)
}

fn tick(v: f32) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(String::from).unwrap_or(s)
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn duration(s: u64) -> String {
    match s {
        s if s >= 86400 => format!("{}d {}h", s / 86400, s / 3600 % 24),
        s if s >= 3600 => format!("{}h {}m", s / 3600, s / 60 % 60),
        s if s >= 60 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

fn ago(s: u64) -> String {
    if s < 5 { "now".into() } else { format!("{} ago", duration(s)) }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that would pull in GPUI's own `test` macro.
    use super::{Scale, bits, duration, pct, rate, thousands};

    #[test]
    fn formats() {
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(999), "999");
        assert_eq!(duration(90061), "1d 1h");
        assert_eq!(bits(2_500_000_000), "2.5 Gbps");
        assert_eq!(rate(3.2e6), "3.1 MB/s");
        assert_eq!(pct(1, 0), 0.0);
    }

    #[test]
    fn scales() {
        const MB: f32 = 1048576.0;
        let rate = |v| Scale::rate(v, 102400.0);
        assert_eq!(rate(0.0).ticks, ["100 KB/s", "50 KB/s", "0"]);
        assert_eq!(rate(1010.0 * 1024.0).ticks, ["1 MB/s", "0.5 MB/s", "0"]);
        assert_eq!(rate(3.2 * MB).ticks, ["4 MB/s", "2 MB/s", "0"]);
        assert_eq!(rate(1020.0 * MB).ticks, ["1 GB/s", "0.5 GB/s", "0"]);
        assert_eq!(Scale::count(0.0).ticks, ["1", "0.5", "0"]);
        assert_eq!(Scale::count(69.0).ticks, ["80", "40", "0"]);
        // Nothing may be drawn above the top label.
        for i in 0..4000 {
            let v = 1.013f32.powi(i % 2000) * 100.0;
            if v < 1e12 {
                assert!(rate(v).max >= v * 0.99999, "{v}");
            }
        }
    }
}
