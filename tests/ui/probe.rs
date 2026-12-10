//! The app's probe lines, which it prints on stdout under BNKSCREENSHOT_PROBE=1,
//! parsed into their key=value fields.
//!
//! A frame line describes the state one output showed at one commit:
//!
//!   probe frame=12 output=HEADLESS-1 phase=annotating selection=100,100,400,300
//!     annotations=1 toolbar=eye@640,676;crop@676,676 ...
//!
//! The other lines mark the steps after it: "probe done" (the image is
//! exported) and "probe served" (a paste was answered). Values never hold
//! spaces. The readers return None for a field the line lacks, so a
//! wait can test any line without first asking what kind it is.

use std::path::PathBuf;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Frame,
    Done,
    Served,
}

#[derive(Clone, Debug)]
pub struct Probe {
    pub kind: Kind,
    fields: Vec<(String, String)>,
}

impl Probe {
    /// The probe line in line, or None for any other output.
    pub fn parse(line: &str) -> Option<Probe> {
        let rest = line.strip_prefix("probe ")?;
        let (kind, fields) = match rest.split_once(' ') {
            Some(("done", fields)) => (Kind::Done, fields),
            Some(("served", fields)) => (Kind::Served, fields),
            _ if rest.starts_with("frame=") => (Kind::Frame, rest),
            _ => return None,
        };
        let fields = (fields.split(' ').filter(|word| !word.is_empty()))
            .map(|word| {
                let (key, value) = word.split_once('=')?;
                Some((key.to_string(), value.to_string()))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Probe { kind, fields })
    }

    /// The raw value of key.
    pub fn get(&self, key: &str) -> Option<&str> {
        (self.fields.iter())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn number<T: FromStr>(&self, key: &str) -> Option<T> {
        self.get(key)?.parse().ok()
    }

    /// The frame number, counted across every output's commits.
    pub fn frame(&self) -> Option<u64> {
        self.number("frame")
    }

    pub fn output(&self) -> Option<&str> {
        self.get("output")
    }

    /// selecting, annotating, editing or text.
    pub fn phase(&self) -> Option<&str> {
        self.get("phase")
    }

    /// The selection as x, y, w, h in the output's device pixels. Only the
    /// line of the output that holds it has one.
    pub fn selection(&self) -> Option<(i32, i32, i32, i32)> {
        let mut parts = self.get("selection")?.split(',').map(|n| n.parse().ok());
        let rect = (
            parts.next()??,
            parts.next()??,
            parts.next()??,
            parts.next()??,
        );
        parts.next().is_none().then_some(rect)
    }

    /// How many markers and areas there are.
    pub fn annotations(&self) -> Option<usize> {
        self.number("annotations")
    }

    /// How many characters the open text field holds.
    pub fn field(&self) -> Option<usize> {
        self.number("field")
    }

    /// The position of name in a list of name@x,y entries under key, such as
    /// toolbar=, popup_buttons= or popover=: a button center in output-local
    /// logical pixels.
    pub fn point(&self, key: &str, name: &str) -> Option<(f64, f64)> {
        self.get(key)?.split(';').find_map(|entry| {
            let (entry_name, at) = entry.split_once('@')?;
            let (x, y) = at.split_once(',')?;
            (entry_name == name).then_some(())?;
            Some((x.parse().ok()?, y.parse().ok()?))
        })
    }

    /// Where the done line says the image was saved, or None if it was not.
    pub fn path(&self) -> Option<PathBuf> {
        self.get("path").filter(|p| *p != "-").map(PathBuf::from)
    }

    /// The exported image's size, from the done line.
    pub fn size(&self) -> Option<(u32, u32)> {
        Some((self.number("width")?, self.number("height")?))
    }

    /// The type a served line answered.
    pub fn mime(&self) -> Option<&str> {
        self.get("mime")
    }

    /// How many bytes a served line wrote.
    pub fn bytes(&self) -> Option<usize> {
        self.number("bytes")
    }
}
