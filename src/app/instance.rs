//! One overlay at a time, and the hotkey closing it when pressed again.
//!
//! The process showing the overlay holds a lock in the runtime dir and
//! listens on a socket beside it. A second launch finds the lock taken,
//! connects to the socket and exits. The connection carries no data:
//! arriving is the whole message, and the overlay cancels when its listener
//! turns readable. The claim lasts only while the overlay is up, so a new
//! screenshot can start while an earlier one still serves the clipboard.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use crate::platform::error::{Error, Result};

const LOCK_NAME: &str = "bnkscreenshot.lock";
const SOCKET_NAME: &str = "bnkscreenshot.sock";

pub enum Claim {
    /// This process shows the overlay.
    First(Instance),
    /// Another process holds the lock and has been asked to close.
    Second,
}

/// The overlay's hold on the lock and the socket a second launch connects
/// to. Dropping it removes the socket name, then unlocks.
pub struct Instance {
    listener: Option<UnixListener>,
    socket: PathBuf,
    // Closing the file releases the flock. Declared last so it drops after
    // the listener: a launch in between finds the lock busy and no socket,
    // and exits without effect.
    _lock: File,
}

impl Instance {
    /// The listener, readable once a second launch has connected. None when
    /// it could not be set up; the hotkey then only opens.
    pub fn close_requests(&self) -> Option<RawFd> {
        self.listener.as_ref().map(|l| l.as_raw_fd())
    }
}

impl Drop for Instance {
    #[allow(
        clippy::disallowed_methods,
        reason = "the runtime directory is local, so removing a name there cannot stall"
    )]
    fn drop(&mut self) {
        if self.listener.take().is_some() {
            let _ = fs::remove_file(&self.socket);
        }
    }
}

/// Take the lock in dir, or ask the process holding it to close.
pub fn claim_in(dir: &Path) -> Result<Claim> {
    let lock_path = dir.join(LOCK_NAME);
    let socket = dir.join(SOCKET_NAME);
    let Some(lock) = try_acquire_lock(&lock_path)? else {
        ask_to_close(&socket);
        return Ok(Claim::Second);
    };
    // An overlay that cannot listen still runs: refusing to start would leave
    // a hotkey that does nothing.
    let listener = match listen(&socket) {
        Ok(l) => Some(l),
        Err(e) => {
            crate::warn(format_args!("the hotkey cannot close this overlay: {e}"));
            None
        }
    };
    Ok(Claim::First(Instance {
        listener,
        socket,
        _lock: lock,
    }))
}

/// The lock at path, or None when another process holds it.
#[allow(
    clippy::disallowed_methods,
    reason = "the claim is taken before the first frame, in the runtime directory, which is local"
)]
fn try_acquire_lock(path: &Path) -> Result<Option<File>> {
    // std opens with O_CLOEXEC, so no child inherits the lock.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| Error::msg(format!("cannot open {}: {e}", path.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => {
            Err(Error::msg(format!("cannot lock {}: {e}", path.display())))
        }
    }
}

/// Listen at path. Only the lock holder gets here, so a socket file already
/// there was left by a process that exited, and is removed to free the name.
/// The listener never accepts: the overlay cancels on the first connection.
#[allow(
    clippy::disallowed_methods,
    reason = "the claim is taken before the first frame, in the runtime directory, which is local"
)]
fn listen(path: &Path) -> Result<UnixListener> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let listener = UnixListener::bind(path)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Connect to the open overlay's socket and hang up. A failure leaves that
/// overlay as it is and is not reported: it may still be starting.
fn ask_to_close(path: &Path) {
    let _ = UnixStream::connect(path);
}

#[cfg(test)]
mod tests {
    use crate::app::instance::*;
    use crate::dev::scratch::scratch_dir;
    use crate::platform::ffi::PollSet;

    fn asked_to_close(instance: &Instance) -> bool {
        let mut poll = PollSet::new();
        let slot = poll.add(instance.close_requests().expect("listener"));
        poll.wait(Some(std::time::Duration::ZERO)).expect("poll");
        poll.readable(slot)
    }

    /// A second launch finds the lock busy. A lock that cannot be taken at
    /// all is an error, so the hotkey never fails silently.
    #[test]
    fn the_lock_tells_another_instance_apart_from_a_failure() {
        let dir = scratch_dir("lock");
        let path = dir.join(LOCK_NAME);
        let first = try_acquire_lock(&path).expect("first");
        assert!(first.is_some());
        // flock belongs to the open file, so a second open in this process
        // contends with the first exactly as another process would.
        assert!(try_acquire_lock(&path).expect("second").is_none());
        drop(first);
        assert!(try_acquire_lock(&path).expect("third").is_some());
        assert!(try_acquire_lock(&dir.join("missing").join(LOCK_NAME)).is_err());
    }

    /// The second launch asks the open overlay to close, including after an
    /// earlier process exited and left its socket file behind.
    #[test]
    fn a_second_launch_asks_the_first_to_close() {
        let dir = scratch_dir("claim");
        let stale = UnixListener::bind(dir.join(SOCKET_NAME)).expect("stale socket");
        drop(stale);
        let Ok(Claim::First(open)) = claim_in(&dir) else {
            panic!("the claim beside a stale socket did not take the lock");
        };
        assert!(!asked_to_close(&open), "nobody has pressed the hotkey yet");
        assert!(matches!(claim_in(&dir), Ok(Claim::Second)));
        assert!(asked_to_close(&open));
    }

    /// Dropping the claim frees the lock and the name, so the next launch
    /// shows its own overlay.
    #[test]
    fn dropping_the_claim_lets_the_next_launch_take_it() {
        let dir = scratch_dir("drop");
        let Ok(Claim::First(first)) = claim_in(&dir) else {
            panic!("the first claim did not take the lock");
        };
        drop(first);
        assert!(!dir.join(SOCKET_NAME).exists());
        assert!(matches!(claim_in(&dir), Ok(Claim::First(_))));
    }
}
