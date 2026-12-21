//! The platform layer: the compositor, the keyboard, fonts, compression and the
//! kernel, behind safe Rust interfaces.
//!
//! - Wayland: the wire codec (wire), the connection (conn), protocol opcodes
//!   and constants (protocol), and shared-memory pixel buffers (shm).
//! - Input: keymaps, modifiers and compose through libxkbcommon (xkb).
//! - Text: font matching through fontconfig (fontconfig), glyphs and metrics
//!   through FreeType (freetype), and UAX 29 grapheme segmentation
//!   (grapheme).
//! - Data: deflate and CRC-32 through zlib (zlib).
//! - Foundation: libc calls and the local wall-clock time behind safe
//!   wrappers (ffi), the minimal error type (error) and device-pixel geometry
//!   (geom).
//!
//! A module here depends only on std, the system libraries and other platform
//! modules, never on the render or app layers above it.
//! platform_only_depends_on_itself checks.

pub(crate) mod conn;
pub(crate) mod error;
pub(crate) mod ffi;
pub(crate) mod fontconfig;
pub(crate) mod freetype;
pub(crate) mod geom;
pub(crate) mod grapheme;
pub(crate) mod protocol;
pub(crate) mod shm;
pub(crate) mod wire;
pub(crate) mod xkb;
pub(crate) mod zlib;
