//! The dashboard window.

mod chart;
pub mod desktop;
mod lists;
mod lm_cards;
mod lm_tabs;
mod settings_panel;
mod strip;
mod timeline;
mod widgets;

use chart::Area;
use desktop::{Desktop, Frame};
use gpui::prelude::*;
use gpui::*;
use lists::{LISTS, List, list_note};
use lm_tabs::LmTab;
use settings_panel::LimitEdit;
use std::collections::HashMap;
use std::rc::Rc;
use vitals_adapters::releases;
use vitals_core::format::*;
use vitals_core::metrics::temp_key;
use vitals_core::model::Snapshot;
use vitals_core::ports::*;
use vitals_core::session::Session;
use vitals_core::settings::Sort;
use vitals_core::timeline::{Chart, DOWN, Detail, READ, Range, Timeline, UP, WRITE};
use widgets::*;

/// How long a start in the tray waits for the icon to appear before opening the window instead.
const TRAY_WAIT_S: f64 = 20.0;

pub struct Vitals {
    session: Session,
    os: Os,
    desktop: Rc<dyn Desktop>,
    /// Where the cards are scrolled to.
    scroll: ScrollHandle,
    list: List,
    /// Whether keys go into the name to look for.
    typing: bool,
    detail: Option<Detail>,
    areas: HashMap<Chart, Area>,
    hover: Option<(Chart, usize)>,
    drag: Option<timeline::Drag>,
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
    starts_at_login: bool,
    tray: Option<Box<dyn Tray>>,
    focus: FocusHandle,
}

/// Everything the window needs from start-up.
pub struct Setup {
    pub session: Session,
    pub os: Os,
    pub desktop: Rc<dyn Desktop>,
    pub samples: async_channel::Receiver<Snapshot>,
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
            session: setup.session,
            os: setup.os,
            desktop: setup.desktop,
            scroll: ScrollHandle::new(),
            list: List::Processes,
            typing: false,
            detail: None,
            areas: HashMap::new(),
            hover: None,
            drag: None,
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
            starts_at_login: false,
            tray,
            focus: cx.focus_handle(),
        }
    }

    /// Opens the first window, or none when starting in the tray.
    pub fn begin(&mut self, cx: &mut Context<Self>) {
        self.waiting_in_tray &= self.tray.is_some() && !self.session.settings.compact;
        // Where windows can be hidden, the main one always exists and `attach` decides what shows.
        if self.desktop.can_hide() || !(self.session.settings.compact || self.waiting_in_tray) {
            self.open_main(cx);
        } else if self.session.settings.compact {
            self.open_strip(cx);
        }
    }

    fn open_main(&mut self, cx: &mut Context<Self>) {
        let desktop = self.desktop.clone();
        let screens: Vec<_> = cx.displays().iter().map(|d| d.bounds().size).collect();
        let options = WindowOptions {
            // Where it can be hidden, the view moves it to its last position first, then shows it.
            show: !desktop.can_hide(),
            window_bounds: desktop.opening_bounds(
                self.session.settings.window,
                self.session.settings.maximized,
                &screens,
            ),
            window_min_size: Some(size(px(480.), px(360.))),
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
        cx.spawn(async move |this, cx| {
            let Err(e) = opening.await else { return };
            let text = format!("Vitals can't open its window, so it has to end.\n\n{e}");
            let _ = this.update(cx, |v, _| {
                v.session.finish();
                if let Some(t) = v.tray.as_ref().filter(|_| !v.desktop.can_hide()) {
                    t.notify("Vitals can't open its window", &e.to_string());
                }
            });
            desktop::complain(&text);
            let _ = this.update(cx, |v, cx| v.quit(cx));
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
        let desktop = self.desktop.clone();
        desktop.prepare(window);
        desktop.restore_placement(window, self.session.settings.window);
        if !desktop.can_hide() {
            self.shown = true;
        } else if self.session.settings.compact {
            cx.spawn(async |this, cx| this.update(cx, |v, cx| v.open_strip(cx))).detach();
        } else if !self.waiting_in_tray {
            cx.spawn(async |this, cx| this.update(cx, |v, cx| v.show_main(cx))).detach();
        }
        if self.session.settings.pinned {
            desktop.set_topmost(window, true);
        }
        window.focus(&self.focus, cx);
    }

    fn on_sample(&mut self, s: Snapshot, cx: &mut Context<Self>) {
        let alerts = self.session.on_sample(s);
        if self.list == List::Alerts {
            self.session.new_alerts = 0;
        }
        if let Some(t) = &self.tray {
            alerts.into_iter().for_each(|a| t.notify(&a.title, &a.body));
        }
        self.update_tray();
        // The icon can take a while after signing in. Without one, only the window is left.
        if self.waiting_in_tray && self.session.age() > TRAY_WAIT_S {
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

    fn update_tray(&self) {
        let Some(t) = &self.tray else { return };
        let paused = self.session.paused();
        let s = &self.session.snap;
        let mut tip = format!("CPU {:.0}%  ·  Memory {:.0}%", s.cpu, pct(s.mem_used, s.mem_total));
        if let Some(g) = &s.gpu {
            let vram = pct(g.vram_used, g.vram_total);
            tip += &format!("\nGPU {:.0}%  ·  VRAM {vram:.0}%  ·  {} °C", g.util, g.temp);
        }
        let tip = if paused { "Vitals (paused)".into() } else { tip };
        t.set_status(tip, paused, self.session.settings.compact);
    }

    fn remember_bounds(&mut self, window: &Window) {
        // Nothing is worth remembering until the saved placement has been applied and shown.
        if !self.shown {
            return;
        }
        if let Some((rect, maximized)) = self.desktop.placement(window) {
            self.session.settings.window = Some(rect);
            self.session.settings.maximized = maximized;
        }
    }

    /// Brings up the main window, opening it if necessary.
    fn show_main(&mut self, cx: &mut Context<Self>) {
        self.waiting_in_tray = false;
        let Some(main) = self.main else { return self.open_main(cx) };
        let maximize = !self.shown && self.session.settings.maximized;
        self.shown = true;
        let desktop = self.desktop.clone();
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, _| desktop.reveal(window, maximize));
        });
    }

    /// Hides the main window, or closes it where hiding isn't possible.
    fn put_away(&mut self, cx: &mut Context<Self>) {
        let desktop = self.desktop.clone();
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
            TrayCommand::Compact if self.session.settings.compact => self.close_strip(cx),
            TrayCommand::Compact => self.open_strip(cx),
            TrayCommand::Pause => self.toggle_pause(cx),
            TrayCommand::Quit => self.quit(cx),
        }
    }

    /// Whether the window may really close. In tray mode it only hides.
    fn on_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.session.settings.close_to_tray || !self.has_icon() {
            self.quit(cx);
            return true;
        }
        if !self.session.settings.tray_hint_shown {
            self.session.settings.tray_hint_shown = true;
            if let Some(t) = &self.tray {
                t.notify(
                    "Vitals is still running",
                    "Click its icon next to the clock to open it, or right-click to quit.",
                );
            }
        }
        self.settings_open = false;
        self.guests = None;
        self.session.save_settings();
        if self.desktop.can_hide() {
            self.desktop.hide(window);
            return false;
        }
        // Forgotten first, so that its closing doesn't end the program.
        self.main = None;
        true
    }

    fn quit(&mut self, cx: &mut Context<Self>) {
        self.session.finish();
        if let Some(t) = self.tray.take() {
            t.remove();
        }
        cx.quit();
    }

    fn set_interval(&mut self, ms: u64, cx: &mut Context<Self>) {
        self.session.set_interval(ms);
        cx.notify();
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        self.session.toggle_pause();
        self.update_tray();
        cx.notify();
    }

    fn toggle_pin(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.desktop.can_pin() {
            return;
        }
        self.session.settings.pinned = !self.session.settings.pinned;
        self.desktop.set_topmost(window, self.session.settings.pinned);
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Ctrl+C doesn't mean sorting by CPU.
        let held = &e.keystroke.modifiers;
        if held.control || held.alt || held.platform {
            return;
        }
        if self.edit_key(&e.keystroke.key) {
            return cx.notify();
        }
        if self.find_key(&e.keystroke, cx) {
            return;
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
            "i" => self.set_sort(Sort::Io, cx),
            "f" | "/" => self.start_find(cx),
            "a" => {
                self.show_list(List::Alerts, cx);
                self.scroll.scroll_to_top_of_item(LISTS);
            }
            "s" => self.toggle_settings(cx),
            "k" => self.open_strip(cx),
            "l" => self.set_range(Range::Live, cx),
            "h" => self.set_range(Range::Hour, cx),
            "d" => self.set_range(Range::Day, cx),
            "w" => self.set_range(Range::Week, cx),
            "o" => self.set_range(Range::Month, cx),
            "y" => self.set_range(Range::Year, cx),
            "+" | "=" | "add" => self.zoom(true, cx),
            "-" | "subtract" => self.zoom(false, cx),
            "left" | "," => self.change_time(cx, |charts| charts.move_by_half(false)),
            "right" | "." => self.change_time(cx, |charts| charts.move_by_half(true)),
            "escape" if self.settings_open => self.toggle_settings(cx),
            "escape" if self.detail.is_none() && self.session.charts.zoomed() => {
                self.change_time(cx, Timeline::unzoom);
            }
            "escape" if self.detail.is_none() && self.session.find.is_some() => self.end_find(cx),
            "escape" => {
                self.detail = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.session.settings.sort = sort;
        cx.notify();
    }

    // ---- pieces ----

    fn titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let width = window.viewport_size().width;
        let (wide, roomy) = (width > px(820.), width >= px(680.));
        let ranges = Range::ALL.map(|(range, label)| {
            button(label, self.session.charts.range == range)
                .when(!roomy, |d| d.px(px(5.)))
                .id(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_range(range, cx)))
        });
        let picked = self.picked_time(cx);
        let paused = self.session.paused();
        let newer = self.session.newer_version();
        // Without the room, the button for the settings stands out, and they say it.
        let hint = newer.is_some() && !wide;
        let frame = self.desktop.frame(window);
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
                    // The system's own title bar already says it, and a picked time needs the room.
                    .when(frame != Frame::System && (wide || picked.is_none()), |d| {
                        d.child(div().font_weight(FontWeight::SEMIBOLD).child("Vitals"))
                    })
                    .when(wide, |d| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(INK3))
                                .child(format!("Up {}", duration(self.session.snap.uptime_s))),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .pr(px(8.))
                    .map(|d| match picked {
                        Some(picked) => d.child(picked),
                        None => d.children(ranges),
                    })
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
                        .when(self.desktop.can_pin(), |d| {
                            d.child(
                                button("On top", self.session.settings.pinned)
                                    .id("pin")
                                    .on_click(cx.listener(|this, _, w, cx| this.toggle_pin(w, cx))),
                            )
                        })
                    })
                    .when_some(newer.filter(|_| wide), |d, version| {
                        d.child(
                            button(format!("{version} is out"), false)
                                .text_color(rgb(BLUE))
                                .id("update")
                                .on_click(|_, _, cx| cx.open_url(releases::PAGE)),
                        )
                    })
                    .child(
                        button("Settings", self.settings_open)
                            .when(hint, |d| d.text_color(rgb(BLUE)))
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

    /// What goes in the corner of a card: a warning, and which number the chart shows if it isn't the
    /// usual one.
    fn beside_title(&self, chart: Chart, cx: &mut Context<Self>) -> Option<Div> {
        let warning = self.session.warning(chart).map(|(t, text)| pill(tone(t), text));
        let both = [self.chip(chart, cx), warning];
        both.iter().any(Option::is_some).then(|| {
            div().min_w_0().flex().items_center().gap(px(8.)).children(both.into_iter().flatten())
        })
    }

    fn cpu(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.session.snap;
        let clock = self.number(Chart::Cpu, "clock", format!("{:.2} GHz", s.ghz), cx);
        let about =
            div().flex().gap(px(6.)).child(clock).children(self.session.cpu_temp().map(|t| {
                let temp = self.number(Chart::Cpu, &temp_key(&t.name), degrees(t.celsius), cx);
                div().flex().gap(px(6.)).child("·").child(temp)
            }));
        let head = headline(format!("{:.0}", s.cpu), "%", about);
        let counts = [
            ("Processes", s.processes.to_string(), "processes"),
            ("Threads", thousands(s.threads as u64), "threads"),
        ];
        let foot = self.facts(Chart::Cpu, counts, cx);
        let shown = self.session.charts.picked(Chart::Cpu).map(|m| m.key.clone());
        let cores = div().h(px(26.)).flex().gap(px(2.)).children(s.cores.iter().enumerate().map(
            |(i, &c)| {
                let key = format!("core/{}", i + 1);
                let on = shown.as_ref() == Some(&key);
                div()
                    .id(("core", i))
                    .cursor_pointer()
                    .when(on, |d| d.border_1().border_color(rgb(INK)))
                    .hover(|s| s.bg(rgb(PICKED)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.session.charts.toggle(Chart::Cpu, &key);
                        cx.notify();
                    }))
                    .flex_1()
                    .h_full()
                    .rounded(px(2.))
                    .bg(rgb(TRACK))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .child(
                        div()
                            .w_full()
                            .h(relative((c / 100.0).max(0.03)))
                            .rounded(px(2.))
                            .bg(rgb(BLUE)),
                    )
            },
        ));
        let plot = self.plot(Chart::Cpu, cx);
        card("CPU", self.beside_title(Chart::Cpu, cx))
            .child(head)
            .child(plot)
            .child(cores)
            .child(foot)
    }

    fn memory(&mut self, cx: &mut Context<Self>) -> Div {
        let s = &self.session.snap;
        let p = pct(s.mem_used, s.mem_total);
        let used = format!("{} of {}", gb(s.mem_used), gb(s.mem_total));
        let commit = format!("{} / {}", gb_n(s.commit), gb(s.commit_limit));
        let more =
            [(self.session.words.commit, commit, "commit"), ("Cached", gb(s.mem_cached), "cached")];
        let foot = self.facts(Chart::Mem, more, cx);
        let plot = self.plot(Chart::Mem, cx);
        card("Memory", self.beside_title(Chart::Mem, cx))
            .child(headline(format!("{p:.0}"), "%", used))
            .child(plot)
            .child(foot)
    }

    fn gpu(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(g) = self.session.snap.gpu.clone() else {
            return card("GPU", None).child(empty("No supported GPU found."));
        };
        // A card that is asleep doesn't say how warm it is.
        let temp = self.session.gpu_temp().filter(|_| g.temp > 0).map(|t| {
            let temp = self.number(Chart::Gpu, &temp_key(&t.name), degrees(t.celsius), cx);
            div().flex_none().flex().gap(px(6.)).child("·").child(temp)
        });
        let about = div()
            .flex()
            .gap(px(6.))
            .child(div().min_w_0().truncate().child(g.name.clone()))
            .children(temp);
        let head = headline(format!("{:.0}", g.util), "%", about);
        let more = [
            ("Power", power(g.watts, g.watts_limit), "gpu/power"),
            ("Clock", format!("{} MHz", thousands(g.core_mhz as u64)), "gpu/clock"),
            ("Fan", g.fan.map_or("n/a".into(), |f| format!("{f}%")), "gpu/fan"),
        ];
        let foot = self.facts(Chart::Gpu, more, cx);
        let plot = self.plot(Chart::Gpu, cx);
        card("GPU", self.beside_title(Chart::Gpu, cx)).child(head).child(plot).child(foot)
    }

    fn vram(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(g) = self.session.snap.gpu.clone() else {
            return card("VRAM", None).child(empty("No supported GPU found."));
        };
        let p = pct(g.vram_used, g.vram_total);
        let lm = self.session.lm_usage().vram.min(g.vram_used);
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
            .child(self.number(Chart::Vram, "vram/lm", key(BLUE, "LM Studio", gb(lm)), cx))
            .child(self.number(
                Chart::Vram,
                "vram/other",
                key(0x6b7280, "Other", gb(g.vram_used - lm)),
                cx,
            ))
            .when_some(g.reserved, |d, r| {
                d.child(
                    div().text_color(rgb(INK2)).child(format!("{} set aside, rest is RAM", gb(r))),
                )
            });
        let plot = self.plot(Chart::Vram, cx);
        card(
            if g.reserved.is_some() { "GPU memory" } else { "VRAM" },
            self.beside_title(Chart::Vram, cx),
        )
        .child(headline(format!("{p:.0}"), "%", used))
        .child(plot)
        .child(bar)
        .child(legend)
    }

    fn disk(&mut self, cx: &mut Context<Self>) -> Div {
        let t = &self.session.charts;
        let legend = div()
            .flex()
            .flex_wrap()
            .gap_x(px(14.))
            .child(key(BLUE, "Read", rate(t.last(READ))))
            .child(key(ORANGE, "Write", rate(t.last(WRITE))));
        let disks = self.session.snap.disks.iter().map(|d| {
            let (busy, delay) = (format!("busy/{}", d.name), format!("delay/{}", d.name));
            let busy = self.number(Chart::Disk, &busy, format!("{:.0}% busy", d.active), cx);
            let delay = self.number(Chart::Disk, &delay, format!("{:.1} ms", d.latency_ms), cx);
            let both = div().flex().gap(px(6.)).child(busy).child("·").child(delay);
            row(format!("{} activity", d.name), both)
        });
        let disks: Vec<_> = disks.collect();
        let volumes = self.session.snap.volumes.iter().map(|v| {
            let used = 1.0 - ratio(v.free, v.total);
            let color = if used > 0.95 { WARN } else { BLUE };
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(row(
                    format!("{} space", v.name),
                    self.number(
                        Chart::Disk,
                        &format!("free/{}", v.name),
                        format!("{} free", gb(v.free)),
                        cx,
                    ),
                ))
                .child(meter(used, color))
        });
        let volumes: Vec<_> = volumes.collect();
        let details = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .text_size(px(12.))
            .children(disks)
            .children(volumes);
        let plot = self.plot(Chart::Disk, cx);
        card("Disk", self.beside_title(Chart::Disk, cx)).child(legend).child(plot).child(details)
    }

    fn network(&mut self, cx: &mut Context<Self>) -> Div {
        let t = &self.session.charts;
        let legend = div()
            .flex()
            .flex_wrap()
            .gap_x(px(14.))
            .child(key(BLUE, "Down", rate(t.last(DOWN))))
            .child(key(ORANGE, "Up", rate(t.last(UP))));
        let links = self.session.snap.nets.iter().map(|n| row(n.name.clone(), link(n.link_bps)));
        let details = div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .text_size(px(12.))
            .children(links)
            .child(row("Received".into(), bytes(self.session.net_total.0)))
            .child(row("Sent".into(), bytes(self.session.net_total.1)));
        let plot = self.plot(Chart::Net, cx);
        card("Network", None).child(legend).child(plot).child(details)
    }

    /// `room` is the width inside the card.
    fn processes(&mut self, room: Pixels, cx: &mut Context<Self>) -> Div {
        if let Some(d) = &self.detail {
            return self.busy_card(d, cx);
        }
        let alerts = match self.session.new_alerts {
            0 => "Alerts".into(),
            n => format!("Alerts  ·  {n} new"),
        };
        let tabs = [
            (List::Processes, "Processes".into()),
            (List::Temperatures, "Temperatures".into()),
            (List::Alerts, alerts),
        ]
        .map(|(list, label)| {
            button(label, self.list == list)
                .id(("list", list as usize))
                .on_click(cx.listener(move |this, _, _, cx| this.show_list(list, cx)))
        });
        let card = card("Details", Some(div().flex().gap(px(2.)).children(tabs)));
        match self.list {
            List::Processes => {}
            List::Temperatures => return self.temperatures(card, cx),
            List::Alerts => return self.past_alerts(card, cx),
        }
        // What isn't sorted by gives way, so that names stay readable.
        let sort = self.session.settings.sort;
        let all = room >= px(5. * 76. + 150.);
        let (vram, io) = (all || sort != Sort::Io, all || sort == Sort::Io);
        let find = self.find_box(cx);
        let head = |label: &'static str, sort: Sort| {
            let on = self.session.settings.sort == sort;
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
            .child(find)
            .child(head("CPU", Sort::Cpu))
            .child(head("Memory", Sort::Mem))
            .child(head("GPU", Sort::Gpu))
            .when(vram, |d| d.child(head("VRAM", Sort::Vram)))
            .when(io, |d| d.child(head("I/O", Sort::Io)));
        let procs = self.session.sorted_procs();
        let none = procs.is_empty() && self.session.find.is_some();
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
                .when(vram, |d| {
                    let used = if p.vram > 0 { bytes(p.vram as f64) } else { "–".into() };
                    d.child(zero(p.vram > 0, used))
                })
                .when(io, |d| {
                    // Less than that would only flicker.
                    let on = p.io >= 1024.0;
                    d.child(zero(on, if on { rate(p.io) } else { "–".into() }))
                });
            [row.into_any_element()]
                .into_iter()
                .chain(open.then(|| self.guest_rows(vram && io).into_any_element()))
        });
        card.child(header).child(
            div()
                .id("process-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows)
                .when(none, |d| d.child(list_note("No program of that name is running."))),
        )
    }

    fn temperatures(&mut self, card: Div, cx: &mut Context<Self>) -> Div {
        let cpu_off = self.os.cpu_temp.as_ref().is_some_and(|x| matches!(x.state(), Extra::Off(_)));
        if self.session.snap.temps.is_empty() {
            return card.child(empty("No temperature sensors found."));
        }
        let plot = div().h(px(88.)).flex_none().flex().child(self.plot(Chart::Temps, cx));
        let shown = self.session.charts.picked(Chart::Temps).map(|m| m.key.clone());
        let header = table_row()
            .text_color(rgb(INK3))
            .child(name_cell().child("Part"))
            .children(["Now", "Highest", "Limit"].map(|label| cell().child(label)));
        let rows = self.session.snap.temps.iter().map(|t| {
            let color = |v: f32| rgb(if t.limit.is_some_and(|l| v >= l) { WARN } else { INK });
            let top = self.session.highest_temp(t);
            let key = temp_key(&t.name);
            table_row()
                .id(SharedString::from(key.clone()))
                .cursor_pointer()
                .rounded(px(4.))
                .when(shown.as_ref() == Some(&key), |d| d.bg(rgb(PICKED)))
                .hover(|s| s.bg(rgb(PICKED)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.session.charts.show(Chart::Temps, &key);
                    cx.notify();
                }))
                .child(name_cell().truncate().child(t.name.clone()))
                .child(cell().text_color(color(t.celsius)).child(degrees(t.celsius)))
                .child(match top {
                    Some(top) => cell().text_color(color(top)).child(degrees(top)),
                    None => cell().text_color(rgb(INK3)).child("–"),
                })
                .child(cell().text_color(rgb(INK3)).child(t.limit.map_or("–".into(), degrees)))
        });
        let rows: Vec<_> = rows.collect();
        card.child(plot).child(header).child(
            div()
                .id("temperature-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows)
                .child(list_note(self.session.temps_note()))
                .when(cpu_off, |d| {
                    d.child(list_note("The CPU's is optional. Turn it on in the settings."))
                }),
        )
    }

    fn toggle_guests(&mut self, cx: &mut Context<Self>) {
        self.guests = match self.guests.take() {
            Some(_) => None,
            None => self.os.guests.as_ref().map(|g| g.watch(self.session.snap.cores.len())),
        };
        cx.notify();
    }

    fn guest_rows(&self, five: bool) -> Div {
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
                .children((0..if five { 3 } else { 2 }).map(|_| cell()))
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
        // Without the gaps and edges.
        let room = if cols == 4 { (width - px(34.)) / 2. } else { width - px(24.) } - px(30.);
        let temps = self.list == List::Temperatures;
        // On a wide window the tables take whatever height is left.
        let bottom = div()
            .flex()
            .gap(px(10.))
            // Temperatures come with a chart.
            .when(cols == 4, |d| d.flex_1().min_h(px(if temps { 300. } else { 200. })))
            .when(cols < 4, |d| d.flex_col().flex_none())
            .child(
                self.processes(room, cx)
                    .when(cols < 4, |d| d.h(px(if temps { 370. } else { 320. })))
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
            .font_family(self.desktop.font())
            .text_size(px(13.))
            .line_height(relative(1.35))
            .child(self.titlebar(window, cx))
            .child(
                div()
                    .id("body")
                    .track_scroll(&self.scroll)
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
            .when(self.desktop.frame(window) == Frame::Own && !window.is_maximized(), |d| {
                d.children(resize_edges())
            })
    }
}
