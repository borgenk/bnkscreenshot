//! Colors and logical sizes of everything the overlay draws. Colors are
//! 0xAARRGGBB with straight alpha; sizes are logical pixels, multiplied by the
//! output's scale at layout and paint time.

/// Dim over everything while selecting (25%).
pub const DIM_SELECTING: u8 = 64;
/// Dim outside the selection while annotating (45%).
pub const DIM_ANNOTATING: u8 = 115;

pub const ACCENT: u32 = 0xff3b82f6;
pub const GREEN: u32 = 0xff22c55e;
pub const WHITE: u32 = 0xffffffff;
pub const DANGER: u32 = 0xfff87171;

pub const SELECTION_INNER: u32 = 0xffffffff;
pub const SELECTION_OUTER: u32 = 0x80000000;
/// The squares on the selection's corners and sides while annotating, and
/// how far from an edge a press still grabs it.
pub const GRIP_SIZE: f64 = 8.0;
pub const GRIP_REACH: f64 = 6.0;
pub const HOVER_OUTLINE: u32 = ACCENT;
pub const HOVER_OUTLINE_WIDTH: f64 = 2.0;

/// The chips (size, tooltip and comment preview) and the key bar.
pub const CHIP_BG: u32 = 0xe618181b;
pub const CHIP_TEXT: u32 = 0xffe4e4e7;
pub const SIZE_PX: f64 = 11.0;
pub const SIZE_PAD: (f64, f64) = (4.0, 8.0);
pub const SIZE_GAP: f64 = 6.0;
pub const CHIP_PX: f64 = 12.0;
pub const CHIP_PAD: (f64, f64) = (6.0, 10.0);
pub const CHIP_GAP: f64 = 8.0;
/// Characters of a comment shown in its hover chip.
pub const CHIP_COMMENT_CHARS: usize = 40;

/// The bar centered at the top of each output while selecting: each key as
/// a key cap with what it does.
pub const BAR_TOP: f64 = 24.0;
pub const BAR_PX: f64 = 12.0;
pub const BAR_HEIGHT: f64 = 32.0;
/// After the last caption.
pub const BAR_END: f64 = 14.0;
/// Between one key's caption and the next key's cap.
pub const BAR_GAP: f64 = 16.0;
pub const KEY_PX: f64 = 11.0;
pub const KEY_HEIGHT: f64 = 20.0;
pub const KEY_PAD: f64 = 6.0;
pub const KEY_RADIUS: f64 = 4.0;
pub const KEY_BG: u32 = 0xff27272a;
pub const KEY_BORDER: u32 = 0xff52525b;
/// Between a key cap and what the key does.
pub const KEY_GAP: f64 = 6.0;
pub const CAPTION: u32 = 0xffa1a1aa;
/// The key that shows windows and lets a click pick one, listed first when
/// there is window data.
pub const BAR_WINDOWS_KEY: (&str, &str) = ("Ctrl", "pick a window");
/// The keys and what they do while selecting.
pub const BAR_KEYS: [(&str, &str); 2] = [("Enter", "whole screen"), ("Esc", "cancel")];

pub const MARKER: u32 = ACCENT;
pub const MARKER_RADIUS: f64 = 11.0;
pub const MARKER_RADIUS_HOT: f64 = 12.5;
pub const MARKER_RING: f64 = 1.5;
pub const MARKER_PX: f64 = 11.0;
/// Hit slop around a marker or badge beyond its drawn radius.
pub const MARKER_HIT_SLOP: f64 = 4.0;

pub const AREA: u32 = GREEN;
pub const AREA_FILL: u32 = 0x1a22c55e;
pub const AREA_STROKE: f64 = 2.0;
pub const AREA_DASH: f64 = 6.0;
pub const AREA_GAP: f64 = 4.0;

/// The button on the top-right of a hovered text's frame that deletes it.
pub const DELETE_RADIUS: f64 = 8.0;
pub const DELETE_BG: u32 = 0xff18181b;
pub const DELETE_RING: u32 = 0xff3f3f46;
pub const DELETE_HOT: u32 = DANGER;
pub const DELETE_ICON: u32 = 0xffe4e4e7;
/// Half the length of each stroke of the cross.
pub const DELETE_CROSS: f64 = 3.0;

/// Handles on a selected arrow or line.
pub const HANDLE_RADIUS: f64 = 5.0;
pub const HANDLE_RING: f64 = 1.5;
/// The frame around a selected, edited or hovered text, outside its box.
pub const TEXT_FRAME_GAP: f64 = 8.0;
/// The frame of a text that is only under the pointer.
pub const TEXT_FRAME_HOVER: u32 = 0x993b82f6;
/// How far to either side of a text's frame a press moves the text.
pub const TEXT_EDGE_REACH: f64 = 6.0;
/// The corners of the frames around texts and grouped things.
pub const FRAME_RADIUS: f64 = 4.0;
/// The frame around each grouped marker, area or stroke, outside it.
pub const GROUP_FRAME_GAP: f64 = 4.0;
/// The Select tool's rubber band.
pub const MARQUEE_FILL: u32 = 0x1f3b82f6;
pub const MARQUEE_LINE: u32 = ACCENT;
/// Hit slop around strokes beyond their drawn extent.
pub const DRAWING_HIT_SLOP: f64 = 4.0;

pub const POPUP_WIDTH: f64 = 300.0;
pub const POPUP_PAD: f64 = 12.0;
pub const POPUP_BG: u32 = 0xff18181b;
pub const POPUP_BORDER: u32 = 0xff27272a;
pub const POPUP_TITLE: u32 = 0xffa1a1aa;
pub const POPUP_TITLE_PX: f64 = 12.0;
pub const FIELD_GAP: f64 = 8.0;
pub const FIELD_BG: u32 = 0xff27272a;
pub const FIELD_BORDER: u32 = 0xff3f3f46;
pub const FIELD_RADIUS: f64 = 6.0;
pub const FIELD_PAD: (f64, f64) = (8.0, 10.0);
pub const FIELD_TEXT: u32 = 0xfffafafa;
pub const FIELD_PX: f64 = 13.0;
pub const FIELD_MAX_LINES: usize = 8;
pub const PLACEHOLDER: u32 = 0xff71717a;
pub const PLACEHOLDER_TEXT: &str = "Add a comment";
pub const CARET: u32 = 0xfffafafa;
pub const CARET_WIDTH: f64 = 1.5;
pub const TEXT_SELECTION: u32 = 0x663b82f6;
pub const BUTTONS_GAP: f64 = 10.0;
pub const BUTTON_PX: f64 = 13.0;
pub const BUTTON_PAD: (f64, f64) = (6.0, 10.0);
pub const PRIMARY_PAD: (f64, f64) = (6.0, 14.0);
pub const BUTTON_SPACING: f64 = 4.0;
/// Where the popup sits relative to a marker and an area.
pub const POPUP_MARKER_OFFSET: f64 = 20.0;
pub const POPUP_AREA_GAP: f64 = 12.0;
pub const EDGE_MARGIN: f64 = 8.0;

pub const TOOLBAR_HEIGHT: f64 = 40.0;
/// The toolbar's distance from the selection it sits under or over.
pub const TOOLBAR_GAP: f64 = 12.0;
/// Its inset when it sits inside a selection with no room around it.
pub const TOOLBAR_EDGE: f64 = 24.0;
pub const TOOLBAR_BG: u32 = 0xff18181b;
pub const TOOLBAR_BORDER: u32 = 0xff27272a;
pub const TOOL_BUTTON: f64 = 32.0;
pub const TOOL_GAP: f64 = 4.0;
pub const TOOL_PAD: f64 = 4.0;
pub const SEPARATOR: u32 = 0xff3f3f46;
pub const SEPARATOR_HEIGHT: f64 = 20.0;
pub const SEPARATOR_MARGIN: f64 = 8.0;
pub const BUTTON_HOVER: u32 = 0xff27272a;
pub const BUTTON_ACTIVE: u32 = 0xff3f3f46;
/// The side of the square behind a hovered or active button.
pub const BUTTON_BACK: f64 = 32.0;
/// Corner radii: panels (the toolbar, the popover, the popup, the key
/// bar), buttons, and chips.
pub const PANEL_RADIUS: f64 = 8.0;
pub const BUTTON_RADIUS: f64 = 6.0;
pub const CHIP_RADIUS: f64 = 4.0;
pub const ICON: u32 = 0xffe4e4e7;
pub const ICON_ACTIVE: u32 = 0xffffffff;
pub const ICON_OFF: u32 = 0xff52525b;
pub const ICON_STROKE: f64 = 1.75;
pub const ICON_BOX: f64 = 18.0;
pub const TOOLTIP_GAP: f64 = 8.0;
pub const SWATCH_RADIUS: f64 = 10.0;
pub const SWATCH_RING_RADIUS: f64 = 13.0;
pub const SWATCH_RING: f64 = 2.0;
pub const SWATCH_RING_COLOR: u32 = 0xfffafafa;
pub const COLOR_BUTTON_RADIUS: f64 = 8.0;
pub const COLOR_BUTTON_RING: f64 = 1.5;
/// The size discs, smallest to largest.
pub const SIZE_DOTS: [f64; 4] = [2.5, 4.0, 5.5, 7.5];

/// Caret blink half period and the idle time after which it rests on.
pub const BLINK_MS: u64 = 530;
pub const BLINK_REST_MS: u64 = 10_000;
