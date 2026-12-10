//! Opcodes and constants for the interfaces only the rig speaks: the virtual
//! keyboard and pointer, output configuration, and the background layer the
//! backdrop sits on. The interfaces the app speaks too come from its own
//! protocol module. Request opcodes are bare names, event opcodes carry an EV_
//! prefix, and each is the zero-based position of its request or event in the
//! protocol XML.

/// zwlr_layer_shell_v1's bottom-most layer, below every window.
pub const LAYER_BACKGROUND: u32 = 0;

pub mod zwp_virtual_keyboard_manager_v1 {
    /// The wl_seat, then the new keyboard id.
    pub const CREATE_VIRTUAL_KEYBOARD: u16 = 0;
}

pub mod zwp_virtual_keyboard_v1 {
    /// The format, an fd holding the keymap, and its size in bytes.
    pub const KEYMAP: u16 = 0;
    pub const KEY: u16 = 1;
    /// Depressed, latched and locked modifier masks, then the group.
    pub const MODIFIERS: u16 = 2;
    pub const KEYMAP_FORMAT_XKB_V1: u32 = 1;
    pub const KEY_STATE_RELEASED: u32 = 0;
    pub const KEY_STATE_PRESSED: u32 = 1;
}

pub mod zwlr_virtual_pointer_manager_v1 {
    /// The wl_seat, then the new pointer id.
    pub const CREATE_VIRTUAL_POINTER: u16 = 0;
}

pub mod zwlr_virtual_pointer_v1 {
    /// A position within an extent, all unsigned integers. The compositor maps
    /// the extent onto its whole output layout.
    pub const MOTION_ABSOLUTE: u16 = 1;
    pub const BUTTON: u16 = 2;
    pub const FRAME: u16 = 4;
    pub const BUTTON_STATE_RELEASED: u32 = 0;
    pub const BUTTON_STATE_PRESSED: u32 = 1;
    /// The left mouse button, as Linux input-event-codes number it.
    pub const BTN_LEFT: u32 = 0x110;
}

pub mod zwlr_output_manager_v1 {
    /// The new configuration id, then the serial of the last done event.
    pub const CREATE_CONFIGURATION: u16 = 0;
    /// A new zwlr_output_head_v1, one per output.
    pub const EV_HEAD: u16 = 0;
    /// The end of a description of the outputs, with its serial.
    pub const EV_DONE: u16 = 1;
}

pub mod zwlr_output_head_v1 {
    /// The head's output name.
    pub const EV_NAME: u16 = 0;
}

pub mod zwlr_output_configuration_v1 {
    /// The new configuration head id, then the head.
    pub const ENABLE_HEAD: u16 = 0;
    /// The head.
    pub const DISABLE_HEAD: u16 = 1;
    pub const APPLY: u16 = 2;
    pub const DESTROY: u16 = 4;
    pub const EV_SUCCEEDED: u16 = 0;
    pub const EV_FAILED: u16 = 1;
    pub const EV_CANCELLED: u16 = 2;
}

pub mod zwlr_output_configuration_head_v1 {
    /// The scale as a wl_fixed.
    pub const SET_SCALE: u16 = 4;
}

// Interface names as wl_registry.global advertises them.
pub const IFACE_KEYBOARD_MANAGER: &str = "zwp_virtual_keyboard_manager_v1";
pub const IFACE_POINTER_MANAGER: &str = "zwlr_virtual_pointer_manager_v1";
pub const IFACE_OUTPUT_MANAGER: &str = "zwlr_output_manager_v1";
