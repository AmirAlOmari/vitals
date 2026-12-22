//! The LM Studio card.

use super::Vitals;
use super::chart;
use super::widgets::*;
use crate::core::lm::{self, Link, Phase};
use crate::core::model::Proc;
use crate::core::now;
use crate::core::requests::{Request, model_key};
use gpui::prelude::*;
use gpui::*;
use std::sync::atomic::Ordering;

impl Vitals {
    pub fn lm_studio(&self, cx: &mut Context<Self>) -> Div {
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
        let toggle = button("Token stats", on)
            .id("token-stats")
            .on_click(cx.listener(|this, _, _, cx| this.toggle_token_stats(cx)));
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
            format!("unloads in {}", duration((t as f64 / 1000.0 - now()).max(0.0) as u64))
        });
        let mut about: Vec<String> =
            [&m.params, &m.quant].into_iter().filter(|s| !s.is_empty()).cloned().collect();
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
                div()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(rgb(INK2))
                    .child(about.join("  ·  ")),
            );

        let own = |r: &&Request| model_key(&r.model) == model_key(&m.id);
        let last = lm.requests.iter().rev().find(own);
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

        let speeds: Vec<f32> = {
            let mut v: Vec<_> =
                lm.requests.iter().rev().filter(own).take(40).map(|r| r.tps).collect();
            v.reverse();
            v
        };
        let best = speeds.iter().copied().fold(0.0, f32::max);
        let scale = Scale::count(best);
        let history = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(row(
                "Speed by request".into(),
                if best > 0.0 { format!("best {best:.0} tok/s") } else { String::new() },
            ))
            .child(div().flex_1().min_h(px(38.)).py(px(4.)).flex().child(scale.labels()).child(
                div().flex_1().min_w_0().child(chart::columns(
                    speeds,
                    40,
                    scale.max,
                    rgb(BLUE),
                    rgb(GRID),
                )),
            ));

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
        last: Option<&Request>,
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
                format!(
                    "The last reply ran at {:.0} tok/s; the best recently was {best:.0}.",
                    r.tps
                ),
            ));
        }
        (!self.lm.engine.is_empty()).then(|| (INK3, format!("Engine: {}", self.lm.engine)))
    }
}
