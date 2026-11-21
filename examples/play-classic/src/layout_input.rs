//! Layout-independent keyboard bindings for the classic harness.
//!
//! `prim-input` binds named actions to physical key identities and keeps the
//! active layout's label only for display. Macroquad's X11 backend reports an
//! active-layout keysym, not a physical key, so a hard-coded `KeyCode::R`
//! follows the letter R across layouts (on Colemak that is the QWERTY S
//! position). This adapter asks X11 for the *current keysym* of each canonical
//! QWERTY physical key, then reads that keysym from macroquad's window input.
//! It never polls XQueryKeymap: the game window is not always visible on the
//! shell's X display, and global key state would then miss real input.

use macroquad::prelude::{is_key_down, KeyCode};
use prim_input::{ActionId, KeyLabel, KeyState, KeyboardBindings, KeyboardEvent, PhysicalKeyId};
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::os::raw::{c_char, c_int, c_ulong};
use std::ptr::NonNull;

#[cfg(target_os = "linux")]
#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut c_void;
    fn XCloseDisplay(display: *mut c_void) -> c_int;
    fn XDisplayKeycodes(display: *mut c_void, min: *mut c_int, max: *mut c_int) -> c_int;
    fn XGetKeyboardMapping(
        display: *mut c_void,
        first_keycode: c_int,
        count: c_int,
        per_keycode: *mut c_int,
    ) -> *mut c_ulong;
    fn XFree(data: *mut c_void) -> c_int;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    ShiftLock,
    CameraLeft,
    CameraRight,
    PitchUp,
    PitchDown,
    ZoomIn,
    ZoomOut,
    Forward,
    Back,
    Left,
    Right,
    ToggleFreecam,
    Jump,
    Reset,
}

/// `(action, QWERTY physical key, invariant fallback key)`.
///
/// The fallback is only used when no X display is available. Letter entries
/// are replaced at runtime with the keysym currently produced by the same
/// physical key, so Colemak reads `P` for QWERTY R and `R` for QWERTY S.
const BINDINGS: &[(Action, &str, KeyCode)] = &[
    (Action::ShiftLock, "shift.left", KeyCode::LeftShift),
    (Action::ShiftLock, "shift.right", KeyCode::RightShift),
    (Action::CameraLeft, "left", KeyCode::Left),
    (Action::CameraRight, "right", KeyCode::Right),
    (Action::PitchUp, "page_up", KeyCode::PageUp),
    (Action::PitchDown, "page_down", KeyCode::PageDown),
    (Action::ZoomIn, "i", KeyCode::I),
    (Action::ZoomOut, "o", KeyCode::O),
    (Action::Forward, "w", KeyCode::W),
    (Action::Back, "s", KeyCode::S),
    (Action::Left, "a", KeyCode::A),
    (Action::Right, "d", KeyCode::D),
    (Action::ToggleFreecam, "v", KeyCode::V),
    (Action::Jump, "space", KeyCode::Space),
    (Action::Reset, "r", KeyCode::R),
];

fn physical_id(name: &str) -> PhysicalKeyId {
    PhysicalKeyId::new(format!("qwerty.{name}")).expect("physical key name is not empty")
}

fn action_id(action: Action) -> ActionId {
    let name = match action {
        Action::ShiftLock => "camera.shift_lock",
        Action::CameraLeft => "camera.turn_left",
        Action::CameraRight => "camera.turn_right",
        Action::PitchUp => "camera.pitch_up",
        Action::PitchDown => "camera.pitch_down",
        Action::ZoomIn => "camera.zoom_in",
        Action::ZoomOut => "camera.zoom_out",
        Action::Forward => "move.forward",
        Action::Back => "move.back",
        Action::Left => "move.left",
        Action::Right => "move.right",
        Action::ToggleFreecam => "view.toggle_freecam",
        Action::Jump => "humanoid.jump",
        Action::Reset => "humanoid.reset",
    };
    ActionId::new(name).expect("action name is not empty")
}

/// Standard PC X11 keycodes for QWERTY physical positions. X11 keycodes are
/// scancodes plus 8 and stay stable when the active layout changes; the keysym
/// returned by macroquad does not.
fn x11_keycode(physical: &str) -> Option<u8> {
    Some(match physical {
        "w" => 25,
        "a" => 38,
        "s" => 39,
        "d" => 40,
        "i" => 31,
        "o" => 32,
        "v" => 55,
        "r" => 27,
        "space" => 65,
        "shift.left" => 50,
        "shift.right" => 62,
        "left" => 113,
        "right" => 114,
        "page_up" => 112,
        "page_down" => 117,
        _ => return None,
    })
}

const LETTER_KEYS: [KeyCode; 26] = [
    KeyCode::A, KeyCode::B, KeyCode::C, KeyCode::D, KeyCode::E, KeyCode::F, KeyCode::G,
    KeyCode::H, KeyCode::I, KeyCode::J, KeyCode::K, KeyCode::L, KeyCode::M, KeyCode::N,
    KeyCode::O, KeyCode::P, KeyCode::Q, KeyCode::R, KeyCode::S, KeyCode::T, KeyCode::U,
    KeyCode::V, KeyCode::W, KeyCode::X, KeyCode::Y, KeyCode::Z,
];

/// Convert an X11 keysym to the macroquad key that delivers it. Only the keys
/// the harness uses are mapped; anything else keeps the invariant fallback.
fn keycode_from_keysym(keysym: u64) -> Option<KeyCode> {
    match keysym {
        0x20 => Some(KeyCode::Space),
        0xff51 => Some(KeyCode::Left),
        0xff53 => Some(KeyCode::Right),
        0xff55 => Some(KeyCode::PageUp),
        0xff56 => Some(KeyCode::PageDown),
        0xffe1 => Some(KeyCode::LeftShift),
        0xffe2 => Some(KeyCode::RightShift),
        _ if (0x41..=0x5a).contains(&keysym) => {
            Some(LETTER_KEYS[(keysym - 0x41) as usize])
        }
        _ if (0x61..=0x7a).contains(&keysym) => {
            Some(LETTER_KEYS[(keysym - 0x61) as usize])
        }
        _ => None,
    }
}

struct X11Keyboard {
    display: NonNull<c_void>,
    min_keycode: c_int,
    max_keycode: c_int,
}

impl X11Keyboard {
    fn open() -> Option<Self> {
        if std::env::var_os("DISPLAY").is_none() {
            return None;
        }
        let display = unsafe { XOpenDisplay(std::ptr::null()) };
        let display = NonNull::new(display)?;
        let (mut min_keycode, mut max_keycode) = (0, 0);
        unsafe { XDisplayKeycodes(display.as_ptr(), &mut min_keycode, &mut max_keycode) };
        Some(Self { display, min_keycode, max_keycode })
    }

    /// The keysym currently assigned to a physical key. This reflects the
    /// active layout without depending on which window has keyboard focus.
    fn keysym_for(&self, keycode: u8) -> Option<u64> {
        let keycode = keycode as c_int;
        if keycode < self.min_keycode || keycode > self.max_keycode {
            return None;
        }
        unsafe {
            let mut per_keycode = 0;
            let mapping = XGetKeyboardMapping(
                self.display.as_ptr(),
                keycode,
                1,
                &mut per_keycode,
            );
            if mapping.is_null() || per_keycode < 1 {
                return None;
            }
            let keysym = *mapping as u64;
            XFree(mapping as *mut c_void);
            Some(keysym)
        }
    }
}

impl Drop for X11Keyboard {
    fn drop(&mut self) {
        unsafe { XCloseDisplay(self.display.as_ptr()) };
    }
}

/// The harness's action view. Call `update()` once per frame before reading
/// `down()` or `pressed()`.
pub struct LayoutInput {
    bindings: KeyboardBindings,
    x11: Option<X11Keyboard>,
    down: BTreeSet<ActionId>,
    previous: BTreeSet<ActionId>,
}

impl LayoutInput {
    pub fn new() -> Self {
        let mut bindings = KeyboardBindings::new();
        for (action, physical, _) in BINDINGS {
            bindings.bind(physical_id(physical), action_id(*action));
        }
        Self {
            bindings,
            x11: X11Keyboard::open(),
            down: BTreeSet::new(),
            previous: BTreeSet::new(),
        }
    }

    fn macroquad_key(&self, physical: &str, fallback: KeyCode) -> KeyCode {
        x11_keycode(physical)
            .and_then(|keycode| self.x11.as_ref().and_then(|x11| x11.keysym_for(keycode)))
            .and_then(keycode_from_keysym)
            .unwrap_or(fallback)
    }

    pub fn update(&mut self) {
        self.previous = std::mem::take(&mut self.down);
        for (action, physical, fallback) in BINDINGS {
            let id = physical_id(physical);
            let key = self.macroquad_key(physical, *fallback);
            let is_down = is_key_down(key);
            self.bindings.observe(KeyboardEvent {
                physical: id,
                label: KeyLabel::Named(format!("QWERTY {physical}")),
                state: if is_down { KeyState::Pressed } else { KeyState::Released },
                repeat: false,
            });
            if is_down {
                self.down.insert(action_id(*action));
            }
        }
    }

    pub fn down(&self, action: Action) -> bool {
        self.down.contains(&action_id(action))
    }

    pub fn pressed(&self, action: Action) -> bool {
        let id = action_id(action);
        self.down.contains(&id) && !self.previous.contains(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_is_bound_to_the_qwerty_r_physical_position() {
        let reset = BINDINGS
            .iter()
            .find(|(action, _, _)| *action == Action::Reset)
            .expect("reset should be bound");
        assert_eq!(reset.1, "r");
        assert_eq!(x11_keycode(reset.1), Some(27));
        assert!(
            BINDINGS
                .iter()
                .filter(|(action, _, _)| *action == Action::Reset)
                .all(|(_, physical, _)| *physical != "s")
        );
    }

    #[test]
    fn movement_uses_qwerty_physical_positions() {
        let physical_for = |action| {
            BINDINGS
                .iter()
                .find(|(bound, _, _)| *bound == action)
                .map(|(_, physical, _)| *physical)
        };
        assert_eq!(physical_for(Action::Forward), Some("w"));
        assert_eq!(physical_for(Action::Back), Some("s"));
        assert_eq!(physical_for(Action::Left), Some("a"));
        assert_eq!(physical_for(Action::Right), Some("d"));
    }

    #[test]
    fn keysyms_map_to_macroquad_keys() {
        assert_eq!(keycode_from_keysym(0x70), Some(KeyCode::P));
        assert_eq!(keycode_from_keysym(0x72), Some(KeyCode::R));
        assert_eq!(keycode_from_keysym(0x20), Some(KeyCode::Space));
        assert_eq!(keycode_from_keysym(0xffff), None);
    }
}
