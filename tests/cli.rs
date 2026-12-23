//! The binary's command line and its startup errors, run as a real process.

#![allow(
    clippy::disallowed_methods,
    reason = "a test drives the app from outside, through files, processes and waits"
)]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Output, Stdio};

use crate::dev::test_dir::TestDir;

// The binary has no library target to import from.
#[path = "../src/dev"]
mod dev {
    pub mod test_dir;
}

/// The binary with no Wayland display and the test's own folder as its runtime
/// dir, so nothing can reach a compositor or another instance.
fn command(runtime: &TestDir, args: &[&OsStr]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bnkscreenshot"));
    command
        .args(args)
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_RUNTIME_DIR", runtime.as_os_str());
    command
}

fn run(args: &[&str]) -> Output {
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    let runtime = TestDir::new("cli");
    command(&runtime, &args).output().expect("the binary runs")
}

/// The write end of a pipe whose read end is already closed, so every write
/// to it fails with EPIPE.
fn closed_pipe() -> Stdio {
    let (reader, writer) = std::io::pipe().expect("a pipe");
    drop(reader);
    Stdio::from(writer)
}

#[test]
fn help_prints_usage_and_exits_zero() {
    let out = run(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.starts_with("Usage: bnkscreenshot"), "{stdout}");
    assert!(out.stderr.is_empty());
}

#[test]
fn version_prints_the_package_version() {
    let out = run(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("bnkscreenshot {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn an_unknown_argument_exits_two_with_usage_on_stderr() {
    let out = run(&["--frobnicate"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("Usage: bnkscreenshot"), "{stderr}");
}

#[test]
fn no_wayland_display_exits_two_with_a_message() {
    let out = run(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "bnkscreenshot: cannot connect to the Wayland display\n"
    );
}

#[test]
fn an_argument_that_is_not_utf8_exits_two_with_usage() {
    let runtime = TestDir::new("cli");
    let out = command(&runtime, &[OsStr::from_bytes(b"--\xff")])
        .output()
        .expect("the binary runs");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.starts_with("Usage: bnkscreenshot"), "{stderr}");
}

/// A reader that went away (bnkscreenshot --help | true) does not turn the
/// exit code into a crash.
#[test]
fn printing_into_a_closed_pipe_keeps_the_exit_code() {
    let runtime = TestDir::new("cli");
    let help = command(&runtime, &[OsStr::new("--help")])
        .stdout(closed_pipe())
        .status()
        .expect("the binary runs");
    assert_eq!(help.code(), Some(0));
    let unknown = command(&runtime, &[OsStr::new("--frobnicate")])
        .stderr(closed_pipe())
        .status()
        .expect("the binary runs");
    assert_eq!(unknown.code(), Some(2));
    let no_display = command(&runtime, &[])
        .stderr(closed_pipe())
        .status()
        .expect("the binary runs");
    assert_eq!(no_display.code(), Some(2));
}
