//! One output's frozen image through ext-image-copy-capture-v1.
//!
//! ```text
//!  create_source(output) -> create_session(source, options 0)
//!        buffer_size, shm_format..., done      (Constraints)
//!  ShmFile + pool + buffer -> create_frame -> attach_buffer -> damage -> capture
//!        transform, damage, presentation_time, ready | failed
//!  ready: destroy frame, session, source, buffer and pool; keep the mapping
//! ```
//!
//! The capture is cursor-free (options 0) and is taken before any overlay
//! buffer is attached, so it never contains the overlay.

use crate::app::wayland::{Ids, ShmBuffer};
use crate::platform::conn::Connection;
use crate::platform::error::{Error, Result};
use crate::platform::protocol::{
    ext_image_capture_source_v1, ext_image_copy_capture_frame_v1 as frame,
    ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1 as session,
    ext_output_image_capture_source_manager_v1, wl_output, wl_shm,
};
use crate::platform::shm::ShmFile;
use crate::platform::wire::{Arg, Message, Reader};

/// What a session announced about the buffers it accepts, up to done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Constraints {
    size: Option<(u32, u32)>,
    xrgb: bool,
    argb: bool,
}

impl Constraints {
    pub fn on_size(&mut self, width: u32, height: u32) {
        self.size = Some((width, height));
    }

    pub fn on_format(&mut self, format: u32) {
        match format {
            wl_shm::FORMAT_XRGB8888 => self.xrgb = true,
            wl_shm::FORMAT_ARGB8888 => self.argb = true,
            _ => {}
        }
    }

    /// The buffer to allocate: its size and shm format. XRGB is preferred;
    /// ARGB works too, as its alpha is ignored.
    pub fn buffer(&self) -> std::result::Result<(u32, u32, u32), Unusable> {
        let (w, h) = self
            .size
            .filter(|&(w, h)| w > 0 && h > 0)
            .ok_or(Unusable::NoSize)?;
        let format = if self.xrgb {
            wl_shm::FORMAT_XRGB8888
        } else if self.argb {
            wl_shm::FORMAT_ARGB8888
        } else {
            return Err(Unusable::NoFormat);
        };
        Ok((w, h, format))
    }
}

/// Why a session's constraints allow no buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    NoSize,
    NoFormat,
}

#[derive(Debug, PartialEq, Eq)]
pub enum State {
    Negotiating,
    Capturing,
    Ready,
}

/// Object ids that exist only until the capture is ready.
struct Live {
    source: u32,
    session: u32,
    frame: Option<u32>,
    buffer: Option<ShmBuffer>,
}

pub struct Capture {
    state: State,
    constraints: Constraints,
    live: Option<Live>,
    /// The frozen base: the capture buffer exactly as the compositor wrote
    /// it. Never written after ready, and kept until the overlay closes. The
    /// mapping outlives its pool and buffer.
    shm: Option<ShmFile>,
}

impl Capture {
    /// Ask for one frame of the output. ids allocates new object ids.
    pub fn start(
        conn: &mut Connection,
        ids: &mut Ids,
        source_manager: u32,
        capture_manager: u32,
        output: u32,
    ) -> Self {
        let source = ids.alloc();
        conn.request(
            source_manager,
            ext_output_image_capture_source_manager_v1::CREATE_SOURCE,
            &[Arg::NewId(source), Arg::Object(output)],
        );
        let session = ids.alloc();
        conn.request(
            capture_manager,
            ext_image_copy_capture_manager_v1::CREATE_SESSION,
            &[Arg::NewId(session), Arg::Object(source), Arg::Uint(0)],
        );
        Self {
            state: State::Negotiating,
            constraints: Constraints::default(),
            live: Some(Live {
                source,
                session,
                frame: None,
                buffer: None,
            }),
            shm: None,
        }
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// The frozen pixels and their stride in pixels, once ready.
    pub fn base(&self) -> Option<(&[u32], u32, u32, i32)> {
        if self.state != State::Ready {
            return None;
        }
        let shm = self.shm.as_ref()?;
        Some((
            shm.pixels(),
            shm.width(),
            shm.height(),
            (shm.stride() / 4) as i32,
        ))
    }

    /// Whether object is one of this capture's live objects.
    pub fn owns(&self, object: u32) -> bool {
        self.live
            .as_ref()
            .is_some_and(|l| l.session == object || l.frame == Some(object))
    }

    /// Release the frozen pixels.
    pub fn release(&mut self) {
        self.shm = None;
    }

    /// Handle an event if it belongs to this capture. Returns Ok(true) when
    /// it did. Errors are the startup failures for the output named name.
    pub fn handle(
        &mut self,
        conn: &mut Connection,
        ids: &mut Ids,
        shm_global: u32,
        msg: &Message,
        name: &str,
    ) -> Result<bool> {
        let (object, opcode) = (msg.object, msg.opcode);
        let r = &mut Reader::new(msg.body());
        let Some(live) = &self.live else {
            return Ok(false);
        };
        let failed = |reason: &str| Error::msg(format!("capturing {name} failed: {reason}"));
        if object == live.session {
            match opcode {
                session::EV_BUFFER_SIZE => {
                    let (w, h) = (r.u32()?, r.u32()?);
                    self.constraints.on_size(w, h);
                }
                session::EV_SHM_FORMAT => self.constraints.on_format(r.u32()?),
                session::EV_DONE => {
                    let (w, h, format) = match self.constraints.buffer() {
                        Ok(b) => b,
                        Err(Unusable::NoSize) => return Err(failed("no buffer size")),
                        Err(Unusable::NoFormat) => {
                            return Err(Error::msg("no supported capture format"));
                        }
                    };
                    let current = self.shm.as_ref().map(|s| (s.width(), s.height()));
                    if current != Some((w, h)) {
                        self.capture(conn, ids, shm_global, w, h, format)?;
                    }
                }
                session::EV_STOPPED => return Err(failed("stopped")),
                _ => {}
            }
            return Ok(true);
        }
        if Some(object) == live.frame {
            match opcode {
                frame::EV_TRANSFORM => {
                    if r.u32()? != wl_output::TRANSFORM_NORMAL {
                        return Err(Error::msg("rotated outputs are not supported"));
                    }
                }
                frame::EV_READY => self.finish(conn),
                frame::EV_FAILED => {
                    let reason = match r.u32()? {
                        frame::FAILURE_REASON_BUFFER_CONSTRAINTS => "buffer constraints",
                        frame::FAILURE_REASON_STOPPED => "stopped",
                        _ => "unknown",
                    };
                    return Err(failed(reason));
                }
                _ => {}
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// Allocate a buffer of the announced size and capture into it. A later
    /// done with a new size lands here again and replaces the first try.
    fn capture(
        &mut self,
        conn: &mut Connection,
        ids: &mut Ids,
        shm_global: u32,
        w: u32,
        h: u32,
        format: u32,
    ) -> Result<()> {
        let Some(live) = &mut self.live else {
            return Ok(());
        };
        destroy_buffers(conn, live);
        let (shm, buffer) = ShmBuffer::create(conn, ids, shm_global, w, h, format)?;
        let frame_id = ids.alloc();
        conn.request(live.session, session::CREATE_FRAME, &[Arg::NewId(frame_id)]);
        conn.request(frame_id, frame::ATTACH_BUFFER, &[Arg::Object(buffer.id)]);
        conn.request(
            frame_id,
            frame::DAMAGE_BUFFER,
            &[
                Arg::Int(0),
                Arg::Int(0),
                Arg::Int(w as i32),
                Arg::Int(h as i32),
            ],
        );
        conn.request(frame_id, frame::CAPTURE, &[]);
        live.frame = Some(frame_id);
        live.buffer = Some(buffer);
        self.shm = Some(shm);
        self.state = State::Capturing;
        Ok(())
    }

    fn finish(&mut self, conn: &mut Connection) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        destroy_buffers(conn, &mut live);
        conn.request(live.session, session::DESTROY, &[]);
        conn.request(live.source, ext_image_capture_source_v1::DESTROY, &[]);
        self.state = State::Ready;
    }
}

/// Destroy the frame, the wl_buffer and the pool, leaving the mapping.
fn destroy_buffers(conn: &mut Connection, live: &mut Live) {
    if let Some(f) = live.frame.take() {
        conn.request(f, frame::DESTROY, &[]);
    }
    if let Some(b) = live.buffer.take() {
        b.destroy(conn);
    }
}

#[cfg(test)]
mod tests {
    use crate::app::capture::*;

    #[test]
    fn xrgb_is_preferred_and_argb_is_the_fallback() {
        let mut c = Constraints::default();
        c.on_size(1280, 720);
        c.on_format(wl_shm::FORMAT_ARGB8888);
        assert_eq!(
            c.buffer().expect("argb"),
            (1280, 720, wl_shm::FORMAT_ARGB8888)
        );
        c.on_format(wl_shm::FORMAT_XRGB8888);
        assert_eq!(
            c.buffer().expect("xrgb"),
            (1280, 720, wl_shm::FORMAT_XRGB8888)
        );
    }

    #[test]
    fn a_session_without_a_usable_format_or_size_is_refused() {
        let mut c = Constraints::default();
        c.on_size(1280, 720);
        c.on_format(0x3432_5241);
        assert_eq!(c.buffer(), Err(Unusable::NoFormat));
        let mut c = Constraints::default();
        c.on_format(wl_shm::FORMAT_XRGB8888);
        assert_eq!(c.buffer(), Err(Unusable::NoSize));
        c.on_size(0, 720);
        assert_eq!(c.buffer(), Err(Unusable::NoSize), "an empty size");
    }

    #[test]
    fn a_later_size_replaces_the_first() {
        let mut c = Constraints::default();
        c.on_size(1280, 720);
        c.on_format(wl_shm::FORMAT_XRGB8888);
        c.on_size(2400, 1200);
        assert_eq!(c.buffer().expect("size").0, 2400);
    }
}
