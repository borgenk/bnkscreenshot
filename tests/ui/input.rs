//! A keyboard and a mouse that exist only inside the test compositor, and the
//! display settings a person would change by hand.
//!
//! wlroots compositors let a client create virtual input devices. What this
//! sends, the compositor delivers to the focused surface exactly as it would a
//! real key press or click, so the app's whole input path runs: focus, the
//! keymap, modifiers, and the pointer's position on its output.
//!
//! Positions are global logical pixels, the compositor's output layout. The
//! driver follows the layout through wl_output and xdg_output, so a position
//! names the same spot after an output changes scale.

use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::client::Client;
use crate::platform::ffi;
use crate::platform::protocol::{
    IFACE_OUTPUT, IFACE_SEAT, IFACE_XDG_OUTPUT_MANAGER, wl_output, zxdg_output_manager_v1,
    zxdg_output_v1,
};
use crate::platform::wire::{Arg, Message, Reader};
use crate::protocol::{
    IFACE_KEYBOARD_MANAGER, IFACE_OUTPUT_MANAGER, IFACE_POINTER_MANAGER,
    zwlr_output_configuration_head_v1, zwlr_output_configuration_v1, zwlr_output_head_v1,
    zwlr_output_manager_v1, zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1,
    zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1,
};

/// Linux evdev key codes, as the virtual keyboard takes them. The names follow
/// the keys of a US keyboard.
pub mod key {
    pub const ESC: u32 = 1;
    pub const N1: u32 = 2;
    pub const N2: u32 = 3;
    pub const N3: u32 = 4;
    pub const N4: u32 = 5;
    pub const N5: u32 = 6;
    pub const N6: u32 = 7;
    pub const N7: u32 = 8;
    pub const N8: u32 = 9;
    pub const N9: u32 = 10;
    pub const N0: u32 = 11;
    pub const MINUS: u32 = 12;
    pub const EQUAL: u32 = 13;
    pub const Q: u32 = 16;
    pub const W: u32 = 17;
    pub const E: u32 = 18;
    pub const R: u32 = 19;
    pub const T: u32 = 20;
    pub const Y: u32 = 21;
    pub const U: u32 = 22;
    pub const I: u32 = 23;
    pub const O: u32 = 24;
    pub const P: u32 = 25;
    pub const LEFT_BRACE: u32 = 26;
    pub const RIGHT_BRACE: u32 = 27;
    pub const ENTER: u32 = 28;
    pub const LEFT_CTRL: u32 = 29;
    pub const A: u32 = 30;
    pub const S: u32 = 31;
    pub const D: u32 = 32;
    pub const F: u32 = 33;
    pub const G: u32 = 34;
    pub const H: u32 = 35;
    pub const J: u32 = 36;
    pub const K: u32 = 37;
    pub const L: u32 = 38;
    pub const SEMICOLON: u32 = 39;
    pub const APOSTROPHE: u32 = 40;
    pub const GRAVE: u32 = 41;
    pub const LEFT_SHIFT: u32 = 42;
    pub const BACKSLASH: u32 = 43;
    pub const Z: u32 = 44;
    pub const X: u32 = 45;
    pub const C: u32 = 46;
    pub const V: u32 = 47;
    pub const B: u32 = 48;
    pub const N: u32 = 49;
    pub const M: u32 = 50;
    pub const COMMA: u32 = 51;
    pub const DOT: u32 = 52;
    pub const SLASH: u32 = 53;
    pub const SPACE: u32 = 57;
}

/// What each printable ASCII character is on a US keyboard: the character
/// the key types, the one it types with Shift, and the key.
const US_KEYS: &[(char, char, u32)] = &[
    ('1', '!', key::N1),
    ('2', '@', key::N2),
    ('3', '#', key::N3),
    ('4', '$', key::N4),
    ('5', '%', key::N5),
    ('6', '^', key::N6),
    ('7', '&', key::N7),
    ('8', '*', key::N8),
    ('9', '(', key::N9),
    ('0', ')', key::N0),
    ('-', '_', key::MINUS),
    ('=', '+', key::EQUAL),
    ('q', 'Q', key::Q),
    ('w', 'W', key::W),
    ('e', 'E', key::E),
    ('r', 'R', key::R),
    ('t', 'T', key::T),
    ('y', 'Y', key::Y),
    ('u', 'U', key::U),
    ('i', 'I', key::I),
    ('o', 'O', key::O),
    ('p', 'P', key::P),
    ('[', '{', key::LEFT_BRACE),
    (']', '}', key::RIGHT_BRACE),
    ('a', 'A', key::A),
    ('s', 'S', key::S),
    ('d', 'D', key::D),
    ('f', 'F', key::F),
    ('g', 'G', key::G),
    ('h', 'H', key::H),
    ('j', 'J', key::J),
    ('k', 'K', key::K),
    ('l', 'L', key::L),
    (';', ':', key::SEMICOLON),
    ('\'', '"', key::APOSTROPHE),
    ('`', '~', key::GRAVE),
    ('\\', '|', key::BACKSLASH),
    ('z', 'Z', key::Z),
    ('x', 'X', key::X),
    ('c', 'C', key::C),
    ('v', 'V', key::V),
    ('b', 'B', key::B),
    ('n', 'N', key::N),
    ('m', 'M', key::M),
    (',', '<', key::COMMA),
    ('.', '>', key::DOT),
    ('/', '?', key::SLASH),
    (' ', ' ', key::SPACE),
];

/// A modifier a chord holds down.
#[derive(Clone, Copy, Debug)]
pub enum Modifier {
    Shift,
    Ctrl,
}

impl Modifier {
    fn key(self) -> u32 {
        match self {
            Modifier::Shift => key::LEFT_SHIFT,
            Modifier::Ctrl => key::LEFT_CTRL,
        }
    }

    /// The modifier's bit in the keymap's modifier mask. Shift and Control
    /// are the first and third real modifiers of every xkb keymap.
    fn mask(self) -> u32 {
        match self {
            Modifier::Shift => 1,
            Modifier::Ctrl => 1 << 2,
        }
    }
}

/// A US layout, by reference to the system's xkb data, which the compositor
/// compiles.
const KEYMAP: &str = "xkb_keymap {\n\
    xkb_keycodes { include \"evdev+aliases(qwerty)\" };\n\
    xkb_types { include \"complete\" };\n\
    xkb_compat { include \"complete\" };\n\
    xkb_symbols { include \"pc+us+inet(evdev)\" };\n\
};\n";

/// The wire positions per logical pixel. The compositor divides the position
/// by the extent and multiplies by the layout size, so a pointer can land on
/// a fraction of a logical pixel, as the probe's button centers may ask.
const SUBPIXELS: f64 = 256.0;

/// How long the compositor gets to apply a new output configuration.
const APPLY_DEADLINE: Duration = Duration::from_secs(5);

/// An output as the compositor lays it out, in logical pixels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// What an output configuration does to one head.
enum Head {
    Keep,
    Scale(f64),
    Disable,
}

/// An output and the two objects that describe it.
struct Tracked {
    wl_output: u32,
    xdg_output: u32,
    output: Output,
}

pub struct Input {
    client: Client,
    keyboard: u32,
    pointer: u32,
    outputs: Vec<Tracked>,
    /// The output manager, its heads (one per output, with its name), and
    /// the serial of the layout it last described, which a configuration has
    /// to quote.
    output_manager: u32,
    heads: Vec<(u32, String)>,
    output_serial: u32,
    started: Instant,
}

impl Input {
    /// Connect to the compositor at socket and create one keyboard and one
    /// pointer on its seat.
    pub fn connect(socket: &Path) -> Input {
        let mut client = Client::connect(socket);
        let seat = client.bind(IFACE_SEAT, 1);
        let keyboards = client.bind(IFACE_KEYBOARD_MANAGER, 1);
        let pointers = client.bind(IFACE_POINTER_MANAGER, 1);
        let output_manager = client.bind(IFACE_OUTPUT_MANAGER, 1);
        let xdg_outputs = client.bind(IFACE_XDG_OUTPUT_MANAGER, 3);
        // Version 4 is the first that sends the output's name.
        let outputs = (client.bind_each(IFACE_OUTPUT, 4).into_iter())
            .map(|wl_output| {
                let xdg_output = client.new_id();
                client.request(
                    xdg_outputs,
                    zxdg_output_manager_v1::GET_XDG_OUTPUT,
                    &[Arg::NewId(xdg_output), Arg::Object(wl_output)],
                );
                Tracked {
                    wl_output,
                    xdg_output,
                    output: Output::default(),
                }
            })
            .collect();

        let keyboard = client.new_id();
        client.request(
            keyboards,
            zwp_virtual_keyboard_manager_v1::CREATE_VIRTUAL_KEYBOARD,
            &[Arg::Object(seat), Arg::NewId(keyboard)],
        );
        // The compositor maps the keymap and reads it as a C string, so it
        // ends in a NUL that the size counts.
        let text = format!("{KEYMAP}\0");
        let mut file = File::from(ffi::memfd(text.len()).expect("create the keymap file"));
        file.write_all(text.as_bytes()).expect("write the keymap");
        client.request_with_fd(
            keyboard,
            zwp_virtual_keyboard_v1::KEYMAP,
            &[
                Arg::Uint(zwp_virtual_keyboard_v1::KEYMAP_FORMAT_XKB_V1),
                Arg::Uint(text.len() as u32),
            ],
            file.as_fd(),
        );

        let pointer = client.new_id();
        client.request(
            pointers,
            zwlr_virtual_pointer_manager_v1::CREATE_VIRTUAL_POINTER,
            &[Arg::Object(seat), Arg::NewId(pointer)],
        );

        let mut input = Input {
            client,
            keyboard,
            pointer,
            outputs,
            output_manager,
            heads: Vec::new(),
            output_serial: 0,
            started: Instant::now(),
        };
        input.settle();
        assert!(!input.outputs.is_empty(), "the compositor has no outputs");
        for tracked in &input.outputs {
            let output = &tracked.output;
            assert!(
                !output.name.is_empty() && output.width > 0 && output.height > 0,
                "an output was not described: {output:?}"
            );
        }
        assert_eq!(
            input.heads.len(),
            input.outputs.len(),
            "the output manager should describe every output"
        );
        input
    }

    /// The outputs, in the order the compositor announced them.
    pub fn outputs(&self) -> Vec<Output> {
        self.outputs.iter().map(|t| t.output.clone()).collect()
    }

    /// Set the scale of every output, as a display settings panel would.
    /// Rig::set_output_scale also repaints the backdrop for the new size.
    pub fn set_output_scale(&mut self, scale: f64) {
        self.configure(&format!("output scale {scale}"), |_| Head::Scale(scale));
    }

    /// Turn the output named name off, as unplugging it would.
    pub fn disable_output(&mut self, name: &str) {
        assert!(
            self.heads.iter().any(|(_, n)| n == name),
            "no output is named {name}"
        );
        self.configure(&format!("turning {name} off"), |head| {
            if head == name {
                Head::Disable
            } else {
                Head::Keep
            }
        });
    }

    /// Apply a new output configuration, with change saying what happens to
    /// each head by name, and wait until the compositor took it. The protocol
    /// wants every head named in a configuration, so a head that keeps its
    /// state is enabled as it is.
    fn configure(&mut self, what: &str, change: impl Fn(&str) -> Head) {
        let configuration = self.client.new_id();
        self.client.request(
            self.output_manager,
            zwlr_output_manager_v1::CREATE_CONFIGURATION,
            &[Arg::NewId(configuration), Arg::Uint(self.output_serial)],
        );
        for (head, name) in self.heads.clone() {
            let head_change = change(&name);
            if let Head::Disable = head_change {
                self.client.request(
                    configuration,
                    zwlr_output_configuration_v1::DISABLE_HEAD,
                    &[Arg::Object(head)],
                );
                continue;
            }
            let head_configuration = self.client.new_id();
            self.client.request(
                configuration,
                zwlr_output_configuration_v1::ENABLE_HEAD,
                &[Arg::NewId(head_configuration), Arg::Object(head)],
            );
            if let Head::Scale(scale) = head_change {
                self.client.request(
                    head_configuration,
                    zwlr_output_configuration_head_v1::SET_SCALE,
                    // A wl_fixed: 24.8 fixed point.
                    &[Arg::Int((scale * 256.0).round() as i32)],
                );
            }
        }
        self.client
            .request(configuration, zwlr_output_configuration_v1::APPLY, &[]);
        let deadline = Instant::now() + APPLY_DEADLINE;
        let outcome = loop {
            let events = self.settle();
            if let Some(event) = events.iter().find(|m| m.object == configuration) {
                break event.opcode;
            }
            assert!(
                Instant::now() < deadline,
                "the compositor never answered the output configuration for {what}"
            );
        };
        match outcome {
            zwlr_output_configuration_v1::EV_SUCCEEDED => {}
            zwlr_output_configuration_v1::EV_FAILED => {
                panic!("the compositor refused {what}")
            }
            zwlr_output_configuration_v1::EV_CANCELLED => {
                panic!("the output configuration for {what} was out of date")
            }
            other => panic!("unexpected output configuration event {other}"),
        }
        self.client
            .request(configuration, zwlr_output_configuration_v1::DESTROY, &[]);
        // The compositor announces some of the new layout after the outcome.
        self.settle();
    }

    /// Put the pointer at x, y.
    pub fn move_to(&mut self, x: f64, y: f64) {
        let (left, top, width, height) = self.layout();
        let (wire_x, wire_y) = ((x - left) * SUBPIXELS, (y - top) * SUBPIXELS);
        let (extent_x, extent_y) = (width * SUBPIXELS, height * SUBPIXELS);
        assert!(
            (0.0..extent_x).contains(&wire_x) && (0.0..extent_y).contains(&wire_y),
            "{x},{y} is outside the outputs"
        );
        let time = self.time();
        self.client.request(
            self.pointer,
            zwlr_virtual_pointer_v1::MOTION_ABSOLUTE,
            &[
                Arg::Uint(time),
                Arg::Uint(wire_x.round() as u32),
                Arg::Uint(wire_y.round() as u32),
                Arg::Uint(extent_x as u32),
                Arg::Uint(extent_y as u32),
            ],
        );
        self.client
            .request(self.pointer, zwlr_virtual_pointer_v1::FRAME, &[]);
        self.settle();
    }

    /// Press the left button where the pointer is.
    pub fn press(&mut self) {
        self.button(zwlr_virtual_pointer_v1::BUTTON_STATE_PRESSED);
    }

    /// Release the left button where the pointer is.
    pub fn release(&mut self) {
        self.button(zwlr_virtual_pointer_v1::BUTTON_STATE_RELEASED);
    }

    /// Click the left button at x, y.
    pub fn click(&mut self, x: f64, y: f64) {
        self.move_to(x, y);
        self.press();
        self.release();
    }

    /// Press at from, move to to in steps equal moves, and release there.
    pub fn drag(&mut self, from: (f64, f64), to: (f64, f64), steps: u32) {
        assert!(steps > 0, "a drag needs at least one step");
        self.move_to(from.0, from.1);
        self.press();
        for step in 1..=steps {
            let t = f64::from(step) / f64::from(steps);
            self.move_to(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        }
        self.release();
    }

    /// Press and release code.
    pub fn tap(&mut self, code: u32) {
        self.chord(&[], code);
    }

    /// Press code while holding modifiers.
    ///
    /// A virtual keyboard states its modifiers itself. The compositor does not
    /// work them out from the modifier keys, as it would for a real keyboard.
    pub fn chord(&mut self, modifiers: &[Modifier], code: u32) {
        let mask = modifiers.iter().fold(0, |mask, m| mask | m.mask());
        for modifier in modifiers {
            self.key(modifier.key(), zwp_virtual_keyboard_v1::KEY_STATE_PRESSED);
        }
        if mask != 0 {
            self.modifiers(mask);
        }
        self.key(code, zwp_virtual_keyboard_v1::KEY_STATE_PRESSED);
        self.key(code, zwp_virtual_keyboard_v1::KEY_STATE_RELEASED);
        for modifier in modifiers.iter().rev() {
            self.key(modifier.key(), zwp_virtual_keyboard_v1::KEY_STATE_RELEASED);
        }
        if mask != 0 {
            self.modifiers(0);
        }
        self.settle();
    }

    /// Press a modifier and keep it down until let_go, stating it as
    /// chord does.
    pub fn hold(&mut self, modifier: Modifier) {
        self.key(modifier.key(), zwp_virtual_keyboard_v1::KEY_STATE_PRESSED);
        self.modifiers(modifier.mask());
        self.settle();
    }

    pub fn let_go(&mut self, modifier: Modifier) {
        self.key(modifier.key(), zwp_virtual_keyboard_v1::KEY_STATE_RELEASED);
        self.modifiers(0);
        self.settle();
    }

    /// Type text on the US keyboard, holding Shift for capitals and the
    /// shifted symbols. Only printable ASCII has keys.
    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let (plain, _, code) = US_KEYS
                .iter()
                .find(|(plain, shifted, _)| c == *plain || c == *shifted)
                .unwrap_or_else(|| panic!("no US key types {c:?}"));
            if c == *plain {
                self.tap(*code);
            } else {
                self.chord(&[Modifier::Shift], *code);
            }
        }
    }

    fn button(&mut self, state: u32) {
        let time = self.time();
        self.client.request(
            self.pointer,
            zwlr_virtual_pointer_v1::BUTTON,
            &[
                Arg::Uint(time),
                Arg::Uint(zwlr_virtual_pointer_v1::BTN_LEFT),
                Arg::Uint(state),
            ],
        );
        self.client
            .request(self.pointer, zwlr_virtual_pointer_v1::FRAME, &[]);
        self.settle();
    }

    fn key(&mut self, code: u32, state: u32) {
        let time = self.time();
        self.client.request(
            self.keyboard,
            zwp_virtual_keyboard_v1::KEY,
            &[Arg::Uint(time), Arg::Uint(code), Arg::Uint(state)],
        );
    }

    fn modifiers(&mut self, depressed: u32) {
        self.client.request(
            self.keyboard,
            zwp_virtual_keyboard_v1::MODIFIERS,
            &[
                Arg::Uint(depressed),
                Arg::Uint(0),
                Arg::Uint(0),
                Arg::Uint(0),
            ],
        );
    }

    /// The box around every output, as left, top, width and height: the
    /// extent the compositor maps a virtual pointer's position onto.
    fn layout(&self) -> (f64, f64, f64, f64) {
        let outputs = self.outputs.iter().map(|t| &t.output);
        let left = outputs.clone().map(|o| o.x).min().unwrap_or(0);
        let top = outputs.clone().map(|o| o.y).min().unwrap_or(0);
        let right = outputs.clone().map(|o| o.x + o.width).max().unwrap_or(0);
        let bottom = outputs.map(|o| o.y + o.height).max().unwrap_or(0);
        (
            f64::from(left),
            f64::from(top),
            f64::from(right - left),
            f64::from(bottom - top),
        )
    }

    /// Wait until the compositor has handled everything sent so far, and keep
    /// the outputs current with what it said meanwhile.
    fn settle(&mut self) -> Vec<Message> {
        let events = self.client.roundtrip();
        for event in &events {
            self.absorb(event);
        }
        events
    }

    fn absorb(&mut self, event: &Message) {
        let mut r = Reader::new(event.body());
        if event.object == self.output_manager {
            match event.opcode {
                zwlr_output_manager_v1::EV_HEAD => {
                    self.heads.push((r.u32().expect("head id"), String::new()));
                }
                zwlr_output_manager_v1::EV_DONE => {
                    self.output_serial = r.u32().expect("output serial");
                }
                _ => {}
            }
            return;
        }
        if event.opcode == zwlr_output_head_v1::EV_NAME
            && let Some((_, name)) = self.heads.iter_mut().find(|(id, _)| *id == event.object)
        {
            *name = r.string().expect("head name").to_string();
            return;
        }
        for tracked in &mut self.outputs {
            let output = &mut tracked.output;
            if event.object == tracked.wl_output && event.opcode == wl_output::EV_NAME {
                output.name = r.string().expect("output name").to_string();
            } else if event.object == tracked.xdg_output {
                match event.opcode {
                    zxdg_output_v1::EV_LOGICAL_POSITION => {
                        output.x = r.i32().expect("logical x");
                        output.y = r.i32().expect("logical y");
                    }
                    zxdg_output_v1::EV_LOGICAL_SIZE => {
                        output.width = r.i32().expect("logical width");
                        output.height = r.i32().expect("logical height");
                    }
                    _ => {}
                }
            }
        }
    }

    fn time(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }
}
