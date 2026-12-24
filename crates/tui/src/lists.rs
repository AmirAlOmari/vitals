//! The lists at the bottom, and what was busy at a chosen moment.

use crate::app::{App, Tab, Target};
use crate::plot::Scatter;
use crate::style::*;
use crate::view::{boxed, columns};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState, Wrap};
use vitals_core::format::*;
use vitals_core::insight::{ModelLine, Tone};
use vitals_core::metrics::temp_key;
use vitals_core::model::Proc;
use vitals_core::ports::Extra;
use vitals_core::settings::Sort;
use vitals_core::timeline::{Chart, Detail};

/// A sentence instead of content.
pub fn say(f: &mut Frame, area: Rect, text: &str) {
    f.render_widget(Paragraph::new(text).style(dim()).wrap(Wrap { trim: true }), area);
}

fn right(text: impl Into<String>) -> Cell<'static> {
    Cell::from(Line::from(text.into()).right_aligned())
}

/// A dimmed dash where there is nothing to say.
fn or_dash(text: Option<String>) -> Cell<'static> {
    text.map_or_else(|| right("–").style(dim()), right)
}

/// Cuts or fills a text to a width on screen, where some scripts take two columns per letter.
fn fit(text: &str, width: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        out.push(c);
        if Span::raw(&out).width() > width {
            out.pop();
            break;
        }
    }
    let missing = width.saturating_sub(Span::raw(&out).width());
    out + &" ".repeat(missing)
}

struct List {
    /// Names and widths of the columns after the first, which takes what is left.
    columns: Vec<(String, u16)>,
    first: Line<'static>,
    rows: Vec<Row<'static>>,
    /// Below the rows, where there is room.
    notes: Vec<String>,
}

impl App {
    pub fn panel(&mut self, f: &mut Frame, area: Rect, tabs: &[Tab], shown: Tab) {
        if area.height < 3 {
            return;
        }
        if let Some(d) = self.detail.clone().filter(|_| Tab::SYSTEM.contains(&shown)) {
            // A click on the title goes back.
            self.targets.push((Rect { height: 1, ..area }, Target::Tab(self.system_tab)));
            return self.busy(f, area, &d);
        }
        let new = self.session.new_alerts;
        let label = |t: Tab, short: bool, style| {
            let symbol = icon(match t {
                Tab::Processes => icon::VIEW_LIST,
                Tab::Temperatures => icon::THERMOMETER,
                Tab::Alerts => icon::ALERT,
                Tab::Requests => icon::HISTORY,
                Tab::Models => icon::BRAIN,
                Tab::Speed => icon::SPEEDOMETER,
            });
            let count = if t == Tab::Alerts && new > 0 { format!(" {new}") } else { String::new() };
            let name = if short { t.short_label() } else { t.label() };
            Span::styled(format!(" {symbol}{name}{count} "), style)
        };
        let fits = |short: &bool| {
            let all: usize = tabs.iter().map(|t| label(*t, *short, dim()).width()).sum();
            all + 4 <= area.width as usize
        };
        let mut title = Line::default();
        if let Some(short) = [false, true].into_iter().find(fits) {
            for &t in tabs {
                let style = match t == shown {
                    true if t == self.tab => chosen(),
                    true => bold(),
                    false => dim(),
                };
                let label = label(t, short, style);
                let x = area.x + 1 + title.width() as u16;
                let at = Rect::new(x, area.y, label.width() as u16, 1);
                self.targets.push((at, Target::Tab(t)));
                title.spans.push(label);
            }
        } else {
            title.spans.push(label(shown, false, chosen()));
        }
        let mut inner = boxed(f, area, title, Vec::new());
        if shown == Tab::Temperatures && inner.height >= 13 && inner.width >= 22 {
            inner = self.temperature_chart(f, inner);
        }
        let list = match shown {
            Tab::Processes => Ok(self.processes(inner.width)),
            Tab::Temperatures => self.temperatures(),
            Tab::Alerts => self.past_alerts(),
            Tab::Requests => self.requests(inner.width),
            Tab::Models => self.models(inner.width),
            Tab::Speed => return self.speed(f, inner),
        };
        match list {
            Ok(l) => self.list(f, inner, shown, l),
            Err(why) => {
                self.rows[shown as usize] = 0;
                say(f, inner, &why);
            }
        }
    }

    /// The selected temperature over time. Returns the room below.
    fn temperature_chart(&mut self, f: &mut Frame, area: Rect) -> Rect {
        let temps = &self.session.snap.temps;
        let selected = self.selected[Tab::Temperatures as usize];
        let Some(t) = temps.get(selected).or(temps.last()) else { return area };
        self.session.charts.show(Chart::Temps, &temp_key(&t.name));
        let height = (area.height / 2).min(12);
        self.chart(f, Rect { height, ..area }, Chart::Temps);
        Rect { y: area.y + height, height: area.height - height, ..area }
    }

    fn list(&mut self, f: &mut Frame, area: Rect, tab: Tab, list: List) {
        let i = tab as usize;
        let n = list.rows.len();
        self.rows[i] = n;
        self.selected[i] = self.selected[i].min(n.saturating_sub(1));
        let mut widths = vec![Constraint::Fill(1)];
        widths.extend(list.columns.iter().map(|c| Constraint::Length(c.1)));
        let mut header = vec![Cell::from(list.first)];
        header.extend(list.columns.into_iter().map(|c| right(c.0)));
        let table = Table::new(list.rows, widths)
            .header(Row::new(header).style(dim()))
            .row_highlight_style(chosen());
        // Kept between draws, so that the list only scrolls when the selection leaves it.
        let selected = (tab == self.tab).then_some(self.selected[i]);
        let offset = self.offset[i].min(n.saturating_sub(area.height.saturating_sub(1) as usize));
        let mut state = TableState::new().with_offset(offset).with_selected(selected);
        f.render_stateful_widget(table, area, &mut state);
        self.offset[i] = state.offset();
        let rows = Rect { y: area.y + 1, height: area.height.saturating_sub(1), ..area };
        self.targets.push((rows, Target::List(tab, self.offset[i])));
        let below = Rect {
            y: rows.y + (n as u16).min(rows.height),
            height: rows.height.saturating_sub(n as u16),
            ..rows
        };
        if !below.is_empty() && !list.notes.is_empty() {
            say(f, below, &list.notes.join("\n"));
        }
    }

    fn processes(&self, width: u16) -> List {
        let sort = self.session.settings.sort;
        let mut columns = vec![
            ("CPU", 7, Sort::Cpu),
            ("Memory", 9, Sort::Mem),
            ("GPU", 6, Sort::Gpu),
            ("VRAM", 8, Sort::Vram),
            ("I/O", 11, Sort::Io),
        ];
        // What isn't sorted by gives way, so that names stay readable.
        let hidden = if sort == Sort::Io { Sort::Vram } else { Sort::Io };
        if width < 86 {
            columns.retain(|c| c.2 != hidden);
        }
        let shown = |by: Sort| columns.iter().any(|c| c.2 == by);
        let head = |(name, width, by): (&str, u16, Sort)| {
            (if by == sort { format!("{name} ↓") } else { name.into() }, width)
        };
        let is_host =
            |p: &Proc| self.os.guests.as_ref().is_some_and(|g| g.is_host_process(&p.name));
        let mut rows = Vec::new();
        for p in self.session.sorted_procs().into_iter().take(200) {
            let mut name = vec![Span::raw(p.name.clone())];
            if p.count > 1 {
                name.push(Span::styled(format!(" ×{}", p.count), dim()));
            }
            // All of WSL is this one process, so it can be opened up.
            let host = is_host(p);
            let open = host && self.guests.is_some();
            if host {
                let label = if open { "  Linux programs ▴" } else { "  Linux programs ▾" };
                name.push(Span::styled(label, dim()));
            }
            let cpu = right(format!("{:.1}%", p.cpu));
            let mut cells = vec![
                Cell::from(Line::from(name)),
                if p.cpu >= 0.05 { cpu } else { cpu.style(dim()) },
                right(bytes(p.mem as f64)),
                or_dash((p.gpu >= 0.5).then(|| percent(p.gpu))),
            ];
            if shown(Sort::Vram) {
                cells.push(or_dash((p.vram > 0).then(|| bytes(p.vram as f64))));
            }
            if shown(Sort::Io) {
                // Less than that would only flicker.
                cells.push(or_dash((p.io >= 1024.0).then(|| rate(p.io))));
            }
            rows.push(Row::new(cells));
            if open {
                rows.extend(self.guest_rows());
            }
        }
        let mut notes = Vec::new();
        let first = match &self.session.find {
            None => "Name".into(),
            Some(text) => {
                if rows.is_empty() {
                    notes.push("No program of that name is running.".into());
                }
                let cursor = if self.typing { "▏" } else { "  Esc: all" };
                Line::from(vec!["Find: ".into(), Span::styled(text.clone(), bold()), cursor.into()])
            }
        };
        List { columns: columns.into_iter().map(head).collect(), first, rows, notes }
    }

    fn past_alerts(&self) -> Result<List, String> {
        let past = &self.session.past_alerts;
        if past.is_empty() {
            return Err(self.session.no_alerts().into());
        }
        let rows = past.iter().rev().map(|p| {
            let body = Span::styled(format!("  {}", p.alert.body), dim());
            let when = right(self.session.charts.moment(p.at, &*self.session.time)).style(dim());
            let what = Line::from(vec![Span::raw(p.alert.title.clone()), body]);
            Row::new([Cell::from(what), when])
        });
        let notes = vec!["Enter shows that time in the charts.".to_string()];
        let columns = vec![("When".to_string(), 17)];
        Ok(List { columns, first: "What".into(), rows: rows.collect(), notes })
    }

    fn guest_rows(&self) -> Vec<Row<'static>> {
        let note = |text: String| vec![Row::new([format!("  {text}")]).style(dim())];
        let b = match self.guests.as_ref().and_then(|w| w.latest()) {
            None => return note("Asking WSL…".into()),
            Some(Err(e)) => return note(e),
            Some(Ok(b)) => b,
        };
        // Short, because it has to fit the column of names.
        let [programs, cache, total] = [b.programs, b.cache, b.total].map(|v| bytes(v as f64));
        let mut rows = note(format!("{programs} programs, {cache} cache, of {total}"));
        let several = b.procs.iter().any(|p| p.distro != b.procs[0].distro);
        rows.extend(b.procs.iter().take(8).map(|p| {
            let mut extra = if p.count > 1 { format!(" ×{}", p.count) } else { String::new() };
            if several {
                extra += &format!("  {}", p.distro);
            }
            let name = vec![format!("  {}", p.name).into(), Span::styled(extra, dim())];
            let cpu = or_dash(p.cpu.map(|c| format!("{c:.1}%")));
            Row::new([Cell::from(Line::from(name)), cpu, right(bytes(p.mem as f64))])
        }));
        rows
    }

    fn temperatures(&self) -> Result<List, String> {
        if self.session.snap.temps.is_empty() {
            return Err("No temperature sensors found.".into());
        }
        let rows = self.session.snap.temps.iter().map(|t| {
            let show = |v: f32| {
                let hot = t.limit.is_some_and(|l| v >= l);
                let cell = right(degrees(v));
                if hot { cell.style(tone(Tone::Warn)) } else { cell }
            };
            let top = self.session.highest_temp(t);
            let limit = or_dash(t.limit.map(degrees)).style(dim());
            let top = top.map_or_else(|| or_dash(None).style(dim()), show);
            Row::new([Cell::from(t.name.clone()), show(t.celsius), top, limit])
        });
        let mut notes = vec![self.session.temps_note().to_string()];
        if self.os.cpu_temp.as_ref().is_some_and(|x| matches!(x.state(), Extra::Off(_))) {
            notes.push("The CPU's is optional. Turn it on in the settings (s).".into());
        }
        let columns = [("Now", 8), ("Highest", 8), ("Limit", 8)].map(|c| (c.0.to_string(), c.1));
        Ok(List { columns: columns.into(), first: "Part".into(), rows: rows.collect(), notes })
    }

    fn no_requests(&self) -> String {
        let on = self.session.token_stats();
        let why = if on {
            "Each request shows up here once a model answers it."
        } else {
            "Token stats are off. Turn them on in the settings (s)."
        };
        why.into()
    }

    fn requests(&self, width: u16) -> Result<List, String> {
        let requests = &self.session.lm.requests;
        if requests.is_empty() {
            return Err(self.no_requests());
        }
        let roomy = width >= 68;
        let mut columns = vec![("When", 11), ("Reply tok", 9), ("tok/s", 7)];
        if roomy {
            columns.splice(1..1, [("Prompt tok", 10), ("First token", 11)]);
        }
        let rows = requests.iter().rev().take(200).map(|r| {
            let mut cells = vec![
                Cell::from(r.model.clone()),
                right(age(r)).style(dim()),
                right(thousands(r.tokens)),
                right(format!("{:.1}", r.tps)),
            ];
            if roomy {
                let first = right(format!("{:.2} s", r.prompt_ms / 1000.0));
                cells.splice(2..2, [right(thousands(r.prompt_tokens)), first]);
            }
            Row::new(cells)
        });
        let columns = columns.into_iter().map(|c| (c.0.to_string(), c.1)).collect();
        Ok(List { columns, first: "Model".into(), rows: rows.collect(), notes: Vec::new() })
    }

    fn models(&mut self, width: u16) -> Result<List, String> {
        let lines = self.session.lm.model_lines()?;
        // The same model stays selected when the order changes.
        if let Some(i) = lines.iter().position(|l| Some(&l.key) == self.model.as_ref()) {
            self.selected[Tab::Models as usize] = i;
        }
        let roomy = width >= 74;
        let mut columns = vec![("tok/s", 7), ("", 11)];
        if roomy {
            columns.splice(1..1, [("Prompt tok/s", 12), ("Requests", 8)]);
        }
        let rows = lines.iter().map(|l| {
            let mut name = vec![Span::raw(l.name.clone())];
            if l.instance.is_some() {
                name.push(Span::styled(" ●", tone(Tone::Good)));
            }
            name.push(Span::styled(format!("  {}", l.about.replace("  ·  ", " · ")), dim()));
            let s = l.stats.as_ref();
            let mut cells = vec![
                Cell::from(Line::from(name)),
                or_dash(s.and_then(|s| s.tps).map(|v| format!("{v:.1}"))),
                self.model_action(l),
            ];
            if roomy {
                let prompt = or_dash(s.and_then(|s| s.prompt_tps).map(|v| thousands(v as u64)));
                let count = or_dash(s.map(|s| thousands(s.requests as u64)));
                cells.splice(2..2, [prompt, count]);
            }
            Row::new(cells)
        });
        let rows = rows.collect();
        let columns = columns.into_iter().map(|c| (c.0.to_string(), c.1)).collect();
        let notes = self.session.lm.action_error.iter().cloned().collect();
        Ok(List { columns, first: "Model".into(), rows, notes })
    }

    /// What Enter does to a model, or what is happening to it.
    fn model_action(&self, l: &ModelLine) -> Cell<'static> {
        if !l.on_disk {
            return Cell::default();
        }
        let action = self.session.lm.action.as_ref();
        if let Some((_, load)) = action.filter(|a| a.0 == l.key) {
            return right(if *load { "Loading…" } else { "Unloading…" }).style(tone(Tone::Busy));
        }
        match &l.instance {
            None => right("Load"),
            Some(_) if l.busy && l.instance == self.confirm_unload => {
                right("Stop reply?").style(tone(Tone::Warn))
            }
            Some(_) => right("Unload"),
        }
    }

    fn speed(&mut self, f: &mut Frame, area: Rect) {
        let i = Tab::Speed as usize;
        let Some(speeds) = self.session.lm.speed_by_length(self.focus.as_deref()) else {
            self.rows[i] = 0;
            return say(f, area, &self.no_requests());
        };
        self.rows[i] = speeds.models.len();
        self.selected[i] = speeds.models.iter().position(|m| *m == speeds.focus).unwrap_or(0);
        let name = self.session.lm.model_name(&speeds.focus);
        let head = Line::from(vec![
            Span::styled("● ", blue()),
            Span::styled(name, bold()),
            Span::styled(
                format!("  {} of {}, ↑↓ for others", self.selected[i] + 1, self.rows[i]),
                dim(),
            ),
        ]);
        f.render_widget(head, area);
        if area.height < 5 || area.width < 20 {
            return;
        }
        let scale = Scale::count(speeds.requests.iter().map(|r| r.tps).fold(0.0, f32::max));
        let left = 4;
        let plot = Rect::new(area.x + left, area.y + 1, area.width - left, area.height - 3);
        for (y, text) in [0, plot.height / 2, plot.height - 1].into_iter().zip(&scale.ticks) {
            let at = Rect::new(area.x, plot.y + y, left - 1, 1);
            f.render_widget(Line::styled(text.clone(), dim()).right_aligned(), at);
        }
        let dots = speeds.requests.iter().map(|r| {
            let color = if speeds.focused(r) { blue() } else { tone(Tone::Quiet) };
            (speeds.x(r), r.tps / scale.max, color)
        });
        f.render_widget(Scatter(dots.collect()), plot);
        let (lo, hi) = speeds.powers;
        let [a, b, c] = [lo, (lo + hi) / 2, hi].map(|p| Line::styled(tokens(1u64 << p), dim()));
        let below = Rect { y: plot.bottom(), height: 1, ..plot };
        f.render_widget(a, below);
        f.render_widget(b.centered(), below);
        f.render_widget(c.right_aligned(), below);
        let caption = Line::styled("Reply speed in tok/s, by prompt length in tokens", dim());
        f.render_widget(caption.centered(), Rect { y: below.y + 1, ..below });
    }

    fn busy(&self, f: &mut Frame, area: Rect, d: &Detail) {
        let title = Line::styled(" Busiest programs ", chosen());
        let notes = ["e other chart · Esc back", "Esc back"].map(|n| Line::styled(n, dim()));
        let inner = boxed(f, area, title, notes.into());
        let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
        let s = &self.session;
        let back = s.charts.back_of(d.t, s.interval());
        let mut lines = vec![Line::styled(d.title(&*s.time), bold())];
        if let Some(r) = back.and_then(|b| self.reading(d.chart, b)) {
            let name = match self.chart_name(d.chart) {
                "" => String::new(),
                name => format!("{name} "),
            };
            lines.push(Line::from(vec![Span::styled(name, dim()), r.into()]));
        }
        for title in back.map_or(vec![], |b| s.alerts_at(d.chart, b)) {
            lines.push(Line::styled(title.to_string(), tone(Tone::Warn)));
        }
        if let Some(n) = d.note().filter(|_| inner.height >= 12) {
            lines.push(Line::styled(n, dim()));
        }
        let used = (lines.len() as u16).min(inner.height);
        f.render_widget(Paragraph::new(lines), inner);
        let rest = Rect { y: inner.y + used, height: inner.height - used, ..inner };
        let blocks = s.charts.busiest(d);
        // As few columns as the height allows, for longer names.
        let widest = (rest.width as usize / 15).clamp(1, blocks.len());
        let across = (1..=widest).find(|n| blocks.len().div_ceil(*n) * 5 <= rest.height as usize);
        let across = across.unwrap_or(widest);
        for (i, (title, rows)) in blocks.into_iter().enumerate() {
            let y = rest.y + (i / across * 5) as u16;
            let at = columns(Rect { y, height: 5, ..rest }, across)[i % across];
            let at = Rect { width: at.width.saturating_sub(2), ..at }.intersection(rest);
            let own = i == 0 && d.group.is_some();
            let mut lines = vec![Line::styled(title, if own { bold() } else { dim() })];
            if rows.is_empty() {
                lines.push(Line::styled("nothing", dim()));
            }
            for (name, value) in rows {
                // The name gives way, not the number.
                let room = (at.width as usize).saturating_sub(value.chars().count() + 1);
                lines.push(format!("{} {value}", fit(&name, room)).into());
            }
            f.render_widget(Paragraph::new(lines), at);
        }
    }

    fn chart_name(&self, chart: Chart) -> &'static str {
        use Chart::*;
        // The reading names it by itself then.
        if self.session.charts.picked(chart).is_some() {
            return "";
        }
        match chart {
            Cpu => "CPU",
            Mem => "Memory",
            Gpu => "GPU",
            Vram => "VRAM",
            Disk => "Disk",
            Net => "Network",
            Lm | Temps => "",
        }
    }
}
