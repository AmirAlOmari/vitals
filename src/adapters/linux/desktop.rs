//! Window handling on Wayland and X11.
//!
//! Wayland leaves placement to the desktop: a program can't hide its window, move it or keep it on
//! top. So the main window is closed instead of hidden, only its size is remembered, and the strip
//! uses the protocol made for panels, which does let it stay on top in a corner.

use crate::ui::desktop::{Desktop, Frame};
use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
use gpui::{Bounds, Decorations, Pixels, Size, Window, WindowBounds, WindowKind, point, px, size};
use std::process::Command;

pub struct LinuxDesktop {
    font: &'static str,
    wayland: bool,
}

impl LinuxDesktop {
    pub fn new() -> Self {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
        Self { font: Box::leak(system_font().into_boxed_str()), wayland }
    }
}

/// The font the user's system picks for plain text.
fn system_font() -> String {
    let out = Command::new("fc-match").args(["-f", "%{family[0]}", "sans-serif"]).output();
    let name = out.ok().and_then(|o| String::from_utf8(o.stdout).ok()).unwrap_or_default();
    if name.trim().is_empty() { "Noto Sans".into() } else { name.trim().into() }
}

impl Desktop for LinuxDesktop {
    fn can_hide(&self) -> bool {
        false
    }

    fn can_pin(&self) -> bool {
        false
    }

    /// KDE and most others draw a title bar when asked. GNOME leaves it to the program.
    fn frame(&self, window: &Window) -> Frame {
        match window.window_decorations() {
            Decorations::Server => Frame::System,
            Decorations::Client { .. } => Frame::Own,
        }
    }

    fn font(&self) -> &'static str {
        self.font
    }

    fn opening_bounds(
        &self,
        saved: Option<[i32; 4]>,
        maximized: bool,
        screens: &[Size<Pixels>],
    ) -> Option<WindowBounds> {
        // Too tall a window gets cut to an odd size by KDE. The screens are often reported smaller
        // than they are, as if a scale of 125% were 200%, so they only decide about the first start.
        let small = |s: &Size<Pixels>| s.width < px(1280.) || s.height < px(1000.);
        let first_time_on_small =
            saved.is_none() && !screens.is_empty() && screens.iter().all(small);
        let maximized = maximized || first_time_on_small;
        let [left, top, right, bottom] = saved.unwrap_or([0, 0, 1256, 930]).map(|v| px(v as f32));
        let bounds = Bounds::new(point(left, top), size(right - left, bottom - top));
        Some(if maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        })
    }

    fn strip_kinds(&self) -> Vec<WindowKind> {
        let mut kinds = Vec::new();
        if self.wayland {
            kinds.push(WindowKind::LayerShell(LayerShellOptions {
                namespace: "vitals".into(),
                layer: Layer::Top,
                anchor: Anchor::BOTTOM | Anchor::RIGHT,
                margin: Some((px(0.), px(12.), px(12.), px(0.))),
                keyboard_interactivity: KeyboardInteractivity::None,
                ..Default::default()
            }));
        }
        // Without that protocol (GNOME) it is an ordinary small window.
        kinds.push(WindowKind::PopUp);
        kinds
    }

    fn prepare(&self, _: &Window) {}

    fn set_topmost(&self, _: &Window, _: bool) {}

    fn hide(&self, _: &Window) {}

    fn reveal(&self, window: &Window, _: bool) {
        window.activate_window();
    }

    fn placement(&self, window: &Window) -> Option<([i32; 4], bool)> {
        let bounds = window.window_bounds();
        let maximized = matches!(bounds, WindowBounds::Maximized(_));
        let (WindowBounds::Windowed(b) | WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b)) =
            bounds;
        let edges = [b.left(), b.top(), b.right(), b.bottom()];
        Some((edges.map(|v| f32::from(v).round() as i32), maximized))
    }

    fn restore_placement(&self, _: &Window, _: Option<[i32; 4]>) {}

    fn strip_placer(&self, _: &Window, _: Option<[i32; 2]>, _: [f32; 2]) -> Box<dyn FnOnce()> {
        Box::new(|| {})
    }

    fn corner(&self, _: &Window) -> Option<[i32; 2]> {
        None
    }
}
