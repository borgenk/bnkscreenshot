//! Where the PNG goes and how it gets there.
//!
//! The directory is bnkscreenshot under the user's pictures directory, which
//! comes from XDG_PICTURES_DIR in user-dirs.dirs, or ~/Pictures. The name is
//! the local time, YYYY-MM-DD_HH-MM-SS.png, with _2, _3 and so on when taken.
//! The bytes go to a dot-prefixed temporary file in the same directory that is
//! renamed into place, so a reader never sees a partial file.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::platform::error::{Error, Result};

/// The pictures directory from the environment's home and config home.
pub fn pictures_dir(home: &Path, config_home: Option<&Path>) -> PathBuf {
    let config = config_home.map_or_else(|| home.join(".config"), Path::to_path_buf);
    fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| parse_user_dirs(&text, home))
        .unwrap_or_else(|| home.join("Pictures"))
}

/// XDG_PICTURES_DIR from the text of a user-dirs.dirs file. Values are
/// double-quoted and either absolute or start with $HOME.
pub fn parse_user_dirs(text: &str, home: &Path) -> Option<PathBuf> {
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
pub fn stamp(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> String {
    format!("{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
}

/// Write png as dir/stamp.png (or the first free _N variant), creating dir.
/// Returns the final path.
pub fn save_png(dir: &Path, stamp: &str, png: &[u8]) -> Result<PathBuf> {
    fs::create_dir_all(dir)
        .map_err(|e| Error::msg(format!("cannot create {}: {e}", dir.display())))?;
    let tmp = dir.join(format!(".{stamp}.png.tmp"));
    let written =
        fs::File::create(&tmp).and_then(|mut f| f.write_all(png).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(Error::msg(format!("cannot write {}: {e}", tmp.display())));
    }
    let path = free_name(dir, stamp);
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(Error::msg(format!("cannot write {}: {e}", path.display())));
    }
    Ok(path)
}

/// dir/stamp.png, or dir/stamp_N.png for the first N from 2 that is free.
fn free_name(dir: &Path, stamp: &str) -> PathBuf {
    let first = dir.join(format!("{stamp}.png"));
    if !first.exists() {
        return first;
    }
    let mut n = 2u32;
    loop {
        let candidate = dir.join(format!("{stamp}_{n}.png"));
        if !candidate.exists() {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::dev::scratch::scratch_dir;
    use crate::save::*;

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
        let tmp = scratch_dir("fallback");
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
        let tmp = scratch_dir("collision");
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
    fn the_atomic_write_leaves_no_temporary_file() {
        let tmp = scratch_dir("atomic");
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
        let tmp = scratch_dir("readonly");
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
