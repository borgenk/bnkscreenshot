//! Test-only tooling: the counting allocator and the reference frame, both
//! over a fixed scene painted offscreen with the fixture font; the folder
//! each test writes its files in; and the check that each layer names nothing
//! above it.

pub mod alloc;
pub mod frame;
mod layers;
pub mod test_dir;
