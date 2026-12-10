//! Folders for tests that touch the disk. Each call makes a new, empty folder
//! under the build folder, beside the test binary, and nothing deletes it:
//! cargo clean does. A test can therefore never remove a path it did not make.

use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

/// A new, empty folder named after the test. The name carries the process id
/// and a count, and the folder is created only if no earlier run left one by
/// that name, so a test never starts beside another run's files.
pub fn scratch_dir(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("the test binary's path");
    // The test binary sits in the profile's deps folder.
    let root = exe
        .parent()
        .and_then(|deps| deps.parent())
        .expect("the profile folder")
        .join("scratch");
    fs::create_dir_all(&root).expect("create the scratch folder");
    let pid = std::process::id();
    for n in 0.. {
        let dir = root.join(format!("{name}-{pid}-{n}"));
        match fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => panic!("cannot create {}: {e}", dir.display()),
        }
    }
    panic!("no free scratch folder name for {name}");
}

#[cfg(test)]
mod tests {
    use crate::dev::scratch::*;

    #[test]
    fn each_call_makes_a_new_empty_folder() {
        let a = scratch_dir("twice");
        std::fs::write(a.join("file"), b"x").expect("write");
        let b = scratch_dir("twice");
        assert_ne!(a, b);
        assert_eq!(std::fs::read_dir(&b).expect("read dir").count(), 0);
    }
}
