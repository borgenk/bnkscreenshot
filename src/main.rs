//! bnkscreenshot: freeze the screen, select a region, annotate it, and hand
//! its PNG, or a text report with the PNG, to the clipboard.

#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests read and write their own files and wait on their own threads"
    )
)]

mod app;
#[cfg(test)]
mod dev;
mod drawing;
mod export;
mod field;
mod keymap;
mod layout;
mod paint;
mod platform;
mod render;
mod report;
mod save;
mod scene;
mod session;
mod style;
mod theme;
mod windows;

use std::fmt;
use std::io::Write;
use std::process::ExitCode;

#[cfg(all(test, feature = "perf-alloc"))]
#[global_allocator]
static ALLOCATOR: dev::alloc::Counting = dev::alloc::Counting;

const USAGE: &str = "\
Usage: bnkscreenshot [--help | --version]

Freezes every output, lets you select a region and annotate it with markers,
areas and drawings. Ctrl+C copies the image as a PNG. Enter copies a text
report written for coding agents together with the PNG, and saves the PNG
under your pictures directory.
";

fn main() -> ExitCode {
    // Arguments are compared as OS strings, so one that is not UTF-8 is just
    // an unknown argument.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => match app::run() {
            Ok(app::Exit::Copied | app::Exit::Toggled) => ExitCode::SUCCESS,
            Ok(app::Exit::Canceled) => ExitCode::from(1),
            Err(e) => {
                warn(format_args!("{e}"));
                ExitCode::from(2)
            }
        },
        [flag] if flag == "--help" || flag == "-h" => {
            let _ = std::io::stdout().write_all(USAGE.as_bytes());
            ExitCode::SUCCESS
        }
        [flag] if flag == "--version" || flag == "-V" => {
            let _ = writeln!(
                std::io::stdout(),
                "bnkscreenshot {}",
                env!("CARGO_PKG_VERSION")
            );
            ExitCode::SUCCESS
        }
        _ => {
            let _ = std::io::stderr().write_all(USAGE.as_bytes());
            ExitCode::from(2)
        }
    }
}

/// Print "bnkscreenshot: message" on stderr. A write that fails (a reader
/// that went away) is ignored: there is nowhere left to report it, and the
/// print macros would panic instead.
fn warn(message: fmt::Arguments) {
    let _ = writeln!(std::io::stderr(), "bnkscreenshot: {message}");
}
