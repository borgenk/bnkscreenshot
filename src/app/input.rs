//! The seat: pointer and keyboard events turned into session commands, key
//! repeat on the client, and the cursor shape.
//!
//! Pointer positions arrive in surface logical pixels and become
//! output-local device pixels through the output's factor s. The layout
//! hit-tests them, so a click lands where its target is painted.

use std::time::{Duration, Instant};

use crate::app::State;
use crate::keymap::{self, Mods};
use crate::layout::Cursor;
use crate::platform::error::Result;
use crate::platform::protocol::{
    wl_keyboard, wl_pointer, wl_seat, wp_cursor_shape_device_v1 as shape,
    wp_cursor_shape_manager_v1,
};
use crate::platform::wire::{Arg, Message, Reader};
use crate::platform::xkb::Xkb;
use crate::session::{Action, Clicks, Command, Session};

/// Presses this close in time and space to the one before count up from a
/// single click to a double and a triple.
const MULTI_CLICK_MS: u32 = 400;
const MULTI_CLICK_SLOP: f64 = 4.0;
/// A stalled loop catches up on at most this many repeats at once.
const MAX_REPEATS_PER_TICK: u32 = 8;
/// Repeat rate (keys per second) and delay (ms) until repeat_info arrives.
const DEFAULT_RATE: i32 = 25;
const DEFAULT_DELAY: i32 = 600;

struct Repeat {
    key: u32,
    action: Action,
    next: Instant,
}

struct LastPress {
    time: u32,
    output: usize,
    x: f64,
    y: f64,
    clicks: Clicks,
}

pub struct Input {
    pointer: Option<u32>,
    keyboard: Option<u32>,
    /// Whether an overlay surface holds the keyboard, between
    /// wl_keyboard.enter and leave.
    keyboard_focus: bool,
    cursor_device: Option<u32>,
    xkb: Xkb,
    /// The latest wl_pointer.enter serial, which set_shape needs.
    enter_serial: u32,
    shape: Option<Cursor>,
    /// The output under the pointer and the position on it in surface
    /// logical pixels. None until the first enter.
    focus: Option<usize>,
    position: (f64, f64),
    moved: bool,
    last_press: Option<LastPress>,
    /// The serial of the latest key or button event, for set_selection.
    pub serial: u32,
    rate: i32,
    delay: i32,
    repeat: Option<Repeat>,
    /// Whether Ctrl is held, as last told to the session.
    ctrl: bool,
}

impl Input {
    pub fn new() -> Result<Self> {
        Ok(Self {
            pointer: None,
            keyboard: None,
            keyboard_focus: false,
            cursor_device: None,
            xkb: Xkb::new()?,
            enter_serial: 0,
            shape: None,
            focus: None,
            position: (0.0, 0.0),
            moved: false,
            last_press: None,
            serial: 0,
            rate: DEFAULT_RATE,
            delay: DEFAULT_DELAY,
            repeat: None,
            ctrl: false,
        })
    }

    /// When the next key repeat is due.
    pub fn next_wake(&self) -> Option<Instant> {
        self.repeat.as_ref().map(|r| r.next)
    }

    /// Whether the overlay holds the keyboard, or the seat has none. A
    /// compositor may drop a selection set by a client without keyboard
    /// focus.
    pub fn may_set_selection(&self) -> bool {
        self.keyboard.is_none() || self.keyboard_focus
    }

    pub fn stop_repeat(&mut self) {
        self.repeat = None;
    }

    fn mods(&self) -> Mods {
        Mods {
            ctrl: self.xkb.ctrl_active(),
            shift: self.xkb.shift_active(),
            alt: self.xkb.alt_active(),
            logo: self.xkb.logo_active(),
        }
    }
}

impl State {
    /// Handle a seat, pointer or keyboard event.
    pub(crate) fn handle_input(&mut self, msg: &Message) -> Result<bool> {
        let r = &mut Reader::new(msg.body());
        let Some((seat, version)) = self.globals.seat else {
            return Ok(false);
        };
        if msg.object == seat {
            if msg.opcode == wl_seat::EV_CAPABILITIES {
                self.on_capabilities(seat, version, r.u32()?);
            }
            return Ok(true);
        }
        if Some(msg.object) == self.input.pointer {
            self.on_pointer(msg.opcode, r)?;
            return Ok(true);
        }
        if Some(msg.object) == self.input.keyboard {
            self.on_keyboard(msg.opcode, r)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn on_capabilities(&mut self, seat: u32, version: u32, caps: u32) {
        if caps & wl_seat::CAPABILITY_POINTER != 0 && self.input.pointer.is_none() {
            let id = self.ids.alloc();
            self.conn
                .request(seat, wl_seat::GET_POINTER, &[Arg::NewId(id)]);
            self.input.pointer = Some(id);
            if let Some(manager) = self.globals.cursor_shape_manager {
                let device = self.ids.alloc();
                self.conn.request(
                    manager,
                    wp_cursor_shape_manager_v1::GET_POINTER,
                    &[Arg::NewId(device), Arg::Object(id)],
                );
                self.input.cursor_device = Some(device);
            }
        } else if caps & wl_seat::CAPABILITY_POINTER == 0
            && let Some(p) = self.input.pointer.take()
        {
            if version >= wl_pointer::VERSION_RELEASE {
                self.conn.request(p, wl_pointer::RELEASE, &[]);
            }
            if let Some(d) = self.input.cursor_device.take() {
                self.conn.request(d, shape::DESTROY, &[]);
            }
            self.input.focus = None;
        }
        if caps & wl_seat::CAPABILITY_KEYBOARD != 0 && self.input.keyboard.is_none() {
            let id = self.ids.alloc();
            self.conn
                .request(seat, wl_seat::GET_KEYBOARD, &[Arg::NewId(id)]);
            self.input.keyboard = Some(id);
        }
        // A keyboard that goes away keeps its object: its keymap event may
        // still be in flight with an fd that must be taken in order.
    }

    fn on_pointer(&mut self, opcode: u16, r: &mut Reader) -> Result<()> {
        match opcode {
            wl_pointer::EV_ENTER => {
                self.input.enter_serial = r.u32()?;
                let surface = r.u32()?;
                let (x, y) = (r.fixed()?, r.fixed()?);
                self.input.focus = self.output_of_surface(surface);
                self.input.position = (x, y);
                self.input.moved = true;
                // The compositor resets the cursor on enter.
                self.input.shape = None;
            }
            wl_pointer::EV_LEAVE => {
                self.input.focus = None;
                self.input.moved = false;
                self.command(Command::Leave);
            }
            wl_pointer::EV_MOTION => {
                let _time = r.u32()?;
                self.input.position = (r.fixed()?, r.fixed()?);
                self.input.moved = true;
            }
            wl_pointer::EV_BUTTON => {
                let serial = r.u32()?;
                let time = r.u32()?;
                let button = r.u32()?;
                let pressed = r.u32()? == wl_pointer::BUTTON_STATE_PRESSED;
                self.input.serial = serial;
                if button == wl_pointer::BTN_LEFT {
                    self.flush_motion();
                    self.on_button(time, pressed);
                }
            }
            wl_pointer::EV_FRAME => self.flush_motion(),
            _ => {}
        }
        Ok(())
    }

    /// The pointer position on its output in device pixels.
    fn device_position(&self) -> Option<(usize, f64, f64)> {
        let output = self.input.focus?;
        let s = self.session.as_ref()?.output(output)?.s;
        let (x, y) = self.input.position;
        Some((output, x * s, y * s))
    }

    fn pointer_command(
        &self,
        output: usize,
        x: f64,
        y: f64,
    ) -> Option<crate::session::PointerEvent> {
        let session = self.session.as_ref()?;
        let o = self.outputs.get(output)?;
        let (layout, text) = (o.layout.as_ref()?, o.text.as_ref()?);
        Some(layout.pointer_event(session, text, x, y, self.input.xkb.shift_active()))
    }

    /// Deliver the motion of the frame that just ended.
    fn flush_motion(&mut self) {
        if !self.input.moved {
            return;
        }
        self.input.moved = false;
        let Some((output, x, y)) = self.device_position() else {
            return;
        };
        if let Some(ev) = self.pointer_command(output, x, y) {
            self.command(Command::Motion(ev));
        }
    }

    /// Take the hover again where the pointer rests. A key, a held key or a
    /// release can change what is under it: a removed text, or the
    /// selection taking every press while Ctrl is held. During a press
    /// the hover waits for the next motion or the release.
    pub(crate) fn rehover(&mut self) {
        if self.session.as_ref().is_none_or(Session::pressing) {
            return;
        }
        let Some((output, x, y)) = self.device_position() else {
            return;
        };
        let Some(ev) = self.pointer_command(output, x, y) else {
            return;
        };
        let Some(session) = &mut self.session else {
            return;
        };
        if session.hover() == ev.hit {
            return;
        }
        // Motion with no press held only moves the hover; it never finishes.
        session.apply(Command::Motion(ev));
        self.refresh_layouts();
    }

    fn on_button(&mut self, time: u32, pressed: bool) {
        let Some((output, x, y)) = self.device_position() else {
            return;
        };
        let Some(ev) = self.pointer_command(output, x, y) else {
            return;
        };
        if !pressed {
            self.command(Command::Release(ev));
            return;
        }
        let (lx, ly) = self.input.position;
        // Each press is measured against the one before it, so a slow
        // or wandering run starts over at a single click.
        let clicks = self
            .input
            .last_press
            .as_ref()
            .filter(|p| {
                p.output == output
                    && time.wrapping_sub(p.time) <= MULTI_CLICK_MS
                    && (p.x - lx).abs() <= MULTI_CLICK_SLOP
                    && (p.y - ly).abs() <= MULTI_CLICK_SLOP
            })
            .map_or(Clicks::Single, |p| p.clicks.next());
        self.input.last_press = Some(LastPress {
            time,
            output,
            x: lx,
            y: ly,
            clicks,
        });
        self.blink_reset();
        self.command(Command::Press { ev, clicks });
    }

    fn on_keyboard(&mut self, opcode: u16, r: &mut Reader) -> Result<()> {
        match opcode {
            wl_keyboard::EV_KEYMAP => {
                let format = r.u32()?;
                // The fd is taken even when it cannot be used, so the next
                // fd-carrying event gets its own.
                let fd = self.conn.take_fd();
                let size = r.u32()?;
                if format == wl_keyboard::KEYMAP_FORMAT_XKB_V1
                    && let Some(fd) = fd
                    && let Err(e) =
                        self.input
                            .xkb
                            .load_keymap_fd(format, std::os::fd::AsFd::as_fd(&fd), size)
                {
                    crate::warn(format_args!("keymap: {e}"));
                }
            }
            wl_keyboard::EV_ENTER => {
                self.input.serial = r.u32()?;
                self.input.keyboard_focus = true;
            }
            wl_keyboard::EV_LEAVE => {
                self.input.keyboard_focus = false;
                self.input.xkb.reset_held_state();
                self.input.repeat = None;
                self.sync_ctrl();
            }
            wl_keyboard::EV_KEY => {
                let serial = r.u32()?;
                let _time = r.u32()?;
                let key = r.u32()?;
                let pressed = r.u32()? == wl_keyboard::KEY_STATE_PRESSED;
                self.input.serial = serial;
                if pressed {
                    self.on_key(key);
                } else if self.input.repeat.as_ref().is_some_and(|rep| rep.key == key) {
                    self.input.repeat = None;
                }
            }
            wl_keyboard::EV_MODIFIERS => {
                let _serial = r.u32()?;
                let (depressed, latched, locked, group) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
                self.input
                    .xkb
                    .update_modifiers(depressed, latched, locked, group);
                self.sync_ctrl();
            }
            wl_keyboard::EV_REPEAT_INFO => {
                self.input.rate = r.i32()?;
                self.input.delay = r.i32()?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Tell the session when Ctrl goes down or comes up. The modifiers
    /// event carries it, and losing the keyboard lets it go.
    fn sync_ctrl(&mut self) {
        let ctrl = self.input.mods().ctrl;
        if ctrl != self.input.ctrl {
            self.input.ctrl = ctrl;
            self.command(Command::Ctrl(ctrl));
        }
    }

    fn on_key(&mut self, key: u32) {
        let Some(session) = &self.session else {
            return;
        };
        let mode = session.key_mode();
        let Some(sym) = self.input.xkb.key_sym(key) else {
            return;
        };
        // key_text runs compose, so it is asked once per press.
        let typed = self.input.xkb.key_text(key);
        let mut buf = [0u8; 4];
        let text = typed.map(|c| &*c.encode_utf8(&mut buf));
        let Some((action, repeats)) = keymap::action(mode, sym, self.input.mods(), text) else {
            return;
        };
        self.input.repeat = None;
        if repeats && self.input.rate > 0 && self.input.xkb.key_repeats(key) {
            let delay = Duration::from_millis(self.input.delay.max(0) as u64);
            self.input.repeat = Some(Repeat {
                key,
                action: action.clone(),
                next: Instant::now() + delay,
            });
        }
        self.blink_reset();
        self.command(Command::Key(action));
    }

    /// Fire the repeats that are due.
    pub(crate) fn fire_repeat(&mut self, now: Instant) {
        let interval = Duration::from_millis(1000 / self.input.rate.max(1) as u64);
        for _ in 0..MAX_REPEATS_PER_TICK {
            let Some(rep) = &mut self.input.repeat else {
                return;
            };
            if rep.next > now {
                return;
            }
            rep.next += interval;
            let action = rep.action.clone();
            self.blink_reset();
            self.command(Command::Key(action));
        }
        // Behind by more than a tick's worth: drop the backlog.
        if let Some(rep) = &mut self.input.repeat
            && rep.next <= now
        {
            rep.next = now + interval;
        }
    }

    /// Set the pointer shape for what is under the pointer, when it changed.
    pub(crate) fn update_cursor(&mut self) {
        let (Some(device), Some(output), Some(session)) =
            (self.input.cursor_device, self.input.focus, &self.session)
        else {
            return;
        };
        let Some(layout) = self.outputs.get(output).and_then(|o| o.layout.as_ref()) else {
            return;
        };
        let wanted = layout.cursor(session, session.hover());
        if self.input.shape == Some(wanted) {
            return;
        }
        let id = match wanted {
            Cursor::Default => shape::SHAPE_DEFAULT,
            Cursor::Pointer => shape::SHAPE_POINTER,
            Cursor::Crosshair => shape::SHAPE_CROSSHAIR,
            Cursor::Text => shape::SHAPE_TEXT,
            Cursor::Move => shape::SHAPE_MOVE,
            Cursor::ResizeNs => shape::SHAPE_NS_RESIZE,
            Cursor::ResizeEw => shape::SHAPE_EW_RESIZE,
            Cursor::ResizeNwse => shape::SHAPE_NWSE_RESIZE,
            Cursor::ResizeNesw => shape::SHAPE_NESW_RESIZE,
        };
        self.conn.request(
            device,
            shape::SET_SHAPE,
            &[Arg::Uint(self.input.enter_serial), Arg::Uint(id)],
        );
        self.input.shape = Some(wanted);
    }
}

#[cfg(test)]
mod tests {
    use crate::app::input::Input;

    /// A finish from the pointer sets the selection only while the overlay
    /// holds the keyboard. A seat with no keyboard has no focus to lose, so
    /// it never blocks the copy.
    #[test]
    fn the_selection_needs_keyboard_focus_only_when_there_is_a_keyboard() {
        let mut input = Input::new().expect("xkb");
        assert!(input.may_set_selection(), "no keyboard");
        input.keyboard = Some(20);
        assert!(!input.may_set_selection(), "a keyboard focused elsewhere");
        input.keyboard_focus = true;
        assert!(input.may_set_selection(), "the overlay holds the keyboard");
    }
}
