//! Hand-drawn charts: straight to GPU paths, no per-point elements.

use gpui::*;
use std::cell::Cell;
use std::rc::Rc;

/// Where a chart was last painted, so mouse positions can be mapped to samples.
pub type Area = Rc<Cell<Bounds<Pixels>>>;

/// How many of `slots` back the pointer is, or `None` when outside the plot.
pub fn sample_at(area: &Area, pos: Point<Pixels>, slots: usize) -> Option<usize> {
    area.get().contains(&pos).then(|| nearest_sample(area, pos, slots))
}

/// The same for a pointer that may have left the plot.
pub fn nearest_sample(area: &Area, pos: Point<Pixels>, slots: usize) -> usize {
    let b = area.get();
    let f = (pos.x - b.left()) / b.size.width.max(px(1.));
    ((1.0 - f.clamp(0.0, 1.0)) * (slots - 1) as f32).round() as usize
}

/// Lines at the top, middle and bottom, where the scale's three labels sit.
fn grid_lines(b: Bounds<Pixels>, color: Rgba, window: &mut Window) {
    for f in [0.0, 0.5, 1.0] {
        let y = (b.top() + (b.size.height - px(1.)) * f).floor();
        window.paint_quad(fill(Bounds::new(point(b.left(), y), size(b.size.width, px(1.))), color));
    }
}

/// One line. NaN leaves a gap.
#[derive(Clone)]
pub struct Series {
    pub values: Vec<f32>,
    /// The highest reading behind each averaged value, or empty.
    pub peaks: Vec<f32>,
    pub color: Rgba,
}

#[derive(Default)]
pub struct Marks {
    pub hover: Option<usize>,
    /// A clicked moment that stays marked.
    pub pinned: Option<usize>,
    /// From where to where the pointer is being dragged.
    pub selected: Option<(usize, usize)>,
    /// Where something alerted.
    pub alerts: Vec<usize>,
}

/// Lines over a shared 0..`max` scale, newest at the right. The first series gets a soft fill. The
/// colours are for the grid and for alerts.
pub fn lines(
    series: Vec<Series>,
    slots: usize,
    max: f32,
    marks: Marks,
    [grid, warn]: [Rgba; 2],
    area: Area,
) -> impl IntoElement + use<> {
    let max = max.max(f32::EPSILON);
    canvas(
        move |b, _, _| area.set(b),
        move |b, _, window, _| {
            grid_lines(b, grid, window);
            let step = b.size.width / (slots - 1) as f32;
            for (n, s) in series.iter().enumerate() {
                let x0 = b.right() - step * s.values.len().saturating_sub(1) as f32;
                let at = |i: usize, v: f32| {
                    let f = (v / max).clamp(0.0, 1.0);
                    // Keep the 2px stroke inside the plot at both extremes.
                    let h = b.size.height - px(2.);
                    point(x0 + step * i as f32, b.top() + px(1.) + h * (1.0 - f))
                };
                for run in runs(&s.values) {
                    let line: Vec<_> = run.clone().map(|i| at(i, s.values[i])).collect();
                    if line.len() == 1 {
                        // A lone reading between gaps would otherwise be invisible.
                        let o = line[0] - point(px(1.), px(1.));
                        window.paint_quad(fill(Bounds::new(o, size(px(2.), px(2.))), s.color));
                        continue;
                    }
                    if !s.peaks.is_empty() {
                        let top = run.clone().map(|i| at(i, s.peaks[i].max(s.values[i])));
                        polygon(
                            top.chain(line.iter().rev().copied()),
                            Rgba { a: 0.28, ..s.color },
                            window,
                        );
                    }
                    if n == 0 {
                        let (first, last) = (line[0].x, line[line.len() - 1].x);
                        let floor = [point(last, b.bottom()), point(first, b.bottom())];
                        polygon(
                            line.iter().copied().chain(floor),
                            Rgba { a: 0.12, ..s.color },
                            window,
                        );
                    }
                    let mut p = PathBuilder::stroke(px(1.75));
                    p.move_to(line[0]);
                    line[1..].iter().for_each(|q| p.line_to(*q));
                    if let Ok(p) = p.build() {
                        window.paint_path(p, s.color);
                    }
                }
            }
            if let Some((a, b2)) = marks.selected {
                let (left, right) = (b.right() - step * a.max(b2) as f32, a.min(b2));
                let width = b.right() - step * right as f32 - left;
                let band = Bounds::new(point(left, b.top()), size(width, b.size.height));
                window.paint_quad(fill(band, rgba(0xffffff28)));
            }
            // Small triangles that hang from the top edge.
            for back in marks.alerts {
                let x = b.right() - step * back as f32;
                let corner = |dx: f32, dy: f32| point(x + px(dx), b.top() + px(dy));
                polygon(
                    [corner(-4., 0.), corner(4., 0.), corner(0., 7.)].into_iter(),
                    warn,
                    window,
                );
            }
            for (back, color, w) in
                [(marks.hover, 0xffffff50, px(1.)), (marks.pinned, 0xffffffb0, px(1.))]
            {
                if let Some(back) = back {
                    let x = b.right() - step * back as f32;
                    window.paint_quad(fill(
                        Bounds::new(point(x, b.top()), size(w, b.size.height)),
                        rgba(color),
                    ));
                }
            }
        },
    )
    .size_full()
}

fn polygon(points: impl Iterator<Item = Point<Pixels>>, color: Rgba, window: &mut Window) {
    let mut p = PathBuilder::fill();
    for (i, q) in points.enumerate() {
        if i == 0 { p.move_to(q) } else { p.line_to(q) }
    }
    p.close();
    if let Ok(p) = p.build() {
        window.paint_path(p, color);
    }
}

/// The stretches of `values` that have readings.
fn runs(values: &[f32]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, v) in values.iter().chain([&f32::NAN]).enumerate() {
        match (v.is_finite(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                out.push(s..i);
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// One column per value, newest at the right, `slots` wide.
pub fn columns(
    values: Vec<f32>,
    slots: usize,
    max: f32,
    color: Rgba,
    grid: Rgba,
) -> impl IntoElement {
    let max = max.max(f32::EPSILON);
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            grid_lines(b, grid, window);
            let slot = b.size.width / slots as f32;
            let w = (slot - px(2.)).min(px(24.)).max(px(1.));
            let first = slots.saturating_sub(values.len());
            for (i, v) in values.iter().rev().take(slots).rev().enumerate() {
                let h = (b.size.height * (v / max).clamp(0.0, 1.0)).max(px(1.));
                let origin = point(b.left() + slot * (first + i) as f32, b.bottom() - h);
                let r = px(3.).min(w / 2.).min(h);
                window.paint_quad(
                    fill(Bounds::new(origin, size(w, h)), color).corner_radii(Corners {
                        top_left: r,
                        top_right: r,
                        ..Default::default()
                    }),
                );
            }
        },
    )
    .size_full()
}

/// A dot at 0..1 across and 0..1 up.
#[derive(Clone, Copy)]
pub struct Dot {
    pub x: f32,
    pub y: f32,
    pub color: Rgba,
}

fn dot_at(b: Bounds<Pixels>, d: &Dot) -> Point<Pixels> {
    // Inset, so dots at the edges stay whole.
    let r = px(4.);
    point(
        b.left() + r + (b.size.width - r * 2.) * d.x,
        b.bottom() - r - (b.size.height - r * 2.) * d.y,
    )
}

/// The dot closest to the pointer, if one is near.
pub fn dot_near(area: &Area, pos: Point<Pixels>, dots: &[Dot]) -> Option<usize> {
    let b = area.get();
    let far = |d: &Dot| {
        let p = dot_at(b, d) - pos;
        f32::from(p.x).hypot(f32::from(p.y))
    };
    let near = dots.iter().enumerate().map(|(i, d)| (i, far(d)));
    near.filter(|d| d.1 < 18.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|d| d.0)
}

pub fn scatter(dots: Vec<Dot>, hover: Option<usize>, grid: Rgba, area: Area) -> impl IntoElement {
    canvas(
        move |b, _, _| area.set(b),
        move |b, _, window, _| {
            grid_lines(b, grid, window);
            let mut circle = |d: &Dot, r: Pixels, color: Rgba| {
                let o = dot_at(b, d) - point(r, r);
                window
                    .paint_quad(fill(Bounds::new(o, size(r * 2., r * 2.)), color).corner_radii(r));
            };
            for d in &dots {
                circle(d, px(3.5), d.color);
            }
            if let Some(d) = hover.and_then(|i| dots.get(i)) {
                circle(d, px(6.), rgb(0xffffff));
                circle(d, px(4.), Rgba { a: 1.0, ..d.color });
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::runs;

    #[test]
    fn gaps_split_the_line() {
        let n = f32::NAN;
        assert_eq!(runs(&[1.0, 2.0, n, 3.0, n, n, 4.0, 5.0]), [0..2, 3..4, 6..8]);
        assert!(runs(&[n, n]).is_empty() && runs(&[]).is_empty());
    }
}
