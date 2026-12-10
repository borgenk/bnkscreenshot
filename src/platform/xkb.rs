//! Keyboard translation backed by libxkbcommon.
//!
//! The compositor sends an XKB keymap over wl_keyboard.keymap; libxkbcommon
//! compiles it and owns layout and modifier state. This layer answers only what
//! the machine can answer about a keycode: the keysym it resolves to under the
//! current layout (key_sym), the text it types (key_text), whether it
//! auto-repeats, and which modifiers are held. What a key means is the app's
//! business.
//!
//! Text runs through libxkbcommon's Compose machine, built from the compose
//! table of the user's locale, so dead keys and compose sequences resolve:
//! dead_acute then a types one á. A key mid-sequence types nothing until the
//! sequence completes; a key in no sequence types its own text.

use core::ffi::{c_char, c_int, c_void};
use core::ptr::NonNull;
use std::ffi::CString;
use std::os::fd::BorrowedFd;

use crate::platform::error::{Error, Result};
use crate::platform::ffi;

/// The keysyms the app binds that have no character of their own, from
/// xkbcommon-keysyms.h. A Latin-1 letter's keysym is its code point, so a
/// letter binding compares against u32::from('a').
pub mod keysym {
    pub const BACKSPACE: u32 = 0xff08;
    pub const RETURN: u32 = 0xff0d;
    pub const ESCAPE: u32 = 0xff1b;
    pub const HOME: u32 = 0xff50;
    pub const LEFT: u32 = 0xff51;
    pub const RIGHT: u32 = 0xff53;
    pub const END: u32 = 0xff57;
    pub const INSERT: u32 = 0xff63;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const KP_HOME: u32 = 0xff95;
    pub const KP_LEFT: u32 = 0xff96;
    pub const KP_RIGHT: u32 = 0xff98;
    pub const KP_END: u32 = 0xff9c;
    pub const KP_DELETE: u32 = 0xff9f;
    pub const KP_ADD: u32 = 0xffab;
    pub const KP_SUBTRACT: u32 = 0xffad;
    pub const KP_1: u32 = 0xffb1;
    pub const KP_8: u32 = 0xffb8;
    pub const DELETE: u32 = 0xffff;
    pub const PLUS: u32 = 0x2b;
    pub const MINUS: u32 = 0x2d;
    pub const EQUAL: u32 = 0x3d;
    pub const DIGIT_1: u32 = 0x31;
    pub const DIGIT_8: u32 = 0x38;
}

/// Wayland sends evdev keycodes; XKB numbers them 8 higher.
const EVDEV_OFFSET: u32 = 8;

/// The only keymap format wl_keyboard.keymap carries a keymap in (xkb_v1),
/// which is XKB_KEYMAP_FORMAT_TEXT_V1 to libxkbcommon.
const XKB_KEYMAP_FORMAT_TEXT_V1: u32 = 1;
/// The effective modifier state: depressed, latched (sticky keys) and locked
/// folded together. Bit 3 of enum xkb_state_component; asking only the
/// depressed mods would tell a sticky-keys user their Ctrl is not held.
const XKB_STATE_MODS_EFFECTIVE: u32 = 1 << 3;
/// libxkbcommon's names for the modifiers. Alt is Mod1 and Super is Mod4 in
/// the standard keymaps; AltGr is a different modifier, so typing an AltGr
/// character does not read as Alt.
const XKB_MOD_NAME_SHIFT: &[u8] = b"Shift\0";
const XKB_MOD_NAME_CTRL: &[u8] = b"Control\0";
const XKB_MOD_NAME_ALT: &[u8] = b"Mod1\0";
const XKB_MOD_NAME_LOGO: &[u8] = b"Mod4\0";

/// Compose status after feeding a keysym. The fourth, XKB_COMPOSE_NOTHING (0,
/// the keysym is in no sequence), is the catch-all in key_text.
const XKB_COMPOSE_COMPOSING: c_int = 1;
const XKB_COMPOSE_COMPOSED: c_int = 2;
const XKB_COMPOSE_CANCELLED: c_int = 3;

#[link(name = "xkbcommon")]
unsafe extern "C" {
    fn xkb_context_new(flags: u32) -> *mut c_void;
    fn xkb_context_unref(ctx: *mut c_void);
    fn xkb_keymap_new_from_string(
        ctx: *mut c_void,
        string: *const c_char,
        format: u32,
        flags: u32,
    ) -> *mut c_void;
    fn xkb_keymap_unref(keymap: *mut c_void);
    fn xkb_keymap_key_repeats(keymap: *mut c_void, key: u32) -> c_int;
    fn xkb_state_new(keymap: *mut c_void) -> *mut c_void;
    fn xkb_state_unref(state: *mut c_void);
    fn xkb_state_update_mask(
        state: *mut c_void,
        depressed_mods: u32,
        latched_mods: u32,
        locked_mods: u32,
        depressed_layout: u32,
        latched_layout: u32,
        locked_layout: u32,
    ) -> u32;
    fn xkb_state_key_get_utf8(state: *mut c_void, key: u32, buf: *mut c_char, size: usize)
    -> c_int;
    fn xkb_state_key_get_one_sym(state: *mut c_void, key: u32) -> u32;
    fn xkb_state_mod_name_is_active(state: *mut c_void, name: *const c_char, kind: u32) -> c_int;
    fn xkb_compose_table_new_from_locale(
        ctx: *mut c_void,
        locale: *const c_char,
        flags: u32,
    ) -> *mut c_void;
    fn xkb_compose_table_unref(table: *mut c_void);
    fn xkb_compose_state_new(table: *mut c_void, flags: u32) -> *mut c_void;
    fn xkb_compose_state_unref(state: *mut c_void);
    fn xkb_compose_state_reset(state: *mut c_void);
    fn xkb_compose_state_feed(state: *mut c_void, keysym: u32) -> c_int;
    fn xkb_compose_state_get_status(state: *mut c_void) -> c_int;
    fn xkb_compose_state_get_utf8(state: *mut c_void, buf: *mut c_char, size: usize) -> c_int;
}

/// Owns the libxkbcommon context and, once a keymap arrives, the keymap and
/// its state. Until then every key query answers None or false, which is right
/// before wl_keyboard.keymap.
pub struct Xkb {
    ctx: NonNull<c_void>,
    keymap: Option<NonNull<c_void>>,
    state: Option<NonNull<c_void>>,
    /// The Compose machine, or None when the locale has no compose table;
    /// every key then types its own text.
    compose: Option<NonNull<c_void>>,
}

impl Xkb {
    pub fn new() -> Result<Self> {
        // SAFETY: xkb_context_new takes flags by value and returns null on
        // failure.
        let ctx = unsafe { xkb_context_new(0) };
        let ctx = NonNull::new(ctx).ok_or_else(|| Error::msg("xkb_context_new failed"))?;
        let compose = new_compose(ctx);
        Ok(Self {
            ctx,
            keymap: None,
            state: None,
            compose,
        })
    }

    /// Install the keymap from wl_keyboard.keymap: its format, and an fd
    /// holding size bytes of NUL-terminated text.
    pub fn load_keymap_fd(&mut self, format: u32, fd: BorrowedFd<'_>, size: u32) -> Result<()> {
        if format != XKB_KEYMAP_FORMAT_TEXT_V1 {
            return Err(Error::msg(format!(
                "the compositor sent a keymap in format {format}, not xkb_v1"
            )));
        }
        let len = usize::try_from(size).map_err(|_| Error::msg("keymap size out of range"))?;
        self.load_keymap(&ffi::read_mapped(fd, len)?)
    }

    /// Install a keymap from its text. Trailing NULs are dropped; an interior
    /// NUL is refused.
    fn load_keymap(&mut self, bytes: &[u8]) -> Result<()> {
        let end = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        let text = CString::new(bytes.get(..end).unwrap_or_default())
            .map_err(|_| Error::msg("the keymap holds an embedded NUL"))?;
        // SAFETY: ctx is live; text is NUL-terminated and outlives the call.
        let keymap = unsafe {
            xkb_keymap_new_from_string(
                self.ctx.as_ptr(),
                text.as_ptr(),
                XKB_KEYMAP_FORMAT_TEXT_V1,
                0,
            )
        };
        let keymap =
            NonNull::new(keymap).ok_or_else(|| Error::msg("the keymap does not compile"))?;
        // SAFETY: keymap is live; the state takes its own reference.
        let state = unsafe { xkb_state_new(keymap.as_ptr()) };
        let Some(state) = NonNull::new(state) else {
            // SAFETY: keymap came from xkb_keymap_new_from_string and this is
            // its only reference.
            unsafe { xkb_keymap_unref(keymap.as_ptr()) };
            return Err(Error::msg("xkb_state_new failed"));
        };
        if let Some(old) = self.state.replace(state) {
            // SAFETY: old came from xkb_state_new and is released once.
            unsafe { xkb_state_unref(old.as_ptr()) };
        }
        if let Some(old) = self.keymap.replace(keymap) {
            // SAFETY: old came from xkb_keymap_new_from_string and is released
            // once.
            unsafe { xkb_keymap_unref(old.as_ptr()) };
        }
        Ok(())
    }

    /// Apply wl_keyboard.modifiers, so Shift, Caps Lock and the layout group
    /// affect the next key lookup.
    pub fn update_modifiers(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let Some(state) = self.state else { return };
        // SAFETY: state is live; the call takes the masks by value.
        unsafe {
            xkb_state_update_mask(state.as_ptr(), depressed, latched, locked, 0, 0, group);
        }
    }

    /// Drop every modifier and any half-typed compose sequence, as
    /// wl_keyboard.leave asks: the releases and the rest of the sequence go
    /// to another client, so a modifier kept here would stay held. The
    /// compositor sends the current modifiers again after the next enter.
    pub fn reset_held_state(&self) {
        self.update_modifiers(0, 0, 0, 0);
        if let Some(compose) = self.compose {
            // SAFETY: compose is live; reset only clears its sequence.
            unsafe { xkb_compose_state_reset(compose.as_ptr()) };
        }
    }

    pub fn shift_active(&self) -> bool {
        self.mod_active(XKB_MOD_NAME_SHIFT)
    }

    pub fn ctrl_active(&self) -> bool {
        self.mod_active(XKB_MOD_NAME_CTRL)
    }

    pub fn alt_active(&self) -> bool {
        self.mod_active(XKB_MOD_NAME_ALT)
    }

    pub fn logo_active(&self) -> bool {
        self.mod_active(XKB_MOD_NAME_LOGO)
    }

    fn mod_active(&self, name: &[u8]) -> bool {
        let Some(state) = self.state else {
            return false;
        };
        // SAFETY: state is live; name is a NUL-terminated static string.
        let active = unsafe {
            xkb_state_mod_name_is_active(
                state.as_ptr(),
                name.as_ptr().cast::<c_char>(),
                XKB_STATE_MODS_EFFECTIVE,
            )
        };
        active > 0
    }

    /// Whether the keymap marks keycode as auto-repeating: text and editing
    /// keys do, modifiers do not.
    pub fn key_repeats(&self, keycode: u32) -> bool {
        let (Some(keymap), Some(key)) = (self.keymap, keycode.checked_add(EVDEV_OFFSET)) else {
            return false;
        };
        // SAFETY: keymap is live; the call reads the key's repeat flag.
        unsafe { xkb_keymap_key_repeats(keymap.as_ptr(), key) != 0 }
    }

    /// The keysym keycode resolves to under the current layout and modifiers,
    /// or None before a keymap arrives. Shortcuts bind on this, so they follow
    /// the letter the user sees on any layout.
    pub fn key_sym(&self, keycode: u32) -> Option<u32> {
        let state = self.state?;
        let key = keycode.checked_add(EVDEV_OFFSET)?;
        // SAFETY: state is live; the call only reads it.
        Some(unsafe { xkb_state_key_get_one_sym(state.as_ptr(), key) })
    }

    /// The character keycode types under the current modifiers and the
    /// Compose machine, or None when it types nothing: a modifier, a named
    /// key, a key mid-sequence, one that cancels a sequence, or a key Ctrl
    /// turns into a control character.
    ///
    /// This advances the Compose machine, so it is called once per press. A
    /// sequence that composes to several characters types nothing.
    pub fn key_text(&self, keycode: u32) -> Option<char> {
        let state = self.state?;
        let key = keycode.checked_add(EVDEV_OFFSET)?;
        let mut buf = [0u8; 16];
        let n = match self.compose {
            Some(compose) => {
                // SAFETY: state is live; the call only reads it.
                let sym = unsafe { xkb_state_key_get_one_sym(state.as_ptr(), key) };
                // SAFETY: compose is live; feeding advances its sequence.
                unsafe { xkb_compose_state_feed(compose.as_ptr(), sym) };
                // SAFETY: compose is live; the call only reads it.
                match unsafe { xkb_compose_state_get_status(compose.as_ptr()) } {
                    XKB_COMPOSE_COMPOSING => return None,
                    XKB_COMPOSE_CANCELLED => {
                        // SAFETY: compose is live; this clears the abandoned
                        // sequence.
                        unsafe { xkb_compose_state_reset(compose.as_ptr()) };
                        return None;
                    }
                    XKB_COMPOSE_COMPOSED => {
                        // SAFETY: compose is live; buf is writable for its
                        // length, and the call writes at most that.
                        let n = unsafe {
                            xkb_compose_state_get_utf8(
                                compose.as_ptr(),
                                buf.as_mut_ptr().cast::<c_char>(),
                                buf.len(),
                            )
                        };
                        // SAFETY: compose is live; this readies it for the
                        // next sequence.
                        unsafe { xkb_compose_state_reset(compose.as_ptr()) };
                        n
                    }
                    _ => key_utf8(state, key, &mut buf),
                }
            }
            None => key_utf8(state, key, &mut buf),
        };
        // Like snprintf, the return is the length the whole text needs; a
        // longer one was cut and is not one character anyway.
        let text = buf.get(..usize::try_from(n).ok()?)?;
        let mut chars = core::str::from_utf8(text).ok()?.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_control() => Some(c),
            _ => None,
        }
    }
}

impl Drop for Xkb {
    fn drop(&mut self) {
        // SAFETY: each pointer came from its matching xkb_*_new and this is
        // the only reference held; each is released once, the context last.
        unsafe {
            if let Some(compose) = self.compose.take() {
                xkb_compose_state_unref(compose.as_ptr());
            }
            if let Some(state) = self.state.take() {
                xkb_state_unref(state.as_ptr());
            }
            if let Some(keymap) = self.keymap.take() {
                xkb_keymap_unref(keymap.as_ptr());
            }
            xkb_context_unref(self.ctx.as_ptr());
        }
    }
}

/// The UTF-8 key types under the current modifiers, written into buf; the
/// length it needs, snprintf style.
fn key_utf8(state: NonNull<c_void>, key: u32, buf: &mut [u8]) -> c_int {
    // SAFETY: state is live; buf is writable for its length, and the call
    // writes at most that, NUL included.
    unsafe {
        xkb_state_key_get_utf8(
            state.as_ptr(),
            key,
            buf.as_mut_ptr().cast::<c_char>(),
            buf.len(),
        )
    }
}

/// A Compose machine for the user's locale, or None when the locale has no
/// compose table. Input then has no dead keys, which is not an error.
fn new_compose(ctx: NonNull<c_void>) -> Option<NonNull<c_void>> {
    let locale = compose_locale(|name| std::env::var(name).ok());
    let locale = CString::new(locale).or_else(|_| CString::new("C")).ok()?;
    // SAFETY: ctx is live; locale is NUL-terminated and outlives the call,
    // which returns null when the locale has no table.
    let table = unsafe { xkb_compose_table_new_from_locale(ctx.as_ptr(), locale.as_ptr(), 0) };
    compose_state_for(NonNull::new(table)?)
}

/// A Compose machine over table, taking over the caller's reference to it.
fn compose_state_for(table: NonNull<c_void>) -> Option<NonNull<c_void>> {
    // SAFETY: table is live; the state takes its own reference to it.
    let state = unsafe { xkb_compose_state_new(table.as_ptr(), 0) };
    // SAFETY: this releases the caller's reference, once, whether or not the
    // state was made.
    unsafe { xkb_compose_table_unref(table.as_ptr()) };
    NonNull::new(state)
}

/// The locale whose compose table to load: the first of LC_ALL, LC_CTYPE and
/// LANG that is set and not empty, else C. POSIX reads an empty one as unset.
/// var reads one environment variable.
fn compose_locale(var: impl Fn(&str) -> Option<String>) -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(var)
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "C".to_string())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::fd::AsFd;

    use crate::platform::xkb::*;

    /// The smallest keymap that can answer "is Ctrl held" and type: Control_L
    /// mapped into the real Control modifier, the a key, a dead acute key, and
    /// a key that types two characters. The keycodes carry the evdev offset of
    /// 8, so AC01 = 38 is evdev 30, AD03 = 26 is evdev 18 and AD04 = 27 is
    /// evdev 19.
    const MINIMAL_KEYMAP: &str = r#"
xkb_keymap {
  xkb_keycodes "min" {
    minimum = 8; maximum = 255;
    <LCTL> = 37; <AC01> = 38; <AD03> = 26; <AD04> = 27; <RTRN> = 36;
  };
  xkb_types "min" {
    type "ONE_LEVEL" { modifiers = none; map[none] = Level1; level_name[Level1] = "Any"; };
  };
  xkb_compatibility "min" {
    interpret Control_L { action = SetMods(modifiers = Control); };
  };
  xkb_symbols "min" {
    key <LCTL> { type = "ONE_LEVEL", [ Control_L ] };
    key <AC01> { type = "ONE_LEVEL", [ a ] };
    key <AD03> { type = "ONE_LEVEL", [ dead_acute ] };
    key <AD04> { type = "ONE_LEVEL", [ dead_grave ] };
    key <RTRN> { type = "ONE_LEVEL", [ Return ] };
    modifier_map Control { <LCTL> };
  };
};
"#;

    const KEY_A: u32 = 30;
    const KEY_DEAD_ACUTE: u32 = 18;
    const KEY_DEAD_GRAVE: u32 = 19;
    const KEY_RETURN: u32 = 28;
    const KEY_LEFT_CTRL: u32 = 29;

    /// Control is real modifier 2 in every keymap, so its mask is 1 << 2, the
    /// bit a compositor sends in wl_keyboard.modifiers.
    const CTRL_MASK: u32 = 1 << 2;

    /// A compose table in the Compose file format: one sequence that composes
    /// to a character, and one that composes to two.
    const COMPOSE_TABLE: &str = "<dead_acute> <a> : \"á\"\n<dead_grave> <a> : \"ab\"\n";

    // Declared for the tests only. The compose table comes from a buffer, so
    // the suite does not depend on the system's compose files.
    #[link(name = "xkbcommon")]
    unsafe extern "C" {
        fn xkb_compose_table_new_from_buffer(
            ctx: *mut c_void,
            buffer: *const c_char,
            length: usize,
            locale: *const c_char,
            format: u32,
            flags: u32,
        ) -> *mut c_void;
        fn xkb_keysym_from_name(name: *const c_char, flags: u32) -> u32;
    }

    #[test]
    fn the_named_keysyms_are_the_librarys() {
        for (name, sym) in [
            ("BackSpace", keysym::BACKSPACE),
            ("Return", keysym::RETURN),
            ("Escape", keysym::ESCAPE),
            ("Home", keysym::HOME),
            ("Left", keysym::LEFT),
            ("Right", keysym::RIGHT),
            ("End", keysym::END),
            ("Insert", keysym::INSERT),
            ("KP_Enter", keysym::KP_ENTER),
            ("KP_Home", keysym::KP_HOME),
            ("KP_Left", keysym::KP_LEFT),
            ("KP_Right", keysym::KP_RIGHT),
            ("KP_End", keysym::KP_END),
            ("KP_Delete", keysym::KP_DELETE),
            ("KP_Add", keysym::KP_ADD),
            ("KP_Subtract", keysym::KP_SUBTRACT),
            ("KP_1", keysym::KP_1),
            ("KP_8", keysym::KP_8),
            ("Delete", keysym::DELETE),
            ("plus", keysym::PLUS),
            ("minus", keysym::MINUS),
            ("equal", keysym::EQUAL),
            ("1", keysym::DIGIT_1),
            ("8", keysym::DIGIT_8),
            ("a", u32::from('a')),
            ("Z", u32::from('Z')),
        ] {
            let c_name = CString::new(name).unwrap();
            // SAFETY: c_name is NUL-terminated and outlives the call; flags 0
            // matches the name exactly.
            let found = unsafe { xkb_keysym_from_name(c_name.as_ptr(), 0) };
            assert_eq!(found, sym, "{name}");
        }
    }

    /// A keymap fd as the compositor sends one: a file holding the text and
    /// its NUL.
    fn keymap_fd(text: &str) -> (std::fs::File, u32) {
        let mut file = std::fs::File::from(ffi::memfd(0).expect("memfd"));
        file.write_all(text.as_bytes()).unwrap();
        file.write_all(&[0]).unwrap();
        (file, text.len() as u32 + 1)
    }

    fn with_keymap() -> Xkb {
        let mut xkb = Xkb::new().expect("xkb context");
        let (file, size) = keymap_fd(MINIMAL_KEYMAP);
        xkb.load_keymap_fd(1, file.as_fd(), size)
            .expect("the minimal keymap compiles");
        xkb
    }

    /// An Xkb with MINIMAL_KEYMAP and libxkbcommon's Compose machine running
    /// COMPOSE_TABLE in place of the locale's table.
    fn composing() -> Xkb {
        let mut xkb = with_keymap();
        let locale = CString::new("C").unwrap();
        // SAFETY: ctx is live; the buffer and locale outlive the call. Format
        // 1 is XKB_COMPOSE_FORMAT_TEXT_V1.
        let table = unsafe {
            xkb_compose_table_new_from_buffer(
                xkb.ctx.as_ptr(),
                COMPOSE_TABLE.as_ptr().cast::<c_char>(),
                COMPOSE_TABLE.len(),
                locale.as_ptr(),
                1,
                0,
            )
        };
        let table = NonNull::new(table).expect("the fixture compose table compiles");
        let state = compose_state_for(table).expect("a compose state");
        if let Some(old) = xkb.compose.replace(state) {
            // SAFETY: the locale's state this replaces is released once.
            unsafe { xkb_compose_state_unref(old.as_ptr()) };
        }
        xkb
    }

    #[test]
    fn a_dead_key_composes_with_the_key_after_it() {
        let xkb = composing();
        assert_eq!(xkb.key_text(KEY_DEAD_ACUTE), None, "mid-sequence");
        assert_eq!(xkb.key_text(KEY_A), Some('á'), "the next key completes it");
        assert_eq!(
            xkb.key_text(KEY_A),
            Some('a'),
            "the machine is ready for a fresh sequence"
        );
    }

    #[test]
    fn a_key_outside_any_sequence_cancels_it_and_types_nothing() {
        let xkb = composing();
        assert_eq!(xkb.key_text(KEY_DEAD_ACUTE), None);
        assert_eq!(
            xkb.key_text(KEY_RETURN),
            None,
            "Return cancels the sequence"
        );
        assert_eq!(xkb.key_text(KEY_A), Some('a'), "and the accent is gone");
    }

    #[test]
    fn a_sequence_composing_to_several_characters_types_nothing() {
        let xkb = composing();
        assert_eq!(xkb.key_text(KEY_DEAD_GRAVE), None);
        assert_eq!(xkb.key_text(KEY_A), None, "\"ab\" is not one character");
        assert_eq!(xkb.key_text(KEY_A), Some('a'), "the machine was reset");
    }

    #[test]
    fn a_half_typed_sequence_does_not_survive_losing_focus() {
        let xkb = composing();
        assert_eq!(xkb.key_text(KEY_DEAD_ACUTE), None, "sequence in flight");
        xkb.reset_held_state();
        assert_eq!(
            xkb.key_text(KEY_A),
            Some('a'),
            "the abandoned accent did not outlive the focus"
        );
    }

    #[test]
    fn keys_resolve_to_their_keysyms_and_named_keys_type_nothing() {
        let xkb = with_keymap();
        assert_eq!(xkb.key_sym(KEY_A), Some(u32::from('a')));
        assert_eq!(xkb.key_sym(KEY_RETURN), Some(keysym::RETURN));
        assert_eq!(xkb.key_text(KEY_RETURN), None, "Return types no text");
        assert_eq!(xkb.key_text(KEY_LEFT_CTRL), None);
        assert!(xkb.key_repeats(KEY_A), "a letter repeats");
    }

    #[test]
    fn ctrl_keeps_the_keysym_and_types_no_control_character() {
        let xkb = with_keymap();
        xkb.update_modifiers(CTRL_MASK, 0, 0, 0);
        assert_eq!(
            xkb.key_sym(KEY_A),
            Some(u32::from('a')),
            "Ctrl+A binds on the letter"
        );
        assert_eq!(xkb.key_text(KEY_A), None, "not 0x01");
    }

    #[test]
    fn losing_focus_clears_a_held_modifier() {
        let xkb = with_keymap();
        xkb.update_modifiers(CTRL_MASK, 0, 0, 0);
        assert!(xkb.ctrl_active(), "the depressed mask makes Ctrl active");
        xkb.reset_held_state();
        assert!(!xkb.ctrl_active(), "leaving the surface drops it");
        xkb.update_modifiers(CTRL_MASK, 0, 0, 0);
        assert!(xkb.ctrl_active(), "the next modifiers event restores it");
    }

    #[test]
    fn each_modifier_reads_from_its_own_real_modifier() {
        // Real modifier indices are fixed in every keymap: Shift 0, Control
        // 2, Mod1 3.
        let xkb = with_keymap();
        type Query = fn(&Xkb) -> bool;
        let queries: [(&str, Query); 3] = [
            ("shift", Xkb::shift_active),
            ("ctrl", Xkb::ctrl_active),
            ("alt", Xkb::alt_active),
        ];
        for (held, bit) in [("shift", 0), ("ctrl", 2), ("alt", 3)] {
            xkb.update_modifiers(1 << bit, 0, 0, 0);
            for (name, query) in queries {
                assert_eq!(query(&xkb), name == held, "{name} with {held} held");
            }
        }
    }

    #[test]
    fn a_latched_or_locked_modifier_counts_as_active() {
        // Sticky keys latch a modifier: tapped and released, it applies to the
        // next key, and the compositor reports it in the latched mask with
        // nothing depressed. Locked modifiers have the same shape.
        let xkb = with_keymap();
        xkb.update_modifiers(0, CTRL_MASK, 0, 0);
        assert!(xkb.ctrl_active(), "a latched Ctrl is active");
        xkb.update_modifiers(0, 0, CTRL_MASK, 0);
        assert!(xkb.ctrl_active(), "a locked Ctrl is active");
        xkb.update_modifiers(0, 0, 0, 0);
        assert!(!xkb.ctrl_active(), "and neither outlives a reset");
    }

    #[test]
    fn queries_are_inert_without_a_keymap() {
        let xkb = Xkb::new().expect("xkb context");
        assert_eq!(xkb.key_sym(KEY_A), None);
        assert_eq!(xkb.key_text(KEY_A), None);
        assert!(!xkb.key_repeats(KEY_A));
        assert!(!xkb.shift_active() && !xkb.ctrl_active() && !xkb.alt_active());
    }

    #[test]
    fn a_keycode_near_the_top_of_the_range_does_not_overflow() {
        let xkb = with_keymap();
        assert_eq!(xkb.key_sym(u32::MAX), None);
        assert_eq!(xkb.key_text(u32::MAX), None);
        assert!(!xkb.key_repeats(u32::MAX));
    }

    #[test]
    fn a_bad_keymap_is_refused_and_the_old_one_kept() {
        let mut xkb = with_keymap();
        let (file, size) = keymap_fd("xkb_keymap { not a keymap");
        assert!(xkb.load_keymap_fd(1, file.as_fd(), size).is_err());
        assert!(
            xkb.load_keymap_fd(0, file.as_fd(), size).is_err(),
            "format no_keymap"
        );
        assert!(
            xkb.load_keymap_fd(1, file.as_fd(), size + 4096).is_err(),
            "a size past the end of the file"
        );
        assert!(
            xkb.load_keymap(b"xkb_keymap {\0}").is_err(),
            "an interior NUL"
        );
        assert_eq!(
            xkb.key_sym(KEY_A),
            Some(u32::from('a')),
            "still the old keymap"
        );
    }

    #[test]
    fn an_empty_locale_variable_reads_as_unset() {
        fn env<'a>(vars: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<String> + 'a {
            move |name| {
                vars.iter()
                    .find(|(var, _)| *var == name)
                    .map(|(_, value)| value.to_string())
            }
        }
        let set = [
            ("LC_ALL", "fr_FR.UTF-8"),
            ("LC_CTYPE", "de_DE.UTF-8"),
            ("LANG", "en_US.UTF-8"),
        ];
        assert_eq!(compose_locale(env(&set)), "fr_FR.UTF-8");
        assert_eq!(compose_locale(env(&[])), "C");
        let empty_all = [
            ("LC_ALL", ""),
            ("LC_CTYPE", "de_DE.UTF-8"),
            ("LANG", "en_US.UTF-8"),
        ];
        assert_eq!(compose_locale(env(&empty_all)), "de_DE.UTF-8");
        let only_lang = [("LC_ALL", ""), ("LC_CTYPE", ""), ("LANG", "en_US.UTF-8")];
        assert_eq!(compose_locale(env(&only_lang)), "en_US.UTF-8");
        let all_empty = [("LC_ALL", ""), ("LC_CTYPE", ""), ("LANG", "")];
        assert_eq!(compose_locale(env(&all_empty)), "C");
    }
}
