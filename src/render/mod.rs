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
//! app above it. render_only_depends_on_platform_and_itself checks.

pub(crate) mod canvas;
pub(crate) mod png;
pub(crate) mod shapes;
pub(crate) mod text;
