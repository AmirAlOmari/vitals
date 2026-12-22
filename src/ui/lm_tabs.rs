//! The card with LM Studio's requests, a comparison of models, and speed by prompt length.

use super::Vitals;
use super::chart::{self, Dot};
use super::widgets::*;
use crate::core::lm::{Link, Phase};
use crate::core::now;
use crate::core::requests::{Request, Summary, compare, model_key};
use gpui::prelude::*;
use gpui::*;
use std::sync::atomic::Ordering;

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
        let on = self.control.token_stats.load(Ordering::Relaxed);
        empty(if on {
            "Each request shows up here once a model answers it."
        } else {
            "Token stats are off."
        })
    }

    fn request_list(&self, card: Div) -> Div {
        if self.lm.requests.is_empty() {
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
        let rows = self.lm.requests.iter().rev().take(60).map(|r| {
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

    fn model_name(&self, key: &str) -> String {
        let found = self.lm.catalog.iter().find(|e| e.key == key).map(|e| e.name.clone());
        found.filter(|n| !n.is_empty()).unwrap_or_else(|| key.to_string())
    }

    fn model_list(&self, card: Div, roomy: bool, cx: &mut Context<Self>) -> Div {
        let lm = &self.lm;
        let stats = compare(&lm.requests);
        let of = |key: &str| stats.iter().find(|s| s.model == key);
        struct Line<'a> {
            key: &'a str,
            about: String,
            stats: Option<&'a Summary>,
            /// The loaded copy to unload, or none when it could be loaded.
            instance: Option<&'a String>,
            on_disk: bool,
        }
        let mut lines: Vec<Line> = lm
            .catalog
            .iter()
            .map(|e| {
                let mut about = vec![e.quant.clone(), bytes(e.size as f64)];
                about.retain(|s| !s.is_empty());
                if !e.instances.is_empty() {
                    about.push(match e.instances.len() {
                        1 => "loaded".into(),
                        n => format!("{n} copies loaded"),
                    });
                }
                Line {
                    key: &e.key,
                    about: about.join("  ·  "),
                    stats: of(&e.key),
                    instance: e.instances.last(),
                    on_disk: true,
                }
            })
            .collect();
        let gone = stats.iter().filter(|s| lm.catalog.iter().all(|e| e.key != s.model));
        lines.extend(gone.map(|s| Line {
            key: &s.model,
            // Without a catalog there is no telling what is on disk.
            about: if lm.catalog.is_empty() { String::new() } else { "no longer on disk".into() },
            stats: Some(s),
            instance: None,
            on_disk: false,
        }));
        if lines.is_empty() {
            return card.child(empty(match (&lm.link, &lm.catalog_error) {
                (Link::Offline | Link::Connecting, _) => {
                    "LM Studio's local server isn't running.".into()
                }
                (_, Some(e)) => format!("Can't list the models. {e}."),
                _ => "No models on disk.".to_string(),
            }));
        }
        let speed = |l: &Line| l.stats.and_then(|s| s.tps).unwrap_or(-1.0);
        // Loaded models stay in place: a row that jumps could put another button under the pointer.
        lines.sort_by(|a, b| b.on_disk.cmp(&a.on_disk).then(speed(b).total_cmp(&speed(a))));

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
            let s = l.stats;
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
                                .child(div().min_w_0().truncate().child(self.model_name(l.key)))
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
                .child(
                    cell()
                        .w(px(108.))
                        .when(l.on_disk, |d| d.child(self.load_button(l.key, l.instance, cx))),
                )
        });
        let problem = lm.action_error.clone().map(|e| {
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

    fn load_button(
        &self,
        key: &str,
        instance: Option<&String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = SharedString::from(format!("load-{key}"));
        if let Some((model, load)) = &self.lm.action {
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
        let busy = instance.is_some_and(|i| {
            self.lm.models.iter().any(|m| &m.id == i && (m.phase != Phase::Idle || m.queued > 0))
        });
        let asked = busy && instance == self.confirm_unload.as_ref();
        let label = match (instance, asked) {
            (None, _) => "Load",
            (_, false) => "Unload",
            (_, true) => "Stop reply?",
        };
        let (key, instance) = (key.to_string(), instance.cloned());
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
        // Shown at once, before the thread gets going.
        self.lm.action = Some((key.clone(), instance.is_none()));
        let models = self.models.clone();
        models.state().lock().unwrap().action = self.lm.action.clone();
        let (tx, rx) = async_channel::bounded::<()>(1);
        std::thread::spawn(move || {
            let load = instance.is_none();
            let target = instance.unwrap_or_else(|| key.clone());
            models.change(key, &target, load);
            let _ = tx.send_blocking(());
        });
        // Updates are paused sometimes, so don't wait for the next one.
        cx.spawn(async move |this, cx| {
            let _ = rx.recv().await;
            let _ = this.update(cx, |this, cx| {
                this.lm = this.models.state().lock().unwrap().clone();
                cx.notify();
            });
        })
        .detach();
    }

    // ---- speed by prompt length ----

    fn speed_chart(&mut self, card: Div, cx: &mut Context<Self>) -> Div {
        let usable = |r: &&Request| r.length > 0 && r.tokens >= 10;
        let requests: Vec<Request> = self.lm.requests.iter().filter(usable).cloned().collect();
        let Some(last) = requests.last() else {
            return card.child(self.no_requests());
        };
        let mut models: Vec<String> = Vec::new();
        for r in requests.iter().rev() {
            let key = model_key(&r.model);
            if models.iter().all(|m| m != key) {
                models.push(key.into());
            }
        }
        let latest = model_key(&last.model).to_string();
        let focus = self.lm_focus.clone().filter(|f| models.contains(f)).unwrap_or(latest);

        let (lo, hi) = length_range(requests.iter().map(|r| r.length));
        let scale = Scale::count(requests.iter().map(|r| r.tps).fold(0.0, f32::max));
        // The chosen model goes on top.
        let mut order: Vec<&Request> = requests.iter().collect();
        order.sort_by_key(|r| model_key(&r.model) == focus);
        let dots: Vec<Dot> = order
            .iter()
            .map(|r| Dot {
                x: ((r.length as f32).log2() - lo as f32) / (hi - lo) as f32,
                y: r.tps / scale.max,
                color: if model_key(&r.model) == focus {
                    rgba(0x3987e5d0)
                } else {
                    rgba(0x8b93a166)
                },
            })
            .collect();
        let hovered = self.dot_hover.filter(|i| *i < dots.len());
        let tip = hovered.map(|i| {
            let r = order[i];
            format!(
                "{:.1} tok/s  ·  {} token prompt  ·  {} token reply  ·  {}",
                r.tps,
                thousands(r.length),
                thousands(r.tokens),
                age(r)
            )
        });

        let chips = models.iter().take(6).map(|m| {
            let on = *m == focus;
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
                .child(div().min_w_0().truncate().child(self.model_name(m)))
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
        let width = scale.width;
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
                .child(div().flex_1().min_h_0().flex().child(scale.labels()).child(plot))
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

fn age(r: &Request) -> String {
    ago((now() - r.at).max(0.0) as u64)
}

/// Powers of two around all lengths, with a whole one in the middle.
fn length_range(lengths: impl Iterator<Item = u64> + Clone) -> (u32, u32) {
    let lo = lengths.clone().min().unwrap_or(1).max(1).ilog2();
    let hi = lengths.max().unwrap_or(1).max(1).next_power_of_two().ilog2().max(lo + 2);
    (lo, hi + (hi - lo) % 2)
}

/// Like "512" or "32K", the way context sizes are usually written.
fn tokens(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{}M", n >> 20),
        n if n >= 1024 => format!("{}K", n >> 10),
        n => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::{length_range, tokens};

    #[test]
    fn length_axis_covers_everything_evenly() {
        assert_eq!(length_range([1000, 30_000].into_iter()), (9, 15));
        assert_eq!(length_range([1000, 60_000].into_iter()), (9, 17));
        assert_eq!(length_range([4096].into_iter()), (12, 14));
        assert_eq!(length_range([1].into_iter()), (0, 2));
        assert_eq!([512, 32_768, 1 << 20].map(tokens), ["512", "32K", "1M"]);
    }
}
