//! The charts' data over time: the live window, saved history, and what caused a peak.

use super::chart::{self, Marks, POINTS, Ring, Series};
use super::widgets::*;
use super::{ChartId, Vitals};
use crate::core::history::{self, Causes, METRICS, Store, Values, View};
use crate::core::model::{Proc, Snapshot};
use crate::core::now;
use crate::core::ports::{HistoryLog, LocalTime};
use gpui::prelude::*;
use gpui::*;
use std::collections::VecDeque;

/// Positions in [`Values`].
pub const CPU: usize = 0;
pub const MEM: usize = 1;
pub const GPU: usize = 2;
pub const VRAM: usize = 3;
pub const READ: usize = 4;
pub const WRITE: usize = 5;
pub const DOWN: usize = 6;
pub const UP: usize = 7;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Range {
    Live,
    Hour,
    Day,
    Week,
}

impl Range {
    pub const ALL: [(Range, &str); 4] =
        [(Range::Live, "Live"), (Range::Hour, "1h"), (Range::Day, "24h"), (Range::Week, "7d")];

    /// Seconds covered, for the saved ranges.
    fn span(self) -> u32 {
        match self {
            Range::Live => 0,
            Range::Hour => 3600,
            Range::Day => 86_400,
            Range::Week => 7 * 86_400,
        }
    }
}

const SLOTS: usize = 240;

pub struct Timeline {
    pub range: Range,
    live: [Ring; METRICS],
    /// When each live reading was taken, and what was busy then.
    moments: VecDeque<(f64, Causes)>,
    store: Store,
    view: View,
    view_end: u32,
}

/// A clicked moment.
pub struct Detail {
    chart: ChartId,
    t: f64,
    /// True when this is the peak of a longer stretch rather than one reading.
    peak: bool,
    causes: Causes,
}

impl Timeline {
    pub fn new(log: Box<dyn HistoryLog>) -> Self {
        Self {
            range: Range::Live,
            live: Default::default(),
            moments: VecDeque::new(),
            store: Store::new(log, now() as u32),
            view: View::default(),
            view_end: 0,
        }
    }

    pub fn push(&mut self, s: &Snapshot) {
        let mut v: Values = [f32::NAN; METRICS];
        v[CPU] = s.cpu;
        v[MEM] = pct(s.mem_used, s.mem_total);
        if let Some(g) = &s.gpu {
            v[GPU] = g.util;
            v[VRAM] = pct(g.vram_used, g.vram_total);
        }
        v[READ] = s.disks.iter().map(|d| d.read).sum::<f64>() as f32;
        v[WRITE] = s.disks.iter().map(|d| d.write).sum::<f64>() as f32;
        v[DOWN] = s.nets.iter().map(|n| n.down).sum::<f64>() as f32;
        v[UP] = s.nets.iter().map(|n| n.up).sum::<f64>() as f32;

        let store = &mut self.store;
        let ids: Vec<u16> = s.procs.iter().map(|p| store.intern(&p.name)).collect();
        let top =
            |f: fn(&Proc) -> f32| history::top(s.procs.iter().zip(&ids).map(|(p, id)| (*id, f(p))));
        let causes = [
            top(|p| p.cpu),
            top(|p| p.mem as f32),
            top(|p| p.gpu),
            top(|p| p.vram as f32),
            top(|p| p.io),
        ];

        let t = now();
        self.live.iter_mut().zip(v).for_each(|(ring, v)| ring.push(v));
        if self.moments.len() == POINTS {
            self.moments.pop_front();
        }
        self.moments.push_back((t, causes));
        if self.store.push(t as u32, &v, &causes) {
            self.refresh_view();
        }
    }

    pub fn finish(&mut self) {
        self.store.finish();
    }

    pub fn set_range(&mut self, range: Range) {
        self.range = range;
        self.refresh_view();
    }

    fn refresh_view(&mut self) {
        let span = self.range.span();
        if span > 0 {
            // Whole slots, so the picture doesn't shimmer as time moves on.
            let slot = span / SLOTS as u32;
            self.view_end = (now() as u32 / slot + 1) * slot;
            self.view = self.store.view(self.view_end, span, SLOTS);
        }
    }

    pub fn last(&self, metric: usize) -> f32 {
        self.live[metric].last()
    }

    fn slots(&self) -> usize {
        if self.range == Range::Live { POINTS } else { SLOTS }
    }

    /// The live line, whatever range the main window shows. Only the newest half, for the strip.
    pub fn live(&self, metric: usize, color: u32) -> Series {
        let mut values = self.live[metric].values();
        values.drain(..values.len().saturating_sub(POINTS / 2));
        Series { values, peaks: Vec::new(), color: rgb(color) }
    }

    fn series(&self, metric: usize, color: u32) -> Series {
        let (values, peaks) = if self.range == Range::Live {
            (self.live[metric].values(), Vec::new())
        } else {
            (self.view.avg[metric].clone(), self.view.max[metric].clone())
        };
        Series { values, peaks, color: rgb(color) }
    }

    /// The highest reading on screen.
    pub fn highest(&self, metric: usize) -> f32 {
        let s = self.series(metric, 0);
        s.values.iter().chain(&s.peaks).copied().filter(|v| v.is_finite()).fold(0.0, f32::max)
    }

    /// Seconds covered by one slot.
    fn slot_s(&self, interval_ms: u64) -> f64 {
        if self.range == Range::Live {
            interval_ms as f64 / 1000.0
        } else {
            self.range.span() as f64 / SLOTS as f64
        }
    }

    /// The time shown `back` slots from the right edge.
    fn time_at(&self, back: usize, interval_ms: u64) -> f64 {
        let slot = self.slot_s(interval_ms);
        if self.range != Range::Live {
            return self.view_end as f64 - (back as f64 + 0.5) * slot;
        }
        match self.moments.len().checked_sub(back + 1) {
            Some(i) => self.moments[i].0,
            // Left of the first reading: where it would have been.
            None => {
                let first = self.moments.front().map_or_else(now, |m| m.0);
                first - (back + 1 - self.moments.len()) as f64 * slot
            }
        }
    }

    /// The slot that shows time `t`, if it is on screen.
    fn back_of(&self, t: f64, interval_ms: u64) -> Option<usize> {
        if self.range == Range::Live {
            let i = self.moments.iter().position(|m| m.0 >= t - 0.001)?;
            return (t >= self.moments[0].0 - 0.001).then_some(self.moments.len() - 1 - i);
        }
        let back = (self.view_end as f64 - t) / self.slot_s(interval_ms);
        (back >= 0.0 && back < SLOTS as f64).then_some(back as usize)
    }
}

impl Vitals {
    pub fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.time.set_range(range);
        self.hover = None;
        cx.notify();
    }

    pub(super) fn plot(
        &mut self,
        id: ChartId,
        lines: &[(&'static str, usize, u32)],
        scale: Scale,
        format: fn(f32) -> String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let interval = self.interval();
        let t = &self.time;
        let slots = t.slots();
        let series: Vec<Series> = lines.iter().map(|&(_, m, c)| t.series(m, c)).collect();
        let hover = self.hover.filter(|h| h.0 == id).map(|h| h.1);
        let pinned = self.detail.as_ref().and_then(|d| t.back_of(d.t, interval));
        let tip = hover.and_then(|back| {
            let values: Vec<String> = series
                .iter()
                .zip(lines)
                .filter_map(|(s, (name, ..))| {
                    let i = s.values.len().checked_sub(back + 1)?;
                    let v = Some(s.values[i]).filter(|v| v.is_finite())?;
                    let mut text = format(v);
                    // Only worth the space when the peak was clearly higher.
                    if let Some(p) = s.peaks.get(i).filter(|p| format(**p) != text) {
                        text += &format!(" (peak {})", format(*p));
                    }
                    Some(if name.is_empty() { text } else { format!("{name} {text}") })
                })
                .collect();
            let when = when(t.time_at(back, interval), t.range, &*self.os.time);
            (!values.is_empty()).then(|| format!("{}  ·  {when}", values.join("  ")))
        });

        let area = self.areas.entry(id).or_default().clone();
        let (hit, clicked) = (area.clone(), area.clone());
        let metrics: Vec<usize> = lines.iter().map(|l| l.1).collect();
        let plot = div()
            .id(("plot", id as usize))
            .relative()
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .child(chart::lines(series, slots, scale.max, Marks { hover, pinned }, rgb(GRID), area))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let next = chart::sample_at(&hit, e.position, slots).map(|b| (id, b));
                if next != this.hover {
                    this.hover = next;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    if let Some(back) = chart::sample_at(&clicked, e.position, slots) {
                        this.explain(id, &metrics, back);
                        cx.notify();
                    }
                }),
            )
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
                        .whitespace_nowrap()
                        .child(tip),
                )
            });
        let ticks = self.time_ticks(interval);
        let width = scale.width;
        div()
            .flex_1()
            .min_h(px(66.))
            .pt(px(4.))
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().child(scale.labels()).child(plot))
            .child(
                div()
                    .h(px(14.))
                    .flex_none()
                    .ml(width)
                    .pt(px(2.))
                    .flex()
                    .justify_between()
                    .text_size(px(10.))
                    .line_height(px(12.))
                    .text_color(rgb(INK2))
                    .children(ticks),
            )
    }

    /// Labels for the left edge, the middle and the right edge.
    fn time_ticks(&self, interval: u64) -> [String; 3] {
        let t = &self.time;
        let at = |back| t.time_at(back, interval);
        let label = |time: f64| match t.range {
            Range::Live => short_age(now() - time),
            Range::Hour | Range::Day => self.os.time.clock(time, false),
            Range::Week => self.os.time.weekday(time),
        };
        let last = t.slots() - 1;
        [label(at(last)), label(at(last / 2)), "now".into()]
    }

    /// Opens or closes the list of what was busy at a point on a chart.
    fn explain(&mut self, chart: ChartId, metrics: &[usize], back: usize) {
        let interval = self.interval();
        let t = &self.time;
        let same = |d: &Detail| d.chart == chart && t.back_of(d.t, interval) == Some(back);
        if self.detail.as_ref().is_some_and(same) {
            self.detail = None;
            return;
        }
        self.detail =
            if t.range == Range::Live {
                let i = t.moments.len().checked_sub(back + 1);
                i.map(|i| Detail { chart, t: t.moments[i].0, peak: false, causes: t.moments[i].1 })
            } else {
                // Of two lines, the higher one is what drew the click.
                let i = t.slots() - 1 - back;
                let high =
                    |m: &&usize| Some(t.view.max[**m][i]).filter(|v| v.is_finite()).unwrap_or(-1.0);
                let metric = metrics.iter().max_by(|a, b| high(a).total_cmp(&high(b)));
                let slot = t.range.span() / SLOTS as u32;
                let from = t.view_end - (back as u32 + 1) * slot;
                metric
                    .and_then(|&m| t.store.peak(m, from, from + slot))
                    .map(|(time, causes)| Detail { chart, t: time as f64, peak: true, causes })
            };
    }

    /// Takes the place of the process list while a moment is selected.
    pub fn busy_card(&self, d: &Detail, cx: &mut Context<Self>) -> Div {
        let back = button("Back to live", false).id("back-to-live").on_click(cx.listener(
            |this, _, _, cx| {
                this.detail = None;
                cx.notify();
            },
        ));
        let own = match d.chart {
            ChartId::Cpu => history::group_of(CPU),
            ChartId::Mem => history::group_of(MEM),
            ChartId::Gpu => history::group_of(GPU),
            ChartId::Vram => history::group_of(VRAM),
            ChartId::Disk => history::group_of(READ),
            ChartId::Net => history::group_of(DOWN),
        };
        type Group = (&'static str, fn(f32) -> String);
        let groups: [Group; history::GROUPS] = [
            ("CPU", |v| format!("{v:.1}%")),
            ("Memory", |v| bytes(v as f64)),
            ("GPU", percent),
            ("VRAM", |v| bytes(v as f64)),
            ("Reads and writes", rate),
        ];
        let mut order: Vec<usize> = (0..groups.len()).collect();
        order.sort_by_key(|g| Some(*g) != own);
        let blocks = order.into_iter().map(|g| {
            let (title, format) = groups[g];
            let rows: Vec<_> = d.causes[g]
                .iter()
                .filter(|c| c.0 != 0)
                .map(|&(id, v)| row_ink(self.time.store.name(id).to_string(), format(v)))
                .collect();
            let none = rows.is_empty();
            div()
                .w(px(170.))
                .flex_grow(1.)
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_color(rgb(if Some(g) == own { INK } else { INK3 }))
                        .when(Some(g) == own, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(title),
                )
                .children(rows)
                .when(none, |d| d.child(div().text_color(rgb(INK3)).child("Nothing notable")))
        });
        let what = if d.peak { "at the peak around" } else { "at" };
        let note = own.is_none().then(|| {
            div()
                .text_size(px(12.))
                .text_color(rgb(INK2))
                .child("The system doesn't record which program used the network. This is what else was busy.")
        });
        card("Busiest programs", Some(div().child(back)))
            .child(div().child(format!("Busiest {what} {}", moment(d.t, &*self.os.time))))
            .children(note)
            .child(
                div()
                    .id("busy-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_wrap()
                    .content_start()
                    .gap_x(px(22.))
                    .gap_y(px(12.))
                    .text_size(px(12.))
                    .children(blocks)
                    // Empty columns keep the last row lined up with the ones above.
                    .children((0..3).map(|_| div().w(px(170.)).flex_grow(1.))),
            )
    }
}

fn row_ink(label: String, value: String) -> Div {
    div()
        .flex()
        .justify_between()
        .gap(px(8.))
        .child(div().min_w_0().truncate().child(label))
        .child(div().flex_none().text_color(rgb(INK2)).child(value))
}

/// A point in time, as precisely as the range can tell.
fn when(t: f64, range: Range, time: &dyn LocalTime) -> String {
    match range {
        Range::Live => {
            let age = (now() - t).max(0.0);
            if age < 1.5 { "now".into() } else { format!("{age:.0}s ago") }
        }
        Range::Hour => time.clock(t, true),
        Range::Day => time.clock(t, false),
        Range::Week => format!("{} {}", time.weekday(t), time.clock(t, false)),
    }
}

fn moment(t: f64, time: &dyn LocalTime) -> String {
    let clock = time.clock(t, true);
    if now() - t > 20.0 * 3600.0 { format!("{clock} on {}", time.weekday(t)) } else { clock }
}

fn short_age(s: f64) -> String {
    if s < 90.0 { format!("{s:.0}s ago") } else { format!("{:.0} min ago", s / 60.0) }
}
