//! The card with LM Studio's requests, a comparison of models, and speed by prompt length.

use super::Vitals;
use super::chart::{self, Dot};
use super::widgets::*;
use gpui::prelude::*;
use gpui::*;
use vitals_core::format::{Scale, age, thousands, tokens};
use vitals_core::insight::ModelLine;

#[derive(Clone, Copy, PartialEq)]
pub enum LmTab {
    Requests,
    Models,
    Speed,
}

impl Vitals {
    pub fn lm_history(&mut self, roomy: bool, cx: &mut Context<Self>) -> Div {
        let tabs = [
            (LmTab::Requests, "Requests"),
            (LmTab::Models, "Models"),
            (LmTab::Speed, "Speed by length"),
        ]
        .map(|(tab, label)| {
            button(label, self.lm_tab == tab).id(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.lm_tab = tab;
                    this.dot_hover = None;
                    cx.notify();
                },
            ))
        });
        let title = if roomy { "LM Studio history" } else { "History" };
        let card = card(title, Some(div().flex().gap(px(2.)).children(tabs)));
        match self.lm_tab {
            LmTab::Requests => self.request_list(card),
            LmTab::Models => self.model_list(card, roomy, cx),
            LmTab::Speed => self.speed_chart(card, cx),
        }
    }

    fn no_requests(&self) -> Div {
        let on = self.session.token_stats();
        empty(if on {
            "Each request shows up here once a model answers it."
        } else {
            "Token stats are off."
        })
    }

    fn request_list(&self, card: Div) -> Div {
        if self.session.lm.requests.is_empty() {
            return card.child(self.no_requests());
        }
        let header = table_row()
            .text_color(rgb(INK3))
            .child(name_cell().child("Model"))
            .child(cell().child("When"))
            .child(cell().child("Prompt tok"))
            .child(cell().child("Reply tok"))
            .child(cell().child("First token"))
            .child(cell().child("tok/s"));
        let rows = self.session.lm.requests.iter().rev().take(60).map(|r| {
            table_row()
                .child(name_cell().truncate().child(r.model.clone()))
                .child(cell().text_color(rgb(INK2)).child(age(r)))
                .child(cell().child(thousands(r.prompt_tokens)))
                .child(cell().child(thousands(r.tokens)))
                .child(cell().child(format!("{:.2} s", r.prompt_ms / 1000.0)))
                .child(cell().child(format!("{:.1}", r.tps)))
        });
        card.child(header).child(scroll("request-list").children(rows))
    }

    // ---- comparing, loading and unloading models ----

    fn model_list(&self, card: Div, roomy: bool, cx: &mut Context<Self>) -> Div {
        let lines = match self.session.lm.model_lines() {
            Ok(l) => l,
            Err(why) => return card.child(empty(why)),
        };

        let header = table_row()
            .text_color(rgb(INK3))
            .child(name_cell().child("Model"))
            .child(cell().child("tok/s"))
            .when(roomy, |d| {
                d.child(cell().w(px(90.)).child("Prompt tok/s")).child(cell().child("Requests"))
            })
            .child(cell().w(px(108.)));
        let rows = lines.into_iter().map(|l| {
            let number = |v: Option<String>| {
                let known = v.is_some();
                cell()
                    .text_color(rgb(if known { INK } else { INK3 }))
                    .child(v.unwrap_or("–".into()))
            };
            let button = l.on_disk.then(|| self.load_button(&l, cx));
            let s = l.stats.as_ref();
            table_row()
                .h(px(40.))
                .child(
                    name_cell()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().min_w_0().truncate().child(l.name.clone()))
                                .when(l.instance.is_some(), |d| d.child(dot(GOOD))),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(rgb(INK2))
                                .child(l.about),
                        ),
                )
                .child(number(s.and_then(|s| s.tps).map(|v| format!("{v:.1}"))))
                .when(roomy, |d| {
                    d.child(
                        number(s.and_then(|s| s.prompt_tps).map(|v| thousands(v as u64)))
                            .w(px(90.)),
                    )
                    .child(number(s.map(|s| thousands(s.requests as u64))))
                })
                .child(cell().w(px(108.)).children(button))
        });
        let problem = self.session.lm.action_error.clone().map(|e| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(7.))
                .text_size(px(12.))
                .text_color(rgb(INK2))
                .child(dot(WARN))
                .child(div().flex_1().min_w_0().child(e))
        });
        card.child(header).child(scroll("model-list").children(rows)).children(problem)
    }

    fn load_button(&self, line: &ModelLine, cx: &mut Context<Self>) -> Stateful<Div> {
        let (key, instance) = (&line.key, &line.instance);
        let id = SharedString::from(format!("load-{key}"));
        if let Some((model, load)) = &self.session.lm.action {
            // One at a time. LM Studio can't cancel a load through this API.
            let label = match (model == key, load) {
                (true, true) => "Loading…",
                (true, false) => "Unloading…",
                _ if instance.is_some() => "Unload",
                _ => "Load",
            };
            return div()
                .id(id)
                .px(px(9.))
                .text_color(rgb(if model == key { INK } else { INK3 }))
                .child(label);
        }
        let busy = line.busy;
        let asked = busy && *instance == self.confirm_unload;
        let label = match (instance, asked) {
            (None, _) => "Load",
            (_, false) => "Unload",
            (_, true) => "Stop reply?",
        };
        let (key, instance) = (key.clone(), instance.clone());
        button(label, false)
            .border_1()
            .border_color(rgb(if asked { WARN } else { 0x363b45 }))
            .id(id)
            .on_click(cx.listener(move |this, _, _, cx| {
                if busy && !asked {
                    this.confirm_unload = instance.clone();
                } else {
                    this.confirm_unload = None;
                    this.change_model(key.clone(), instance.clone(), cx);
                }
                cx.notify();
            }))
    }

    /// Unloads `instance`, or loads the model if there is none.
    fn change_model(&mut self, key: String, instance: Option<String>, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::bounded::<()>(1);
        self.session.change_model(key, instance, move || _ = tx.send_blocking(()));
        // Updates are paused sometimes, so don't wait for the next one.
        cx.spawn(async move |this, cx| {
            let _ = rx.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.session.refresh_models();
                cx.notify();
            });
        })
        .detach();
    }

    // ---- speed by prompt length ----

    fn speed_chart(&mut self, card: Div, cx: &mut Context<Self>) -> Div {
        let Some(speeds) = self.session.lm.speed_by_length(self.lm_focus.as_deref()) else {
            return card.child(self.no_requests());
        };
        let order = &speeds.requests;
        let (lo, hi) = speeds.powers;
        let scale = Scale::count(order.iter().map(|r| r.tps).fold(0.0, f32::max));
        let dots: Vec<Dot> = order
            .iter()
            .map(|r| Dot {
                x: speeds.x(r),
                y: r.tps / scale.max,
                color: if speeds.focused(r) { rgba(0x3987e5d0) } else { rgba(0x8b93a166) },
            })
            .collect();
        let hovered = self.dot_hover.filter(|i| *i < dots.len());
        let tip = hovered.map(|i| {
            let r = &order[i];
            format!(
                "{:.1} tok/s  ·  {} token prompt  ·  {} token reply  ·  {}",
                r.tps,
                thousands(r.length),
                thousands(r.tokens),
                age(r)
            )
        });

        let chips = speeds.models.iter().take(6).map(|m| {
            let on = *m == speeds.focus;
            let model = m.clone();
            div()
                .id(SharedString::from(format!("focus-{m}")))
                .flex()
                .items_center()
                .gap(px(6.))
                .max_w(px(240.))
                .px(px(8.))
                .py(px(2.))
                .rounded(px(9.))
                .cursor_pointer()
                .when(on, |d| d.bg(rgb(TRACK)))
                .text_color(rgb(if on { INK } else { INK2 }))
                .hover(|s| s.text_color(rgb(INK)))
                .child(dot(if on { BLUE } else { 0x6b7280 }))
                .child(div().min_w_0().truncate().child(self.session.lm.model_name(m)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lm_focus = Some(model.clone());
                    this.dot_hover = None;
                    cx.notify();
                }))
        });
        let area = self.dot_area.clone();
        let (hit, targets) = (area.clone(), dots.clone());
        let plot = div()
            .id("speed-plot")
            .relative()
            .flex_1()
            .min_w_0()
            .child(chart::scatter(dots, hovered, rgb(GRID), area))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let next = chart::dot_near(&hit, e.position, &targets);
                if next != this.dot_hover {
                    this.dot_hover = next;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside && this.dot_hover.take().is_some() {
                    cx.notify();
                }
            }));
        let ticks = [lo, (lo + hi) / 2, hi].map(|p| tokens(1u64 << p));
        let width = label_width(&scale);
        let caption = tip.unwrap_or("Reply speed in tok/s, by prompt length in tokens".into());
        card.child(
            div().flex_none().flex().flex_wrap().gap(px(4.)).text_size(px(12.)).children(chips),
        )
        .child(
            div()
                .flex_none()
                .truncate()
                .text_size(px(12.))
                .text_color(rgb(if hovered.is_some() { INK } else { INK2 }))
                .child(caption),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(60.))
                .pt(px(4.))
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().flex().child(labels(&scale)).child(plot))
                .child(
                    div()
                        .ml(width)
                        .pt(px(3.))
                        .flex_none()
                        .flex()
                        .justify_between()
                        .text_size(px(10.))
                        .text_color(rgb(INK2))
                        .children(ticks),
                ),
        )
    }
}

fn scroll(id: &'static str) -> Stateful<Div> {
    div().id(id).flex_1().min_h_0().overflow_y_scroll().flex().flex_col()
}
