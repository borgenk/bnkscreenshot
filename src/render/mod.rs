//! The render layer: software painting into XRGB8888 pixel buffers.
//!
//! - canvas: a clipped view of a pixel buffer with copy, fill, dim and blend.
//! - shapes: antialiased circles, rounded rectangles, polylines, polygons and
//!   dashed outlines, from signed distances.
//! - text: measuring, wrapping, caret mapping and drawing text, with an
//!   optional outline around the glyphs.
//! - png: the PNG encoder for the exported image.
//!
//! A module here depends only on itself and the platform layer, never on the
//! app above it. The test at the bottom checks.

pub(crate) mod canvas;
pub(crate) mod png;
pub(crate) mod shapes;
pub(crate) mod text;

#[cfg(test)]
mod tests {
    /// A module here may name crate::render, crate::platform and std, never
    /// the app above it. This walks the sources, nested directories included,
    /// and checks.
    #[test]
    fn render_only_depends_on_platform_and_itself() {
        let mut stack = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/render"
        ))];
        let mut offenders = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("read src/render") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let src = std::fs::read_to_string(&path).expect("read render source");
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                for (line_no, line) in src.lines().enumerate() {
                    if line.trim_start().starts_with("//") {
                        continue;
                    }
                    for (idx, _) in line.match_indices("crate::") {
                        let after = &line[idx + "crate::".len()..];
                        let module: String = after
                            .chars()
                            .take_while(|c| c.is_alphanumeric() || *c == '_')
                            .collect();
                        if !module.is_empty() && module != "render" && module != "platform" {
                            offenders.push(format!("{name}:{}: crate::{module}", line_no + 1));
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "render must depend only on itself and platform:\n{}",
            offenders.join("\n")
        );
    }
}
