//! The picture behind everything: a background-layer surface on every output,
//! painted in device pixels with a known pattern or one color. A test can then
//! say exactly what any pixel of the screen should be.
//!
//! Each buffer is the output's mode size, shown through wp_viewport at the
//! logical size the compositor configures, so at an integer scale every buffer
//! pixel is one device pixel.
//!
//! The client is passive: it reads events only when the rig calls it. It
//! needs no frame callbacks, because a roundtrip after a commit is enough for
//! the compositor to show the new buffer in any capture taken afterwards, even
//! where the app's overlay hides it.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::client::Client;
use crate::input::Output;
use crate::platform::protocol::{
    IFACE_COMPOSITOR, IFACE_LAYER_SHELL, IFACE_OUTPUT, IFACE_SHM, IFACE_VIEWPORTER, wl_buffer,
    wl_compositor, wl_output, wl_shm, wl_shm_pool, wl_surface, wp_viewport, wp_viewporter,
    zwlr_layer_shell_v1, zwlr_layer_surface_v1,
};
use crate::platform::shm::ShmFile;
use crate::platform::wire::{Arg, Message, Reader};
use crate::protocol::LAYER_BACKGROUND;

/// The backdrop's color at device pixel x, y of an output w by h pixels, as
/// 0xRRGGBB: red grows left to right, green top to bottom, and blue is a
/// checkerboard of 32 pixel squares, so a pixel off by one in either direction
/// has a different color.
pub fn pattern(x: u32, y: u32, w: u32, h: u32) -> u32 {
    let red = x * 255 / (w - 1);
    let green = y * 255 / (h - 1);
    let blue = ((x / 32 + y / 32) % 2) * 255;
    red << 16 | green << 8 | blue
}

/// How long the compositor gets to configure the surfaces for a new layout.
const CONFIGURE_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum Fill {
    Pattern,
    Solid(u32),
}

/// The surface on one output.
struct Surface {
    wl_output: u32,
    name: String,
    /// The output's current mode, in device pixels: the buffer size.
    mode: (u32, u32),
    surface: u32,
    layer_surface: u32,
    viewport: u32,
    /// The logical size of the last configure.
    size: (u32, u32),
    /// The buffer on screen and the memory behind it.
    buffer: Option<(u32, ShmFile)>,
}

pub struct Backdrop {
    client: Client,
    shm: u32,
    surfaces: Vec<Surface>,
    fill: Fill,
}

impl Backdrop {
    /// Connect to the compositor at socket and cover every output with the
    /// pattern. Returns once the compositor has the buffers.
    pub fn start(socket: &Path) -> Backdrop {
        let mut client = Client::connect(socket);
        let compositor = client.bind(IFACE_COMPOSITOR, 4);
        let shm = client.bind(IFACE_SHM, 1);
        let layer_shell = client.bind(IFACE_LAYER_SHELL, 1);
        let viewporter = client.bind(IFACE_VIEWPORTER, 1);
        // Version 4 is the first that sends the output's name.
        let outputs = client.bind_each(IFACE_OUTPUT, 4);
        let mut surfaces = Vec::new();
        for wl_output in outputs {
            let surface = client.new_id();
            client.request(
                compositor,
                wl_compositor::CREATE_SURFACE,
                &[Arg::NewId(surface)],
            );
            let layer_surface = client.new_id();
            client.request(
                layer_shell,
                zwlr_layer_shell_v1::GET_LAYER_SURFACE,
                &[
                    Arg::NewId(layer_surface),
                    Arg::Object(surface),
                    Arg::Object(wl_output),
                    Arg::Uint(LAYER_BACKGROUND),
                    Arg::Str("backdrop"),
                ],
            );
            // Size 0 on both axes with every edge anchored: the whole output.
            client.request(
                layer_surface,
                zwlr_layer_surface_v1::SET_ANCHOR,
                &[Arg::Uint(
                    zwlr_layer_surface_v1::ANCHOR_TOP
                        | zwlr_layer_surface_v1::ANCHOR_BOTTOM
                        | zwlr_layer_surface_v1::ANCHOR_LEFT
                        | zwlr_layer_surface_v1::ANCHOR_RIGHT,
                )],
            );
            client.request(
                layer_surface,
                zwlr_layer_surface_v1::SET_SIZE,
                &[Arg::Uint(0), Arg::Uint(0)],
            );
            client.request(
                layer_surface,
                zwlr_layer_surface_v1::SET_EXCLUSIVE_ZONE,
                &[Arg::Int(-1)],
            );
            let viewport = client.new_id();
            client.request(
                viewporter,
                wp_viewporter::GET_VIEWPORT,
                &[Arg::NewId(viewport), Arg::Object(surface)],
            );
            // The first commit carries no buffer; the compositor answers it
            // with the size to use.
            client.request(surface, wl_surface::COMMIT, &[]);
            surfaces.push(Surface {
                wl_output,
                name: String::new(),
                mode: (0, 0),
                surface,
                layer_surface,
                viewport,
                size: (0, 0),
                buffer: None,
            });
        }
        assert!(!surfaces.is_empty(), "the compositor has no outputs");
        let mut backdrop = Backdrop {
            client,
            shm,
            surfaces,
            fill: Fill::Pattern,
        };
        backdrop.settle();
        backdrop.paint();
        backdrop
    }

    /// Repaint every output in color (0xRRGGBB).
    pub fn solid(&mut self, color: u32) {
        self.fill = Fill::Solid(color);
        self.paint();
    }

    /// Follow a change of the output layout: wait until each surface is
    /// configured to its output's new logical size, then repaint.
    pub fn fit(&mut self, outputs: &[Output]) {
        let deadline = Instant::now() + CONFIGURE_DEADLINE;
        loop {
            self.settle();
            let fitted = self.surfaces.iter().all(|s| {
                outputs.iter().any(|o| {
                    o.name == s.name && (o.width, o.height) == (s.size.0 as i32, s.size.1 as i32)
                })
            });
            if fitted {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the backdrop was never configured for the outputs {outputs:?}"
            );
        }
        self.paint();
    }

    /// Paint a new buffer for every surface and commit it.
    fn paint(&mut self) {
        let fill = self.fill;
        for i in 0..self.surfaces.len() {
            let (mode, size) = (self.surfaces[i].mode, self.surfaces[i].size);
            assert!(
                mode.0 > 1 && mode.1 > 1 && size.0 > 0 && size.1 > 0,
                "the backdrop's output {} is not described",
                self.surfaces[i].name
            );
            let mut pixels = ShmFile::new(mode.0, mode.1).expect("allocate a backdrop buffer");
            let (w, h) = mode;
            for (index, pixel) in pixels.pixels_mut().iter_mut().enumerate() {
                let (x, y) = (index as u32 % w, index as u32 / w);
                *pixel = match fill {
                    Fill::Pattern => pattern(x, y, w, h),
                    Fill::Solid(color) => color,
                };
            }
            let pool = self.client.new_id();
            self.client.request_with_fd(
                self.shm,
                wl_shm::CREATE_POOL,
                &[Arg::NewId(pool), Arg::Int(pixels.size() as i32)],
                pixels.fd(),
            );
            let buffer = self.client.new_id();
            self.client.request(
                pool,
                wl_shm_pool::CREATE_BUFFER,
                &[
                    Arg::NewId(buffer),
                    Arg::Int(0),
                    Arg::Int(w as i32),
                    Arg::Int(h as i32),
                    Arg::Int(pixels.stride() as i32),
                    Arg::Uint(wl_shm::FORMAT_XRGB8888),
                ],
            );
            // The buffer keeps the pool's memory; the pool itself is done.
            self.client.request(pool, wl_shm_pool::DESTROY, &[]);

            let surface = &self.surfaces[i];
            let (id, viewport) = (surface.surface, surface.viewport);
            self.client.request(
                viewport,
                wp_viewport::SET_DESTINATION,
                &[Arg::Int(size.0 as i32), Arg::Int(size.1 as i32)],
            );
            self.client.request(
                id,
                wl_surface::ATTACH,
                &[Arg::Object(buffer), Arg::Int(0), Arg::Int(0)],
            );
            self.client.request(
                id,
                wl_surface::DAMAGE_BUFFER,
                &[
                    Arg::Int(0),
                    Arg::Int(0),
                    Arg::Int(w as i32),
                    Arg::Int(h as i32),
                ],
            );
            self.client.request(id, wl_surface::COMMIT, &[]);
            // The commit replaced the old buffer, so it may go. Its memory is
            // never written again, which keeps destroying it before the
            // compositor releases it safe.
            if let Some((old, _)) = self.surfaces[i].buffer.replace((buffer, pixels)) {
                self.client.request(old, wl_buffer::DESTROY, &[]);
            }
        }
        self.settle();
    }

    /// Read what the compositor has sent: output modes and names, and
    /// configures, which are acknowledged at once.
    fn settle(&mut self) {
        for event in self.client.roundtrip() {
            self.absorb(&event);
        }
    }

    fn absorb(&mut self, event: &Message) {
        let mut r = Reader::new(event.body());
        for surface in &mut self.surfaces {
            if event.object == surface.wl_output {
                match event.opcode {
                    wl_output::EV_MODE => {
                        let flags = r.u32().expect("mode flags");
                        let width = r.i32().expect("mode width");
                        let height = r.i32().expect("mode height");
                        if flags & wl_output::MODE_CURRENT != 0 {
                            surface.mode = (width as u32, height as u32);
                        }
                    }
                    wl_output::EV_NAME => {
                        surface.name = r.string().expect("output name").to_string();
                    }
                    _ => {}
                }
            } else if event.object == surface.layer_surface {
                match event.opcode {
                    zwlr_layer_surface_v1::EV_CONFIGURE => {
                        let serial = r.u32().expect("configure serial");
                        surface.size = (
                            r.u32().expect("configure width"),
                            r.u32().expect("configure height"),
                        );
                        self.client.request(
                            surface.layer_surface,
                            zwlr_layer_surface_v1::ACK_CONFIGURE,
                            &[Arg::Uint(serial)],
                        );
                    }
                    zwlr_layer_surface_v1::EV_CLOSED => {
                        panic!("the compositor closed the backdrop on {}", surface.name)
                    }
                    _ => {}
                }
            }
        }
    }
}
