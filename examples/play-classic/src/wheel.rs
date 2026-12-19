//! Window config and wheel-event capture for play-classic.
//!
//! macroquad overwrites `mouse_wheel()` per queued event, so a subscriber keeps
//! individual events. This is harness/device plumbing, not engine input policy.

use macroquad::miniquad::EventHandler;

/// macroquad's `mouse_wheel()` overwrites its value for every queued wheel
/// event, so two events in one frame become one zoom step. This subscriber
/// keeps the individual events, which source `OnMouseWheel` handles separately.
#[derive(Default)]
pub(crate) struct WheelSink {
    pub(crate) events: Vec<(f32, f32)>,
}

impl EventHandler for WheelSink {
    fn update(&mut self) {}

    fn draw(&mut self) {}

    fn mouse_wheel_event(&mut self, x: f32, y: f32) {
        self.events.push((x, y));
    }
}

/// Prefer the compositor's native pointer path on Wayland sessions. X11 clients
/// only receive synthesized button 4/5 events from XWayland; the Wayland backend
/// receives `wl_pointer.axis` and preserves the compositor's scroll deltas.
pub(crate) fn window_conf() -> macroquad::window::Conf {
    use macroquad::miniquad::conf::{LinuxBackend, Platform};

    let sample_count = std::env::var("PRIM_MSAA")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(4);
    let backend = match std::env::var("PRIM_LINUX_BACKEND").as_deref() {
        Ok("x11") | Ok("x11-only") => LinuxBackend::X11Only,
        Ok("wayland") | Ok("wayland-only") => LinuxBackend::WaylandOnly,
        Ok("x11-fallback") => LinuxBackend::X11WithWaylandFallback,
        Ok("wayland-fallback") | Err(_) if std::env::var_os("WAYLAND_DISPLAY").is_some() => {
            LinuxBackend::WaylandWithX11Fallback
        }
        _ => LinuxBackend::X11Only,
    };

    macroquad::window::Conf {
        window_title: "Classic Map".to_owned(),
        // Wayland scales the surface by the compositor's output factor. Without
        // this, the framebuffer stays at logical resolution and is upscaled,
        // which is the jagged rendering seen on HiDPI KDE sessions.
        high_dpi: true,
        // X11's default GLX context and the Wayland EGL context do not always
        // resolve edges identically. Request explicit multisampling so the
        // native Wayland path does not fall back to raw 1x edge aliases.
        sample_count,
        platform: Platform {
            linux_backend: backend,
            ..Default::default()
        },
        ..Default::default()
    }
}
