//! The running overlay: bring-up, the event loop, Done, serving and exit.
//!
//! ```text
//!  connect -> claim the single instance -> registry -> outputs -> window data
//!    -> per output: capture session, layer surface with a bufferless commit
//!       (the keyboard is ours from here)
//!    -> every capture ready and every surface configured, within 2 s
//!    -> fonts, session, layouts, first frame on every output
//!    -> interactive loop -> Cancel (exit 1) or Done
//!  Done: export, PNG, set_selection, tear the overlay down, release the
//!        claim; for the report, start the save on its own thread
//!        -> serve until cancelled; once the save answers, the report
//!        -> wait for the save, then for serves -> 0
//! ```
//!
//! One thread runs the loop on poll(2) over the Wayland socket, the
//! single-instance listener and an eventfd the worker threads signal. Key
//! repeat and the caret blink are deadlines that set the poll timeout. The
//! loop never touches the user's files: the save runs on its own thread.

mod capture;
mod clipboard;
mod input;
mod instance;
mod output;
pub(crate) mod overlay;
mod probe;
mod wayland;
mod window_list;

use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::app::capture::{Capture, State as CaptureState};
use crate::app::clipboard::{Clipboard, SERVE_GRACE};
use crate::app::input::Input;
use crate::app::instance::{Claim, Instance};
use crate::app::output::Output;
use crate::app::overlay::{Event as OverlayEvent, Overlay, Present};
use crate::app::probe::Probe;
use crate::app::wayland::{Globals, Ids, Required};
use crate::app::window_list::WindowList;
use crate::export;
use crate::layout::{Faces, Layout};
use crate::platform::conn::{Connection, Fill};
use crate::platform::error::{Error, Result};
use crate::platform::ffi::{self, PollSet};
use crate::platform::freetype::{FontFiles, Fonts};
use crate::platform::wire::Message;
use crate::render::png;
use crate::render::text::Text;
use crate::report::{self, Saved};
use crate::save::Saving;
use crate::session::{self, Command, Finish, Outcome, Selection, Session};
use crate::theme;
use crate::windows::{self, WindowInfo};

/// How long the compositor has to deliver every capture and configure.
const BRING_UP_DEADLINE: Duration = Duration::from_secs(2);
/// Outputs whose horizontal and vertical scales differ by more than this are
/// refused.
const SCALE_TOLERANCE: f64 = 0.01;

/// How the process ends.
pub enum Exit {
    /// Copied and served: exit 0.
    Copied,
    /// Canceled before the copy: exit 1.
    Canceled,
    /// Another overlay was open and has been asked to close: exit 0.
    Toggled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunPhase {
    BringUp,
    Interactive,
    Serving,
}

/// The caret blink: on and off every half period, resting on after a
/// stretch without input.
struct Blink {
    since: Instant,
}

impl Blink {
    fn on(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.since);
        if elapsed >= Duration::from_millis(theme::BLINK_REST_MS) {
            return true;
        }
        (elapsed.as_millis() / u128::from(theme::BLINK_MS)).is_multiple_of(2)
    }

    fn next_change(&self, now: Instant) -> Option<Instant> {
        let elapsed = now.saturating_duration_since(self.since);
        let rest = Duration::from_millis(theme::BLINK_REST_MS);
        if elapsed >= rest {
            return None;
        }
        let half = u128::from(theme::BLINK_MS);
        let next = (elapsed.as_millis() / half + 1) * half;
        let next = Duration::from_millis(u64::try_from(next).unwrap_or(u64::MAX)).min(rest);
        Some(self.since + next)
    }
}

/// The report finish between the copy and its save's answer: what the
/// report needs besides the saved path.
struct PendingReport {
    saving: Saving,
    selection: Selection,
    output_name: String,
    size: (u32, u32),
}

pub(crate) struct State {
    conn: Connection,
    ids: Ids,
    globals: Globals,
    window_list: WindowList,
    pending_sync: Option<u32>,
    run_phase: RunPhase,
    outputs: Vec<Output>,
    session: Option<Session>,
    input: Input,
    clipboard: Clipboard,
    instance: Option<Instance>,
    probe: Probe,
    /// Worker threads (the paste reader, the save) signal this to wake the
    /// loop.
    events: OwnedFd,
    report: Option<PendingReport>,
    blink: Blink,
    outcome: Option<Outcome>,
    /// The compositor hung up.
    closed: bool,
    scratch: String,
    poll: PollSet,
}

/// Run the overlay from connect to exit.
pub fn run() -> Result<Exit> {
    let cannot_connect = || Error::msg("cannot connect to the Wayland display");
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty()) {
        return Err(cannot_connect());
    }
    let conn = Connection::connect().map_err(|_| cannot_connect())?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(cannot_connect)?;
    let instance = match instance::claim_in(&runtime)? {
        Claim::First(instance) => instance,
        Claim::Second => return Ok(Exit::Toggled),
    };
    let mut state = State {
        conn,
        ids: Ids::new(),
        globals: Globals::default(),
        window_list: WindowList::Idle,
        pending_sync: None,
        run_phase: RunPhase::BringUp,
        outputs: Vec::new(),
        session: None,
        input: Input::new()?,
        clipboard: Clipboard::new(),
        instance: Some(instance),
        probe: Probe::from_env(),
        events: ffi::eventfd()?,
        report: None,
        blink: Blink {
            since: Instant::now(),
        },
        outcome: None,
        closed: false,
        scratch: String::new(),
        poll: PollSet::new(),
    };
    state.bring_up()?;
    match state.interact()? {
        Outcome::Done(finish) => {
            state.done(finish)?;
            state.serve()?;
            Ok(Exit::Copied)
        }
        _ => Ok(Exit::Canceled),
    }
}

impl State {
    fn bring_up(&mut self) -> Result<()> {
        self.get_registry()?;
        let req = self.globals.require()?;
        self.create_data_device();
        // A second roundtrip collects what the bound outputs announce.
        self.roundtrip()?;
        self.outputs.retain(Output::complete);
        if self.outputs.is_empty() {
            return Err(Error::msg("no outputs"));
        }
        for o in &self.outputs {
            o.check_transform()?;
        }
        self.ask_windows();

        for o in &mut self.outputs {
            o.capture = Some(Capture::start(
                &mut self.conn,
                &mut self.ids,
                req.source_manager,
                req.capture_manager,
                o.wl_output,
            ));
        }
        let overlay_globals = overlay::Globals {
            compositor: req.compositor,
            layer_shell: req.layer_shell,
            viewporter: self.globals.viewporter,
        };
        for o in &mut self.outputs {
            o.overlay = Some(Overlay::create(
                &mut self.conn,
                &mut self.ids,
                &overlay_globals,
                o.wl_output,
            ));
        }
        // Send capture, overlay, and window-list requests before font matching
        // so the compositor processes them while fontconfig runs.
        flush(&mut self.conn, &mut self.probe)?;
        let fonts = FontFiles::resolve("sans-serif")
            .map_err(|_| Error::msg("no usable font (fontconfig sans-serif)"))?;

        let deadline = Instant::now() + BRING_UP_DEADLINE;
        let ready = self.wait_until(Some(deadline), |s| {
            s.outputs.iter().all(|o| {
                o.capture
                    .as_ref()
                    .is_some_and(|c| *c.state() == CaptureState::Ready)
                    && o.overlay.as_ref().is_some_and(|v| v.logical().is_some())
            })
        })?;
        if self.closed || self.outcome.is_some() {
            return Ok(());
        }
        if !ready {
            return Err(self.bring_up_timeout());
        }
        let windows = self.take_windows();
        self.start_session(&req, &fonts, windows.as_deref())?;
        self.run_phase = RunPhase::Interactive;
        Ok(())
    }

    fn bring_up_timeout(&self) -> Error {
        for (i, o) in self.outputs.iter().enumerate() {
            if o.capture
                .as_ref()
                .is_none_or(|c| *c.state() != CaptureState::Ready)
            {
                return Error::msg(format!(
                    "capturing {} failed: no frame within 2 s",
                    o.name(i)
                ));
            }
        }
        Error::msg("the compositor never configured the overlay")
    }

    /// Size everything from the captures: the session's outputs, the fonts
    /// at each output's device sizes, the layouts and the frame buffers.
    fn start_session(
        &mut self,
        req: &Required,
        fonts: &FontFiles,
        windows: Option<&[WindowInfo]>,
    ) -> Result<()> {
        let mut outputs = Vec::with_capacity(self.outputs.len());
        for (i, o) in self.outputs.iter_mut().enumerate() {
            let (Some(capture), Some(overlay), Some(logical)) =
                (&o.capture, &o.overlay, o.logical())
            else {
                return Err(Error::msg("an output lost its capture"));
            };
            let Some((_, w, h, _)) = capture.base() else {
                return Err(Error::msg("an output lost its capture"));
            };
            // A zero configure leaves the size to the client; the output's
            // logical size is what the surface covers then.
            let (lw, lh) = overlay
                .logical()
                .filter(|&(lw, lh)| lw > 0 && lh > 0)
                .unwrap_or((logical.w, logical.h));
            let s = f64::from(w) / f64::from(lw.max(1));
            let sy = f64::from(h) / f64::from(lh.max(1));
            if (s - sy).abs() > SCALE_TOLERANCE {
                return Err(Error::msg("non-uniform output scale"));
            }
            let (w, h) = (w as i32, h as i32);
            let faces = Faces::at(s);
            let opened = Fonts::open(fonts, &faces.all())
                .map_err(|_| Error::msg("no usable font (fontconfig sans-serif)"))?;
            o.text = Some(Text::new(opened));
            o.layout = Some(Layout::new(i, s, w, h, windows.is_some()));
            let picks = windows
                .map(|list| windows::pick_list(list, (logical.x, logical.y), s, (w, h)))
                .unwrap_or_default();
            outputs.push(session::Output {
                logical,
                width: w,
                height: h,
                s,
                windows: picks,
            });
            if let Some(overlay) = &mut o.overlay {
                overlay.prepare(
                    &mut self.conn,
                    &mut self.ids,
                    req.shm,
                    (w as u32, h as u32),
                    (lw, lh),
                )?;
            }
        }
        self.session = Some(Session::new(outputs));
        self.refresh_layouts();
        Ok(())
    }

    /// The interactive loop, until the session is done or canceled.
    fn interact(&mut self) -> Result<Outcome> {
        loop {
            self.dispatch()?;
            if let Some(text) = self.clipboard.take_paste() {
                self.blink_reset();
                self.command(Command::Pasted(text));
            }
            let now = Instant::now();
            self.fire_repeat(now);
            if self.closed {
                return Ok(Outcome::Cancel);
            }
            if let Some(outcome) = self.outcome {
                return Ok(outcome);
            }
            self.present_all(now)?;
            let wake = [self.input.next_wake(), self.blink_wake(now)]
                .into_iter()
                .flatten()
                .min();
            self.turn(wake.map(|w| w.saturating_duration_since(Instant::now())))?;
        }
    }

    /// Run commands through the session, until a finish or a cancel decides
    /// the outcome. Input that arrived behind the deciding key, in the same
    /// read or while the copy is served, changes nothing: what is copied and
    /// reported is the session as it stood at the finish.
    fn command(&mut self, cmd: Command) {
        if self.outcome.is_some() {
            return;
        }
        let motion = matches!(cmd, Command::Motion(_));
        let Some(session) = &mut self.session else {
            return;
        };
        match session.apply(cmd) {
            Outcome::Continue => {}
            Outcome::Paste => self.request_paste(),
            // A finish from the pointer while another client holds the
            // keyboard: the selection could be dropped, leaving the clipboard
            // empty and this process waiting for a cancelled that never
            // comes. The overlay stays up; once the keyboard is back, the
            // same button or Enter copies.
            Outcome::Done(_) if !self.input.may_set_selection() => {}
            outcome @ (Outcome::Done(_) | Outcome::Cancel) => {
                if self.outcome.is_none() {
                    self.outcome = Some(outcome);
                }
            }
        }
        self.refresh_layouts();
        if !motion {
            self.rehover();
        }
        self.update_cursor();
    }

    pub(crate) fn refresh_layouts(&mut self) {
        let Some(session) = &self.session else {
            return;
        };
        for o in &mut self.outputs {
            if let (Some(layout), Some(text)) = (&mut o.layout, &o.text) {
                layout.update(session, text);
            }
        }
    }

    fn blink_reset(&mut self) {
        self.blink.since = Instant::now();
    }

    fn blink_wake(&self, now: Instant) -> Option<Instant> {
        self.session.as_ref()?.field()?;
        self.blink.next_change(now)
    }

    /// Present every output that has something new to show.
    fn present_all(&mut self, now: Instant) -> Result<()> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        let caret_on = self.blink.on(now);
        for (i, o) in self.outputs.iter_mut().enumerate() {
            let (Some(overlay), Some(capture), Some(layout), Some(text)) =
                (&mut o.overlay, &o.capture, &o.layout, &mut o.text)
            else {
                continue;
            };
            let Some((base, w, h, stride)) = capture.base() else {
                continue;
            };
            let committed = overlay.present(
                &mut self.conn,
                &mut self.ids,
                Present {
                    base,
                    base_stride: stride,
                    session,
                    layout,
                    text,
                    caret_on,
                    scratch: &mut self.scratch,
                },
            );
            if !committed {
                continue;
            }
            if self.probe.enabled() {
                let name = o.name(i);
                if let Some(layout) = &o.layout {
                    self.probe.frame(&name, session, layout, (w, h));
                }
            }
            // Each frame goes out before the next output is painted.
            flush(&mut self.conn, &mut self.probe)?;
        }
        Ok(())
    }

    /// Handle every message that has arrived whole.
    fn dispatch(&mut self) -> Result<()> {
        while let Some(msg) = self.conn.next_message()? {
            self.handle(msg)?;
        }
        Ok(())
    }

    /// Dispatch and wait until pred holds or the deadline passes. Returns
    /// whether pred held.
    fn wait_until(
        &mut self,
        deadline: Option<Instant>,
        pred: impl Fn(&State) -> bool,
    ) -> Result<bool> {
        loop {
            self.dispatch()?;
            if pred(self) {
                return Ok(true);
            }
            if self.closed || self.outcome.is_some() {
                return Ok(false);
            }
            let timeout = match deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(false);
                    }
                    Some(left)
                }
                None => None,
            };
            self.turn(timeout)?;
        }
    }

    /// Send what is queued, then sleep until the compositor, the instance
    /// listener or a worker thread has something, or timeout passes.
    fn turn(&mut self, timeout: Option<Duration>) -> Result<()> {
        if !self.closed {
            flush(&mut self.conn, &mut self.probe)?;
        }
        self.poll.clear();
        let wayland = if self.closed {
            None
        } else if self.conn.has_pending_output() {
            Some(self.poll.add_writable(self.conn.fd()))
        } else {
            Some(self.poll.add(self.conn.fd()))
        };
        let listener = self
            .instance
            .as_ref()
            .and_then(Instance::close_requests)
            .map(|fd| self.poll.add(fd));
        let events = self.poll.add(self.events.as_raw_fd());
        self.poll.wait(timeout)?;
        if let Some(slot) = wayland
            && self.poll.readable(slot)
        {
            match self.conn.fill(None)? {
                Fill::Bytes(0) => self.closed = true,
                Fill::Bytes(_) | Fill::TimedOut => {}
            }
        }
        if let Some(slot) = wayland
            && self.poll.writable(slot)
        {
            flush(&mut self.conn, &mut self.probe)?;
        }
        if listener.is_some_and(|slot| self.poll.readable(slot)) && self.outcome.is_none() {
            self.outcome = Some(Outcome::Cancel);
        }
        if self.poll.readable(events) {
            ffi::event_drain(self.events.as_fd());
        }
        Ok(())
    }

    /// Handle an event for an output, its capture or its overlay.
    fn handle_output(&mut self, msg: &Message) -> Result<bool> {
        let shm = self.globals.shm.unwrap_or(0);
        for i in 0..self.outputs.len() {
            let Some(o) = self.outputs.get_mut(i) else {
                continue;
            };
            if o.handle(msg)? {
                return Ok(true);
            }
            if o.capture.as_ref().is_some_and(|c| c.owns(msg.object)) {
                let name = o.name(i);
                if let Some(capture) = &mut o.capture {
                    capture.handle(&mut self.conn, &mut self.ids, shm, msg, &name)?;
                }
                return Ok(true);
            }
            if let Some(overlay) = &mut o.overlay
                && let Some(event) = overlay.handle(&mut self.conn, msg)?
            {
                match event {
                    OverlayEvent::Closed => {
                        if self.outcome.is_none() {
                            self.outcome = Some(Outcome::Cancel);
                        }
                    }
                    OverlayEvent::None => {}
                }
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The output whose overlay surface is surface.
    fn output_of_surface(&self, surface: u32) -> Option<usize> {
        self.outputs
            .iter()
            .position(|o| o.overlay.as_ref().is_some_and(|v| v.surface() == surface))
    }

    /// Export and put the image on the clipboard, then take the overlay down.
    /// For Finish::Report the text types are offered too and the save starts
    /// on its own thread; the report follows once the save answers. The image
    /// alone has nothing to copy without its PNG, so a failed encode is an
    /// error there; the report still goes out without one.
    fn done(&mut self, finish: Finish) -> Result<()> {
        let Some(session) = &self.session else {
            return Err(Error::msg("done without a session"));
        };
        let selection = session
            .selection()
            .cloned()
            .ok_or_else(|| Error::msg("done without a selection"))?;
        let i = selection.output;
        let o = self
            .outputs
            .get_mut(i)
            .ok_or_else(|| Error::msg("the selection's output is gone"))?;
        let name = o.name(i);
        let (Some(capture), Some(layout), Some(text)) = (&o.capture, &o.layout, &mut o.text) else {
            return Err(Error::msg("the selection's output is gone"));
        };
        let (base, _, _, stride) = capture
            .base()
            .ok_or_else(|| Error::msg("the selection's output has no capture"))?;
        let image = export::export(session, layout, text, base, stride)
            .ok_or_else(|| Error::msg("the selection is empty"))?;
        let size = (image.width, image.height);
        let encoded =
            png::encode_rgb(&image.pixels, image.width, image.height).map(Arc::<[u8]>::from);
        match finish {
            Finish::Image => {
                let png =
                    encoded.map_err(|e| Error::msg(format!("cannot encode the image: {e}")))?;
                self.set_clipboard(finish, Some(png));
                self.teardown();
                self.probe.done(finish, None, size.0, size.1);
                flush(&mut self.conn, &mut self.probe)
            }
            Finish::Report => {
                self.set_clipboard(finish, encoded.as_ref().ok().cloned());
                self.teardown();
                // The save starts once the copy is on its way, so a failed
                // connection ends the run before any file is begun.
                flush(&mut self.conn, &mut self.probe)?;
                let saving = match encoded {
                    Ok(png) => Saving::start(png, self.events.as_fd()),
                    Err(e) => Saving::failed(e.to_string()),
                };
                self.report = Some(PendingReport {
                    saving,
                    selection,
                    output_name: name,
                    size,
                });
                Ok(())
            }
        }
    }

    /// Finish the report once its save has answered.
    fn take_save(&mut self) {
        let Some(saved) = self.report.as_ref().and_then(|r| r.saving.take()) else {
            return;
        };
        if let Some(pending) = self.report.take() {
            self.finish_report(pending, saved);
        }
    }

    /// Build the report around the save's answer, serve it to the sends
    /// waiting for it, and print the done line.
    fn finish_report(
        &mut self,
        pending: PendingReport,
        saved: std::result::Result<PathBuf, String>,
    ) {
        if let Err(e) = &saved {
            crate::warn(format_args!("the screenshot was not saved: {e}"));
        }
        let (annotations, drawings) = self
            .session
            .as_ref()
            .map_or((&[][..], &[][..]), |s| (s.annotations(), s.drawings()));
        let report = report::report(
            &match &saved {
                Ok(path) => Saved::Path(path),
                Err(e) => Saved::Failed(e),
            },
            &pending.selection,
            &pending.output_name,
            annotations,
            drawings,
        );
        self.provide_report(&report);
        let (width, height) = pending.size;
        self.probe
            .done(Finish::Report, saved.ok().as_deref(), width, height);
    }

    /// Destroy every overlay surface and free the frozen captures, then
    /// release the single-instance claim so a new screenshot can start.
    fn teardown(&mut self) {
        self.input.stop_repeat();
        for o in &mut self.outputs {
            if let Some(overlay) = o.overlay.take() {
                overlay.destroy(&mut self.conn);
            }
            if let Some(capture) = &mut o.capture {
                capture.release();
            }
            o.layout = None;
            o.text = None;
        }
        self.instance = None;
        self.run_phase = RunPhase::Serving;
    }

    /// Serve the clipboard until another client takes it or the compositor
    /// goes away, then let the save and running serves finish. The process
    /// never exits with a send unanswered while a serve can still finish,
    /// nor while the file is being written.
    fn serve(&mut self) -> Result<()> {
        let served = self.serve_until_replaced();
        // Also after an error: the save completes, the sends parked for the
        // report get it, and a reader mid-write still gets its bytes. The
        // overlay is gone, so this wait shows nothing on screen.
        if let Some(pending) = self.report.take() {
            let saved = pending.saving.wait();
            self.finish_report(pending, saved);
        }
        // The done line is held until a flush, and the last pass may have
        // queued it just before cancelled ended the loop.
        if !self.closed {
            let _ = flush(&mut self.conn, &mut self.probe);
        }
        self.clipboard.wait_for_serves(SERVE_GRACE);
        served
    }

    fn serve_until_replaced(&mut self) -> Result<()> {
        while !self.clipboard.cancelled() && !self.closed {
            self.dispatch()?;
            self.take_save();
            if self.clipboard.cancelled() || self.closed {
                break;
            }
            self.turn(None)?;
        }
        Ok(())
    }
}

/// Write what is queued for the compositor. Once all of it is out, the probe
/// lines that report it are printed.
fn flush(conn: &mut Connection, probe: &mut Probe) -> Result<()> {
    conn.flush()?;
    if !conn.has_pending_output() {
        probe.sent();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    use crate::app::*;
    use crate::theme;

    /// A state talking to a peer that reads nothing and answers nothing.
    fn silent_compositor() -> (State, UnixStream) {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let state = State {
            conn: Connection::over(ours),
            ids: Ids::new(),
            globals: Globals::default(),
            window_list: WindowList::Idle,
            pending_sync: None,
            run_phase: RunPhase::BringUp,
            outputs: Vec::new(),
            session: None,
            input: Input::new().expect("xkb"),
            clipboard: Clipboard::new(),
            instance: None,
            probe: Probe::from_env(),
            events: ffi::eventfd().expect("eventfd"),
            report: None,
            blink: Blink {
                since: Instant::now(),
            },
            outcome: None,
            closed: false,
            scratch: String::new(),
            poll: PollSet::new(),
        };
        (state, theirs)
    }

    /// A compositor that never delivers the capture fails bring-up at the
    /// deadline, naming the output, rather than hanging with the keyboard
    /// grabbed.
    #[test]
    fn bring_up_gives_up_on_a_capture_that_never_arrives() {
        let (mut state, _peer) = silent_compositor();
        let mut output = Output::new(9, 10);
        output.capture = Some(Capture::start(&mut state.conn, &mut state.ids, 11, 12, 10));
        state.outputs.push(output);
        let start = Instant::now();
        let deadline = start + Duration::from_millis(100);
        let ready = state
            .wait_until(Some(deadline), |s| {
                s.outputs.iter().all(|o| {
                    o.capture
                        .as_ref()
                        .is_some_and(|c| *c.state() == CaptureState::Ready)
                })
            })
            .expect("no error");
        assert!(!ready);
        let waited = start.elapsed();
        assert!(
            waited >= Duration::from_millis(100) && waited < Duration::from_secs(2),
            "{waited:?}"
        );
        assert_eq!(
            state.bring_up_timeout().to_string(),
            "capturing output-1 failed: no frame within 2 s"
        );
    }

    /// The list request goes out, the answer is kept whole and in the
    /// compositor's order once done arrives, and the object is destroyed.
    #[test]
    fn the_window_list_answer_is_kept_in_order_and_ends_at_done() {
        use std::io::{Read, Write};

        use crate::platform::geom::Rect;
        use crate::platform::protocol::bnkscreenshot_window_list_v1 as list;
        use crate::platform::wire::{Arg, encode};
        use crate::session::WindowRef;

        let (mut state, mut peer) = silent_compositor();
        let object = 20;
        state.globals.window_list = Some(object);
        state.ask_windows();

        let mut events = Vec::new();
        for (x, app_id, title) in [(0, "top", "Top"), (100, "", "")] {
            let args = [
                Arg::Int(x),
                Arg::Int(0),
                Arg::Int(50),
                Arg::Int(40),
                Arg::Str(app_id),
                Arg::Str(title),
            ];
            encode(&mut events, object, list::EV_WINDOW, &args).expect("encode");
        }
        encode(&mut events, object, list::EV_DONE, &[]).expect("encode");
        peer.write_all(&events).expect("write the answer");

        let deadline = Instant::now() + Duration::from_secs(2);
        let answered = state
            .wait_until(Some(deadline), |s| s.globals.window_list.is_none())
            .expect("no error");
        assert!(answered);
        let windows = state.take_windows().expect("a whole answer");
        assert_eq!(
            windows,
            [
                WindowInfo {
                    rect: Rect::new(0, 0, 50, 40),
                    window: WindowRef {
                        app_id: "top".into(),
                        title: Some("Top".into()),
                    },
                },
                WindowInfo {
                    rect: Rect::new(100, 0, 50, 40),
                    window: WindowRef {
                        app_id: "unknown".into(),
                        title: None,
                    },
                },
            ]
        );
        assert_eq!(state.take_windows(), None, "the answer is taken once");

        state.conn.flush().expect("flush");
        peer.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("a read timeout");
        let mut sent = [0u8; 16];
        peer.read_exact(&mut sent)
            .expect("the list and destroy requests");
        let words: Vec<u32> = sent
            .as_chunks::<4>()
            .0
            .iter()
            .map(|w| u32::from_ne_bytes(*w))
            .collect();
        let header = |opcode: u16| (8 << 16) | u32::from(opcode);
        assert_eq!(
            words,
            [object, header(list::LIST), object, header(list::DESTROY)]
        );
    }

    /// A compositor that hangs up ends the wait at once.
    #[test]
    fn a_closed_connection_ends_the_wait() {
        let (mut state, peer) = silent_compositor();
        drop(peer);
        let start = Instant::now();
        let ready = state
            .wait_until(Some(start + Duration::from_secs(5)), |_| false)
            .expect("no error");
        assert!(!ready && state.closed);
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_caret_blinks_then_rests_on() {
        let start = Instant::now();
        let blink = Blink { since: start };
        let half = Duration::from_millis(theme::BLINK_MS);
        assert!(blink.on(start));
        assert!(!blink.on(start + half));
        assert!(blink.on(start + half * 2));
        assert_eq!(blink.next_change(start), Some(start + half));
        assert_eq!(
            blink.next_change(start + half + Duration::from_millis(1)),
            Some(start + half * 2)
        );
        let rest = start + Duration::from_millis(theme::BLINK_REST_MS);
        assert!(blink.on(rest));
        assert_eq!(blink.next_change(rest), None);
    }
}
