//! A folder of its own for each test that touches the disk.

use std::fs;
use std::io::ErrorKind;
use std::ops::Deref;
use std::path::{Path, PathBuf};

/// A new, empty folder in the system temp folder. It is deleted with everything
/// in it when the value goes out of scope, so a test holds the value while it
/// uses the folder.
#[must_use]
pub struct TestDir {
    path: PathBuf,
    kept: bool,
}

impl TestDir {
    /// Make a folder named after the test. It is always one this call made: a
    /// name already taken is passed over, never emptied or reused.
    pub fn new(name: &str) -> TestDir {
        // The real, absolute path, so the delete does not depend on the working
        // directory.
        let temp = std::env::temp_dir()
            .canonicalize()
            .expect("the system temp folder");
        let pid = std::process::id();
        let mut n = 0;
        loop {
            let path = temp.join(format!("bnkscreenshot-{name}-{pid}-{n}"));
            match fs::create_dir(&path) {
                Ok(()) => return TestDir { path, kept: false },
                Err(e) if e.kind() == ErrorKind::AlreadyExists => n += 1,
                Err(e) => panic!("cannot create {}: {e}", path.display()),
            }
        }
    }

    /// Leave the folder on disk when the value goes out of scope.
    pub fn keep(&mut self) {
        self.kept = true;
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        if !self.kept {
            // An error is ignored: a panic here, while a failed test unwinds,
            // would abort the whole run.
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::dev::test_dir::TestDir;

    #[test]
    fn each_folder_is_new_and_goes_alone_with_its_contents() {
        let a = TestDir::new("twice");
        fs::create_dir(a.join("sub")).expect("a folder in it");
        fs::write(a.join("sub/file"), b"x").expect("a file in it");

        let b = TestDir::new("twice");
        assert_eq!(fs::read_dir(&b).expect("read dir").count(), 0);
        let gone = b.to_path_buf();
        drop(b);
        assert!(!gone.exists());
        assert!(a.join("sub/file").exists(), "the other one stays");

        let gone = a.to_path_buf();
        drop(a);
        assert!(!gone.exists(), "deleted with what was in it");
    }

    #[test]
    fn a_kept_folder_stays() {
        let mut dir = TestDir::new("kept");
        dir.keep();
        let path = dir.to_path_buf();
        drop(dir);
        fs::remove_dir(&path).expect("the kept folder, still there and empty");
    }
}
