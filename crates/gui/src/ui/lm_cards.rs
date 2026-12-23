//! The LM Studio card.

use super::Vitals;
use super::chart;
use super::widgets::*;
use gpui::prelude::*;
use gpui::*;
use vitals_core::format::{Scale, gb};
use vitals_core::insight::{CONTEXT_FULL, OFFLINE};
use vitals_core::lm::Link;
use vitals_core::timeline::Chart;

impl Vitals {
    pub fn lm_studio(&mut self, cx: &mut Context<Self>) -> Div {
        let picked = self.session.charts.picked(Chart::Lm).is_some();
        let picked = picked.then(|| self.plot(Chart::Lm, cx).into_any_element());
        let lm = &self.session.lm;
        let (mood, text) = lm.status();
        let status = pill(tone(mood), text);
        let on = self.session.token_stats();
        let toggle = button("Token stats", on)
            .id("token-stats")
            .on_click(cx.listener(|this, _, _, cx| this.toggle_token_stats(cx)));
        let right = div().flex().items_center().gap(px(8.)).child(status).child(toggle);
        let card = card("LM Studio", Some(right));
        if lm.link == Link::Offline {
            return card.child(empty(OFFLINE));
        }
        let Some(m) = lm.main_model() else {
            return card.child(empty(lm.nothing_loaded()));
        };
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
            .child(div().truncate().text_size(px(12.)).text_color(rgb(INK2)).child(lm.about(m)));

        // One line high: stats that don't fit a narrow window drop off whole, not clipped.
        let stats = div()
            .flex()
            .flex_wrap()
            .h(px(44.))
            .flex_none()
            .overflow_hidden()
            .gap_x(px(24.))
            .gap_y(px(8.))
            .children(lm.stats(m).map(|(label, value, unit)| {
                let key = match label {
                    "Speed" => "lm/speed",
                    "Prompt speed" => "lm/prompt",
                    _ => "",
                };
                self.number(Chart::Lm, key, stat(label, value, unit), cx)
            }));

        let speeds = lm.speeds(m, 40);
        let best = speeds.iter().copied().fold(0.0, f32::max);
        let scale = Scale::count(best);
        let history = div().flex_1().min_w_0().flex().flex_col().gap(px(6.));
        let history = match picked {
            Some(plot) => history.children(self.chip(Chart::Lm, cx)).child(plot),
            None => history
                .child(row(
                    "Speed by request".into(),
                    if best > 0.0 { format!("best {best:.0} tok/s") } else { String::new() },
                ))
                .child(
                    div().flex_1().min_h(px(38.)).py(px(4.)).flex().child(labels(&scale)).child(
                        div().flex_1().min_w_0().child(chart::columns(
                            speeds,
                            40,
                            scale.max,
                            rgb(BLUE),
                            rgb(GRID),
                        )),
                    ),
                ),
        };

        let usage = self.session.lm_usage();
        let (fill, context) = lm.context(m);
        let resources = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(self.number(Chart::Lm, "lm/context", row("Context".into(), context), cx))
            .child(meter(fill, if fill > CONTEXT_FULL { WARN } else { BLUE }))
            .child(self.number(Chart::Lm, "vram/lm", row("VRAM".into(), gb(usage.vram)), cx))
            .child(self.number(
                Chart::Lm,
                "lm/ram",
                row("System RAM".into(), gb(usage.working_set)),
                cx,
            ))
            .child(self.number(
                Chart::Lm,
                "lm/cpu",
                row("CPU".into(), format!("{:.0}%", usage.cpu)),
                cx,
            ));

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
            .children(lm.note(m, &usage).map(|(mood, text)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.))
                    .text_color(rgb(INK2))
                    .child(dot(tone(mood)))
                    .child(div().flex_1().min_w_0().child(text))
            }))
    }
}
