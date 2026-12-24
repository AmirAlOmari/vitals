//! Charts out of braille characters, each of which has two by four dots, or out of blocks, whose
//! height comes in eighths. Those look better, but need a font that has them.

use crate::style::{faint, marked, marked_peak};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::widgets::Widget;
use vitals_core::timeline::Line;

/// The bits of the dots in a braille character, by column and then from the bottom up.
const DOTS: [[u8; 4]; 2] = [[0x40, 0x04, 0x02, 0x01], [0x80, 0x20, 0x10, 0x08]];

/// Lines over a shared scale from 0 to `max`, newest at the right. The first one is filled.
pub struct Plot {
    /// With the colours of the line and of its peaks.
    pub lines: Vec<(Line, Color, Color)>,
    pub slots: usize,
    pub max: f32,
    /// A marked moment, in slots from the right edge.
    pub mark: Option<usize>,
    /// The time the mouse is being dragged across, in the same way.
    pub selected: Option<(usize, usize)>,
    /// Where something alerted, and the colour for that.
    pub alerts: (Vec<usize>, Color),
    /// Fills with blocks of this colour, which depends on the height from 0 to 1.
    pub solid: Option<fn(f32) -> Color>,
}

pub const BLOCKS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// The slots behind one of `width` columns, counted from the right.
fn covered(column: usize, width: usize, slots: usize) -> std::ops::Range<usize> {
    let from = column * slots / width;
    from..((column + 1) * slots / width).max(from + 1)
}

/// The column that shows a slot, counted from the right.
fn column_of(back: usize, width: usize, slots: usize) -> usize {
    (0..width).find(|c| covered(*c, width, slots).end > back).unwrap_or(0)
}

/// The slot in the middle of a column of characters, `x` from the left.
pub fn slot_at(x: u16, width: u16, slots: usize) -> usize {
    let c = covered(width.saturating_sub(x + 1) as usize, width.max(1) as usize, slots);
    (c.start + c.end - 1) / 2
}

/// Several values that have to share one column. The highest stays visible, or their average if
/// they are averages already.
fn squeeze(values: &[f32], slots: std::ops::Range<usize>, average: bool) -> Option<f32> {
    let known = || {
        let at = |back: usize| values.len().checked_sub(back + 1).map(|i| values[i]);
        slots.clone().filter_map(at).filter(|v| v.is_finite())
    };
    let n = known().count();
    match (n, average) {
        (0, _) => None,
        (_, true) => Some(known().sum::<f32>() / n as f32),
        _ => Some(known().fold(0.0, f32::max)),
    }
}

impl Plot {
    /// The filled first line, one value per column.
    fn fill(&self, area: Rect, buf: &mut Buffer, shade: fn(f32) -> Color) {
        let Some((line, _, deep)) = self.lines.first() else { return };
        let (w, h) = (area.width as usize, area.height as usize);
        let height = |v: f32| {
            let share = (v / self.max.max(f32::EPSILON)).clamp(0.0, 1.0);
            ((share * (h * 8) as f32).round() as usize).max(1)
        };
        let mark = self.mark.map(|back| w - 1 - column_of(back, w, self.slots));
        for x in 0..w {
            let marked_here = mark == Some(x);
            let deep = if marked_here { marked_peak() } else { *deep };
            let slots = covered(w - 1 - x, w, self.slots);
            let average = !line.peaks.is_empty();
            let top = squeeze(&line.values, slots.clone(), average).map_or(0, height);
            let peak = squeeze(&line.peaks, slots, false).map_or(0, height);
            for row in 0..h {
                let within = |top: usize| top.saturating_sub(row * 8).min(8);
                let (top, peak) = (within(top), within(peak));
                let cell = &mut buf[(area.x + x as u16, area.y + (h - 1 - row) as u16)];
                if top > 0 {
                    let shade = shade((row as f32 + 0.5) / h as f32);
                    cell.set_char(BLOCKS[top]).set_fg(if marked_here { marked() } else { shade });
                    if peak == 8 {
                        cell.set_bg(deep);
                    }
                } else if peak > 0 {
                    cell.set_char(BLOCKS[peak]).set_fg(deep);
                }
            }
        }
    }
}

impl Widget for Plot {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let (w, h) = (area.width as usize, area.height as usize);
        let (dots_x, dots_y) = (w * 2, h * 4);
        let height = |v: f32| {
            let share = (v / self.max.max(f32::EPSILON)).clamp(0.0, 1.0);
            ((share * dots_y as f32).round() as usize).max(1)
        };
        if let Some(shade) = self.solid {
            self.fill(area, buf, shade);
        }
        let mut cells = vec![(0u8, Color::Reset); w * h];
        let dotted = self.lines.iter().enumerate().skip(self.solid.is_some() as usize);
        for (n, (line, color, deep)) in dotted {
            let mut dot = |x: usize, y: usize, color: Color| {
                let cell = &mut cells[(h - 1 - y / 4) * w + x / 2];
                *cell = (cell.0 | DOTS[x % 2][y % 4], color);
            };
            let average = !line.peaks.is_empty();
            let mut before: Option<usize> = None;
            // The peaks of a line without filling are a second, darker line above it.
            if n > 0 {
                for x in 0..dots_x {
                    let slots = covered(dots_x - 1 - x, dots_x, self.slots);
                    if let Some(peak) = squeeze(&line.peaks, slots, false).map(height) {
                        dot(x, peak - 1, *deep);
                    }
                }
            }
            for x in 0..dots_x {
                let slots = covered(dots_x - 1 - x, dots_x, self.slots);
                let top = squeeze(&line.values, slots.clone(), average).map(height);
                if let Some(top) = top {
                    if n == 0 {
                        // Peaks first, so that a character with both gets the line's colour.
                        if let Some(peak) = squeeze(&line.peaks, slots, false).map(height) {
                            (top..peak).for_each(|y| dot(x, y, *deep));
                        }
                        (0..top).for_each(|y| dot(x, y, *color));
                    } else {
                        // Down or up to where the last column ended, so the line has no holes.
                        let last = before.unwrap_or(top);
                        let (low, high) = (top.min(last + 1), top.max(last.saturating_sub(1)));
                        (low..=high).for_each(|y| dot(x, y - 1, *color));
                    }
                }
                before = top;
            }
        }
        let column = |back| w - 1 - column_of(back, w, self.slots);
        let mark = self.mark.map(column);
        let selected = self.selected.map(|(a, b)| column(a.max(b))..=column(a.min(b)));
        for (i, (bits, color)) in cells.into_iter().enumerate() {
            let (x, y) = (i % w, i / w);
            let cell = &mut buf[(area.x + x as u16, area.y + y as u16)];
            if bits != 0 {
                // On top of a block, its colour moves behind the dots.
                if BLOCKS[4..].iter().any(|b| cell.symbol().starts_with(*b)) {
                    cell.set_bg(cell.fg);
                }
                cell.set_char(char::from_u32(0x2800 + bits as u32).unwrap_or(' ')).set_fg(color);
            }
            let chosen = mark == Some(x) || selected.as_ref().is_some_and(|s| s.contains(&x));
            if chosen && cell.bg == Color::Reset {
                cell.set_bg(faint());
            }
        }
        // Small triangles that hang from the top edge.
        for back in self.alerts.0 {
            buf[(area.x + column(back) as u16, area.y)].set_char('▼').set_fg(self.alerts.1);
        }
    }
}

/// Single dots, given as shares of the width and the height. Later ones win.
pub struct Scatter(pub Vec<(f32, f32, Color)>);

impl Widget for Scatter {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let place =
            |share: f32, dots: usize| (share.clamp(0.0, 1.0) * (dots - 1) as f32).round() as usize;
        let (w, h) = (area.width as usize, area.height as usize);
        let mut cells = vec![(0u8, Color::Reset); w * h];
        for (x, y, color) in self.0 {
            let (x, y) = (place(x, w * 2), place(y, h * 4));
            let cell = &mut cells[(h - 1 - y / 4) * w + x / 2];
            *cell = (cell.0 | DOTS[x % 2][y % 4], color);
        }
        for (i, (bits, color)) in cells.into_iter().enumerate().filter(|(_, c)| c.0 != 0) {
            let at = (area.x + (i % w) as u16, area.y + (i / w) as u16);
            let dot = char::from_u32(0x2800 + bits as u32).unwrap_or(' ');
            buf[at].set_char(dot).set_fg(color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(values: &[f32], peaks: &[f32], slots: usize, w: u16, h: u16) -> Vec<String> {
        draw_as(None, values, peaks, slots, w, h)
    }

    fn draw_as(
        solid: Option<fn(f32) -> Color>,
        values: &[f32],
        peaks: &[f32],
        slots: usize,
        w: u16,
        h: u16,
    ) -> Vec<String> {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        let line = Line { values: values.into(), peaks: peaks.into() };
        let lines = vec![(line, Color::Blue, Color::Red)];
        Plot {
            lines,
            slots,
            max: 100.0,
            mark: None,
            selected: None,
            alerts: (vec![], Color::Reset),
            solid,
        }
        .render(area, &mut buf);
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect()).collect()
    }

    #[test]
    fn fills_from_the_right() {
        assert_eq!(draw(&[100.0, 100.0], &[], 4, 2, 1), [" ⣿"]);
        assert_eq!(draw(&[50.0, 100.0], &[], 2, 1, 2), ["⢸", "⣿"]);
        assert_eq!(draw(&[0.0, 0.0], &[], 2, 1, 1), ["⣀"], "zero is not the same as unknown");
        assert_eq!(draw(&[f32::NAN, 100.0], &[], 2, 1, 1), ["⢸"]);
        assert_eq!(draw(&[25.0, 25.0], &[100.0, 25.0], 2, 1, 1), ["⣇"]);
    }

    #[test]
    fn blocks_have_finer_steps() {
        let solid = |v: &[f32], peaks: &[f32], w, h| {
            draw_as(Some(|_| Color::Blue), v, peaks, v.len(), w, h)
        };
        assert_eq!(solid(&[0.0, 50.0, 100.0], &[], 3, 1), ["▁▄█"]);
        assert_eq!(solid(&[f32::NAN, 25.0, 75.0], &[], 3, 2), ["  ▄", " ▄█"]);
        assert_eq!(solid(&[25.0], &[75.0], 1, 2), ["▄", "▄"], "the peak goes on above");
    }

    #[test]
    fn a_short_spike_survives_a_narrow_chart() {
        let mut v = [0.0; 120];
        v[60] = 100.0;
        let drawn = draw(&v, &[], 120, 10, 1).concat();
        assert_eq!(drawn.chars().filter(|c| !"⣀".contains(*c)).count(), 1, "{drawn}");
    }

    #[test]
    fn a_click_marks_the_column_it_hit() {
        for (width, slots) in [(7u16, 120), (50, 120), (100, 240), (200, 120)] {
            for x in 0..width {
                let back = slot_at(x, width, slots);
                assert!(back < slots);
                let shown = width as usize - 1 - column_of(back, width as usize, slots);
                assert!(shown.abs_diff(x as usize) <= width as usize / slots, "{x} of {width}");
            }
        }
    }

    #[test]
    fn nothing_breaks_at_odd_sizes() {
        for (w, h) in [(0, 0), (1, 1), (3, 1), (300, 2)] {
            for solid in [None, Some((|_| Color::Blue) as fn(f32) -> Color)] {
                draw_as(solid, &[5.0, 1e9, f32::NAN, -3.0], &[9.0; 4], 120, w, h);
            }
        }
    }
}
