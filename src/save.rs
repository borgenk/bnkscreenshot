//! Where the PNG goes and how it gets there.
//!
//! The directory is bnkscreenshot under the user's pictures directory, which
//! comes from XDG_PICTURES_DIR in user-dirs.dirs, or ~/Pictures. The name is
//! the local time, YYYY-MM-DD_HH-MM-SS.png, with _2, _3 and so on when taken.
//! The bytes go to a dot-prefixed temporary file in the same directory that is
//! renamed into place, so a reader never sees a partial file.
//!
//! The pictures directory can sit on storage that is slow or has stopped
//! answering, so the whole save runs on a thread of its own:
//!
//! ```text
//!  event loop                       save thread
//!  Saving::start(png) --spawn-->    read user-dirs.dirs, mkdir, write, rename
//!  (keeps serving)                  send the answer, signal the eventfd
//!  Saving::take() <----------------------+
//! ```

use std::fs;
use std::io::{ErrorKind, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::platform::error::{Error, Result};
use crate::platform::ffi;

/// A save on its own thread, and the answer it sends back: the final path or
/// why there is none.
pub struct Saving {
    answer: Receiver<std::result::Result<PathBuf, String>>,
}

impl Saving {
    /// Save png under the pictures directory of the environment's HOME and
    /// XDG_CONFIG_HOME. The thread signals events once the answer is ready.
    pub fn start(png: Arc<[u8]>, events: BorrowedFd<'_>) -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        Self::start_in(png, events, home, config_home)
    }

    fn start_in(
        png: Arc<[u8]>,
        events: BorrowedFd<'_>,
        home: Option<PathBuf>,
        config_home: Option<PathBuf>,
    ) -> Self {
        let events = match events.try_clone_to_owned() {
            Ok(fd) => fd,
            Err(e) => return Self::failed(format!("cannot start the save: {e}")),
        };
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("save".into())
            .spawn(move || {
                let saved = save_screenshot(&png, home.as_deref(), config_home.as_deref());
                let _ = tx.send(saved);
                ffi::event_signal(events.as_fd());
            });
        match spawned {
            Ok(_) => Self { answer: rx },
            Err(e) => Self::failed(format!("cannot start the save: {e}")),
        }
    }

    /// A save that failed before it began, such as when the PNG did not
    /// encode. Its answer is ready at once.
    pub fn failed(error: String) -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(Err(error));
        Self { answer: rx }
    }

    /// The answer, once the save has finished.
    pub fn take(&self) -> Option<std::result::Result<PathBuf, String>> {
        match self.answer.try_recv() {
            Ok(saved) => Some(saved),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(STOPPED.into())),
        }
    }

    /// Wait for the answer. Only the exit waits, once the overlay is gone,
    /// so a file being written is never cut short.
    #[allow(
        clippy::disallowed_methods,
        reason = "only the exit waits, once the overlay is gone"
    )]
    pub fn wait(&self) -> std::result::Result<PathBuf, String> {
        self.answer.recv().unwrap_or_else(|_| Err(STOPPED.into()))
    }
}

const STOPPED: &str = "the save stopped without an answer";

/// The save itself: the pictures directory under home, the local time for
/// the name.
fn save_screenshot(
    png: &[u8],
    home: Option<&Path>,
    config_home: Option<&Path>,
) -> std::result::Result<PathBuf, String> {
    let home = home.ok_or_else(|| "HOME is not set".to_string())?;
    let dir = pictures_dir(home, config_home).join("bnkscreenshot");
    let t = ffi::local_now().map_err(|e| e.to_string())?;
    let stamp = stamp(t.year, t.month, t.day, t.hour, t.minute, t.second);
    save_png(&dir, &stamp, png).map_err(|e| e.to_string())
}

/// The pictures directory from the environment's home and config home.
#[allow(clippy::disallowed_methods, reason = "runs on the save thread")]
fn pictures_dir(home: &Path, config_home: Option<&Path>) -> PathBuf {
    let config = config_home.map_or_else(|| home.join(".config"), Path::to_path_buf);
    fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| parse_user_dirs(&text, home))
        .unwrap_or_else(|| home.join("Pictures"))
}

/// XDG_PICTURES_DIR from the text of a user-dirs.dirs file. Values are
/// double-quoted and either absolute or start with $HOME.
fn parse_user_dirs(text: &str, home: &Path) -> Option<PathBuf> {
    for line in text.lines() {
        let line = line.trim();
        let Some(value) = line.strip_prefix("XDG_PICTURES_DIR=") else {
            continue;
        };
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        if let Some(rest) = value.strip_prefix("$HOME") {
            let rest = rest.trim_start_matches('/');
            return Some(if rest.is_empty() {
                home.to_path_buf()
            } else {
                home.join(rest)
            });
        }
        if value.starts_with('/') {
            return Some(PathBuf::from(value));
        }
        return None;
    }
    None
}

/// A file stamp from local time fields: 2026-12-06_03-12-04.
fn stamp(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
}

/// Write png as dir/stamp.png (or the first free _N variant), creating dir.
/// Returns the final path. The bytes go to a temporary file no other save
/// writes; a hard link then gives them the first free name, and fails on a
/// taken one, so two saves in the same second never take one name. Where the
/// filesystem has no hard links, a rename to the first name that looks free
/// does instead.
#[allow(clippy::disallowed_methods, reason = "runs on the save thread")]
fn save_png(dir: &Path, stamp: &str, png: &[u8]) -> Result<PathBuf> {
    fs::create_dir_all(dir)
        .map_err(|e| Error::msg(format!("cannot create {}: {e}", dir.display())))?;
    let (tmp, mut file) = create_temporary(dir, stamp)
        .map_err(|e| Error::msg(format!("cannot write in {}: {e}", dir.display())))?;
    let written = file.write_all(png);
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(Error::msg(format!("cannot write {}: {e}", tmp.display())));
    }
    claim_name(dir, stamp, &tmp).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        Error::msg(format!(
            "cannot write {}: {e}",
            numbered(dir, stamp, 1).display()
        ))
    })
}

/// A new dot-prefixed temporary file in dir, named after stamp and this
/// process, and numbered past any that exist.
#[allow(clippy::disallowed_methods, reason = "runs on the save thread")]
fn create_temporary(dir: &Path, stamp: &str) -> std::io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    for n in 0u32.. {
        let path = dir.join(format!(".{stamp}.{pid}.{n}.png.tmp"));
        match fs::File::create_new(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Give the written file tmp the first free name of stamp.png, stamp_2.png
/// and so on, and remove the temporary name.
#[allow(clippy::disallowed_methods, reason = "runs on the save thread")]
fn claim_name(dir: &Path, stamp: &str, tmp: &Path) -> std::io::Result<PathBuf> {
    for n in 1u32.. {
        let path = numbered(dir, stamp, n);
        match fs::hard_link(tmp, &path) {
            Ok(()) => {
                let _ = fs::remove_file(tmp);
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => {
                let path = free_name(dir, stamp);
                fs::rename(tmp, &path)?;
                return Ok(path);
            }
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// dir/stamp.png for n = 1, dir/stamp_n.png after.
fn numbered(dir: &Path, stamp: &str, n: u32) -> PathBuf {
    if n == 1 {
        dir.join(format!("{stamp}.png"))
    } else {
        dir.join(format!("{stamp}_{n}.png"))
    }
}

/// The first of dir/stamp.png, dir/stamp_2.png and so on that does not
/// exist.
#[allow(clippy::disallowed_methods, reason = "runs on the save thread")]
fn free_name(dir: &Path, stamp: &str) -> PathBuf {
    let mut n = 1u32;
    loop {
        let candidate = numbered(dir, stamp, n);
        if !candidate.exists() {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use std::os::fd::{AsFd, AsRawFd};
    use std::sync::Arc;
    use std::time::Duration;

    use crate::dev::test_dir::TestDir;
    use crate::platform::ffi::{self, PollSet};
    use crate::save::*;

    #[test]
    fn a_save_on_its_thread_answers_with_the_path_and_wakes_the_loop() {
        let tmp = TestDir::new("thread");
        let home = tmp.join("home");
        let events = ffi::eventfd().expect("eventfd");
        let saving = Saving::start_in(
            Arc::from(&b"png"[..]),
            events.as_fd(),
            Some(home.clone()),
            None,
        );
        let mut poll = PollSet::new();
        let slot = poll.add(events.as_raw_fd());
        poll.wait(Some(Duration::from_secs(10))).expect("poll");
        assert!(poll.readable(slot), "the save signals the event fd");
        let path = saving.take().expect("answered").expect("saved");
        assert_eq!(
            path.parent(),
            Some(home.join("Pictures/bnkscreenshot").as_path())
        );
        assert_eq!(std::fs::read(&path).expect("read the saved file"), b"png");
    }

    #[test]
    fn a_save_without_home_answers_with_the_error() {
        let events = ffi::eventfd().expect("eventfd");
        let saving = Saving::start_in(Arc::from(&b"png"[..]), events.as_fd(), None, None);
        assert_eq!(saving.wait(), Err("HOME is not set".to_string()));
    }

    #[test]
    fn user_dirs_values_resolve_against_home() {
        let home = Path::new("/home/user");
        let parse = |text: &str| parse_user_dirs(text, home);
        assert_eq!(
            parse("# comment\nXDG_PICTURES_DIR=\"$HOME/downloads\"\n"),
            Some(PathBuf::from("/home/user/downloads"))
        );
        assert_eq!(
            parse("XDG_PICTURES_DIR=\"/srv/pics\""),
            Some(PathBuf::from("/srv/pics"))
        );
        assert_eq!(
            parse("XDG_PICTURES_DIR=\"$HOME\""),
            Some(PathBuf::from("/home/user"))
        );
        assert_eq!(parse("XDG_DESKTOP_DIR=\"$HOME/Desktop\""), None);
        assert_eq!(parse("XDG_PICTURES_DIR=\"relative\""), None);
    }

    #[test]
    fn a_missing_file_or_key_falls_back_to_pictures() {
        let tmp = TestDir::new("fallback");
        let home = tmp.join("home");
        assert_eq!(pictures_dir(&home, None), home.join("Pictures"));
        let config = tmp.join("config");
        std::fs::create_dir_all(&config).expect("config dir");
        std::fs::write(config.join("user-dirs.dirs"), "XDG_MUSIC_DIR=\"$HOME/m\"\n")
            .expect("write");
        assert_eq!(pictures_dir(&home, Some(&config)), home.join("Pictures"));
        std::fs::write(
            config.join("user-dirs.dirs"),
            "XDG_PICTURES_DIR=\"$HOME/pics\"\n",
        )
        .expect("write");
        assert_eq!(pictures_dir(&home, Some(&config)), home.join("pics"));
    }

    #[test]
    fn stamps_are_zero_padded() {
        assert_eq!(stamp(2026, 1, 2, 3, 4, 5), "2026-01-02_03-04-05");
    }

    #[test]
    fn a_taken_name_gets_a_numbered_suffix() {
        let tmp = TestDir::new("collision");
        let dir = tmp.join("bnkscreenshot");
        let a = save_png(&dir, "2026-12-06_03-12-04", b"one").expect("first");
        let b = save_png(&dir, "2026-12-06_03-12-04", b"two").expect("second");
        let c = save_png(&dir, "2026-12-06_03-12-04", b"three").expect("third");
        assert_eq!(
            a.file_name().and_then(|n| n.to_str()),
            Some("2026-12-06_03-12-04.png")
        );
        assert_eq!(
            b.file_name().and_then(|n| n.to_str()),
            Some("2026-12-06_03-12-04_2.png")
        );
        assert_eq!(
            c.file_name().and_then(|n| n.to_str()),
            Some("2026-12-06_03-12-04_3.png")
        );
        assert_eq!(std::fs::read(&a).expect("read"), b"one");
        assert_eq!(std::fs::read(&c).expect("read"), b"three");
    }

    #[test]
    fn two_saves_at_once_in_the_same_second_keep_their_own_bytes() {
        let tmp = TestDir::new("together");
        let dir = tmp.join("bnkscreenshot");
        let stamp = "2026-12-06_03-12-04";
        let start = std::sync::Barrier::new(2);
        let one = vec![1u8; 1 << 20];
        let two = vec![2u8; 1 << 20];
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| {
                start.wait();
                save_png(&dir, stamp, &one)
            });
            let b = s.spawn(|| {
                start.wait();
                save_png(&dir, stamp, &two)
            });
            (a.join().expect("join"), b.join().expect("join"))
        });
        let (a, b) = (a.expect("the first save"), b.expect("the second save"));
        assert_ne!(a, b);
        assert_eq!(std::fs::read(&a).expect("read"), one);
        assert_eq!(std::fs::read(&b).expect("read"), two);
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .expect("read dir")
            .map(|e| e.expect("entry").file_name().into_string().expect("utf-8"))
            .collect();
        names.sort();
        assert_eq!(names, [format!("{stamp}.png"), format!("{stamp}_2.png")]);
    }

    #[test]
    fn the_atomic_write_leaves_no_temporary_file() {
        let tmp = TestDir::new("atomic");
        save_png(&tmp, "s", b"png").expect("save");
        let names: Vec<_> = std::fs::read_dir(&tmp)
            .expect("read dir")
            .map(|e| e.expect("entry").file_name().into_string().expect("utf-8"))
            .collect();
        assert_eq!(names, ["s.png"]);
    }

    #[test]
    fn a_read_only_directory_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TestDir::new("readonly");
        let dir = tmp.join("locked");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        // Root ignores permissions; the check is meaningless there.
        let probe = dir.join("probe");
        if std::fs::write(&probe, b"").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return;
        }
        let err = save_png(&dir, "s", b"png").expect_err("read-only");
        assert!(err.to_string().starts_with("cannot write"), "{err}");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
}
