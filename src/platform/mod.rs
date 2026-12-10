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
//! modules, never on the render or app layers above it. Rust checks no such
//! direction inside one crate, so the test at the bottom does.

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

#[cfg(test)]
mod tests {
    /// A module here may name only crate::platform (its own siblings) and std,
    /// never anything above it. This walks the sources and checks.
    #[test]
    fn platform_only_depends_on_itself() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/platform");
        let mut offenders = Vec::new();
        for entry in std::fs::read_dir(dir).expect("read src/platform") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).expect("read platform source");
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            for (line_no, line) in src.lines().enumerate() {
                // Doc and line comments may cross-reference any module freely.
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for (idx, _) in line.match_indices("crate::") {
                    let after = &line[idx + "crate::".len()..];
                    let module: String = after
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if !module.is_empty() && module != "platform" {
                        offenders.push(format!("{name}:{}: crate::{module}", line_no + 1));
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "platform modules must not reach outside the layer:\n{}",
            offenders.join("\n")
        );
    }
}
