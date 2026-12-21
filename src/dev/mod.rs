//! Test-only tooling: the counting allocator and the reference frame, both
//! over a fixed scene painted offscreen with the fixture font; the folders
//! tests write their files in; and the check that each layer names nothing
//! above it.

pub mod alloc;
pub mod frame;
mod layers;
pub mod scratch;
