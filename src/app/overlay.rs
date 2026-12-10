//! One output's overlay: a full-screen layer surface showing the frozen
//! capture 1:1 with the UI painted over it, double-buffered with damage.
//!
//! ```text
//!   session change -> Scene::build -> diff against the last committed scene
//!        damage -> stale list of both frames
//!   present (no callback outstanding, current frame not held):
//!        repaint current frame's stale rects -> frame callback, attach,
//!        damage_buffer(this change's damage), commit -> hold, swap frames
//! ```
//!
//! The first buffer is attached only after every capture is ready, so the
//! overlay never appears in a capture. Until then the surface has only had
//! its bufferless commit, which already takes the keyboard.

use crate::app::wayland::{Ids, ShmBuffer};
use crate::layout::Layout;
use crate::paint::Painter;
use crate::platform::conn::Connection;
use crate::platform::error::{Error, Result};
use crate::platform::geom::Rect;
use crate::platform::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_shm, wl_surface, wp_viewport, wp_viewporter,
    zwlr_layer_shell_v1, zwlr_layer_surface_v1 as layer,
};
use crate::platform::shm::ShmFile;
use crate::platform::wire::{Arg, Message, Reader};
use crate::render::canvas::Canvas;
use crate::render::text::Text;
use crate::scene::Scene;
use crate::session::Session;

/// The frame buffers an overlay paints in turn.
const BUFFERS: usize = 2;
/// A stale list that would grow past this collapses into its bounding rect.
const MAX_STALE: usize = 16;

/// What an overlay event changed.
pub enum Event {
    None,
    Closed,
}

struct Frame {
    shm: ShmFile,
    buffer: ShmBuffer,
    /// The compositor holds the buffer until wl_buffer.release. A held
    /// frame is never painted.
    held: bool,
}

pub struct Overlay {
    surface: u32,
    layer_surface: u32,
    viewport: Option<u32>,
    /// The logical size of the last configure; None until the first.
    logical: Option<(i32, i32)>,
    frames: Vec<Frame>,
    current: usize,
    callback: Option<u32>,
    repaint: Repaint,
}

/// The painting half of a present: the scene the compositor shows, the next
/// one being built, the damage between them, and per buffer the rects where
/// it differs from the shown scene. A buffer is repainted only there.
pub struct Repaint {
    shown: Scene,
    next: Scene,
    damage: Vec<Rect>,
    stale: [Vec<Rect>; BUFFERS],
    /// Whether a scene has been shown; until then a paint covers everything.
    has_shown: bool,
}

impl Repaint {
    pub fn new() -> Self {
        Self {
            shown: Scene::default(),
            next: Scene::default(),
            damage: Vec::new(),
            stale: std::array::from_fn(|_| Vec::with_capacity(MAX_STALE)),
            has_shown: false,
        }
    }

    /// Build the next scene and bring buffer up to it in canvas. False when
    /// nothing differs from the shown scene, and nothing is painted.
    pub fn paint(&mut self, buffer: usize, canvas: &mut Canvas, p: Present) -> bool {
        let Present {
            base,
            base_stride,
            session,
            layout,
            text,
            caret_on,
            scratch,
        } = p;
        self.next.build(session, layout, caret_on);
        self.damage.clear();
        if self.has_shown {
            self.next.diff(&self.shown, layout, &mut self.damage);
            if self.damage.is_empty() {
                return false;
            }
        } else {
            self.damage.push(layout.bounds);
        }
        for stale in &mut self.stale {
            if stale.len() + self.damage.len() > MAX_STALE {
                let all =
                    (stale.iter().chain(&self.damage)).fold(Rect::default(), |acc, r| acc.union(r));
                stale.clear();
                stale.push(all);
            } else {
                stale.extend_from_slice(&self.damage);
            }
        }
        let Some(stale) = self.stale.get_mut(buffer) else {
            return false;
        };
        Painter {
            session,
            layout,
            text,
            scratch,
        }
        .repaint(canvas, base, base_stride, &self.next.items, stale);
        stale.clear();
        true
    }

    /// This change's damage, which the commit reports.
    pub fn damage(&self) -> &[Rect] {
        &self.damage
    }

    /// The painted scene is on screen.
    pub fn shown(&mut self) {
        std::mem::swap(&mut self.shown, &mut self.next);
        self.has_shown = true;
    }

    pub fn has_shown(&self) -> bool {
        self.has_shown
    }
}

/// What a present paints from.
pub struct Present<'a> {
    /// The frozen capture and its stride in pixels.
    pub base: &'a [u32],
    pub base_stride: i32,
    pub session: &'a Session,
    pub layout: &'a Layout,
    pub text: &'a mut Text,
    pub caret_on: bool,
    pub scratch: &'a mut String,
}

/// The globals an overlay is made from.
pub struct Globals {
    pub compositor: u32,
    pub layer_shell: u32,
    pub viewporter: Option<u32>,
}

impl Overlay {
    /// Create the layer surface on output and make its bufferless first
    /// commit, which takes the keyboard at once.
    pub fn create(conn: &mut Connection, ids: &mut Ids, g: &Globals, output: u32) -> Self {
        let surface = ids.alloc();
        conn.request(
            g.compositor,
            wl_compositor::CREATE_SURFACE,
            &[Arg::NewId(surface)],
        );
        let viewport = g.viewporter.map(|viewporter| {
            let id = ids.alloc();
            conn.request(
                viewporter,
                wp_viewporter::GET_VIEWPORT,
                &[Arg::NewId(id), Arg::Object(surface)],
            );
            id
        });
        let layer_surface = ids.alloc();
        conn.request(
            g.layer_shell,
            zwlr_layer_shell_v1::GET_LAYER_SURFACE,
            &[
                Arg::NewId(layer_surface),
                Arg::Object(surface),
                Arg::Object(output),
                Arg::Uint(zwlr_layer_shell_v1::LAYER_OVERLAY),
                Arg::Str("bnkscreenshot"),
            ],
        );
        let anchors =
            layer::ANCHOR_TOP | layer::ANCHOR_BOTTOM | layer::ANCHOR_LEFT | layer::ANCHOR_RIGHT;
        conn.request(layer_surface, layer::SET_ANCHOR, &[Arg::Uint(anchors)]);
        conn.request(
            layer_surface,
            layer::SET_SIZE,
            &[Arg::Uint(0), Arg::Uint(0)],
        );
        // -1 covers the whole output, panels included.
        conn.request(layer_surface, layer::SET_EXCLUSIVE_ZONE, &[Arg::Int(-1)]);
        conn.request(
            layer_surface,
            layer::SET_KEYBOARD_INTERACTIVITY,
            &[Arg::Uint(layer::KEYBOARD_INTERACTIVITY_EXCLUSIVE)],
        );
        conn.request(surface, wl_surface::COMMIT, &[]);
        Self {
            surface,
            layer_surface,
            viewport,
            logical: None,
            frames: Vec::new(),
            current: 0,
            callback: None,
            repaint: Repaint::new(),
        }
    }

    pub fn surface(&self) -> u32 {
        self.surface
    }

    pub fn logical(&self) -> Option<(i32, i32)> {
        self.logical
    }

    /// Allocate the two frame buffers at the capture's size (width, height)
    /// and show them at the logical size, so one buffer pixel is one device
    /// pixel.
    pub fn prepare(
        &mut self,
        conn: &mut Connection,
        ids: &mut Ids,
        shm_global: u32,
        (width, height): (u32, u32),
        (lw, lh): (i32, i32),
    ) -> Result<()> {
        match self.viewport {
            Some(viewport) => conn.request(
                viewport,
                wp_viewport::SET_DESTINATION,
                &[Arg::Int(lw), Arg::Int(lh)],
            ),
            None => {
                let n = width as i32 / lw.max(1);
                if n < 1 || n * lw != width as i32 || n * lh != height as i32 {
                    return Err(Error::msg("scaled output without wp_viewporter"));
                }
                if n > 1 {
                    conn.request(self.surface, wl_surface::SET_BUFFER_SCALE, &[Arg::Int(n)]);
                }
            }
        }
        for _ in 0..BUFFERS {
            let (shm, buffer) = ShmBuffer::create(
                conn,
                ids,
                shm_global,
                width,
                height,
                wl_shm::FORMAT_XRGB8888,
            )?;
            self.frames.push(Frame {
                shm,
                buffer,
                held: false,
            });
        }
        Ok(())
    }

    /// Handle an event if it belongs to this overlay.
    pub fn handle(&mut self, conn: &mut Connection, msg: &Message) -> Result<Option<Event>> {
        let (object, opcode) = (msg.object, msg.opcode);
        let r = &mut Reader::new(msg.body());
        if object == self.layer_surface {
            return Ok(Some(match opcode {
                layer::EV_CONFIGURE => {
                    let serial = r.u32()?;
                    let (w, h) = (r.u32()? as i32, r.u32()? as i32);
                    conn.request(
                        self.layer_surface,
                        layer::ACK_CONFIGURE,
                        &[Arg::Uint(serial)],
                    );
                    // A zero size leaves the choice to the client; the
                    // viewport keeps the size it has.
                    if self.repaint.has_shown()
                        && w > 0
                        && h > 0
                        && self.logical != Some((w, h))
                        && let Some(viewport) = self.viewport
                    {
                        conn.request(
                            viewport,
                            wp_viewport::SET_DESTINATION,
                            &[Arg::Int(w), Arg::Int(h)],
                        );
                    }
                    self.logical = Some((w, h));
                    if self.repaint.has_shown() {
                        // The ack takes effect with the next commit.
                        conn.request(self.surface, wl_surface::COMMIT, &[]);
                    }
                    Event::None
                }
                layer::EV_CLOSED => Event::Closed,
                _ => Event::None,
            }));
        }
        if Some(object) == self.callback && opcode == wl_callback::EV_DONE {
            self.callback = None;
            return Ok(Some(Event::None));
        }
        if opcode == wl_buffer::EV_RELEASE
            && let Some(f) = self.frames.iter_mut().find(|f| f.buffer.id == object)
        {
            f.held = false;
            return Ok(Some(Event::None));
        }
        Ok(None)
    }

    /// Present the session if the compositor is ready for a frame. Returns
    /// whether a commit went out.
    pub fn present(&mut self, conn: &mut Connection, ids: &mut Ids, p: Present) -> bool {
        if self.callback.is_some() {
            return false;
        }
        let Some(frame) = self.frames.get_mut(self.current).filter(|f| !f.held) else {
            return false;
        };
        let (w, h) = (frame.shm.width() as i32, frame.shm.height() as i32);
        let stride = (frame.shm.stride() / 4) as i32;
        let Some(mut canvas) = Canvas::new(frame.shm.pixels_mut(), w, h, stride) else {
            return false;
        };
        if !self.repaint.paint(self.current, &mut canvas, p) {
            return false;
        }

        let callback = ids.alloc();
        conn.request(self.surface, wl_surface::FRAME, &[Arg::NewId(callback)]);
        conn.request(
            self.surface,
            wl_surface::ATTACH,
            &[Arg::Object(frame.buffer.id), Arg::Int(0), Arg::Int(0)],
        );
        for d in self.repaint.damage() {
            conn.request(
                self.surface,
                wl_surface::DAMAGE_BUFFER,
                &[Arg::Int(d.x), Arg::Int(d.y), Arg::Int(d.w), Arg::Int(d.h)],
            );
        }
        conn.request(self.surface, wl_surface::COMMIT, &[]);
        frame.held = true;
        self.callback = Some(callback);
        self.current = (self.current + 1) % self.frames.len().max(1);
        self.repaint.shown();
        true
    }

    /// Destroy the surface and its buffers. The compositor drops its hold on
    /// a held buffer with the surface, so every buffer can go at once.
    pub fn destroy(self, conn: &mut Connection) {
        conn.request(self.layer_surface, layer::DESTROY, &[]);
        if let Some(v) = self.viewport {
            conn.request(v, wp_viewport::DESTROY, &[]);
        }
        conn.request(self.surface, wl_surface::DESTROY, &[]);
        for f in self.frames {
            f.buffer.destroy(conn);
        }
    }
}
