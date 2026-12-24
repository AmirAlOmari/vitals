//! The charts of the computer's parts, and LM Studio's card.

use crate::app::{App, Target};
use crate::plot::{BLOCKS, Plot};
use crate::style::*;
use crate::view::boxed;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::text::{Line, Span};
use vitals_core::format::*;
use vitals_core::insight::{CONTEXT_FULL, OFFLINE, Tone};
use vitals_core::lm::Link;
use vitals_core::timeline::Chart;

/// What a chart's card says, whatever its size.
struct Tile {
    title: String,
    value: String,
    /// For the right corner, longest first.
    about: Vec<String>,
    /// More to know, most important first, where there is room.
    facts: Vec<Line<'static>>,
}

fn fact(label: &str, value: String) -> Vec<Span<'static>> {
    vec![Span::styled(format!("{label} "), dim()), value.into(), "   ".into()]
}

fn facts<const N: usize>(all: [(&str, String); N]) -> Line<'static> {
    Line::from(all.into_iter().flat_map(|(l, v)| fact(l, v)).collect::<Vec<_>>())
}

/// A bar that is filled from the left with one or more colours.
fn meter(width: u16, parts: &[(f32, Color)]) -> Line<'static> {
    let mut left = width as usize;
    let mut spans = Vec::new();
    for &(share, color) in parts {
        let n = ((share.clamp(0.0, 1.0) * width as f32).round() as usize).min(left);
        left -= n;
        spans.push(Span::styled("━".repeat(n), color));
    }
    spans.push(Span::styled("━".repeat(left), faint()));
    Line::from(spans)
}

/// One of a few heights, for values from 0 to 1. Braille unless the font has partial blocks, which
/// the classic Windows console lacks.
fn bar(share: f32) -> char {
    if rich() {
        return BLOCKS[(share.clamp(0.0, 1.0) * 8.0).ceil().max(1.0) as usize];
    }
    let i = (share.clamp(0.0, 1.0) * 4.0).ceil() as usize;
    ['⣀', '⣀', '⣤', '⣶', '⣿'][i]
}

/// The short and long names and colours of a chart's lines.
fn series(chart: Chart) -> &'static [(&'static str, &'static str)] {
    match chart {
        Chart::Disk => &[("R", "Read"), ("W", "Write")],
        Chart::Net => &[("↓", "Down"), ("↑", "Up")],
        _ => &[("", "")],
    }
}

impl App {
    fn about(&self, chart: Chart, width: u16) -> Tile {
        let s = &self.session.snap;
        let no_gpu = |title: &str| Tile {
            title: title.into(),
            value: String::new(),
            about: vec!["not found".into()],
            facts: Vec::new(),
        };
        let percent = |v: f32| format!("{v:.0}%");
        match chart {
            Chart::Cpu => {
                let ghz = format!("{:.2} GHz", s.ghz);
                let about = match self.session.cpu_temp().map(|t| degrees(t.celsius)) {
                    Some(t) => vec![format!("{ghz} · {t}"), t],
                    None => vec![ghz],
                };
                // As wide as fits, in whole characters per core.
                let each = (width as usize / s.cores.len().max(1)).clamp(1, 3);
                let core = |c: &f32| bar(c / 100.0).to_string().repeat(each);
                let cores: String = s.cores.iter().map(core).collect();
                let counts = [
                    ("Processes", s.processes.to_string()),
                    ("Threads", thousands(s.threads as u64)),
                ];
                let facts = vec![Line::styled(cores, blue()), facts(counts)];
                Tile { title: "CPU".into(), value: percent(s.cpu), about, facts }
            }
            Chart::Mem => {
                let used = gb(s.mem_used);
                let commit = format!("{} / {}", gb_n(s.commit), gb(s.commit_limit));
                Tile {
                    title: "Memory".into(),
                    value: percent(pct(s.mem_used, s.mem_total)),
                    about: vec![format!("{used} of {}", gb(s.mem_total)), used],
                    facts: vec![
                        facts([(self.session.words.commit, commit)]),
                        facts([("Cached", gb(s.mem_cached))]),
                    ],
                }
            }
            Chart::Gpu => {
                let Some(g) = &s.gpu else { return no_gpu("GPU") };
                // A card that is asleep doesn't say how warm it is.
                let about = match g.temp {
                    0 => vec![g.name.clone()],
                    t => vec![format!("{} · {t} °C", g.name), format!("{t} °C")],
                };
                let clock = format!("{} MHz", thousands(g.core_mhz as u64));
                let fan = g.fan.map_or("n/a".into(), |f| format!("{f}%"));
                Tile {
                    title: "GPU".into(),
                    value: percent(g.util),
                    about,
                    facts: vec![
                        facts([("Power", power(g.watts, g.watts_limit))]),
                        facts([("Clock", clock), ("Fan", fan)]),
                    ],
                }
            }
            Chart::Vram => {
                let Some(g) = &s.gpu else { return no_gpu("VRAM") };
                let lm = self.session.lm_usage().vram.min(g.vram_used);
                let share = |b: u64| ratio(b, g.vram_total);
                let other = g.vram_used - lm;
                let key = |color: Color, label: &str, bytes: u64| {
                    let mut v = vec![Span::styled("● ", color)];
                    v.extend(fact(label, gb(bytes)));
                    v
                };
                let mut legend = key(blue(), "LM Studio", lm);
                legend.extend(key(tone(Tone::Quiet), "Other", other));
                let parts = [(share(lm), blue()), (share(other), tone(Tone::Quiet))];
                let mut facts = vec![meter(width, &parts), legend.into()];
                facts.extend(
                    g.reserved
                        .map(|r| Line::styled(format!("{} set aside, rest is RAM", gb(r)), dim())),
                );
                Tile {
                    title: if g.reserved.is_some() { "GPU memory" } else { "VRAM" }.into(),
                    value: percent(pct(g.vram_used, g.vram_total)),
                    about: vec![
                        format!("{} of {}", gb(g.vram_used), gb(g.vram_total)),
                        gb(g.vram_used),
                    ],
                    facts,
                }
            }
            Chart::Disk => {
                let mut facts: Vec<Line> = Vec::new();
                for v in &s.volumes {
                    let used = 1.0 - ratio(v.free, v.total);
                    let color = if used > 0.95 { tone(Tone::Warn) } else { blue() };
                    let mut line = meter(10, &[(used, color)]);
                    line.spans.push(" ".into());
                    line.spans.extend(fact(&v.name, format!("{} free", gb(v.free))));
                    facts.push(line);
                }
                facts.extend(s.disks.iter().map(|d| {
                    let busy = format!("{:.0}% busy · {:.1} ms", d.active, d.latency_ms);
                    Line::from(fact(&d.name, busy))
                }));
                Tile { title: "Disk".into(), value: String::new(), about: Vec::new(), facts }
            }
            Chart::Net => {
                let (down, up) = self.session.net_total;
                let mut lines = vec![facts([("Received", bytes(down)), ("Sent", bytes(up))])];
                lines.extend(s.nets.iter().map(|n| Line::from(fact(&n.name, link(n.link_bps)))));
                let title = "Network".into();
                Tile { title, value: String::new(), about: Vec::new(), facts: lines }
            }
            // Neither has a card like the others.
            Chart::Lm | Chart::Temps => no_gpu(""),
        }
    }

    /// The latest values of a chart with two lines.
    fn legend(&self, chart: Chart, width: u16) -> Line<'static> {
        let metrics = self.session.charts.metrics(chart);
        let metrics = metrics.iter().zip([blue(), orange()]).zip(series(chart));
        let line = |long: bool| {
            let one = |((&metric, color), &(short, name)): ((&usize, Color), &(&str, &str))| {
                let name = if long { format!("● {name} ") } else { format!("{short} ") };
                let value = rate(self.session.charts.last(metric));
                [Span::styled(name, bold().fg(color)), format!("{value}  ").into()]
            };
            Line::from(metrics.clone().flat_map(one).collect::<Vec<_>>())
        };
        Some(line(true)).filter(|l| l.width() <= width as usize).unwrap_or_else(|| line(false))
    }

    pub fn tile(&mut self, f: &mut Frame, area: Rect, chart: Chart) {
        let Tile { mut title, mut value, about, mut facts } =
            self.about(chart, area.width.saturating_sub(2));
        let charts = &self.session.charts;
        if let Some(m) = charts.picked(chart) {
            title = match m.label.strip_prefix(&title) {
                Some(_) => m.label.clone(),
                None => format!("{title}: {}", m.label),
            };
            value = self.now(chart);
        }
        let two = charts.metrics(chart).len() > 1;
        let warning = self.session.warning(chart);
        let warning = warning.map(|(t, text)| Span::styled(text, bold().fg(tone(t))));
        let symbol = icon(match chart {
            Chart::Cpu => icon::CPU_64_BIT,
            Chart::Mem => icon::MEMORY,
            Chart::Gpu => icon::EXPANSION_CARD,
            Chart::Vram => icon::CHIP,
            Chart::Disk => icon::HARDDISK,
            Chart::Net => icon::ETHERNET,
            Chart::Lm | Chart::Temps => icon::THERMOMETER,
        });
        // The keys act on this one.
        let style = if self.chart == chart { bold() } else { dim() };
        let name = Span::styled(format!(" {symbol}{title} "), style);
        self.targets.push((Rect { height: 1, ..area }, Target::Title(chart)));
        let mut head = Line::from(vec![name, Span::styled(value.clone(), bold())]);
        if area.height < 3 {
            if two {
                head.spans.extend(self.legend(chart, 0).spans);
            }
            head.spans.push(" ".into());
            head.spans.extend(warning);
            return f.render_widget(head, area);
        }
        if !value.is_empty() {
            head.spans.push(" ".into());
        }
        let mut notes: Vec<Line> = Vec::new();
        for text in about {
            let text = Span::styled(text, dim());
            notes.push(match &warning {
                Some(w) => Line::from(vec![w.clone(), "  ".into(), text]),
                None => text.into(),
            });
        }
        notes.extend(warning.map(Line::from));
        let mut inner = boxed(f, area, head, notes);
        if two {
            f.render_widget(self.legend(chart, inner.width), Rect { height: 1, ..inner });
            inner = Rect { y: inner.y + 1, height: inner.height - 1, ..inner };
        }
        // The chart comes first. Six lines let it have times below.
        facts.truncate(inner.height.saturating_sub(6) as usize);
        let [chart_area, below] = split_bottom(inner, facts.len() as u16);
        self.chart(f, chart_area, chart);
        for (i, line) in facts.into_iter().enumerate() {
            f.render_widget(line, Rect { y: below.y + i as u16, height: 1, ..below });
        }
    }

    pub fn chart(&mut self, f: &mut Frame, area: Rect, chart: Chart) {
        let t = &self.session.charts;
        let scale = t.scale(chart);
        let interval = self.session.interval();
        let labels = area.width >= 22 && area.height >= 2;
        let left = if labels { scale.width as u16 + 1 } else { 0 };
        let times = (labels && area.width >= 36 && area.height >= 6) as u16;
        let [plot, below] =
            split_bottom(Rect { x: area.x + left, width: area.width - left, ..area }, times);
        if plot.is_empty() {
            return;
        }
        if labels {
            let [top, middle, bottom] = &scale.ticks;
            let mut label = |y: u16, text: &String| {
                let at = Rect::new(area.x, plot.y + y, left - 1, 1);
                f.render_widget(Line::styled(text.clone(), dim()).right_aligned(), at);
            };
            label(0, top);
            label(plot.height - 1, bottom);
            if plot.height >= 5 {
                label(plot.height / 2, middle);
            }
        }
        if times > 0 {
            let [a, b, c] = t.time_ticks(interval, &*self.session.time);
            f.render_widget(Line::styled(a, dim()), below);
            f.render_widget(Line::styled(b, dim()).centered(), below);
            f.render_widget(Line::styled(c, dim()).right_aligned(), below);
        }
        let colors = [(blue(), deep_blue()), (orange(), deep_orange())];
        let metrics = t.metrics(chart);
        let lines = metrics.iter().zip(colors).map(|(m, (c, deep))| (t.line(*m), c, deep));
        let mark = self.detail.as_ref().and_then(|d| t.back_of(d.t, interval));
        let alerts = self.session.alerts_in(chart).into_iter().map(|a| a.0);
        let widget = Plot {
            lines: lines.collect(),
            slots: t.slots(),
            max: scale.max,
            mark,
            selected: self.drag.filter(|d| d.0 == chart && d.1 != d.2).map(|d| (d.1, d.2)),
            alerts: (alerts.collect(), tone(Tone::Warn)),
            solid: rich().then_some(shade),
        };
        f.render_widget(widget, plot);
        self.targets.push((plot, Target::Chart(chart)));
    }

    /// The values of a chart at a moment, like the window shows under the mouse.
    pub fn reading(&self, chart: Chart, back: usize) -> Option<String> {
        let s = &self.session;
        s.charts.reading(chart, back, s.interval(), &*s.time)
    }

    /// The latest reading of the number that was picked for a chart.
    fn now(&self, chart: Chart) -> String {
        let t = &self.session.charts;
        let v = t.metrics(chart).first().and_then(|m| t.recent(*m, 1).pop());
        v.filter(|v| v.is_finite()).map_or("–".into(), t.unit(chart).format())
    }

    // ---- LM Studio ----

    fn lm_status(&self) -> Span<'static> {
        let (mood, text) = self.session.lm.status();
        Span::styled(format!("● {text}"), tone(mood))
    }

    pub fn lm_line(&self, f: &mut Frame, area: Rect) {
        let lm = &self.session.lm;
        let name = format!(" {}LM Studio ", icon(icon::ROBOT));
        let mut line = Line::from(vec![Span::styled(name, dim()), self.lm_status()]);
        if let Some(m) = lm.main_model() {
            let name = if m.name.is_empty() { &m.id } else { &m.name };
            line.spans.extend(["  ".into(), Span::styled(name.clone(), bold()), "  ".into()]);
            let (label, value, unit) = lm.stats(m)[0].clone();
            line.spans.extend(fact(label, format!("{value} {unit}")));
            line.spans.extend(fact("Context", lm.context(m).1));
        } else if lm.link == Link::Online {
            line.spans.push(Span::styled(format!("  {}", lm.nothing_loaded()), dim()));
        }
        f.render_widget(line, area);
    }

    pub fn lm_card(&mut self, f: &mut Frame, area: Rect) {
        let style = if self.chart == Chart::Lm { bold() } else { dim() };
        let title = Line::styled(format!(" {}LM Studio ", icon(icon::ROBOT)), style);
        self.targets.push((Rect { height: 1, ..area }, Target::Title(Chart::Lm)));
        let inner = boxed(f, area, title, vec![self.lm_status().into()]);
        let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
        let lm = &self.session.lm;
        if lm.link == Link::Offline {
            return crate::lists::say(f, inner, OFFLINE);
        }
        let Some(m) = lm.main_model() else {
            return crate::lists::say(f, inner, &lm.nothing_loaded());
        };
        let name = if m.name.is_empty() { m.id.clone() } else { m.name.clone() };
        let about = lm.about(m).replace("  ·  ", " · ");
        let mut stats = Line::default();
        for (label, value, unit) in lm.stats(m) {
            let next = fact(label, format!("{value} {unit}").trim().into());
            let width: usize = next.iter().map(Span::width).sum();
            // Whole ones only.
            if stats.width() + width > inner.width as usize + 3 {
                break;
            }
            stats.spans.extend(next);
        }
        let usage = self.session.lm_usage();
        let (fill, words) = lm.context(m);
        let color = if fill > CONTEXT_FULL { tone(Tone::Warn) } else { blue() };
        let mut context = Line::from(vec![Span::styled("Context ", dim())]);
        context.spans.extend(meter((inner.width / 3).min(40), &[(fill, color)]).spans);
        context.spans.push(format!(" {words}").into());
        let note = lm.note(m, &usage).map(|(mood, text)| {
            Line::from(vec![Span::styled("● ", tone(mood)), Span::styled(text, dim())])
        });
        let resources = facts([
            ("VRAM", gb(usage.vram)),
            ("System RAM", gb(usage.working_set)),
            ("CPU", percent(usage.cpu)),
        ]);
        let mut lines = vec![
            Line::from(vec![Span::styled(name, bold()), Span::styled(format!("  {about}"), dim())]),
            stats,
            context,
        ];
        lines.extend(note);
        lines.push(resources);
        lines.truncate(inner.height as usize);
        let used = lines.len() as u16;
        for (i, line) in lines.into_iter().enumerate() {
            f.render_widget(line, Rect { y: inner.y + i as u16, height: 1, ..inner });
        }
        // What is left goes to the speed of the latest requests.
        let rest = Rect { y: inner.y + used, height: inner.height - used, ..inner };
        let speeds = lm.speeds(m, inner.width as usize / 2);
        let best = speeds.iter().copied().fold(0.0, f32::max);
        let picked = self.session.charts.picked(Chart::Lm).map(|m| m.label.clone());
        if let Some(label) = picked.filter(|_| rest.height >= 3) {
            let head = Line::from(vec![
                Span::styled(format!("{label} "), dim()),
                Span::styled(self.now(Chart::Lm), bold()),
            ]);
            f.render_widget(head, Rect { y: rest.y + 1, height: 1, ..rest });
            let area = Rect { y: rest.y + 2, height: rest.height - 2, ..rest };
            return self.chart(f, area, Chart::Lm);
        }
        if rest.height < 3 || speeds.is_empty() {
            return;
        }
        let label = format!("Speed by request, best {best:.0} tok/s");
        f.render_widget(Line::styled(label, dim()), Rect { y: rest.y + 1, height: 1, ..rest });
        let bars = Rect { y: rest.y + 2, height: rest.height - 2, ..rest };
        for y in 0..bars.height {
            let from_bottom = (bars.height - 1 - y) as f32;
            let part = |v: &f32| {
                let level = v / best.max(1.0) * bars.height as f32 - from_bottom;
                let full = if level > 0.0 { bar(level) } else { ' ' };
                format!("{full} ")
            };
            let row: String = speeds.iter().map(part).collect();
            f.render_widget(Line::styled(row, blue()), Rect { y: bars.y + y, height: 1, ..bars });
        }
    }
}

/// Cuts `n` lines off the bottom.
fn split_bottom(area: Rect, n: u16) -> [Rect; 2] {
    let n = n.min(area.height);
    let top = Rect { height: area.height - n, ..area };
    [top, Rect { y: top.bottom(), height: n, ..area }]
}
