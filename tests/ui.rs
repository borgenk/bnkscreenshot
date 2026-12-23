//! The app, used: the real binary in a headless labwc, driven by a virtual
//! keyboard and pointer and judged by what grim sees, what the clipboard
//! holds, and the probe lines it prints.
//!
//! Each test starts its own compositor, so they are ignored by default and run
//! with make test-ui. They need labwc, grim and wl-clipboard. Each test has a
//! temp folder with every screenshot taken and the logs of the app and the
//! compositor; a failure keeps it and names it.

#![allow(
    clippy::disallowed_methods,
    reason = "a test drives the app from outside, through files, processes and waits"
)]

// The rig's Wayland clients speak the wire format through the app's own
// connection code and draw into its shared-memory buffers. The binary has no
// library target to import them from, so these files and the ones they name
// are compiled into this test directly, and the rig uses only part of each.
#[allow(dead_code)]
#[path = "../src/platform"]
mod platform {
    pub mod conn;
    pub mod error;
    pub mod ffi;
    pub mod protocol;
    pub mod shm;
    pub mod wire;
}

#[path = "../src/dev"]
mod dev {
    pub mod test_dir;
}

#[path = "ui/backdrop.rs"]
mod backdrop;
#[path = "ui/client.rs"]
mod client;
#[path = "ui/input.rs"]
mod input;
#[path = "ui/probe.rs"]
mod probe;
#[path = "ui/protocol.rs"]
mod protocol;
#[path = "ui/rig.rs"]
mod rig;

use backdrop::pattern;
use input::{Modifier, key};
use probe::{Kind, Probe};
use rig::{App, Image, OUTPUT, Rig, near};

// The rig itself.

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn the_rig_starts_labwc_and_grim_sees_the_backdrop() {
    let mut rig = Rig::start("backdrop");
    let (w, h) = OUTPUT;

    let shot = rig.screenshot("pattern");
    assert_eq!((shot.width, shot.height), OUTPUT);
    assert_eq!(shot.first_difference(0, |x, y| pattern(x, y, w, h)), None);

    let red = 0xff0000;
    rig.backdrop.solid(red);
    let shot = rig.screenshot("red");
    assert_eq!(shot.first_difference(0, |_, _| red), None);
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn wl_copy_and_wl_paste_round_trip_in_the_rig() {
    let rig = Rig::start("clipboard");

    rig.copy_text("keep me");
    assert_eq!(rig.paste("text/plain;charset=utf-8"), b"keep me");
    assert_eq!(rig.paste("text/plain"), b"keep me");

    rig.copy_text("next");
    assert_eq!(rig.paste("text/plain;charset=utf-8"), b"next");
}

// Helpers for the app tests.

const W: u32 = OUTPUT.0;
const H: u32 = OUTPUT.1;

/// The dim the overlay lays over the frozen screen while selecting, and
/// around the selection while annotating, as an alpha of black.
const DIM_SELECTING: u32 = 64;

/// The palette's blue, which also fills markers.
const BLUE: u32 = 0x3b82f6;
const RED: u32 = 0xef4444;

/// color (0xRRGGBB) under black at alpha, rounded as the overlay blends.
fn dimmed(color: u32, alpha: u32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, shift| {
        let c = (color >> shift) & 0xff;
        out | ((c * (255 - alpha) + 127) / 255) << shift
    })
}

/// The report on the clipboard.
fn report(rig: &Rig) -> String {
    String::from_utf8(rig.paste("text/plain;charset=utf-8")).expect("the report is UTF-8")
}

/// The image on the clipboard.
fn pasted_image(rig: &Rig) -> Image {
    Image::decode(&rig.paste("image/png"))
}

/// Where image differs from the backdrop pattern cropped at x0, y0 of the
/// output, if anywhere.
fn crop_difference(image: &Image, x0: u32, y0: u32) -> Option<String> {
    image.first_difference(0, |x, y| pattern(x0 + x, y0 + y, W, H))
}

/// The next frame after last that satisfies done.
fn next(app: &mut App, last: &Probe, what: &str, done: impl Fn(&Probe) -> bool) -> Probe {
    let after = last.frame();
    app.wait(what, |p| p.frame() > after && done(p))
}

/// Drag out a selection and wait until the app annotates it.
fn select(rig: &mut Rig, app: &mut App, from: (f64, f64), to: (f64, f64)) -> Probe {
    rig.input.drag(from, to, 4);
    app.wait("annotating", |p| p.phase() == Some("annotating"))
}

/// Press Enter to finish and wait for the done line.
fn finish(rig: &mut Rig, app: &mut App) -> Probe {
    rig.input.tap(key::ENTER);
    app.wait("done", |p| p.kind == Kind::Done)
}

/// Click at, which drops a marker, type comment, and add it with Enter.
fn add_marker(rig: &mut Rig, app: &mut App, last: &Probe, at: (f64, f64), comment: &str) -> Probe {
    let count = last.annotations().unwrap_or(0);
    rig.input.click(at.0, at.1);
    let popup = format!("new:{}", count + 1);
    let shown = next(app, last, "a new popup", |p| {
        p.get("popup") == Some(popup.as_str())
    });
    rig.input.type_text(comment);
    let typed = next(app, &shown, "the comment", |p| {
        p.field() == Some(comment.len())
    });
    rig.input.tap(key::ENTER);
    next(app, &typed, "the marker added", |p| {
        p.get("popup") == Some("-") && p.annotations() == Some(count + 1)
    })
}

/// Whether name is a timestamp file name, 2026-12-06_03-12-04.png.
fn is_stamp_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".png") else {
        return false;
    };
    stem.len() == 19
        && stem.char_indices().all(|(i, c)| match i {
            4 | 7 | 13 | 16 => c == '-',
            10 => c == '_',
            _ => c.is_ascii_digit(),
        })
}

/// How many pixels in the rect x, y, w, h of image are within tolerance of
/// color.
fn count_near(
    image: &Image,
    (x, y, w, h): (u32, u32, u32, u32),
    color: u32,
    tolerance: u8,
) -> usize {
    (y..y + h)
        .flat_map(|py| (x..x + w).map(move |px| (px, py)))
        .filter(|&(px, py)| near(image.get(px, py), color, tolerance))
        .count()
}

// Bring-up and the frozen overlay.

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn starting_freezes_the_screen_under_a_dim() {
    let mut rig = Rig::start("freeze");
    let mut app = rig.overlay();
    let shown = app.wait("selecting", |p| p.phase() == Some("selecting"));
    assert_eq!(shown.get("buffer"), Some("1280x720"));

    // The live screen turns red; the overlay keeps showing what was there.
    let red = 0xff0000;
    rig.backdrop.solid(red);
    let shot = rig.screenshot("frozen");
    for (x, y) in [
        (5, 5),
        (1274, 5),
        (5, 714),
        (1274, 714),
        (300, 400),
        (900, 500),
    ] {
        let got = shot.get(x, y);
        let want = dimmed(pattern(x, y, W, H), DIM_SELECTING);
        assert!(
            near(got, want, 2),
            "at {x},{y}: got #{got:06x}, want #{want:06x}"
        );
        assert!(!near(got, red, 40), "at {x},{y} the live red shows through");
    }
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn escape_cancels_and_leaves_the_clipboard_alone() {
    let mut rig = Rig::start("escape");
    rig.copy_text("keep me");
    let mut app = rig.overlay();
    rig.input.tap(key::ESC);
    assert_eq!(app.wait_exit(), 1);
    assert_eq!(rig.paste("text/plain"), b"keep me");
    assert_eq!(rig.pics_files(), Vec::<std::path::PathBuf>::new());
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_second_launch_closes_the_open_overlay() {
    let mut rig = Rig::start("toggle");
    let mut first = rig.overlay();
    let mut second = rig.app();
    assert_eq!(second.wait_exit(), 0, "the second launch only asks");
    assert_eq!(first.wait_exit(), 1, "the first closes as canceled");
    let shot = rig.screenshot("after");
    assert_eq!(shot.first_difference(0, |x, y| pattern(x, y, W, H)), None);
}

/// The compositor closes the overlay when its output goes away; the app
/// cancels.
#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn an_output_that_goes_away_cancels_the_screenshot() {
    let mut rig = Rig::with_outputs("unplug", 2);
    rig.copy_text("keep me");
    let mut app = rig.overlay();
    let second = rig.input.outputs()[1].name.clone();
    rig.input.disable_output(&second);
    assert_eq!(app.wait_exit(), 1);
    assert_eq!(rig.paste("text/plain"), b"keep me");
}

// Selection.

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_dragged_region_is_copied_as_png_and_text() {
    let mut rig = Rig::start("region");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    assert_eq!(selected.selection(), Some((100, 100, 400, 300)));

    let done = finish(&mut rig, &mut app);
    let png = rig.paste("image/png");
    let image = Image::decode(&png);
    assert_eq!((image.width, image.height), (400, 300));
    // The exact pattern also proves no overlay pixel is in the capture.
    assert_eq!(crop_difference(&image, 100, 100), None);

    let path = done.path().expect("the image was saved");
    assert_eq!(
        path.parent(),
        Some(rig.pics().join("bnkscreenshot").as_path())
    );
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .expect("a file name");
    assert!(is_stamp_name(name), "{name}");
    assert_eq!(
        report(&rig),
        format!(
            "Screenshot: {}\nSize: 400x300 pixels, from 100,100 on HEADLESS-1\n",
            path.display()
        )
    );
    assert_eq!(std::fs::read(&path).expect("read the saved file"), png);
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn enter_without_a_drag_copies_the_whole_output() {
    let mut rig = Rig::start("whole");
    let mut app = rig.overlay();
    rig.input.move_to(640.0, 360.0);
    rig.input.tap(key::ENTER);
    let selected = app.wait("annotating", |p| p.phase() == Some("annotating"));
    assert_eq!(selected.selection(), Some((0, 0, 1280, 720)));
    let done = finish(&mut rig, &mut app);
    assert_eq!(done.size(), Some(OUTPUT));
    let image = pasted_image(&rig);
    assert_eq!((image.width, image.height), OUTPUT);
    assert_eq!(crop_difference(&image, 0, 0), None);
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_drag_stays_on_the_output_it_started_on() {
    let mut rig = Rig::with_outputs("twoout", 2);
    let outputs = rig.input.outputs();
    let left = outputs
        .iter()
        .find(|o| o.x == 0)
        .expect("an output at x = 0");
    let mut app = rig.overlay();
    rig.input.drag((1200.0, 100.0), (1400.0, 300.0), 6);
    let selected = app.wait("annotating", |p| {
        p.phase() == Some("annotating") && p.output() == Some(left.name.as_str())
    });
    assert_eq!(selected.selection(), Some((1200, 100, 80, 200)));
}

// The clipboard.

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn the_clipboard_is_served_until_another_client_copies() {
    let mut rig = Rig::start("serve");
    let mut app = rig.overlay();
    select(&mut rig, &mut app, (100.0, 100.0), (300.0, 200.0));
    finish(&mut rig, &mut app);

    assert!(rig.paste("text/plain").starts_with(b"Screenshot: "));
    assert!(app.running(), "the app serves after the overlay is gone");
    let shot = rig.screenshot("served");
    assert_eq!(shot.first_difference(0, |x, y| pattern(x, y, W, H)), None);

    rig.copy_text("next");
    let started = std::time::Instant::now();
    assert_eq!(app.wait_exit(), 0);
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    assert_eq!(rig.paste("text/plain"), b"next");
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn the_overlay_closes_and_the_image_pastes_while_the_save_is_stuck() {
    let mut rig = Rig::start("stuck");
    rig.stall_user_dirs();
    let mut app = rig.overlay();
    select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::ENTER);

    rig.wait_for_screen("backdrop", |shot| {
        shot.first_difference(0, |x, y| pattern(x, y, W, H))
            .is_none()
    });
    let png = rig.paste("image/png");
    assert_eq!(crop_difference(&Image::decode(&png), 100, 100), None);

    rig.release_user_dirs();
    let done = app.wait("done", |p| p.kind == Kind::Done);
    let path = done.path().expect("the image was saved");
    assert_eq!(
        path.parent(),
        Some(rig.pics().join("bnkscreenshot").as_path())
    );
    assert!(
        report(&rig).starts_with(&format!("Screenshot: {}\n", path.display())),
        "the report names the saved file"
    );
    assert_eq!(std::fs::read(&path).expect("read the saved file"), png);
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_copy_elsewhere_during_a_stuck_save_waits_for_the_file_then_exits() {
    let mut rig = Rig::start("stuckcopy");
    rig.stall_user_dirs();
    let mut app = rig.overlay();
    select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::ENTER);
    rig.wait_for_screen("backdrop", |shot| {
        shot.first_difference(0, |x, y| pattern(x, y, W, H))
            .is_none()
    });
    rig.copy_text("next");
    assert_eq!(rig.paste("text/plain"), b"next");
    assert!(app.running(), "the save still runs");

    rig.release_user_dirs();
    let done = app.wait("done", |p| p.kind == Kind::Done);
    assert_eq!(app.wait_exit(), 0);
    let path = done.path().expect("the image was saved");
    let image = Image::decode(&std::fs::read(&path).expect("read the saved file"));
    assert_eq!(crop_difference(&image, 100, 100), None);
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn keys_after_enter_leave_the_report_as_the_image_shows_it() {
    let mut rig = Rig::start("lastkeys");
    rig.stall_user_dirs();
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    add_marker(&mut rig, &mut app, &selected, (200.0, 200.0), "keep");
    // R starts the selection over while annotating; here it comes after the
    // finish, before the overlay is gone.
    rig.input.tap(key::ENTER);
    rig.input.tap(key::R);
    rig.wait_for_screen("backdrop", |shot| {
        shot.first_difference(0, |x, y| pattern(x, y, W, H))
            .is_none()
    });

    rig.release_user_dirs();
    app.wait("done", |p| p.kind == Kind::Done);
    let report = report(&rig);
    assert!(
        report.contains("\n1. keep\n   Marker at 100,100\n"),
        "{report}"
    );
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn every_offered_type_is_served() {
    let mut rig = Rig::start("types");
    let mut app = rig.overlay();
    select(&mut rig, &mut app, (100.0, 100.0), (300.0, 200.0));
    finish(&mut rig, &mut app);

    let mut types = rig.clipboard_types();
    types.sort();
    assert_eq!(
        types,
        [
            "UTF8_STRING",
            "image/png",
            "text/plain",
            "text/plain;charset=utf-8"
        ]
    );
    let text = rig.paste("text/plain;charset=utf-8");
    assert!(text.starts_with(b"Screenshot: "));
    assert_eq!(rig.paste("text/plain"), text);
    assert_eq!(rig.paste("UTF8_STRING"), text);
    let image = pasted_image(&rig);
    assert_eq!((image.width, image.height), (200, 100));
    let served = app.wait("a served image", |p| p.mime() == Some("image/png"));
    assert!(served.bytes() > Some(0));
}

// The key bar and moving the selection.

/// The color of a key cap, read 8 px above its center, between its border
/// and its name.
const KEY_BG: u32 = 0x27272a;

/// The bar shows a cap for each key while selecting, takes no presses (a
/// drag starts on a cap), and is painted away once the drag starts.
#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn the_key_bar_lets_a_drag_through_and_hides_during_it() {
    let mut rig = Rig::start("keybar");
    let mut app = rig.overlay();
    let shown = app.wait("the key bar", |p| p.point("keys", "Esc").is_some());
    let caps = [
        shown.point("keys", "Enter").expect("the Enter cap"),
        shown.point("keys", "Esc").expect("the Esc cap"),
    ];
    let shot = rig.screenshot("shown");
    for (x, y) in caps {
        let got = shot.get(x as u32, y as u32 - 8);
        assert!(near(got, KEY_BG, 2), "the cap at {x},{y}: #{got:06x}");
    }

    let (x, y) = caps[1];
    rig.input.move_to(x, y);
    rig.input.press();
    rig.input.move_to(x + 100.0, y + 300.0);
    let dragging = next(&mut app, &shown, "the bar gone", |p| {
        p.get("keys") == Some("-")
    });
    // The drag's size chip sits where the Esc cap was, so the Enter cap,
    // left of the selection, shows the bar painted away.
    let shot = rig.screenshot("dragging");
    let (ex, ey) = caps[0];
    for (x, y) in [(ex as u32, ey as u32), (ex as u32, ey as u32 - 8)] {
        let got = shot.get(x, y);
        let want = dimmed(pattern(x, y, W, H), DIM_SELECTING);
        assert!(
            near(got, want, 2),
            "at {x},{y}: #{got:06x}, want #{want:06x}"
        );
    }
    rig.input.release();
    let selected = next(&mut app, &dragging, "annotating", |p| {
        p.phase() == Some("annotating")
    });
    assert_eq!(
        selected.selection(),
        Some((x as i32, y as i32, 100, 300)),
        "the drag started on the cap"
    );
}

/// The modifiers event of a held Ctrl reaches the app before the drag,
/// since the compositor delivers both in the order the rig sent them.
#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn holding_ctrl_and_dragging_moves_the_selection() {
    let mut rig = Rig::start("move");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (300.0, 250.0));
    assert_eq!(selected.selection(), Some((100, 100, 200, 150)));
    let added = add_marker(&mut rig, &mut app, &selected, (150.0, 150.0), "here");
    rig.input.hold(Modifier::Ctrl);
    rig.input.drag((200.0, 175.0), (400.0, 275.0), 4);
    rig.input.let_go(Modifier::Ctrl);
    let moved = next(&mut app, &added, "the selection moved", |p| {
        p.selection() == Some((300, 200, 200, 150))
    });
    assert_eq!(moved.annotations(), Some(1), "the drag made no area");
    finish(&mut rig, &mut app);
    assert!(
        report(&rig).contains("\n1. here\n   Marker at 50,50\n"),
        "the marker moved along"
    );
    let image = pasted_image(&rig);
    assert_eq!((image.width, image.height), (200, 150));
    let fill = image.get(43, 50);
    assert!(near(fill, BLUE, 6), "the marker is #{fill:06x}");
    let untouched = image.first_difference(0, |x, y| {
        let (dx, dy) = (f64::from(x) - 50.0, f64::from(y) - 50.0);
        if dx.hypot(dy) <= 14.0 {
            image.get(x, y)
        } else {
            pattern(300 + x, 200 + y, W, H)
        }
    });
    assert_eq!(untouched, None, "the crop is the new place");
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn dragging_a_marker_moves_it_and_a_click_still_opens_it() {
    let mut rig = Rig::start("grab");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    let added = add_marker(&mut rig, &mut app, &selected, (200.0, 200.0), "here");
    rig.input.drag((200.0, 200.0), (300.0, 250.0), 4);
    let moved = next(&mut app, &added, "the marker under the pointer", |p| {
        p.get("hover") == Some("marker:1")
    });
    assert_eq!(moved.get("popup"), Some("-"), "a drag opens nothing");
    rig.input.click(300.0, 250.0);
    let opened = next(&mut app, &moved, "the marker opened", |p| {
        p.get("popup") == Some("edit:1")
    });
    rig.input.tap(key::ESC);
    next(&mut app, &opened, "the popup closed", |p| {
        p.get("popup") == Some("-")
    });
    finish(&mut rig, &mut app);
    assert!(report(&rig).contains("\n1. here\n   Marker at 200,150\n"));
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn the_delete_button_on_a_hovered_text_deletes_it() {
    let mut rig = Rig::start("deltext");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::T);
    let mut last = next(&mut app, &selected, "the text tool", |p| {
        p.get("tool") == Some("text")
    });
    for (y, text) in [(200.0, "Hi"), (300.0, "Yo")] {
        rig.input.click(200.0, y);
        let typing = next(&mut app, &last, "typing", |p| p.phase() == Some("text"));
        rig.input.type_text(text);
        let typed = next(&mut app, &typing, "the text", |p| p.field() == Some(2));
        rig.input.tap(key::ENTER);
        last = next(&mut app, &typed, "the text committed", |p| {
            p.phase() == Some("annotating")
        });
    }
    rig.input.move_to(205.0, 205.0);
    let shown = next(&mut app, &last, "the delete button", |p| {
        p.point("delete", "1").is_some()
    });
    let (x, y) = shown.point("delete", "1").expect("the delete button");
    rig.input.click(x, y);
    let deleted = next(&mut app, &shown, "the text deleted", |p| {
        p.get("drawings") == Some("1")
    });
    assert_eq!(
        deleted.get("delete"),
        Some("-"),
        "the text that took its place is not under the pointer"
    );
    assert_eq!(deleted.get("hover"), Some("-"), "the selection is under it");
    finish(&mut rig, &mut app);
    let report = report(&rig);
    assert!(!report.contains("Text \"Hi\""));
    assert!(report.contains("Text \"Yo\""));
    assert_eq!(count_near(&pasted_image(&rig), (90, 90, 80, 60), RED, 4), 0);
}

/// After a text is typed and a click outside commits it, its frame's edge
/// moves it, with the Text tool still on.
#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_committed_text_moves_by_its_edge() {
    let mut rig = Rig::start("textedge");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::T);
    let tool = next(&mut app, &selected, "the text tool", |p| {
        p.get("tool") == Some("text")
    });
    rig.input.click(200.0, 200.0);
    let typing = next(&mut app, &tool, "typing", |p| p.phase() == Some("text"));
    rig.input.type_text("Hi");
    let typed = next(&mut app, &typing, "the text", |p| p.field() == Some(2));
    rig.input.click(400.0, 350.0);
    let committed = next(&mut app, &typed, "the text committed", |p| {
        p.phase() == Some("annotating") && p.get("selected") == Some("1")
    });
    // The frame's left side is 5 px left of the box, which starts at the
    // click.
    rig.input.move_to(195.0, 205.0);
    let edge = next(&mut app, &committed, "the edge under the pointer", |p| {
        p.get("hover") == Some("text-edge:1")
    });
    rig.input.drag((195.0, 205.0), (295.0, 255.0), 4);
    next(&mut app, &edge, "the text moved", |p| {
        p.get("hover") == Some("text-edge:1") && p.phase() == Some("annotating")
    });
    finish(&mut rig, &mut app);
    assert!(
        report(&rig).contains("\n- Text \"Hi\" at 200,150\n"),
        "{}",
        report(&rig)
    );
}

/// The Select tool: a rubber band picks the two markers it encloses, which
/// show a frame, and a drag on one of them carries both. The marker outside
/// the band stays where it is.
#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_rubber_band_picks_markers_and_a_drag_carries_them_together() {
    let mut rig = Rig::start("group");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    let one = add_marker(&mut rig, &mut app, &selected, (150.0, 150.0), "one");
    let two = add_marker(&mut rig, &mut app, &one, (200.0, 200.0), "two");
    let three = add_marker(&mut rig, &mut app, &two, (450.0, 350.0), "three");
    rig.input.tap(key::V);
    let tool = next(&mut app, &three, "the select tool", |p| {
        p.get("tool") == Some("select")
    });
    rig.input.drag((130.0, 130.0), (230.0, 230.0), 4);
    next(&mut app, &tool, "two picked", |p| {
        p.get("group") == Some("2")
    });
    // Each frame crosses the row through its marker's center, left of the
    // disc.
    let shot = rig.screenshot("picked");
    let framed = |x: u32, y: u32| (x - 22..x - 12).any(|x| near(shot.get(x, y), BLUE, 8));
    assert!(framed(150, 150), "marker 1 is framed");
    assert!(framed(200, 200), "marker 2 is framed");
    assert!(!framed(450, 350), "marker 3 is not");

    rig.input.drag((150.0, 150.0), (250.0, 200.0), 4);
    finish(&mut rig, &mut app);
    let report = report(&rig);
    for line in [
        "1. one\n   Marker at 150,100\n",
        "2. two\n   Marker at 200,150\n",
        "3. three\n   Marker at 350,250\n",
    ] {
        assert!(report.contains(line), "{line:?} in {report}");
    }
}

/// Holding Ctrl turns a marker under the pointer into part of the
/// selection at once, without the pointer moving.
#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn holding_ctrl_over_a_marker_hits_the_selection() {
    let mut rig = Rig::start("ctrlhover");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    let added = add_marker(&mut rig, &mut app, &selected, (200.0, 200.0), "here");
    let (x, y) = added.point("toolbar", "color").expect("a color button");
    rig.input.move_to(x, y);
    let away = next(&mut app, &added, "the pointer on the toolbar", |p| {
        p.get("hover") == Some("button:color")
    });
    rig.input.move_to(201.0, 201.0);
    let over = next(&mut app, &away, "the marker under the pointer", |p| {
        p.get("hover") == Some("marker:1")
    });
    rig.input.hold(Modifier::Ctrl);
    // The probe names the selection as no target.
    let held = next(&mut app, &over, "the selection under the pointer", |p| {
        p.get("hover") == Some("-")
    });
    rig.input.let_go(Modifier::Ctrl);
    next(&mut app, &held, "the marker under the pointer again", |p| {
        p.get("hover") == Some("marker:1")
    });
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn ctrl_c_copies_the_annotated_image_alone() {
    let mut rig = Rig::start("ctrlc");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::A);
    let tool = next(&mut app, &selected, "the arrow tool", |p| {
        p.get("tool") == Some("arrow")
    });
    rig.input.drag((150.0, 300.0), (350.0, 150.0), 8);
    next(&mut app, &tool, "the arrow", |p| {
        p.get("drawings") == Some("1")
    });
    rig.input.chord(&[Modifier::Ctrl], key::C);
    let done = app.wait("done", |p| p.kind == Kind::Done);
    assert_eq!(done.get("finish"), Some("image"));
    assert_eq!(done.path(), None);
    assert_eq!(rig.clipboard_types(), ["image/png"]);
    let image = pasted_image(&rig);
    assert_eq!((image.width, image.height), (400, 300));
    let mid = image.get(150, 125);
    assert!(near(mid, RED, 4), "the arrow's shaft is drawn: #{mid:06x}");
    assert_eq!(rig.pics_files(), Vec::<std::path::PathBuf>::new());
}

// Resizing the selection.

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn dragging_an_edge_resizes_the_selection_but_not_past_a_marker() {
    let mut rig = Rig::start("resize");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    let (_, toolbar_y) = selected.point("toolbar", "copy").expect("a copy button");
    assert!(toolbar_y > 400.0, "the toolbar sits under the selection");

    rig.input.drag((500.0, 250.0), (600.0, 250.0), 6);
    let grown = next(&mut app, &selected, "the right edge moved", |p| {
        p.selection() == Some((100, 100, 500, 300))
    });
    let marked = add_marker(&mut rig, &mut app, &grown, (200.0, 200.0), "keep");
    rig.input.drag((100.0, 250.0), (300.0, 250.0), 6);
    next(
        &mut app,
        &marked,
        "the left edge stopped at the marker",
        |p| p.selection() == Some((200, 100, 400, 300)),
    );
    let done = finish(&mut rig, &mut app);
    assert_eq!(done.size(), Some((400, 300)));
    let report = report(&rig);
    assert!(
        report.contains("\nSize: 400x300 pixels, from 200,100 on HEADLESS-1\n"),
        "{report}"
    );
    assert!(
        report.contains("\n1. keep\n   Marker at 0,100\n"),
        "{report}"
    );
    let image = pasted_image(&rig);
    assert_eq!(
        image.get(399, 299),
        pattern(599, 399, W, H),
        "the grown right edge is captured"
    );
}

// Markers, areas, the popup and the toolbar.

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_marker_with_a_comment_lands_in_text_and_image() {
    let mut rig = Rig::start("marker");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    // Capitals and shifted punctuation go through the virtual keyboard too.
    add_marker(
        &mut rig,
        &mut app,
        &selected,
        (300.0, 250.0),
        "Hello, World! 1+1=2",
    );
    finish(&mut rig, &mut app);

    assert!(report(&rig).contains("\n1. Hello, World! 1+1=2\n   Marker at 200,150\n"));
    let image = pasted_image(&rig);
    // Left of the center, inside the disc but off the white number.
    let fill = image.get(193, 150);
    assert!(near(fill, BLUE, 6), "the marker is #{fill:06x}");
    let untouched = image.first_difference(0, |x, y| {
        let (dx, dy) = (f64::from(x) - 200.0, f64::from(y) - 150.0);
        if dx.hypot(dy) <= 14.0 {
            image.get(x, y)
        } else {
            pattern(100 + x, 100 + y, W, H)
        }
    });
    assert_eq!(untouched, None, "nothing is drawn beyond the marker");
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn an_area_is_reported_with_its_rect() {
    let mut rig = Rig::start("area");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.drag((150.0, 150.0), (250.0, 220.0), 4);
    let shown = next(&mut app, &selected, "the area popup", |p| {
        p.get("popup") == Some("new:1")
    });
    rig.input.type_text("Card");
    next(&mut app, &shown, "the comment", |p| p.field() == Some(4));
    rig.input.tap(key::ENTER);
    finish(&mut rig, &mut app);
    assert!(report(&rig).contains("1. Card\n   Area at 50,50, 100x70\n"));
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn escape_in_the_popup_discards_the_new_marker() {
    let mut rig = Rig::start("popesc");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.click(300.0, 250.0);
    let shown = next(&mut app, &selected, "a new popup", |p| {
        p.get("popup") == Some("new:1")
    });
    assert_eq!(shown.annotations(), Some(1));
    rig.input.tap(key::ESC);
    let back = next(&mut app, &shown, "the popup closed", |p| {
        p.get("popup") == Some("-")
    });
    assert_eq!(back.annotations(), Some(0));
    assert_eq!(back.phase(), Some("annotating"));
    assert!(
        app.running(),
        "Escape in the popup does not cancel the screenshot"
    );
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn editing_and_deleting_renumber_the_markers() {
    let mut rig = Rig::start("renumber");
    let mut app = rig.overlay();
    let mut last = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    for (x, comment) in [(200.0, "one"), (300.0, "two"), (400.0, "three")] {
        last = add_marker(&mut rig, &mut app, &last, (x, 200.0), comment);
    }
    rig.input.click(200.0, 200.0);
    let editing = next(&mut app, &last, "the edit popup", |p| {
        p.get("popup") == Some("edit:1")
    });
    let (x, y) = editing
        .point("popup_buttons", "delete")
        .expect("a Delete button");
    rig.input.click(x, y);
    next(&mut app, &editing, "the marker deleted", |p| {
        p.annotations() == Some(2)
    });
    finish(&mut rig, &mut app);
    let report = report(&rig);
    assert!(
        report.contains("\n1. two\n   Marker at 200,100\n2. three\n   Marker at 300,100\n"),
        "{report}"
    );
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn undo_removes_the_newest_annotation() {
    let mut rig = Rig::start("undo");
    let mut app = rig.overlay();
    let mut last = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    for (x, comment) in [(200.0, "kept"), (300.0, "undone")] {
        last = add_marker(&mut rig, &mut app, &last, (x, 200.0), comment);
    }
    rig.input.chord(&[Modifier::Ctrl], key::Z);
    next(&mut app, &last, "the undo", |p| p.annotations() == Some(1));
    finish(&mut rig, &mut app);
    let report = report(&rig);
    assert!(
        report.contains("1. kept\n") && !report.contains("undone"),
        "{report}"
    );
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn the_toolbar_copy_button_finishes() {
    let mut rig = Rig::start("copybtn");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    let (x, y) = selected.point("toolbar", "copy").expect("a copy button");
    rig.input.click(x, y);
    let done = app.wait("done", |p| p.kind == Kind::Done);
    assert_eq!(done.size(), Some((400, 300)));
    rig.copy_text("next");
    assert_eq!(app.wait_exit(), 0);
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn hiding_markers_hides_them_on_screen_but_not_in_the_export() {
    let mut rig = Rig::start("hide");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    let added = add_marker(&mut rig, &mut app, &selected, (300.0, 250.0), "here");
    let shot = rig.screenshot("shown");
    assert!(near(shot.get(293, 250), BLUE, 6), "the marker shows first");

    rig.input.tap(key::H);
    next(&mut app, &added, "markers hidden", |p| {
        p.get("markers") == Some("hidden")
    });
    let shot = rig.screenshot("hidden");
    for (x, y) in [(293, 250), (300, 250), (306, 244)] {
        assert_eq!(
            shot.get(x, y),
            pattern(x, y, W, H),
            "at {x},{y} the marker still shows"
        );
    }

    finish(&mut rig, &mut app);
    assert!(
        near(pasted_image(&rig).get(193, 150), BLUE, 6),
        "the export keeps the marker"
    );
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn pasting_into_the_comment_field() {
    let mut rig = Rig::start("paste");
    rig.copy_text("pasted words");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.click(300.0, 250.0);
    let shown = next(&mut app, &selected, "a new popup", |p| {
        p.get("popup") == Some("new:1")
    });
    rig.input.chord(&[Modifier::Ctrl], key::V);
    let pasted = next(&mut app, &shown, "the paste", |p| p.field() == Some(12));
    rig.input.tap(key::ENTER);
    next(&mut app, &pasted, "the marker added", |p| {
        p.get("popup") == Some("-")
    });
    finish(&mut rig, &mut app);
    assert!(report(&rig).contains("\n1. pasted words\n"));
}

// Scaled outputs.

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_scaled_output_is_captured_at_device_resolution() {
    let mut rig = Rig::start("scaled");
    rig.set_output_scale(2.0);
    let output = rig.input.outputs()[0].clone();
    assert_eq!((output.width, output.height), (640, 360));
    let mut app = rig.overlay();
    let shown = app.wait("selecting", |p| p.phase() == Some("selecting"));
    assert_eq!(shown.get("buffer"), Some("1280x720"));
    let selected = select(&mut rig, &mut app, (50.0, 50.0), (150.0, 100.0));
    assert_eq!(selected.selection(), Some((100, 100, 200, 100)));
    finish(&mut rig, &mut app);
    let image = pasted_image(&rig);
    assert_eq!((image.width, image.height), (200, 100));
    assert_eq!(crop_difference(&image, 100, 100), None);
    rig.copy_text("next");
    assert_eq!(app.wait_exit(), 0);

    // At a fractional scale the image is still in device pixels.
    rig.set_output_scale(1.5);
    let mut app = rig.overlay();
    select(&mut rig, &mut app, (50.0, 50.0), (150.0, 100.0));
    finish(&mut rig, &mut app);
    let image = pasted_image(&rig);
    assert!(
        image.width.abs_diff(150) <= 1 && image.height.abs_diff(75) <= 1,
        "{}x{} is not 1.5 times 100x50",
        image.width,
        image.height
    );
}

// Drawing on the image.

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn an_arrow_lands_in_the_image_and_the_report() {
    let mut rig = Rig::start("arrow");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::A);
    let tool = next(&mut app, &selected, "the arrow tool", |p| {
        p.get("tool") == Some("arrow")
    });
    rig.input.drag((150.0, 300.0), (350.0, 150.0), 8);
    let drawn = next(&mut app, &tool, "the arrow", |p| {
        p.get("drawings") == Some("1")
    });
    assert_eq!(
        drawn.get("selected"),
        Some("1"),
        "a new drawing is selected"
    );
    finish(&mut rig, &mut app);

    let report = report(&rig);
    assert!(
        report.contains("\nDrawn on the image:\n- Arrow from 50,200 to 250,50\n"),
        "{report}"
    );
    let image = pasted_image(&rig);
    let mid = image.get(150, 125);
    assert!(near(mid, RED, 4), "the shaft's middle is #{mid:06x}");
    assert!(
        count_near(&image, (240, 40, 20, 20), RED, 4) > 40,
        "the head is drawn at the end"
    );
    assert_eq!(
        image.get(350, 250),
        pattern(450, 350, W, H),
        "far from the arrow"
    );
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn text_typed_on_the_image_is_drawn_and_reported() {
    let mut rig = Rig::start("text");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::T);
    let tool = next(&mut app, &selected, "the text tool", |p| {
        p.get("tool") == Some("text")
    });
    rig.input.click(200.0, 200.0);
    let typing = next(&mut app, &tool, "typing", |p| p.phase() == Some("text"));
    rig.input.type_text("Hi there");
    let typed = next(&mut app, &typing, "the text", |p| p.field() == Some(8));
    rig.input.tap(key::ENTER);
    next(&mut app, &typed, "the text committed", |p| {
        p.phase() == Some("annotating")
    });
    finish(&mut rig, &mut app);

    assert!(report(&rig).contains("\n- Text \"Hi there\" at 100,100\n"));
    let image = pasted_image(&rig);
    assert!(
        count_near(&image, (100, 100, 120, 40), RED, 4) > 100,
        "the glyphs are drawn in red right of and below the click"
    );
    assert_eq!(
        count_near(&image, (0, 0, 90, 90), RED, 4),
        0,
        "nothing above or left of it"
    );
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn a_quick_triple_click_on_a_text_selects_all_of_it() {
    let mut rig = Rig::start("triple");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::T);
    let tool = next(&mut app, &selected, "the text tool", |p| {
        p.get("tool") == Some("text")
    });
    rig.input.click(200.0, 200.0);
    let typing = next(&mut app, &tool, "typing", |p| p.phase() == Some("text"));
    rig.input.type_text("one two three");
    let typed = next(&mut app, &typing, "the text", |p| p.field() == Some(13));
    rig.input.tap(key::ENTER);
    let committed = next(&mut app, &typed, "the text committed", |p| {
        p.phase() == Some("annotating")
    });

    for _ in 0..3 {
        rig.input.click(215.0, 212.0);
    }
    rig.input.type_text("x");
    let replaced = next(&mut app, &committed, "all of the text replaced", |p| {
        p.phase() == Some("text") && p.field() == Some(1)
    });
    rig.input.tap(key::ENTER);
    next(&mut app, &replaced, "the text committed", |p| {
        p.phase() == Some("annotating")
    });
    finish(&mut rig, &mut app);

    assert!(report(&rig).contains("\n- Text \"x\" at 100,100\n"));
}

#[test]
#[ignore = "needs labwc, grim and wl-clipboard; run with make test-ui"]
fn the_palette_size_and_outline_restyle_the_selected_line() {
    let mut rig = Rig::start("style");
    let mut app = rig.overlay();
    let selected = select(&mut rig, &mut app, (100.0, 100.0), (500.0, 400.0));
    rig.input.tap(key::L);
    let tool = next(&mut app, &selected, "the line tool", |p| {
        p.get("tool") == Some("line")
    });
    rig.input.drag((150.0, 250.0), (450.0, 250.0), 6);
    let drawn = next(&mut app, &tool, "the line", |p| {
        p.get("selected") == Some("1")
    });

    let (x, y) = drawn.point("toolbar", "color").expect("a color button");
    rig.input.click(x, y);
    let open = next(&mut app, &drawn, "the color popover", |p| {
        p.get("popover") != Some("-")
    });
    let (x, y) = open.point("popover", "blue").expect("a blue swatch");
    rig.input.click(x, y);
    let blue = next(&mut app, &open, "blue", |p| {
        p.get("color") == Some("blue") && p.get("popover") == Some("-")
    });
    rig.input.tap(key::EQUAL);
    let large = next(&mut app, &blue, "large", |p| p.get("size") == Some("large"));
    rig.input.tap(key::O);
    next(&mut app, &large, "no outline", |p| {
        p.get("outline") == Some("off")
    });
    finish(&mut rig, &mut app);

    let image = pasted_image(&rig);
    // A large stroke is 8 px wide: 3 px from the center line is still on it.
    for (x, y) in [(200, 150), (200, 147), (200, 153)] {
        let got = image.get(x, y);
        assert!(near(got, BLUE, 4), "at {x},{y}: #{got:06x}");
    }
    // Without an outline the pixels just beyond the stroke are untouched.
    for (x, y) in [(200, 144), (200, 156)] {
        assert_eq!(
            image.get(x, y),
            pattern(100 + x, 100 + y, W, H),
            "at {x},{y}"
        );
    }
    assert!(report(&rig).contains("\n- Line from 50,150 to 350,150\n"));
}
