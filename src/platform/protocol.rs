//! Opcodes and constants for the Wayland interfaces bnkscreenshot speaks. Only
//! the requests and events it uses are listed. Request opcodes are bare names,
//! event opcodes carry an EV_ prefix, and enum values are named after their
//! enum. Each opcode is the zero-based position of its request or event in the
//! protocol XML.

/// The wl_display object always has id 1.
pub const WL_DISPLAY: u32 = 1;

pub mod wl_display {
    pub const SYNC: u16 = 0;
    pub const GET_REGISTRY: u16 = 1;
    pub const EV_ERROR: u16 = 0;
    /// The compositor has forgotten an object id, which the client may reuse.
    pub const EV_DELETE_ID: u16 = 1;
}

pub mod wl_registry {
    pub const BIND: u16 = 0;
    pub const EV_GLOBAL: u16 = 0;
    pub const EV_GLOBAL_REMOVE: u16 = 1;
}

pub mod wl_callback {
    pub const EV_DONE: u16 = 0;
}

pub mod wl_compositor {
    pub const CREATE_SURFACE: u16 = 0;
}

pub mod wl_surface {
    pub const DESTROY: u16 = 0;
    pub const ATTACH: u16 = 1;
    /// A one-shot wl_callback that fires when the compositor is ready for the
    /// next frame.
    pub const FRAME: u16 = 3;
    pub const COMMIT: u16 = 6;
    /// The integer scale the buffer is drawn at, for a compositor without
    /// wp_viewporter.
    pub const SET_BUFFER_SCALE: u16 = 8;
    /// Damage in buffer pixels, which needs no conversion through the buffer
    /// scale or the viewport. Since wl_compositor version 4.
    pub const DAMAGE_BUFFER: u16 = 9;
}

pub mod wl_shm {
    pub const CREATE_POOL: u16 = 0;
    pub const FORMAT_ARGB8888: u32 = 0;
    pub const FORMAT_XRGB8888: u32 = 1;
}

pub mod wl_shm_pool {
    pub const CREATE_BUFFER: u16 = 0;
    pub const DESTROY: u16 = 1;
}

pub mod wl_buffer {
    pub const DESTROY: u16 = 0;
    /// The compositor is done reading the buffer, so the client may paint it.
    pub const EV_RELEASE: u16 = 0;
}

pub mod wl_seat {
    pub const GET_POINTER: u16 = 0;
    pub const GET_KEYBOARD: u16 = 1;
    pub const EV_CAPABILITIES: u16 = 0;
    pub const CAPABILITY_POINTER: u32 = 1;
    pub const CAPABILITY_KEYBOARD: u32 = 2;
}

pub mod wl_pointer {
    /// Since wl_seat version 3.
    pub const RELEASE: u16 = 1;
    pub const EV_ENTER: u16 = 0;
    pub const EV_LEAVE: u16 = 1;
    pub const EV_MOTION: u16 = 2;
    pub const EV_BUTTON: u16 = 3;
    pub const EV_FRAME: u16 = 5;
    pub const BUTTON_STATE_PRESSED: u32 = 1;
    /// The left mouse button, as Linux input-event-codes number it.
    pub const BTN_LEFT: u32 = 0x110;
    /// The seat version that added wl_pointer.release and wl_keyboard.release.
    pub const VERSION_RELEASE: u32 = 3;
}

pub mod wl_keyboard {
    pub const EV_KEYMAP: u16 = 0;
    pub const EV_ENTER: u16 = 1;
    pub const EV_LEAVE: u16 = 2;
    pub const EV_KEY: u16 = 3;
    pub const EV_MODIFIERS: u16 = 4;
    /// The repeat rate in keys per second and the delay in milliseconds.
    pub const EV_REPEAT_INFO: u16 = 5;
    pub const KEYMAP_FORMAT_XKB_V1: u32 = 1;
    pub const KEY_STATE_PRESSED: u32 = 1;
}

pub mod wl_output {
    pub const EV_GEOMETRY: u16 = 0;
    pub const EV_MODE: u16 = 1;
    pub const EV_DONE: u16 = 2;
    pub const EV_SCALE: u16 = 3;
    pub const EV_NAME: u16 = 4;
    /// The mode flag of the mode in use.
    pub const MODE_CURRENT: u32 = 1;
    pub const TRANSFORM_NORMAL: u32 = 0;
}

pub mod wl_data_device_manager {
    pub const CREATE_DATA_SOURCE: u16 = 0;
    pub const GET_DATA_DEVICE: u16 = 1;
}

pub mod wl_data_device {
    pub const SET_SELECTION: u16 = 1;
    /// A new wl_data_offer, carrying its id, before its offer events.
    pub const EV_DATA_OFFER: u16 = 0;
    /// The offer holding the clipboard, or a null id for an empty one.
    pub const EV_SELECTION: u16 = 5;
}

pub mod wl_data_source {
    pub const OFFER: u16 = 0;
    pub const DESTROY: u16 = 1;
    /// A client wants the data: the MIME type, then an fd to write it to and
    /// close.
    pub const EV_SEND: u16 = 1;
    /// Another source replaced this one as the selection.
    pub const EV_CANCELLED: u16 = 2;
}

pub mod wl_data_offer {
    /// The MIME type, then an fd the source writes the data to.
    pub const RECEIVE: u16 = 1;
    pub const DESTROY: u16 = 2;
    /// One MIME type the offer can provide.
    pub const EV_OFFER: u16 = 0;
}

pub mod zxdg_output_manager_v1 {
    pub const GET_XDG_OUTPUT: u16 = 1;
}

pub mod zxdg_output_v1 {
    pub const EV_LOGICAL_POSITION: u16 = 0;
    pub const EV_LOGICAL_SIZE: u16 = 1;
    pub const EV_NAME: u16 = 3;
}

pub mod zwlr_layer_shell_v1 {
    /// The new layer surface id, the wl_surface, the wl_output (or null), the
    /// layer and the namespace.
    pub const GET_LAYER_SURFACE: u16 = 0;
    pub const LAYER_OVERLAY: u32 = 3;
}

pub mod zwlr_layer_surface_v1 {
    pub const SET_SIZE: u16 = 0;
    pub const SET_ANCHOR: u16 = 1;
    pub const SET_EXCLUSIVE_ZONE: u16 = 2;
    pub const SET_KEYBOARD_INTERACTIVITY: u16 = 4;
    pub const ACK_CONFIGURE: u16 = 6;
    pub const DESTROY: u16 = 7;
    /// The serial, then the logical width and height to use.
    pub const EV_CONFIGURE: u16 = 0;
    pub const EV_CLOSED: u16 = 1;
    pub const ANCHOR_TOP: u32 = 1;
    pub const ANCHOR_BOTTOM: u32 = 2;
    pub const ANCHOR_LEFT: u32 = 4;
    pub const ANCHOR_RIGHT: u32 = 8;
    pub const KEYBOARD_INTERACTIVITY_EXCLUSIVE: u32 = 1;
}

pub mod wp_viewporter {
    /// The new wp_viewport id, then the wl_surface.
    pub const GET_VIEWPORT: u16 = 1;
}

pub mod wp_viewport {
    pub const DESTROY: u16 = 0;
    /// The logical size the buffer is shown at.
    pub const SET_DESTINATION: u16 = 2;
}

pub mod wp_cursor_shape_manager_v1 {
    /// The new shape device id, then the wl_pointer.
    pub const GET_POINTER: u16 = 1;
}

pub mod wp_cursor_shape_device_v1 {
    pub const DESTROY: u16 = 0;
    /// The serial of the latest wl_pointer.enter, then the shape.
    pub const SET_SHAPE: u16 = 1;
    pub const SHAPE_DEFAULT: u32 = 1;
    pub const SHAPE_POINTER: u32 = 4;
    pub const SHAPE_CROSSHAIR: u32 = 8;
    pub const SHAPE_TEXT: u32 = 9;
    pub const SHAPE_MOVE: u32 = 13;
    pub const SHAPE_EW_RESIZE: u32 = 26;
    pub const SHAPE_NS_RESIZE: u32 = 27;
    pub const SHAPE_NESW_RESIZE: u32 = 28;
    pub const SHAPE_NWSE_RESIZE: u32 = 29;
}

pub mod ext_output_image_capture_source_manager_v1 {
    /// The new ext_image_capture_source_v1 id, then the wl_output.
    pub const CREATE_SOURCE: u16 = 0;
}

pub mod ext_image_capture_source_v1 {
    pub const DESTROY: u16 = 0;
}

pub mod ext_image_copy_capture_manager_v1 {
    /// The new session id, the capture source, then the options.
    pub const CREATE_SESSION: u16 = 0;
}

pub mod ext_image_copy_capture_session_v1 {
    pub const CREATE_FRAME: u16 = 0;
    pub const DESTROY: u16 = 1;
    /// The buffer width and height a frame needs, in device pixels.
    pub const EV_BUFFER_SIZE: u16 = 0;
    /// One wl_shm format the compositor can write.
    pub const EV_SHM_FORMAT: u16 = 1;
    /// The end of a batch of buffer constraints.
    pub const EV_DONE: u16 = 4;
    pub const EV_STOPPED: u16 = 5;
}

pub mod ext_image_copy_capture_frame_v1 {
    pub const DESTROY: u16 = 0;
    pub const ATTACH_BUFFER: u16 = 1;
    pub const DAMAGE_BUFFER: u16 = 2;
    pub const CAPTURE: u16 = 3;
    pub const EV_TRANSFORM: u16 = 0;
    /// The buffer holds the frame.
    pub const EV_READY: u16 = 3;
    /// The capture failed, with a failure reason.
    pub const EV_FAILED: u16 = 4;
    pub const FAILURE_REASON_BUFFER_CONSTRAINTS: u32 = 1;
    pub const FAILURE_REASON_STOPPED: u32 = 2;
}

pub mod bnkscreenshot_window_list_v1 {
    pub const DESTROY: u16 = 0;
    /// Answered by one EV_WINDOW per window on screen, topmost first, then
    /// EV_DONE.
    pub const LIST: u16 = 1;
    /// x, y, width and height in global logical pixels, then the app id and
    /// the title.
    pub const EV_WINDOW: u16 = 0;
    pub const EV_DONE: u16 = 1;
}

// Interface names as wl_registry.global advertises them, and the highest
// version bound of each. A global is bound at the smaller of its advertised
// version and this cap.
pub const IFACE_COMPOSITOR: &str = "wl_compositor";
pub const IFACE_SHM: &str = "wl_shm";
pub const IFACE_SEAT: &str = "wl_seat";
pub const IFACE_OUTPUT: &str = "wl_output";
pub const IFACE_DATA_DEVICE_MANAGER: &str = "wl_data_device_manager";
pub const IFACE_LAYER_SHELL: &str = "zwlr_layer_shell_v1";
pub const IFACE_XDG_OUTPUT_MANAGER: &str = "zxdg_output_manager_v1";
pub const IFACE_VIEWPORTER: &str = "wp_viewporter";
pub const IFACE_CURSOR_SHAPE_MANAGER: &str = "wp_cursor_shape_manager_v1";
pub const IFACE_OUTPUT_CAPTURE_SOURCE_MANAGER: &str = "ext_output_image_capture_source_manager_v1";
pub const IFACE_IMAGE_COPY_CAPTURE_MANAGER: &str = "ext_image_copy_capture_manager_v1";
pub const IFACE_WINDOW_LIST: &str = "bnkscreenshot_window_list_v1";

/// The floor as well as the cap: wl_surface.damage_buffer needs version 4.
pub const VERSION_COMPOSITOR: u32 = 4;
pub const VERSION_SHM: u32 = 1;
/// Version 7 is the last that sends wheel clicks as axis_discrete and key
/// events as only pressed and released, so repeat is the client's.
pub const VERSION_SEAT: u32 = 7;
/// Version 4 sends wl_output.name, the name the probe lines report.
pub const VERSION_OUTPUT: u32 = 4;
pub const VERSION_DATA_DEVICE_MANAGER: u32 = 3;
pub const VERSION_LAYER_SHELL: u32 = 4;
/// From version 3, wl_output.done ends each batch of xdg_output events.
pub const VERSION_XDG_OUTPUT_MANAGER: u32 = 3;
pub const VERSION_VIEWPORTER: u32 = 1;
pub const VERSION_CURSOR_SHAPE_MANAGER: u32 = 1;
pub const VERSION_OUTPUT_CAPTURE_SOURCE_MANAGER: u32 = 1;
pub const VERSION_IMAGE_COPY_CAPTURE_MANAGER: u32 = 1;
pub const VERSION_WINDOW_LIST: u32 = 1;
