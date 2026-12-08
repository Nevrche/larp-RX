//! Mouse and keyboard as one gamepad (`LARP_MNK=1`; off unless set).
//!
//! Ported from Darner (GPL-3.0, TrustNo1, git.gtahub.st/trustno1/Darner,
//! release v2026.12.04.01: `crates/darner-hle/src/modules/gameinput.rs` and
//! `mnk.rs`, `crates/darner-core/src/pad.rs`), so a player gets the same keys
//! and the same mouse as there:
//!
//! - the mouse turns the title's camera 1:1 (`crate::mousehook`): Windows raw
//!   input, no pointer speed or acceleration, `LARP_MOUSE_SENS` radians per
//!   count (default 0.0015) times the title's own zoom scale, `[` and `]` a
//!   step of 15% down and up while playing (logged, not saved),
//!   `LARP_MOUSE_INVERT_Y=1` turns up and down around;
//! - the mouse is captured (hidden, kept in the window) while the world is
//!   played, and let go on pause menus, the map, the F10 menu, the title's
//!   own menus, when the window loses focus, and with F6 (F6 again, or a
//!   click in the window, takes it back);
//! - the mouse buttons by seat: on foot, as a passenger and flying, left =
//!   RT (fire), right = LT (aim); driving, left = RB, right = LB; middle = R3
//!   everywhere;
//! - the keys: Darner's stand-in table (WASD move, I/J/K/L look, Z/C
//!   triggers, Space, R, Shift and Ctrl, the letters by where they are on
//!   the keyboard) plus `bindings.ini` (`LARP_MNK_BINDINGS`, Darner's file
//!   format; unset: `bindings.ini` in the package's folder or `bin\`, else
//!   Darner's own default): a key the file binds drives
//!   only what the file says. `LARP_BINDINGS_ONLY=1`: the file's keys alone.
//!   In the driver's seat W and S are throttle and brake (RT, LT);
//! - the weapon wheel: while it is open the mouse pushes the right stick
//!   toward where it moves (`LARP_WHEEL_SENS`, default 0.008).
//!
//! Left out from Darner: the world map's mouse cursor and drag, mouse hover
//! and clicks in the title's menus, mouse wheel bindings, the vehicle camera
//! auto-center bypass and the F1 settings rows. The keyboard keeps pressing
//! the pad when a host pad is in use as well.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use larp_core::pad::{PadControl, letter_in_layout};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

use super::{
    A, B, DOWN, KeyState, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, UP, VIEW, X, Y,
};
use crate::mousehook::{self, VehicleSeat};

const DEFAULT_MOUSE_SENS: f32 = 0.0015;
const MIN_MOUSE_SENS: f32 = 0.00005;
const MAX_MOUSE_SENS: f32 = 0.05;
const DEFAULT_WHEEL_SENS: f32 = 0.008;
const WHEEL_DEADZONE: f32 = 0.28;
/// The key that lets the mouse go and takes it back (F7 to F10 are the layer's own).
pub(crate) const VK_TOGGLE: u32 = 0x75; // F6
pub(crate) const VK_SENS_DOWN: u32 = 0xDB; // [
pub(crate) const VK_SENS_UP: u32 = 0xDD; // ]

fn var_is(name: &str, value: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v == value)
}

fn var_f32(name: &str) -> Option<f32> {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
}

/// Mouse and keyboard is on: `LARP_MNK=1` at the start, then the F10 menu's switch
/// ([`set_enabled`]).
static ON: LazyLock<std::sync::atomic::AtomicBool> =
    LazyLock::new(|| std::sync::atomic::AtomicBool::new(var_is("LARP_MNK", "1")));
/// The mouse may turn the camera while mouse and keyboard is on (`LARP_NATIVE_MOUSE=0` never).
static NATIVE_MOUSE_ALLOWED: LazyLock<bool> = LazyLock::new(|| !var_is("LARP_NATIVE_MOUSE", "0"));
static MOUSE_INVERT_Y: LazyLock<bool> = LazyLock::new(|| var_is("LARP_MOUSE_INVERT_Y", "1"));
static BINDINGS_ONLY: LazyLock<bool> = LazyLock::new(|| var_is("LARP_BINDINGS_ONLY", "1"));
static MOUSE_SENS_BITS: LazyLock<AtomicU32> = LazyLock::new(|| {
    let sens = var_f32("LARP_MOUSE_SENS")
        .unwrap_or(DEFAULT_MOUSE_SENS)
        .clamp(MIN_MOUSE_SENS, MAX_MOUSE_SENS);
    AtomicU32::new(sens.to_bits())
});
static WHEEL_SENS: LazyLock<f32> = LazyLock::new(|| {
    var_f32("LARP_WHEEL_SENS")
        .unwrap_or(DEFAULT_WHEEL_SENS)
        .clamp(0.0005, 0.1)
});

/// Mouse and keyboard is on (`LARP_MNK=1`, or the F10 menu's switch).
pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The F10 menu's switch: mouse and keyboard on or off while the title runs. Off lets the
/// mouse go at once; the camera hook and the raw mouse input stay in place and only act
/// while it is on.
pub fn set_enabled(on: bool) {
    if ON.swap(on, Ordering::SeqCst) == on {
        return;
    }
    if !on {
        on_focus_lost();
    }
    tracing::info!(on, "mouse and keyboard: switched in the menu");
}

/// The mouse turns the camera (on with mouse and keyboard; `LARP_NATIVE_MOUSE=0` off).
pub fn native_mouse_enabled() -> bool {
    enabled() && *NATIVE_MOUSE_ALLOWED
}

/// Whether the camera hook and the raw mouse input are put in place at the start, so the
/// menu's switch can turn mouse and keyboard on later (`LARP_NATIVE_MOUSE=0`: not).
pub(crate) fn native_mouse_allowed() -> bool {
    *NATIVE_MOUSE_ALLOWED
}

pub fn mouse_sensitivity() -> f32 {
    f32::from_bits(MOUSE_SENS_BITS.load(Ordering::Relaxed))
}

pub fn mouse_invert_y() -> bool {
    *MOUSE_INVERT_Y
}

/// Sensitivity times `factor` (`[`, `]`), within its bounds; logged.
pub fn adjust_mouse_sensitivity(factor: f32) -> f32 {
    let next = (mouse_sensitivity() * factor).clamp(MIN_MOUSE_SENS, MAX_MOUSE_SENS);
    MOUSE_SENS_BITS.store(next.to_bits(), Ordering::Relaxed);
    tracing::info!(
        sensitivity = format_args!("{next:.5}"),
        "mouse and keyboard: mouse sensitivity (LARP_MOUSE_SENS) now"
    );
    next
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_us() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_micros() as u64
}

// ---------------------------------------------------------------------------
// Keys: Darner's stand-in table and `bindings.ini`.
// ---------------------------------------------------------------------------

const VK_ESCAPE: u8 = 0x1B;
const VK_TAB: u8 = 0x09;
const VK_RETURN: u8 = 0x0D;
const VK_BACK: u8 = 0x08;
const VK_UP: u8 = 0x26;
const VK_DOWN: u8 = 0x28;
const VK_LEFT: u8 = 0x25;
const VK_RIGHT: u8 = 0x27;

/// The stand-in pad's keys (Darner's table): key, button. The letters are
/// read by where they are on the keyboard ([`pad_key`]).
const FALLBACK_BUTTONS: [(u8, u32); 20] = [
    (VK_ESCAPE, MENU),
    (VK_TAB, VIEW),
    (VK_RETURN, A),
    (VK_BACK, B),
    (b'X', X),
    (b'Y', Y),
    (VK_UP, UP),
    (VK_DOWN, DOWN),
    (VK_LEFT, LEFT),
    (VK_RIGHT, RIGHT),
    (b'Q', LEFT_SHOULDER),
    (b'E', RIGHT_SHOULDER),
    (b'F', LEFT_STICK),
    (b'H', RIGHT_STICK),
    (0x20, A),           // Space
    (b'R', B),           // reload / back
    (0xA0, LEFT_STICK),  // LShift
    (0xA1, LEFT_STICK),  // RShift
    (0xA2, RIGHT_STICK), // LCtrl
    (0xA3, RIGHT_STICK), // RCtrl
];
const KEY_LT: u8 = b'Z';
const KEY_RT: u8 = b'C';
const KEY_MOVE_UP: u8 = b'W';
const KEY_MOVE_DOWN: u8 = b'S';
const KEY_MOVE_LEFT: u8 = b'A';
const KEY_MOVE_RIGHT: u8 = b'D';
const KEY_LOOK_UP: u8 = b'I';
const KEY_LOOK_DOWN: u8 = b'K';
const KEY_LOOK_LEFT: u8 = b'J';
const KEY_LOOK_RIGHT: u8 = b'L';

/// Where the table's letters are (scan code, set 1) and the letter a US
/// layout prints there: the same keys under the fingers on every layout.
const LETTER_POSITIONS: [(u32, u8); 17] = [
    (0x10, b'Q'),
    (0x11, b'W'),
    (0x12, b'E'),
    (0x13, b'R'),
    (0x15, b'Y'),
    (0x17, b'I'),
    (0x1E, b'A'),
    (0x1F, b'S'),
    (0x20, b'D'),
    (0x21, b'F'),
    (0x23, b'H'),
    (0x24, b'J'),
    (0x25, b'K'),
    (0x26, b'L'),
    (0x2C, b'Z'),
    (0x2D, b'X'),
    (0x2E, b'C'),
];

/// Which of the table's keys `key` is: a letter by its place, other keys by
/// their virtual key; 0 for a letter in none of the table's places.
fn pad_key(key: &KeyState) -> u8 {
    match LETTER_POSITIONS
        .iter()
        .find(|(scan, _)| *scan == key.scan_code)
    {
        Some(&(_, letter)) => letter,
        None if key.virtual_key.is_ascii_uppercase() => 0,
        None => key.virtual_key,
    }
}

/// Whether a held key is the one a binding names: the same key, or the left
/// or right one of a binding to plain Shift, Ctrl or Alt.
fn same_key(bound: u8, held: u8) -> bool {
    bound == held
        || matches!(
            (bound, held),
            (0x10, 0xA0 | 0xA1) | (0x11, 0xA2 | 0xA3) | (0x12, 0xA4 | 0xA5)
        )
}

/// Whether `key` is the key a `bindings.ini` binding `bound` names. A key at one of the
/// table's letter places is read by its place only ([`pad_key`]): on AZERTY the key printed Q
/// sits at the US A place and is A, not also the Q a binding like `RB = Q` names (issue 741:
/// moving left took cover too). Other keys (M, V, G, ...) by the layout's virtual key, and
/// Shift, Ctrl and Alt either side ([`same_key`]).
fn binding_held(bound: u8, key: &KeyState) -> bool {
    if LETTER_POSITIONS.iter().any(|(scan, _)| *scan == key.scan_code) {
        pad_key(key) == bound
    } else {
        same_key(bound, key.virtual_key)
    }
}

const BUTTON_NAMES: &[(&str, u32)] = &[
    ("A", A),
    ("B", B),
    ("X", X),
    ("Y", Y),
    ("LB", LEFT_SHOULDER),
    ("RB", RIGHT_SHOULDER),
    ("LS", LEFT_STICK),
    ("RS", RIGHT_STICK),
    ("Menu", MENU),
    ("View", VIEW),
    ("DpadUp", UP),
    ("DpadDown", DOWN),
    ("DpadLeft", LEFT),
    ("DpadRight", RIGHT),
];
/// The triggers, the left stick's four ways, the right stick's.
const AXES: [&str; 10] = [
    "LT",
    "RT",
    "MoveLeft",
    "MoveRight",
    "MoveDown",
    "MoveUp",
    "LookLeft",
    "LookRight",
    "LookDown",
    "LookUp",
];

/// Darner's own `bindings.ini`, for when `LARP_MNK_BINDINGS` names none.
const DEFAULT_BINDINGS: &str = "\
Sensitivity = 0.135
MoveUp = W
MoveDown = S
MoveLeft = A
MoveRight = D
RT = Mouse1
LT = Mouse2
A = Shift, Enter
B = R, Backspace
X = Space
Y = F
LB = Tab
RB = Q
LS = Ctrl
RS = Mouse3
Menu = Esc
View = V
DpadUp = Up
DpadDown = Down
DpadLeft = Left
DpadRight = Right
";

struct Bindings {
    buttons: Vec<(u8, u32)>,
    axes: [Vec<u8>; 10],
}

fn key(name: &str) -> Option<u8> {
    let name = name.trim().to_ascii_uppercase();
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(name.as_bytes()[0]);
    }
    if let Some(hex) = name.strip_prefix("0X") {
        return u8::from_str_radix(hex, 16)
            .ok()
            .filter(|v| *v > 0 && *v < 255);
    }
    Some(match name.as_str() {
        // Mouse 1-3 are the seat's (see the module); Mouse 4 and 5 are read
        // with the keys, the wheel as one press a notch (`wheel_key`).
        "MOUSE1" => 1,
        "MOUSE2" => 2,
        "MOUSE3" => 4,
        "MOUSE4" => 5,
        "MOUSE5" => 6,
        "WHEELUP" => 0x0E,
        "WHEELDOWN" => 0x0F,
        "BACKSPACE" => 8,
        "CAPSLOCK" => 0x14,
        "TAB" => 9,
        "ENTER" => 13,
        "SHIFT" => 16,
        "CTRL" => 17,
        "ALT" => 18,
        "ESC" => 27,
        "SPACE" => 32,
        "LEFT" => 37,
        "UP" => 38,
        "RIGHT" => 39,
        "DOWN" => 40,
        _ => return None,
    })
}

fn parse(file: &str) -> Result<Bindings, String> {
    let mut b = Bindings {
        buttons: Vec::new(),
        axes: Default::default(),
    };
    // A byte-order mark (Notepad, PowerShell 5's `Set-Content -Encoding utf8`) is no binding.
    let file = file.strip_prefix('\u{feff}').unwrap_or(file);
    for (i, line) in file.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let err = || format!("line {}: {}", i + 1, line);
        let (out, input) = line.split_once('=').ok_or_else(err)?;
        let out = out.trim();
        // The old stick mode's setting; the native mouse has its own.
        if out.eq_ignore_ascii_case("Sensitivity") {
            continue;
        }
        let keys = input
            .split(',')
            .map(|k| key(k).ok_or_else(err))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some((_, bit)) = BUTTON_NAMES
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(out))
        {
            b.buttons.extend(keys.into_iter().map(|k| (k, *bit)));
        } else {
            let index = AXES
                .iter()
                .position(|s| s.eq_ignore_ascii_case(out))
                .ok_or_else(err)?;
            b.axes[index].extend(keys);
        }
    }
    Ok(b)
}

static BINDINGS: LazyLock<Bindings> = LazyLock::new(|| {
    let (from, text) = match std::env::var_os("LARP_MNK_BINDINGS") {
        Some(path) => match std::fs::read_to_string(&path) {
            Ok(text) => (path.to_string_lossy().into_owned(), text),
            Err(e) => {
                tracing::warn!(path = %path.to_string_lossy(), error = %e, "mouse and keyboard: bindings file not read, Darner's defaults used");
                ("the defaults".to_owned(), DEFAULT_BINDINGS.to_owned())
            }
        },
        // Unset: `bindings.ini` in the package's folder (beside `series-x.cmd`), then in
        // `bin\`, if there is one; else Darner's defaults.
        None => std::env::current_exe()
            .ok()
            .and_then(|exe| {
                let bin = exe.parent()?.to_path_buf();
                let root = bin.parent().map(std::path::Path::to_path_buf);
                root.into_iter().chain(Some(bin)).map(|dir| dir.join("bindings.ini")).find(|f| f.is_file())
            })
            .and_then(|file| std::fs::read_to_string(&file).ok().map(|text| (file.display().to_string(), text)))
            .unwrap_or_else(|| ("the defaults".to_owned(), DEFAULT_BINDINGS.to_owned())),
    };
    match parse(&text) {
        Ok(b) => {
            tracing::info!(
                from,
                buttons = b.buttons.len(),
                bindings_only = *BINDINGS_ONLY,
                "mouse and keyboard: key bindings"
            );
            b
        }
        Err(e) => {
            tracing::warn!(
                from,
                error = e,
                "mouse and keyboard: a binding is wrong, Darner's defaults used"
            );
            parse(DEFAULT_BINDINGS).unwrap_or(Bindings {
                buttons: Vec::new(),
                axes: Default::default(),
            })
        }
    }
});

/// The keys bound to each gamepad control, first choice first, for the keyboard
/// prompts (`larp_game::prompts::use_bound_keys`); `None` while mouse and keyboard
/// is off. The right stick is the mouse, so a look way without a key has none.
/// Ported from Darner (`mnk::prompt_keys`).
pub fn prompt_keys() -> Option<Vec<(PadControl, Vec<u8>)>> {
    enabled().then(|| bound_controls(&BINDINGS))
}

/// [`prompt_keys`] for one set of bindings.
fn bound_controls(b: &Bindings) -> Vec<(PadControl, Vec<u8>)> {
    const BUTTON_CONTROLS: [(u32, PadControl); 14] = [
        (A, PadControl::A),
        (B, PadControl::B),
        (X, PadControl::X),
        (Y, PadControl::Y),
        (LEFT_SHOULDER, PadControl::LeftShoulder),
        (RIGHT_SHOULDER, PadControl::RightShoulder),
        (LEFT_STICK, PadControl::LeftStick),
        (RIGHT_STICK, PadControl::RightStick),
        (MENU, PadControl::Menu),
        (VIEW, PadControl::View),
        (UP, PadControl::Up),
        (DOWN, PadControl::Down),
        (LEFT, PadControl::Left),
        (RIGHT, PadControl::Right),
    ];
    // In `AXES`' order.
    const AXIS_CONTROLS: [PadControl; 10] = [
        PadControl::LeftTrigger,
        PadControl::RightTrigger,
        PadControl::LeftStickLeft,
        PadControl::LeftStickRight,
        PadControl::LeftStickDown,
        PadControl::LeftStickUp,
        PadControl::RightStickLeft,
        PadControl::RightStickRight,
        PadControl::RightStickDown,
        PadControl::RightStickUp,
    ];
    let buttons = BUTTON_CONTROLS.iter().map(|&(bit, control)| {
        let keys = b
            .buttons
            .iter()
            .filter(|&&(_, on)| on == bit)
            .map(|&(key, _)| key);
        (control, keys.collect())
    });
    let axes = AXIS_CONTROLS
        .iter()
        .zip(&b.axes)
        .enumerate()
        .filter(|(i, (_, keys))| *i < 6 || !keys.is_empty())
        .map(|(_, (&control, keys))| (control, keys.clone()));
    buttons.chain(axes).collect()
}

/// [`prompt_keys`] as they act in a land or water vehicle's driver seat ([`stand_in_pad`] and
/// [`mouse_pad`] with `VehicleSeat::Driver`): the move up and down keys are also the right and left
/// triggers, left Shift and left Ctrl the left stick's up and down (not with `LARP_BINDINGS_ONLY=1`),
/// and the right and left mouse buttons the left and right bumpers instead of the triggers. For the
/// live icon swap while driving (`crate::iconswap`). `None` while mouse and keyboard is off.
/// After Jaxe's `mnk::prompt_keys_driving`.
pub fn prompt_keys_driving() -> Option<Vec<(PadControl, Vec<u8>)>> {
    enabled().then(|| driving_controls(&BINDINGS, *BINDINGS_ONLY))
}

/// [`prompt_keys_driving`] for one set of bindings.
fn driving_controls(b: &Bindings, bindings_only: bool) -> Vec<(PadControl, Vec<u8>)> {
    const VK_LBUTTON: u8 = 0x01;
    const VK_RBUTTON: u8 = 0x02;
    let is_mouse = |vk: u8| matches!(vk, 0x01 | 0x02 | 0x04 | 0x05 | 0x06);
    // In `AXES`' order: 0 LT, 1 RT, 4 MoveDown, 5 MoveUp.
    let keyboard = |i: usize| b.axes[i].iter().copied().filter(|&vk| !is_mouse(vk));
    bound_controls(b)
        .into_iter()
        .map(|(control, keys)| {
            let keys = match control {
                PadControl::LeftTrigger => b.axes[4].iter().copied().chain(keyboard(0)).collect(),
                PadControl::RightTrigger => b.axes[5].iter().copied().chain(keyboard(1)).collect(),
                PadControl::LeftShoulder => keys.into_iter().chain([VK_RBUTTON]).collect(),
                PadControl::RightShoulder => keys.into_iter().chain([VK_LBUTTON]).collect(),
                PadControl::LeftStickUp if !bindings_only => vec![0xA0],
                PadControl::LeftStickDown if !bindings_only => vec![0xA2],
                PadControl::LeftStickUp | PadControl::LeftStickDown => Vec::new(),
                _ => keys,
            };
            (control, keys)
        })
        .collect()
}

/// For the keyboard prompts: the letter the player's layout prints where the US
/// layout has each of A to Z (Z for W on AZERTY). From Darner.
pub fn printed_letters() -> [u8; 26] {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MAPVK_VSC_TO_VK, MapVirtualKeyExW,
    };
    // SAFETY: plain queries of the calling thread's layout; no pointers.
    let layout = unsafe { GetKeyboardLayout(0) };
    std::array::from_fn(|i| {
        letter_in_layout(b'A' + i as u8, |scan| unsafe {
            MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, layout)
        })
    })
}

/// The pad from `bindings.ini` alone (`LARP_BINDINGS_ONLY=1`). Driving, MoveUp
/// and MoveDown also press the right and left triggers.
fn bound_only_pad(keys: &[KeyState], b: &Bindings, driving: bool) -> PadState {
    let held = |vk: u8| {
        keys.iter()
            .any(|k| binding_held(vk, k))
    };
    let axis = |i: usize| -> f32 {
        if b.axes[i].iter().any(|&vk| held(vk)) {
            1.0
        } else {
            0.0
        }
    };
    let buttons = b
        .buttons
        .iter()
        .fold(0, |all, &(vk, bit)| if held(vk) { all | bit } else { all });
    let (lt, rt, left_x, up, down) = (axis(0), axis(1), axis(3) - axis(2), axis(5), axis(4));
    let (left_trigger, right_trigger, left_y) = if driving {
        (lt.max(down), rt.max(up), 0.0)
    } else {
        (lt, rt, up - down)
    };
    PadState {
        buttons,
        left_trigger,
        right_trigger,
        left_x,
        left_y,
        right_x: axis(7) - axis(6),
        right_y: axis(9) - axis(8),
    }
}

/// The keys' pad: the table, and the file's buttons, a key the file binds
/// driving only that. Driving: W and S are the triggers, Shift and Ctrl
/// pitch (the table's stick clicks on them are off).
fn stand_in_pad(keys: &[KeyState], seat: VehicleSeat) -> PadState {
    let b = &*BINDINGS;
    let driving = seat == VehicleSeat::Driver;
    if *BINDINGS_ONLY {
        return bound_only_pad(keys, b, driving);
    }
    let on_key = |vk: u8| -> f32 {
        if keys.iter().any(|k| pad_key(k) == vk) {
            1.0
        } else {
            0.0
        }
    };
    let rebound = |vk: u8| b.buttons.iter().any(|&(key, _)| same_key(key, vk));
    let on = |vk: u8| if rebound(vk) { 0.0 } else { on_key(vk) };
    let buttons = FALLBACK_BUTTONS
        .iter()
        .filter(|&&(vk, _)| {
            !(driving && matches!(vk, 0xA0..=0xA3)) && !rebound(vk) && on_key(vk) != 0.0
        })
        .fold(0, |all, (_, bit)| all | bit);
    let buttons = b.buttons.iter().fold(buttons, |all, &(vk, bit)| {
        if keys
            .iter()
            .any(|k| binding_held(vk, k))
        {
            all | bit
        } else {
            all
        }
    });
    let (left_trigger, right_trigger, left_y) = if driving {
        (
            on(KEY_LT).max(on(KEY_MOVE_DOWN)),
            on(KEY_RT).max(on(KEY_MOVE_UP)),
            on_key(0xA0) - on_key(0xA2),
        )
    } else {
        (on(KEY_LT), on(KEY_RT), on(KEY_MOVE_UP) - on(KEY_MOVE_DOWN))
    };
    PadState {
        buttons,
        left_trigger,
        right_trigger,
        left_x: on(KEY_MOVE_RIGHT) - on(KEY_MOVE_LEFT),
        left_y,
        right_x: on(KEY_LOOK_RIGHT) - on(KEY_LOOK_LEFT),
        right_y: on(KEY_LOOK_UP) - on(KEY_LOOK_DOWN),
    }
}

// ---------------------------------------------------------------------------
// The mouse.
// ---------------------------------------------------------------------------

static GAME_HWND: AtomicUsize = AtomicUsize::new(0);
static RAW_DX: AtomicI32 = AtomicI32::new(0);
static RAW_DY: AtomicI32 = AtomicI32::new(0);
static CAPTURED: AtomicBool = AtomicBool::new(false);
/// The player has not let the mouse go with F6.
static USER_WANTS: AtomicBool = AtomicBool::new(true);
/// The mouse buttons the window's messages have seen down (bit = virtual key 1, 2, 4).
static LATCHED: AtomicU32 = AtomicU32::new(0);
/// Buttons held when the mouse was taken: not given to the title until let go.
static SWALLOWED: AtomicU32 = AtomicU32::new(0);
/// The block and time of the last delta handed out, and the delta: both of
/// the title's look cameras may ask within one frame.
static BLEND_LATCH: Mutex<(usize, u64, i32, i32)> = Mutex::new((0, 0, 0, 0));
/// The weapon wheel's stick, from the mouse, and whether the wheel was open.
static WHEEL: Mutex<(f32, f32, bool)> = Mutex::new((0.0, 0.0, false));

pub fn mouse_captured() -> bool {
    CAPTURED.load(Ordering::Relaxed)
}

/// The mouse's motion since the last call, for the look hook; repeated for
/// the second camera that asks within 1.5 ms.
pub fn take_mouse_delta_for_block(block: usize) -> (i32, i32) {
    if !mouse_captured() {
        RAW_DX.store(0, Ordering::Relaxed);
        RAW_DY.store(0, Ordering::Relaxed);
        return (0, 0);
    }
    let now = now_us();
    let mut latch = lock(&BLEND_LATCH);
    let (last_block, last_us, last_dx, last_dy) = *latch;
    if block != 0 && last_block != 0 && block != last_block && now.saturating_sub(last_us) < 1_500 {
        return (last_dx, last_dy);
    }
    let dx = RAW_DX.swap(0, Ordering::AcqRel);
    let dy = RAW_DY.swap(0, Ordering::AcqRel);
    *latch = (block, now, dx, dy);
    (dx, dy)
}

/// Asks for raw mouse input on the title's window (its own thread).
pub(crate) fn register_raw_mouse(hwnd: HWND) {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RegisterRawInputDevices};
    if !native_mouse_allowed() || hwnd.is_null() {
        return;
    }
    // SAFETY: a plain query.
    if !unsafe { wm::GetParent(hwnd) }.is_null() {
        return;
    }
    GAME_HWND.store(hwnd as usize, Ordering::Relaxed);
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x02,
        dwFlags: 0,
        hwndTarget: hwnd,
    };
    // SAFETY: one valid entry for `hwnd`.
    if unsafe { RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
        tracing::warn!(error = %std::io::Error::last_os_error(), "mouse and keyboard: RegisterRawInputDevices failed");
    } else {
        tracing::info!("mouse and keyboard: raw mouse input on the title's window");
    }
}

/// `WM_INPUT`: the mouse's motion, while captured.
pub(crate) fn on_raw_input(lparam: isize) {
    use windows_sys::Win32::UI::Input::{
        GetRawInputData, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTHEADER, RID_INPUT,
        RIM_TYPEMOUSE,
    };
    let mut buf = [0u64; 8];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: a buffer large enough for a mouse's `RAWINPUT` (48 bytes).
    let read = unsafe {
        GetRawInputData(
            lparam as HRAWINPUT,
            RID_INPUT,
            buf.as_mut_ptr().cast(),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || (read as usize) < size_of::<RAWINPUTHEADER>() {
        return;
    }
    // SAFETY: 8-byte aligned, holds at least the header.
    let raw = unsafe { &*(buf.as_ptr() as *const RAWINPUT) };
    if raw.header.dwType != RIM_TYPEMOUSE {
        return;
    }
    // SAFETY: a mouse's data.
    let mouse = unsafe { &raw.data.mouse };
    // Raw button-down and wheel events count even without mouse motion.
    // SAFETY: RAWMOUSE's button union is initialized by GetRawInputData.
    let buttons = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
    if mouse_captured() && buttons & 0x0555 != 0 {
        larp_game::prompts::note_input(larp_game::prompts::InputStyle::KeyCaps);
    }
    // Absolute pointers (tablets, remote desktop) give positions, not motion: left out.
    if (mouse.usFlags & MOUSE_MOVE_ABSOLUTE) == 0 {
        if mouse_captured() && (mouse.lLastX != 0 || mouse.lLastY != 0) {
            larp_game::prompts::note_input(larp_game::prompts::InputStyle::KeyCaps);
        }
        RAW_DX.fetch_add(mouse.lLastX, Ordering::Relaxed);
        RAW_DY.fetch_add(mouse.lLastY, Ordering::Relaxed);
    }
}

/// Keeps the cursor inside the window's client area (1 px in).
pub(crate) fn refresh_cursor_clip(hwnd: HWND) {
    if !mouse_captured() && !CONFINED.load(Ordering::Relaxed) {
        return;
    }
    clip_to_client(hwnd);
}

/// Keeps the cursor inside `hwnd`'s client area (1 px in).
fn clip_to_client(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let mut rect = RECT::default();
    // SAFETY: plain queries on a live window.
    unsafe {
        if wm::GetClientRect(hwnd, &mut rect) == 0 {
            return;
        }
        let mut tl = POINT {
            x: rect.left,
            y: rect.top,
        };
        let mut br = POINT {
            x: rect.right,
            y: rect.bottom,
        };
        if ClientToScreen(hwnd, &mut tl) == 0 || ClientToScreen(hwnd, &mut br) == 0 {
            return;
        }
        if br.x - tl.x > 4 && br.y - tl.y > 4 {
            tl.x += 1;
            tl.y += 1;
            br.x -= 1;
            br.y -= 1;
        }
        wm::ClipCursor(&RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        });
    }
}

/// Asks the window's thread to set its cursor again (hidden while captured).
fn notify_window_cursor(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: a posted message to a window of ours.
    unsafe {
        wm::PostMessageW(
            hwnd,
            wm::WM_SETCURSOR,
            hwnd as usize,
            (wm::HTCLIENT as isize) | ((wm::WM_MOUSEMOVE as isize) << 16),
        );
    }
}

/// Takes the mouse or lets it go.
fn apply_capture(capture: bool) {
    let capture = capture && native_mouse_enabled();
    if CAPTURED.swap(capture, Ordering::SeqCst) == capture {
        return;
    }
    RAW_DX.store(0, Ordering::Relaxed);
    RAW_DY.store(0, Ordering::Relaxed);
    let hwnd = GAME_HWND.load(Ordering::Relaxed) as HWND;
    if capture {
        // Buttons already down (the click that took it) stay the player's own.
        SWALLOWED.store(LATCHED.load(Ordering::Relaxed), Ordering::Relaxed);
        refresh_cursor_clip(hwnd);
        tracing::info!("mouse and keyboard: mouse captured");
    } else {
        SWALLOWED.store(0, Ordering::Relaxed);
        // SAFETY: lets the cursor go.
        unsafe { wm::ClipCursor(std::ptr::null()) };
        tracing::info!(
            cause = mousehook::menu_or_paused_cause(),
            "mouse and keyboard: mouse let go"
        );
    }
    notify_window_cursor(hwnd);
}

fn focused() -> bool {
    let hwnd = GAME_HWND.load(Ordering::Relaxed);
    // SAFETY: a plain query.
    hwnd != 0 && unsafe { wm::GetForegroundWindow() } as usize == hwnd
}

/// The window's mouse button messages (the title's thread). Returns true
/// for a click the title is not to see: the one that takes the mouse back.
pub(crate) fn on_button(message: u32) -> bool {
    let (bit, down) = match message {
        wm::WM_LBUTTONDOWN => (1 << 1, true),
        wm::WM_LBUTTONUP => (1 << 1, false),
        wm::WM_RBUTTONDOWN => (1 << 2, true),
        wm::WM_RBUTTONUP => (1 << 2, false),
        wm::WM_MBUTTONDOWN => (1 << 4, true),
        wm::WM_MBUTTONUP => (1 << 4, false),
        _ => return false,
    };
    if down {
        LATCHED.fetch_or(bit, Ordering::Relaxed);
    } else {
        LATCHED.fetch_and(!bit, Ordering::Relaxed);
        SWALLOWED.fetch_and(!bit, Ordering::Relaxed);
    }
    // A left click in the window while the player let the mouse go takes it back.
    if message == wm::WM_LBUTTONDOWN && !mouse_captured() && !USER_WANTS.load(Ordering::Relaxed) {
        USER_WANTS.store(true, Ordering::Relaxed);
        return true;
    }
    false
}

/// The window lost the focus: no button-up messages are coming.
pub(crate) fn on_focus_lost() {
    LATCHED.store(0, Ordering::Relaxed);
    apply_capture(false);
}

/// F6: let the mouse go, or take it back.
pub(crate) fn toggle_capture() {
    let wants = !USER_WANTS.load(Ordering::Relaxed);
    USER_WANTS.store(wants, Ordering::Relaxed);
    tracing::info!(wants, "mouse and keyboard: F6");
}

/// The mouse buttons as the pad, by seat, and the weapon wheel's stick.
fn mouse_pad(seat: VehicleSeat) -> PadState {
    let mut pad = PadState::default();
    let wheel = mouse_captured() && mousehook::is_radial_wheel_active();
    {
        let mut w = lock(&WHEEL);
        if wheel {
            let (dx, dy) = (
                RAW_DX.swap(0, Ordering::AcqRel),
                RAW_DY.swap(0, Ordering::AcqRel),
            );
            let (mut x, mut y) = (w.0 + dx as f32 * *WHEEL_SENS, w.1 - dy as f32 * *WHEEL_SENS);
            let len = (x * x + y * y).sqrt();
            if len > 1.0 {
                (x, y) = (x / len, y / len);
            }
            *w = (x, y, true);
            if len >= WHEEL_DEADZONE {
                // Pushed all the way toward the sector.
                (pad.right_x, pad.right_y) = (x / len, y / len);
            }
        } else if w.2 {
            // The wheel closed: what the mouse did on it does not turn the camera.
            *w = (0.0, 0.0, false);
            RAW_DX.store(0, Ordering::Relaxed);
            RAW_DY.store(0, Ordering::Relaxed);
        }
    }
    if !mouse_captured() {
        lock(&STICK).0.reset();
        return pad;
    }
    // The mouse as the right stick where the camera hook does not take it
    // (lockpicking, carjacking, the wardrobe, other close-ups): the title
    // asked for no camera look lately, or the shop menu is up.
    if !wheel {
        let mut st = lock(&STICK);
        if stick_mode() {
            let now = Instant::now();
            let dt = st.1.map_or(std::time::Duration::from_millis(16), |at| now.duration_since(at));
            st.1 = Some(now);
            let (dx, dy) = (RAW_DX.swap(0, Ordering::AcqRel), RAW_DY.swap(0, Ordering::AcqRel));
            let (x, y) = st.0.step(dx, dy, dt, *STICK_SENS, mouse_invert_y());
            (pad.right_x, pad.right_y) = (x, y);
        } else {
            st.0.reset();
            st.1 = None;
        }
    }
    let held = LATCHED.load(Ordering::Relaxed) & !SWALLOWED.load(Ordering::Relaxed);
    let (lmb, rmb, mmb) = (held & 1 << 1 != 0, held & 1 << 2 != 0, held & 1 << 4 != 0);
    if mmb {
        pad.buttons |= RIGHT_STICK;
    }
    if seat == VehicleSeat::Driver {
        if !wheel {
            if rmb {
                pad.buttons |= LEFT_SHOULDER;
            }
            if lmb {
                pad.buttons |= RIGHT_SHOULDER;
            }
        }
    } else {
        pad.left_trigger = if rmb { 1.0 } else { 0.0 };
        pad.right_trigger = if lmb { 1.0 } else { 0.0 };
    }
    pad
}

/// One poll's stand-in pad from the keys and the mouse; also takes the mouse
/// or lets it go for what is on the screen.
pub(super) fn pad(keys: &[KeyState]) -> PadState {
    let cause = mousehook::menu_or_paused_cause();
    // The shop menu (clothes, the wardrobe) turns the character with the
    // right stick: the mouse stays captured there and is the right stick
    // (`LARP_SHOP_MOUSE_LOOK=0`: let go, as on other menus). A wheel the title
    // shows while it pauses (the car's trunk) keeps it as well.
    let shop = cause == Some("hud_shop_menu") && *SHOP_LOOK;
    SHOP_OPEN.store(shop, Ordering::Relaxed);
    let wheel = mousehook::is_radial_wheel_active();
    let map = crate::mapmouse::is_map_active();
    {
        // What the mouse does, in the log when it changes (wheel, stick, camera).
        static WAS: AtomicU32 = AtomicU32::new(u32::MAX);
        let state = u32::from(wheel) | u32::from(stick_mode()) << 1 | u32::from(shop) << 2 | u32::from(map) << 3;
        if WAS.swap(state, Ordering::Relaxed) != state {
            tracing::info!(
                wheel,
                stick = stick_mode(),
                shop,
                map,
                cause = cause.unwrap_or("none"),
                captured = mouse_captured(),
                look_idle_ms = now_us().saturating_sub(LOOK_ASKED_US.load(Ordering::Relaxed)) / 1000,
                "mouse and keyboard: mouse use"
            );
        }
    }
    let in_menu = (cause.is_some() && !shop && !wheel) || crate::settings::is_open() || map;
    let wants = USER_WANTS.load(Ordering::Relaxed);
    let focus = focused();
    apply_capture(wants && focus && !in_menu);
    // Let go on a menu or the map, the cursor still stays inside the window
    // (a second monitor) unless F6 freed it (`LARP_CONFINE_CURSOR=0`: free).
    confine_cursor(wants && focus && !mouse_captured() && *CONFINE);
    let seat = mousehook::vehicle_seat();
    let k = stand_in_pad(keys, seat);
    let mut m = mouse_pad(seat);
    // The world map with the mouse (`crate::mapmouse`): its clicks are the
    // map's own presses, not the seat's buttons.
    if !mouse_captured() && crate::mapmouse::is_map_active() {
        let map = crate::mapmouse::pad();
        // The middle button is R3 there (the map's 2D / 3D view, as the
        // player's build had it; `LARP_MAP_MIDDLE=x`: X, the map's own pin).
        let middle = if *MAP_MIDDLE_X { X } else { RIGHT_STICK };
        for (on, bit) in [(map.a, A), (map.b, B), (map.x, middle), (map.left_shoulder, LEFT_SHOULDER), (map.right_shoulder, RIGHT_SHOULDER)] {
            if on {
                m.buttons |= bit;
            }
        }
        if map.left_trigger {
            m.left_trigger = 1.0;
        }
        if map.right_trigger {
            m.right_trigger = 1.0;
        }
    }
    let further = |a: f32, b: f32| if b.abs() > a.abs() { b } else { a };
    PadState {
        buttons: k.buttons | m.buttons,
        left_trigger: further(k.left_trigger, m.left_trigger),
        right_trigger: further(k.right_trigger, m.right_trigger),
        left_x: k.left_x,
        left_y: k.left_y,
        right_x: further(k.right_x, m.right_x),
        right_y: further(k.right_y, m.right_y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_with_a_byte_order_mark_are_read() {
        let with = format!("\u{feff}{DEFAULT_BINDINGS}");
        let a = parse(&with).expect("read with a byte-order mark");
        let b = parse(DEFAULT_BINDINGS).expect("the defaults");
        assert_eq!(a.buttons.len(), b.buttons.len());
    }

    fn held(vks: &[u8]) -> Vec<KeyState> {
        vks.iter()
            .map(|&vk| KeyState {
                virtual_key: vk,
                ..Default::default()
            })
            .collect()
    }

    #[test]
    fn darners_default_file_parses() {
        let b = parse(DEFAULT_BINDINGS).unwrap();
        assert!(b.buttons.contains(&(0x20, X)));
        assert_eq!(b.axes[5], vec![b'W']);
    }

    #[test]
    fn a_bound_key_drives_only_its_binding() {
        // Space is A in the table and X in the file: X alone.
        let pad = stand_in_pad(&held(&[0x20]), VehicleSeat::None);
        assert_eq!(pad.buttons, X);
    }

    #[test]
    fn azerty_keys_match_bindings_by_place_only() {
        let key = |scan_code, vk: u8| KeyState { scan_code, virtual_key: vk, ..Default::default() };
        // AZERTY: printed Q at the US A place, printed A at the US Q place.
        assert!(binding_held(b'A', &key(0x1E, b'Q')));
        assert!(!binding_held(b'Q', &key(0x1E, b'Q')));
        assert!(binding_held(b'Q', &key(0x10, b'A')));
        // A letter outside the places goes by what the layout prints; Shift either side.
        assert!(binding_held(b'M', &key(0x27, b'M')));
        assert!(binding_held(0x10, &key(0x2A, 0xA0)));
    }

    #[test]
    fn driving_w_is_the_throttle() {
        let w = [KeyState {
            scan_code: 0x11,
            virtual_key: b'W',
            ..Default::default()
        }];
        let on_foot = stand_in_pad(&w, VehicleSeat::None);
        assert_eq!((on_foot.left_y, on_foot.right_trigger), (1.0, 0.0));
        let driving = stand_in_pad(&w, VehicleSeat::Driver);
        assert_eq!((driving.left_y, driving.right_trigger), (0.0, 1.0));
    }

    #[test]
    fn driving_prompts_follow_the_driver_seat() {
        let b = parse(DEFAULT_BINDINGS).unwrap();
        let keys = |list: &[(PadControl, Vec<u8>)], c: PadControl| {
            list.iter().find(|(k, _)| *k == c).map(|(_, v)| v.clone()).unwrap()
        };
        let foot = bound_controls(&b);
        let drive = driving_controls(&b, false);
        // Triggers: mouse on foot; S and W (the mouse is no trigger) driving.
        assert_eq!(keys(&foot, PadControl::RightTrigger), vec![1]);
        assert_eq!(keys(&drive, PadControl::RightTrigger), vec![b'W']);
        assert_eq!(keys(&drive, PadControl::LeftTrigger), vec![b'S']);
        // The mouse buttons are the bumpers, after the keys.
        assert_eq!(keys(&drive, PadControl::LeftShoulder), vec![0x09, 2]);
        assert_eq!(keys(&drive, PadControl::RightShoulder), vec![b'Q', 1]);
        // Left Shift and Ctrl pitch; with the file's keys alone nothing does.
        assert_eq!(keys(&drive, PadControl::LeftStickUp), vec![0xA0]);
        assert!(keys(&driving_controls(&b, true), PadControl::LeftStickUp).is_empty());
        // The rest as on foot.
        assert_eq!(keys(&drive, PadControl::A), keys(&foot, PadControl::A));
    }
}

// The mouse wheel as keys `WheelUp` and `WheelDown` of `bindings.ini`
// (from ReVIctory's `VICTORY_WHEEL_DPAD`; `LARP_WHEEL_KEYS=0` turns it off).
// On the world map the wheel zooms instead (`crate::mapmouse`).

const KEY_WHEEL_UP: u8 = 0x0E;
const KEY_WHEEL_DOWN: u8 = 0x0F;
static WHEEL_MOVED: AtomicI32 = AtomicI32::new(0);
static WHEEL_KEYS: LazyLock<bool> = LazyLock::new(|| !var_is("LARP_WHEEL_KEYS", "0"));

/// The title's window was sent a turn of the mouse wheel (`WM_MOUSEWHEEL`), not on the map.
pub(crate) fn wheel_moved(delta: i16) {
    WHEEL_MOVED.fetch_add(i32::from(delta), Ordering::Relaxed);
}

/// Each notch of the wheel becomes one press of its key: held for
/// [`WheelPresses::HOLD`], then let go for [`WheelPresses::GAP`], so a title
/// that reads its input once a frame sees every press and every release.
#[derive(Default)]
struct WheelPresses {
    /// Movement not yet a whole notch.
    rest: i32,
    /// Notches waiting for their press: up positive.
    waiting: i32,
    /// The key held and since when.
    held: Option<(u8, Instant)>,
    /// When the last press was let go.
    released: Option<Instant>,
}

impl WheelPresses {
    const NOTCH: i32 = 120;
    const HOLD: std::time::Duration = std::time::Duration::from_millis(100);
    const GAP: std::time::Duration = std::time::Duration::from_millis(70);
    /// Presses kept waiting at most: a fast spin does not run on for seconds.
    const MOST_WAITING: i32 = 3;

    /// Adds `moved` (wheel units) and gives the wheel key held now, if any.
    fn step(&mut self, moved: i32, now: Instant) -> Option<u8> {
        if moved != 0 {
            // A turn the other way drops what was left of the last one.
            if self.rest.signum() * moved.signum() < 0 || self.waiting.signum() * moved.signum() < 0 {
                self.rest = 0;
                self.waiting = 0;
            }
            self.rest += moved;
            let notches = self.rest / Self::NOTCH;
            self.rest -= notches * Self::NOTCH;
            self.waiting = (self.waiting + notches).clamp(-Self::MOST_WAITING, Self::MOST_WAITING);
        }
        if let Some((key, since)) = self.held {
            if now.duration_since(since) < Self::HOLD {
                return Some(key);
            }
            self.held = None;
            self.released = Some(now);
            return None;
        }
        if self.released.is_some_and(|at| now.duration_since(at) < Self::GAP) || self.waiting == 0 {
            return None;
        }
        let key = if self.waiting > 0 { KEY_WHEEL_UP } else { KEY_WHEEL_DOWN };
        self.waiting -= self.waiting.signum();
        self.held = Some((key, now));
        Some(key)
    }
}

/// The wheel key held now, with mouse and keyboard on; `focused`: the
/// title's window has the keyboard (turns are dropped otherwise).
pub(crate) fn wheel_key(focused: bool) -> Option<u8> {
    static PRESSES: LazyLock<Mutex<WheelPresses>> = LazyLock::new(Mutex::default);
    let moved = WHEEL_MOVED.swap(0, Ordering::Relaxed);
    if !enabled() || !*WHEEL_KEYS {
        return None;
    }
    let mut presses = lock(&PRESSES);
    if !focused {
        *presses = WheelPresses::default();
        return None;
    }
    presses.step(moved, Instant::now())
}

#[cfg(test)]
mod wheel_tests {
    use super::*;

    #[test]
    fn one_notch_is_one_press_of_its_key() {
        let t = Instant::now();
        let mut w = WheelPresses::default();
        assert_eq!(w.step(120, t), Some(KEY_WHEEL_UP));
        assert_eq!(w.step(0, t + std::time::Duration::from_millis(50)), Some(KEY_WHEEL_UP));
        assert_eq!(w.step(0, t + std::time::Duration::from_millis(120)), None);
        assert_eq!(w.step(-240, t + std::time::Duration::from_millis(200)), Some(KEY_WHEEL_DOWN));
    }

    #[test]
    fn wheel_names_are_keys() {
        assert_eq!(key("WheelUp"), Some(KEY_WHEEL_UP));
        assert_eq!(key("WheelDown"), Some(KEY_WHEEL_DOWN));
    }
}

// Ported from ReVIctory's mouse handling for the menus and close-ups
// (`VICTORY_SHOP_MOUSE_LOOK`, the mouse as the right stick where its camera
// hook is not live, the cursor kept in the window).

static SHOP_LOOK: LazyLock<bool> = LazyLock::new(|| !var_is("LARP_SHOP_MOUSE_LOOK", "0"));
static CONFINE: LazyLock<bool> = LazyLock::new(|| !var_is("LARP_CONFINE_CURSOR", "0"));
static STICK_ON: LazyLock<bool> = LazyLock::new(|| !var_is("LARP_STICK_MOUSE", "0"));
/// `LARP_STICK_MOUSE_SENS` (default 1): how far the mouse pushes the right stick.
static STICK_SENS: LazyLock<f32> =
    LazyLock::new(|| var_f32("LARP_STICK_MOUSE_SENS").filter(|v| *v > 0.0 && *v <= 20.0).unwrap_or(1.0));
/// The shop menu is up and keeps the mouse ([`pad`]).
static SHOP_OPEN: AtomicBool = AtomicBool::new(false);
/// When the title last asked the camera hook for look input (µs, [`now_us`]).
static LOOK_ASKED_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The camera hook counts as live this long after the title last asked.
const LOOK_LIVE_US: u64 = 100_000;
/// The right stick's filter and the time of its last step.
static STICK: Mutex<(StickFilter, Option<Instant>)> = Mutex::new((StickFilter { vx: 0.0, vy: 0.0 }, None));
/// Whether the cursor is kept in the window while the mouse is let go.
static CONFINED: AtomicBool = AtomicBool::new(false);

/// The camera hook was asked for look input (`crate::mousehook`).
pub(crate) fn note_look_asked() {
    LOOK_ASKED_US.store(now_us(), Ordering::Relaxed);
}

/// The mouse is the right stick even while the title asks for camera look:
/// the shop menu turns the character with the stick.
pub(crate) fn stick_forced() -> bool {
    *STICK_ON && SHOP_OPEN.load(Ordering::Relaxed)
}

/// Whether the captured mouse drives the right stick now.
fn stick_mode() -> bool {
    *STICK_ON
        && (SHOP_OPEN.load(Ordering::Relaxed)
            || now_us().saturating_sub(LOOK_ASKED_US.load(Ordering::Relaxed)) > LOOK_LIVE_US)
}

/// Mouse motion to a stick position: each count pushes the stick, which
/// falls back to the middle with a 45 ms half-life (ReVIctory's `MouseLook`).
struct StickFilter {
    vx: f32,
    vy: f32,
}

impl StickFilter {
    const BASE_SENS: f32 = 0.022;
    const HALF_LIFE_SECS: f32 = 0.045;
    const DEADZONE: f32 = 0.015;

    fn reset(&mut self) {
        self.vx = 0.0;
        self.vy = 0.0;
    }

    fn step(&mut self, dx: i32, dy: i32, dt: std::time::Duration, sens: f32, invert_y: bool) -> (f32, f32) {
        let dt_secs = dt.as_secs_f32().clamp(0.001, 0.25);
        let decay = 0.5_f32.powf(dt_secs / Self::HALF_LIFE_SECS);
        let scale = Self::BASE_SENS * sens;
        let y_sign = if invert_y { 1.0 } else { -1.0 };
        self.vx = (self.vx * decay + dx as f32 * scale).clamp(-1.0, 1.0);
        self.vy = (self.vy * decay + dy as f32 * scale * y_sign).clamp(-1.0, 1.0);
        if dx == 0 && self.vx.abs() < Self::DEADZONE {
            self.vx = 0.0;
        }
        if dy == 0 && self.vy.abs() < Self::DEADZONE {
            self.vy = 0.0;
        }
        (self.vx, self.vy)
    }
}

/// Whether the window shows no cursor: the mouse captured, or let go on a
/// menu or the map but kept in the window (the title's menus and the map
/// draw their own cursor, as in ReVIctory); shown with the F10 menu up and
/// after F6.
pub(crate) fn cursor_hidden() -> bool {
    mouse_captured() || (CONFINED.load(Ordering::Relaxed) && !crate::settings::is_open())
}

/// Keeps the cursor inside the window's client area, hidden, while the mouse
/// is let go on a menu or the map (`on`), or lets it out.
fn confine_cursor(on: bool) {
    let was = CONFINED.swap(on, Ordering::Relaxed);
    let hwnd = GAME_HWND.load(Ordering::Relaxed) as HWND;
    // The cursor's look follows: hidden while kept in, shown when let out.
    static MENU_WAS: AtomicBool = AtomicBool::new(false);
    let menu = crate::settings::is_open();
    if was != on || MENU_WAS.swap(menu, Ordering::Relaxed) != menu {
        notify_window_cursor(hwnd);
    }
    if on {
        // Again now and then: Windows drops the clip on some window changes.
        static LAST_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let now = now_us();
        if !was || now.saturating_sub(LAST_US.load(Ordering::Relaxed)) > 500_000 {
            LAST_US.store(now, Ordering::Relaxed);
            clip_to_client(hwnd);
        }
    } else if was && !mouse_captured() {
        // SAFETY: lets the cursor go.
        unsafe { wm::ClipCursor(std::ptr::null()) };
    }
}

#[cfg(test)]
mod stick_tests {
    use super::*;

    #[test]
    fn the_mouse_pushes_the_stick_and_it_falls_back() {
        let mut f = StickFilter { vx: 0.0, vy: 0.0 };
        let (x, y) = f.step(20, -20, std::time::Duration::from_millis(16), 1.0, false);
        assert!(x > 0.4 && y > 0.4, "{x} {y}");
        let (x, _) = f.step(0, 0, std::time::Duration::from_millis(250), 1.0, false);
        assert_eq!(x, 0.0);
    }
}

static MAP_MIDDLE_X: LazyLock<bool> = LazyLock::new(|| var_is("LARP_MAP_MIDDLE", "x"));
