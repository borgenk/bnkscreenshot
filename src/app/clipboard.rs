//! The clipboard: the data source that carries the report and the PNG, the
//! threads that serve it, and the paste reader for the comment field.
//!
//! ```text
//!  Done: create_data_source -> offer each type -> set_selection (overlay focused)
//!  send(mime, fd) -> serving thread: blocking write_all, close, probe line
//!  cancelled -> no new serves; wait for running ones (5 s) -> exit 0
//! ```
//!
//! Every send takes its fd from the connection, even after cancelled or for
//! an unknown type, so later fd-carrying events get their own fds. The source
//! stays known after cancelled for the sends already on their way.

use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::app::State;
use crate::platform::error::Result;
use crate::platform::ffi::{self, PollSet};
use crate::platform::protocol::{
    wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source,
};
use crate::platform::wire::{Arg, Message, Reader};

const MIME_TEXT_UTF8: &str = "text/plain;charset=utf-8";
const MIME_TEXT: &str = "text/plain";
const MIME_UTF8_STRING: &str = "UTF8_STRING";
const MIME_PNG: &str = "image/png";

/// At most this many sends are served at once; more are closed unanswered.
const MAX_SERVES: usize = 16;
/// How long the exit waits for running serves.
pub const SERVE_GRACE: Duration = Duration::from_secs(5);

/// Paste limits: the field holds 280 chars, so more is never needed, and a
/// slow source cannot hold the reader long.
const PASTE_MAX: usize = 4096;
const PASTE_IDLE: Duration = Duration::from_secs(1);
const PASTE_TOTAL: Duration = Duration::from_secs(2);

/// A wl_data_offer the compositor announced, with its types so far.
struct Offer {
    id: u32,
    mimes: Vec<String>,
}

struct Source {
    id: u32,
    offers: Vec<(&'static str, Arc<[u8]>)>,
}

/// How many serving threads run, and a way to wait for none.
#[derive(Default)]
struct Serves {
    running: Mutex<usize>,
    idle: Condvar,
}

pub struct Clipboard {
    device: Option<u32>,
    /// Offers announced by data_offer, until a selection names one.
    offers: Vec<Offer>,
    selection: Option<Offer>,
    source: Option<Source>,
    cancelled: bool,
    serves: Arc<Serves>,
    paste: Option<Receiver<String>>,
}

impl Clipboard {
    pub fn new() -> Self {
        Self {
            device: None,
            offers: Vec::new(),
            selection: None,
            source: None,
            cancelled: false,
            serves: Arc::default(),
            paste: None,
        }
    }

    /// Whether another client has taken the selection from this source.
    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    /// Wait up to grace for every serving thread to finish.
    pub fn wait_for_serves(&self, grace: Duration) {
        let deadline = Instant::now() + grace;
        let Ok(mut running) = self.serves.running.lock() else {
            return;
        };
        while *running > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            match self.serves.idle.wait_timeout(running, left) {
                Ok((guard, _)) => running = guard,
                Err(_) => return,
            }
        }
    }

    /// The pasted text, once the reader thread has it.
    pub fn take_paste(&mut self) -> Option<String> {
        let text = self.paste.as_ref()?.try_recv().ok()?;
        self.paste = None;
        Some(text)
    }
}

impl State {
    /// Create the data device once the seat and the manager are bound.
    pub(crate) fn create_data_device(&mut self) {
        let (Some(manager), Some((seat, _))) =
            (self.globals.data_device_manager, self.globals.seat)
        else {
            return;
        };
        if self.clipboard.device.is_some() {
            return;
        }
        let id = self.ids.alloc();
        self.conn.request(
            manager,
            wl_data_device_manager::GET_DATA_DEVICE,
            &[Arg::NewId(id), Arg::Object(seat)],
        );
        self.clipboard.device = Some(id);
    }

    /// Put the report, as every text type, and the PNG on the clipboard,
    /// offering only what is given. The overlay must still hold keyboard
    /// focus, or the compositor drops the request. The finish calls this once,
    /// so a run has one source.
    pub(crate) fn set_clipboard(&mut self, report: Option<&str>, png: Option<Vec<u8>>) {
        let (Some(manager), Some(device)) =
            (self.globals.data_device_manager, self.clipboard.device)
        else {
            return;
        };
        let id = self.ids.alloc();
        self.conn.request(
            manager,
            wl_data_device_manager::CREATE_DATA_SOURCE,
            &[Arg::NewId(id)],
        );
        let mut offers = Vec::with_capacity(4);
        if let Some(report) = report {
            let text: Arc<[u8]> = Arc::from(report.as_bytes());
            offers.push((MIME_TEXT_UTF8, text.clone()));
            offers.push((MIME_TEXT, text.clone()));
            offers.push((MIME_UTF8_STRING, text));
        }
        if let Some(png) = png {
            offers.push((MIME_PNG, Arc::from(png)));
        }
        for (mime, _) in &offers {
            self.conn
                .request(id, wl_data_source::OFFER, &[Arg::Str(mime)]);
        }
        self.conn.request(
            device,
            wl_data_device::SET_SELECTION,
            &[Arg::Object(id), Arg::Uint(self.input.serial)],
        );
        self.clipboard.source = Some(Source { id, offers });
    }

    /// Ask the current selection for its text. The reader thread sends the
    /// text back through the event fd; nothing blocks the loop.
    pub(crate) fn request_paste(&mut self) {
        let Some(offer) = &self.clipboard.selection else {
            return;
        };
        let Some(mime) = [MIME_TEXT_UTF8, MIME_TEXT]
            .into_iter()
            .find(|m| offer.mimes.iter().any(|o| o == m))
        else {
            return;
        };
        let Ok((read, write)) = std::io::pipe() else {
            return;
        };
        if self
            .conn
            .request_with_fd(
                offer.id,
                wl_data_offer::RECEIVE,
                &[Arg::Str(mime)],
                write.as_fd(),
            )
            .is_err()
        {
            return;
        }
        // The queue keeps its own copy; ours closes here, so the reader sees
        // end of file once the source closes its end.
        drop(write);
        let (tx, rx) = mpsc::channel();
        let Ok(events) = self.events.try_clone() else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("clipboard-paste".into())
            .spawn(move || read_paste(read.into(), tx, events));
        if spawned.is_ok() {
            self.clipboard.paste = Some(rx);
        }
    }

    /// Handle a data device, data offer or data source event.
    pub(crate) fn handle_clipboard(&mut self, msg: &Message) -> Result<bool> {
        let r = &mut Reader::new(msg.body());
        let cb = &mut self.clipboard;
        if Some(msg.object) == cb.device {
            match msg.opcode {
                wl_data_device::EV_DATA_OFFER => cb.offers.push(Offer {
                    id: r.u32()?,
                    mimes: Vec::new(),
                }),
                wl_data_device::EV_SELECTION => {
                    let id = r.u32()?;
                    let named = cb
                        .offers
                        .iter()
                        .position(|o| o.id == id)
                        .map(|i| cb.offers.swap_remove(i));
                    // Offers the selection did not name were drag offers or
                    // stale; they are never used.
                    for o in cb.offers.drain(..) {
                        self.conn.request(o.id, wl_data_offer::DESTROY, &[]);
                    }
                    if let Some(old) = std::mem::replace(&mut cb.selection, named) {
                        self.conn.request(old.id, wl_data_offer::DESTROY, &[]);
                    }
                }
                _ => {}
            }
            return Ok(true);
        }
        let offer = cb
            .offers
            .iter_mut()
            .chain(cb.selection.as_mut())
            .find(|o| o.id == msg.object);
        if let Some(o) = offer {
            if msg.opcode == wl_data_offer::EV_OFFER {
                o.mimes.push(r.string()?.to_string());
            }
            return Ok(true);
        }
        if cb.source.as_ref().is_none_or(|s| s.id != msg.object) {
            return Ok(false);
        }
        match msg.opcode {
            wl_data_source::EV_SEND => {
                let mime = r.string()?;
                let fd = self.conn.take_fd();
                self.answer_send(mime, fd);
            }
            wl_data_source::EV_CANCELLED if !cb.cancelled => {
                cb.cancelled = true;
                self.conn.request(msg.object, wl_data_source::DESTROY, &[]);
            }
            _ => {}
        }
        Ok(true)
    }

    /// Answer a send on its own thread. Unknown types, sends after cancelled
    /// and sends past MAX_SERVES get their fd closed unanswered.
    fn answer_send(&mut self, mime: &str, fd: Option<OwnedFd>) {
        let Some(fd) = fd else {
            return;
        };
        if self.clipboard.cancelled {
            return;
        }
        let Some(bytes) = self
            .clipboard
            .source
            .as_ref()
            .and_then(|s| s.offers.iter().find(|(m, _)| *m == mime))
            .map(|(_, b)| b.clone())
        else {
            return;
        };
        let serves = self.clipboard.serves.clone();
        {
            let Ok(mut running) = serves.running.lock() else {
                return;
            };
            if *running >= MAX_SERVES {
                return;
            }
            *running += 1;
        }
        let probe = self.probe.enabled();
        let mime = mime.to_string();
        let worker = serves.clone();
        let spawned = std::thread::Builder::new()
            .name("clipboard-serve".into())
            .spawn(move || {
                // Rust ignores SIGPIPE, so a reader that hung up is an EPIPE
                // error here, and the write stops.
                let written = ffi::write_all(fd.as_fd(), &bytes).is_ok();
                drop(fd);
                if written {
                    crate::app::probe::served(probe, &mime, bytes.len());
                }
                finish_serve(&worker);
            });
        if spawned.is_err() {
            finish_serve(&serves);
        }
    }
}

fn finish_serve(serves: &Serves) {
    if let Ok(mut running) = serves.running.lock() {
        *running = running.saturating_sub(1);
        serves.idle.notify_all();
    }
}

/// Read the paste pipe within the limits, then hand the text over and wake
/// the loop. Invalid UTF-8 is replaced, and a cut at PASTE_MAX may split a
/// character, which is replaced too.
fn read_paste(read: OwnedFd, tx: Sender<String>, events: OwnedFd) {
    let mut bytes = Vec::with_capacity(PASTE_MAX);
    let start = Instant::now();
    if ffi::set_nonblocking(read.as_fd()).is_ok() {
        let mut poll = PollSet::new();
        let mut buf = [0u8; 1024];
        while bytes.len() < PASTE_MAX {
            let left = PASTE_TOTAL.saturating_sub(start.elapsed());
            if left.is_zero() {
                break;
            }
            poll.clear();
            let slot = poll.add(read.as_raw_fd());
            if poll.wait(Some(left.min(PASTE_IDLE))).is_err() || !poll.readable(slot) {
                break;
            }
            match ffi::read_once(read.as_fd(), &mut buf) {
                Ok(Some(0)) | Err(_) => break,
                Ok(Some(n)) => {
                    let room = PASTE_MAX - bytes.len();
                    bytes.extend_from_slice(buf.get(..n.min(room)).unwrap_or_default());
                }
                Ok(None) => {}
            }
        }
    }
    let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
    ffi::event_signal(events.as_fd());
}
