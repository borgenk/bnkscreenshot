//! Window data for window snapping and for naming the window under each
//! annotation.
//!
//! The compositor's bnkscreenshot_window_list_v1 global answers a list request
//! with one window event per window it shows, topmost first, then done. Each
//! window carries its bounds in global logical pixels (the space of
//! xdg_output's logical position), its app id and its title. A compositor
//! without the global gives no window data, and the overlay works without
//! snapping.

use crate::platform::geom::{Rect, logical_to_device};
use crate::platform::wire::Reader;
use crate::session::{PickWindow, WindowRef};

/// The most windows one answer keeps. The list is topmost first, so what a
/// longer answer loses is buried under thousands of others.
pub const MAX_WINDOWS: usize = 4096;

/// One window of the compositor's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    /// Global logical pixels.
    pub rect: Rect,
    pub window: WindowRef,
}

/// One window event's arguments: x, y, width, height, app_id and title. None
/// when the body is cut short, a string is not UTF-8, or the size is not
/// positive. An empty app id reads as unknown, and an empty title as none.
pub fn parse_window(body: &[u8]) -> Option<WindowInfo> {
    let mut r = Reader::new(body);
    let x = r.i32().ok()?;
    let y = r.i32().ok()?;
    let w = r.i32().ok()?;
    let h = r.i32().ok()?;
    let app_id = r.string().ok()?;
    let title = r.string().ok()?;
    if w <= 0 || h <= 0 {
        return None;
    }
    let app_id = if app_id.is_empty() { "unknown" } else { app_id };
    Some(WindowInfo {
        rect: Rect::new(x, y, w, h),
        window: WindowRef {
            app_id: app_id.to_owned(),
            title: (!title.is_empty()).then(|| title.to_owned()),
        },
    })
}

/// A global logical rect in an output's device pixels, given the output's
/// logical position and scale. Each edge rounds half up on its own, so
/// adjacent windows stay adjacent.
pub fn to_output(rect: Rect, origin: (i32, i32), s: f64) -> Rect {
    let edge = |v: i32, o: i32| logical_to_device(f64::from(v - o), s);
    let x0 = edge(rect.x, origin.0);
    let y0 = edge(rect.y, origin.1);
    let x1 = edge(rect.right(), origin.0);
    let y1 = edge(rect.bottom(), origin.1);
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// The windows on one output, topmost first, in its device pixels.
pub fn pick_list(
    windows: &[WindowInfo],
    origin: (i32, i32),
    s: f64,
    size: (i32, i32),
) -> Vec<PickWindow> {
    let bounds = Rect::new(0, 0, size.0, size.1);
    windows
        .iter()
        .map(|w| PickWindow {
            rect: to_output(w.rect, origin, s),
            window: w.window.clone(),
        })
        .filter(|p| p.rect.intersects(&bounds))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::platform::geom::{Point, Rect};
    use crate::platform::wire::{Arg, encode};
    use crate::session::{Output, PickWindow, WindowRef};
    use crate::windows::*;

    /// A window event's body, encoded the way the wire carries it.
    fn window_event(x: i32, y: i32, w: i32, h: i32, app_id: &str, title: &str) -> Vec<u8> {
        let mut buf = Vec::new();
        encode(
            &mut buf,
            0xff00_0001,
            0,
            &[
                Arg::Int(x),
                Arg::Int(y),
                Arg::Int(w),
                Arg::Int(h),
                Arg::Str(app_id),
                Arg::Str(title),
            ],
        )
        .expect("encode");
        buf.split_off(8)
    }

    fn info(n: u32, rect: Rect) -> WindowInfo {
        WindowInfo {
            rect,
            window: WindowRef {
                app_id: format!("app{n}"),
                title: None,
            },
        }
    }

    fn app_ids(picks: &[PickWindow]) -> Vec<&str> {
        picks.iter().map(|p| p.window.app_id.as_str()).collect()
    }

    #[test]
    fn a_window_event_decodes_with_every_field() {
        let body = window_event(-20, 22, 1180, 690, "editor", "Example");
        assert_eq!(
            parse_window(&body),
            Some(WindowInfo {
                rect: Rect::new(-20, 22, 1180, 690),
                window: WindowRef {
                    app_id: "editor".into(),
                    title: Some("Example".into()),
                },
            })
        );
    }

    #[test]
    fn an_empty_app_id_reads_as_unknown_and_an_empty_title_as_none() {
        let body = window_event(0, 0, 10, 10, "", "");
        let w = parse_window(&body).expect("window").window;
        assert_eq!((w.app_id.as_str(), w.title), ("unknown", None));
    }

    #[test]
    fn a_window_without_a_positive_size_or_a_whole_body_is_dropped() {
        assert_eq!(parse_window(&window_event(0, 0, 0, 10, "a", "b")), None);
        assert_eq!(parse_window(&window_event(0, 0, 10, -1, "a", "b")), None);
        let body = window_event(0, 0, 10, 10, "app", "title");
        assert_eq!(parse_window(body.get(..body.len() - 4).expect("cut")), None);
    }

    #[test]
    fn the_pick_list_keeps_the_compositors_order() {
        let windows = [
            info(0, Rect::new(10, 10, 50, 50)),
            info(1, Rect::new(0, 0, 100, 100)),
        ];
        let picks = pick_list(&windows, (0, 0), 1.0, (1280, 720));
        assert_eq!(app_ids(&picks), ["app0", "app1"]);
    }

    #[test]
    fn picking_is_inclusive_at_the_top_left_and_exclusive_at_the_bottom_right() {
        let windows = [info(1, Rect::new(10, 20, 100, 50))];
        let out = Output {
            logical: Rect::new(0, 0, 1280, 720),
            width: 1280,
            height: 720,
            s: 1.0,
            windows: pick_list(&windows, (0, 0), 1.0, (1280, 720)),
        };
        assert!(out.window_at(Point::new(10, 20)).is_some());
        assert!(out.window_at(Point::new(109, 69)).is_some());
        assert!(out.window_at(Point::new(110, 20)).is_none());
        assert!(out.window_at(Point::new(10, 70)).is_none());
    }

    #[test]
    fn logical_rects_convert_to_device_pixels_with_rounding() {
        // At 1.5: 11 -> 16.5 -> 17, and the far edge 11 + 21 = 32 -> 48.
        assert_eq!(
            to_output(Rect::new(11, 3, 21, 5), (0, 0), 1.5),
            Rect::new(17, 5, 31, 7)
        );
        // An output to the right subtracts its origin first.
        assert_eq!(
            to_output(Rect::new(1300, 0, 100, 100), (1280, 0), 1.0),
            Rect::new(20, 0, 100, 100)
        );
    }

    #[test]
    fn windows_off_an_output_are_not_listed_for_it() {
        let windows = [
            info(1, Rect::new(0, 0, 1280, 720)),
            info(2, Rect::new(1280, 0, 1280, 720)),
        ];
        let right = pick_list(&windows, (1280, 0), 1.0, (1280, 720));
        assert_eq!(app_ids(&right), ["app2"]);
    }
}
