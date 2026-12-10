//! What a key means. Keys match xkb keysyms, so shortcuts follow the layout,
//! and the modifier test uses the effective modifiers. While a text field has
//! the keyboard, keys edit it; otherwise they are shortcuts.

use crate::platform::xkb::keysym as sym;
use crate::session::{Action, FieldEdit, KeyMode};
use crate::style::{Swatch, Tool};

/// The modifiers that change a key's meaning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

/// The action for a key press, and whether holding the key repeats it.
pub fn action(
    mode: KeyMode,
    keysym: u32,
    mods: Mods,
    text: Option<&str>,
) -> Option<(Action, bool)> {
    match keysym {
        sym::RETURN | sym::KP_ENTER => return Some((Action::Enter, false)),
        sym::ESCAPE => return Some((Action::Escape, false)),
        _ => {}
    }
    match mode {
        KeyMode::Field => field(keysym, mods, text),
        KeyMode::Shortcuts => shortcut(keysym, mods),
    }
}

fn field(keysym: u32, mods: Mods, text: Option<&str>) -> Option<(Action, bool)> {
    let extend = mods.shift;
    let edit = match keysym {
        sym::BACKSPACE if mods.ctrl => FieldEdit::DeleteWordBack,
        sym::BACKSPACE => FieldEdit::Backspace,
        sym::DELETE | sym::KP_DELETE if mods.ctrl => FieldEdit::DeleteWordForward,
        sym::DELETE | sym::KP_DELETE => FieldEdit::Delete,
        sym::LEFT | sym::KP_LEFT if mods.ctrl => FieldEdit::WordLeft { extend },
        sym::LEFT | sym::KP_LEFT => FieldEdit::Left { extend },
        sym::RIGHT | sym::KP_RIGHT if mods.ctrl => FieldEdit::WordRight { extend },
        sym::RIGHT | sym::KP_RIGHT => FieldEdit::Right { extend },
        sym::HOME | sym::KP_HOME => FieldEdit::Home { extend },
        sym::END | sym::KP_END => FieldEdit::End { extend },
        sym::INSERT if mods.shift && !mods.ctrl => {
            return Some((Action::Field(FieldEdit::Paste), false));
        }
        _ if mods.ctrl && !mods.alt => {
            return match letter(keysym) {
                Some('a') => Some((Action::Field(FieldEdit::SelectAll), false)),
                Some('v') => Some((Action::Field(FieldEdit::Paste), false)),
                _ => None,
            };
        }
        _ => {
            let text = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control))?;
            if mods.ctrl || mods.logo {
                return None;
            }
            FieldEdit::Insert(text.to_owned())
        }
    };
    Some((Action::Field(edit), true))
}

fn shortcut(keysym: u32, mods: Mods) -> Option<(Action, bool)> {
    if mods.alt || mods.logo {
        return None;
    }
    if mods.ctrl {
        return match letter(keysym) {
            Some('c') => Some((Action::Copy, false)),
            Some('z') => Some((Action::Undo, false)),
            _ => None,
        };
    }
    let action = match keysym {
        sym::DELETE | sym::KP_DELETE => Action::Delete,
        sym::BACKSPACE => Action::Backspace,
        sym::MINUS | sym::KP_SUBTRACT => Action::SizeStep { up: false },
        sym::PLUS | sym::EQUAL | sym::KP_ADD => Action::SizeStep { up: true },
        sym::DIGIT_1..=sym::DIGIT_8 => swatch(keysym - sym::DIGIT_1)?,
        sym::KP_1..=sym::KP_8 => swatch(keysym - sym::KP_1)?,
        _ => match letter(keysym)? {
            'r' => Action::Reselect,
            'h' => Action::ToggleMarkers,
            'v' => Action::Tool(Tool::Select),
            'c' => Action::Tool(Tool::Comment),
            'a' => Action::Tool(Tool::Arrow),
            'l' => Action::Tool(Tool::Line),
            't' => Action::Tool(Tool::Text),
            'o' => Action::ToggleOutline,
            _ => return None,
        },
    };
    Some((action, false))
}

fn swatch(index: u32) -> Option<Action> {
    Swatch::ALL
        .get(usize::try_from(index).ok()?)
        .map(|&s| Action::Swatch(s))
}

/// The ASCII letter of a Latin letter keysym, lowercased.
fn letter(keysym: u32) -> Option<char> {
    let c = char::from_u32(keysym)?;
    c.is_ascii_alphabetic().then(|| c.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use crate::keymap::*;

    const CTRL: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: false,
        logo: false,
    };
    const SHIFT: Mods = Mods {
        ctrl: false,
        shift: true,
        alt: false,
        logo: false,
    };
    const NONE: Mods = Mods {
        ctrl: false,
        shift: false,
        alt: false,
        logo: false,
    };

    fn shortcut_of(keysym: u32, mods: Mods) -> Option<Action> {
        action(KeyMode::Shortcuts, keysym, mods, None).map(|(a, _)| a)
    }

    fn field_of(keysym: u32, mods: Mods, text: Option<&str>) -> Option<(Action, bool)> {
        action(KeyMode::Field, keysym, mods, text)
    }

    #[test]
    fn enter_and_escape_mean_the_same_in_both_modes() {
        for mode in [KeyMode::Shortcuts, KeyMode::Field] {
            assert_eq!(
                action(mode, 0xff0d, NONE, None),
                Some((Action::Enter, false))
            );
            assert_eq!(
                action(mode, 0xff8d, SHIFT, None),
                Some((Action::Enter, false))
            );
            assert_eq!(
                action(mode, 0xff1b, NONE, None),
                Some((Action::Escape, false))
            );
        }
    }

    #[test]
    fn letters_match_either_case() {
        assert_eq!(shortcut_of(u32::from('r'), NONE), Some(Action::Reselect));
        assert_eq!(shortcut_of(u32::from('R'), SHIFT), Some(Action::Reselect));
        assert_eq!(
            shortcut_of(u32::from('H'), SHIFT),
            Some(Action::ToggleMarkers)
        );
        assert_eq!(shortcut_of(u32::from('Z'), CTRL), Some(Action::Undo));
        assert_eq!(shortcut_of(u32::from('c'), CTRL), Some(Action::Copy));
        assert_eq!(
            shortcut_of(u32::from('c'), NONE),
            Some(Action::Tool(Tool::Comment))
        );
        assert_eq!(
            shortcut_of(u32::from('V'), SHIFT),
            Some(Action::Tool(Tool::Select))
        );
        assert_eq!(
            shortcut_of(u32::from('A'), SHIFT),
            Some(Action::Tool(Tool::Arrow))
        );
        assert_eq!(
            shortcut_of(u32::from('l'), NONE),
            Some(Action::Tool(Tool::Line))
        );
        assert_eq!(
            shortcut_of(u32::from('t'), NONE),
            Some(Action::Tool(Tool::Text))
        );
        assert_eq!(
            shortcut_of(u32::from('o'), NONE),
            Some(Action::ToggleOutline)
        );
    }

    #[test]
    fn digits_pick_colors_and_minus_plus_step_the_size() {
        assert_eq!(shortcut_of(0x31, NONE), Some(Action::Swatch(Swatch::Red)));
        assert_eq!(shortcut_of(0x38, NONE), Some(Action::Swatch(Swatch::White)));
        assert_eq!(
            shortcut_of(0xffb5, NONE),
            Some(Action::Swatch(Swatch::Blue))
        );
        assert_eq!(shortcut_of(0x39, NONE), None, "there are eight colors");
        assert_eq!(
            shortcut_of(0x2d, NONE),
            Some(Action::SizeStep { up: false })
        );
        assert_eq!(shortcut_of(0x3d, NONE), Some(Action::SizeStep { up: true }));
        assert_eq!(
            shortcut_of(0x2b, SHIFT),
            Some(Action::SizeStep { up: true })
        );
    }

    /// Space is no shortcut; in a field it types.
    #[test]
    fn space_is_no_shortcut_and_types_a_space_in_a_field() {
        assert_eq!(shortcut_of(0x20, NONE), None);
        assert_eq!(shortcut_of(0x20, CTRL), None);
        assert_eq!(
            field_of(0x20, NONE, Some(" ")),
            Some((Action::Field(FieldEdit::Insert(" ".into())), true))
        );
    }

    #[test]
    fn alt_and_logo_chords_are_not_shortcuts() {
        let alt = Mods { alt: true, ..NONE };
        let logo = Mods { logo: true, ..NONE };
        assert_eq!(shortcut_of(u32::from('r'), alt), None);
        assert_eq!(shortcut_of(u32::from('r'), logo), None);
    }

    #[test]
    fn in_a_field_letters_type_and_ctrl_letters_edit() {
        assert_eq!(
            field_of(u32::from('h'), NONE, Some("h")),
            Some((Action::Field(FieldEdit::Insert("h".into())), true))
        );
        assert_eq!(
            field_of(u32::from('a'), CTRL, Some("\u{1}")),
            Some((Action::Field(FieldEdit::SelectAll), false))
        );
        assert_eq!(
            field_of(u32::from('v'), CTRL, None),
            Some((Action::Field(FieldEdit::Paste), false))
        );
        assert_eq!(
            field_of(0xff63, SHIFT, None),
            Some((Action::Field(FieldEdit::Paste), false))
        );
        assert_eq!(field_of(u32::from('q'), CTRL, Some("q")), None);
    }

    #[test]
    fn field_motion_and_deletion_repeat_and_honor_ctrl_and_shift() {
        let ctrl_shift = Mods {
            shift: true,
            ..CTRL
        };
        assert_eq!(
            field_of(0xff51, ctrl_shift, None),
            Some((Action::Field(FieldEdit::WordLeft { extend: true }), true))
        );
        assert_eq!(
            field_of(0xff53, NONE, None),
            Some((Action::Field(FieldEdit::Right { extend: false }), true))
        );
        assert_eq!(
            field_of(0xff08, CTRL, None),
            Some((Action::Field(FieldEdit::DeleteWordBack), true))
        );
        assert_eq!(
            field_of(0xffff, NONE, None),
            Some((Action::Field(FieldEdit::Delete), true))
        );
        assert_eq!(
            field_of(0xff57, SHIFT, None),
            Some((Action::Field(FieldEdit::End { extend: true }), true))
        );
    }

    #[test]
    fn control_text_is_not_typed() {
        assert_eq!(field_of(0xff09, NONE, Some("\t")), None);
    }
}
