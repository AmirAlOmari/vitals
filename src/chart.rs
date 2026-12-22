//! Hand-drawn charts: straight to GPU paths, no per-point elements.

use gpui::*;
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;

/// Samples kept and shown per chart.
pub const POINTS: usize = 120;

#[derive(Clone, Default)]
pub struct Ring(VecDeque<f32>);

impl Ring {
    pub fn push(&mut self, v: f32) {
        if self.0.len() == POINTS {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }

    pub fn max(&self) -> f32 {
        self.0.iter().copied().fold(0.0, f32::max)
    }

    /// The value `back` samples ago.
    pub fn back(&self, back: usize) -> Option<f32> {
        self.0.len().checked_sub(back + 1).map(|i| self.0[i])
    }

    fn values(&self) -> Vec<f32> {
        self.0.iter().copied().collect()
    }
}

/// Where a chart was last painted, so mouse positions can be mapped to samples.
pub type Area = Rc<Cell<Bounds<Pixels>>>;

/// How many samples back the pointer is, or `None` when outside the plot.
pub fn sample_at(area: &Area, pos: Point<Pixels>) -> Option<usize> {
    let b = area.get();
    if !b.contains(&pos) || b.size.width <= px(0.) {
        return None;
    }
    let f = (pos.x - b.left()) / b.size.width;
    Some(((1.0 - f) * (POINTS - 1) as f32).round() as usize)
}

/// Lines over a shared 0..`max` scale, newest at the right. The first series gets a soft fill.
pub fn lines(
    series: &[(&Ring, Rgba)],
    max: f32,
    hover: Option<usize>,
    grid: Rgba,
    area: Area,
) -> impl IntoElement + use<> {
    let series: Vec<(Vec<f32>, Rgba)> = series.iter().map(|(r, c)| (r.values(), *c)).collect();
    let max = max.max(f32::EPSILON);
    canvas(
        move |b, _, _| area.set(b),
        move |b, _, window, _| {
            for i in 0..=2 {
                let y = (b.top() + b.size.height * (i as f32 / 2.0)).floor();
                window.paint_quad(fill(
                    Bounds::new(point(b.left(), y), size(b.size.width, px(1.))),
                    grid,
                ));
            }
            let step = b.size.width / (POINTS - 1) as f32;
            for (n, (values, color)) in series.iter().enumerate() {
                if values.len() < 2 {
                    continue;
                }
                let x0 = b.right() - step * (values.len() - 1) as f32;
                let at = |i: usize| {
                    let f = (values[i] / max).clamp(0.0, 1.0);
                    // Keep the 2px stroke inside the plot at both extremes.
                    let h = b.size.height - px(2.);
                    point(x0 + step * i as f32, b.top() + px(1.) + h * (1.0 - f))
                };
                if n == 0 {
                    let mut p = PathBuilder::fill();
                    p.move_to(point(x0, b.bottom()));
                    (0..values.len()).for_each(|i| p.line_to(at(i)));
                    p.line_to(point(b.right(), b.bottom()));
                    p.close();
                    if let Ok(p) = p.build() {
                        window.paint_path(p, Rgba { a: 0.12, ..*color });
                    }
                }
                let mut p = PathBuilder::stroke(px(1.75));
                p.move_to(at(0));
                (1..values.len()).for_each(|i| p.line_to(at(i)));
                if let Ok(p) = p.build() {
                    window.paint_path(p, *color);
                }
            }
            if let Some(back) = hover {
                let x = b.right() - step * back as f32;
                window.paint_quad(fill(
                    Bounds::new(point(x, b.top()), size(px(1.), b.size.height)),
                    rgba(0xffffff50),
                ));
            }
        },
    )
    .size_full()
}

/// One column per value, newest at the right, `slots` wide.
pub fn columns(values: Vec<f32>, slots: usize, max: f32, color: Rgba, grid: Rgba) -> impl IntoElement {
    let max = max.max(f32::EPSILON);
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            window.paint_quad(fill(
                Bounds::new(point(b.left(), b.bottom() - px(1.)), size(b.size.width, px(1.))),
                grid,
            ));
            let slot = b.size.width / slots as f32;
            let w = (slot - px(2.)).min(px(24.)).max(px(1.));
            let first = slots.saturating_sub(values.len());
            for (i, v) in values.iter().rev().take(slots).rev().enumerate() {
                let h = (b.size.height * (v / max).clamp(0.0, 1.0)).max(px(1.));
                let origin = point(b.left() + slot * (first + i) as f32, b.bottom() - h);
                let r = px(3.).min(w / 2.).min(h);
                window.paint_quad(
                    fill(Bounds::new(origin, size(w, h)), color)
                        .corner_radii(Corners { top_left: r, top_right: r, ..Default::default() }),
                );
            }
        },
    )
    .size_full()
}
