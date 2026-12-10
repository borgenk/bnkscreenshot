//! The drawing style: which tool draws, and the color, size and outline a
//! drawing is made with. Pure values; theme holds the pixels they map to.

/// What a press inside the selection makes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    /// A drag picks what it encloses; a drag on something picked moves
    /// everything picked.
    Select,
    /// A click drops a numbered marker, a drag draws a numbered area.
    Comment,
    Arrow,
    Line,
    Text,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Select => "select",
            Tool::Comment => "comment",
            Tool::Arrow => "arrow",
            Tool::Line => "line",
            Tool::Text => "text",
        }
    }
}

/// One of the eight drawing colors.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Swatch {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Black,
    White,
}

impl Swatch {
    /// Palette order, which is also the 1 to 8 key order.
    pub const ALL: [Swatch; 8] = [
        Swatch::Red,
        Swatch::Orange,
        Swatch::Yellow,
        Swatch::Green,
        Swatch::Blue,
        Swatch::Purple,
        Swatch::Black,
        Swatch::White,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Swatch::Red => "red",
            Swatch::Orange => "orange",
            Swatch::Yellow => "yellow",
            Swatch::Green => "green",
            Swatch::Blue => "blue",
            Swatch::Purple => "purple",
            Swatch::Black => "black",
            Swatch::White => "white",
        }
    }

    /// The opaque color as 0xAARRGGBB.
    pub fn argb(self) -> u32 {
        match self {
            Swatch::Red => 0xffef4444,
            Swatch::Orange => 0xfff97316,
            Swatch::Yellow => 0xfffacc15,
            Swatch::Green => 0xff22c55e,
            Swatch::Blue => 0xff3b82f6,
            Swatch::Purple => 0xffa855f7,
            Swatch::Black => 0xff18181b,
            Swatch::White => 0xffffffff,
        }
    }

    /// The border drawn around this color: white, or near-black for colors
    /// whose relative luminance is above 0.6, so the border always contrasts.
    pub fn outline_argb(self) -> u32 {
        if relative_luminance(self.argb()) > 0.6 {
            0xff18181b
        } else {
            0xffffffff
        }
    }
}

/// WCAG relative luminance of an sRGB color.
fn relative_luminance(argb: u32) -> f64 {
    let channel = |shift: u32| {
        let c = f64::from((argb >> shift) & 0xff) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

/// The size step shared by stroke width and text size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Small,
    Medium,
    Large,
    Huge,
}

impl Size {
    pub const ALL: [Size; 4] = [Size::Small, Size::Medium, Size::Large, Size::Huge];

    /// The position in Size::ALL, which lists the sizes in declaration order.
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Size::Small => "small",
            Size::Medium => "medium",
            Size::Large => "large",
            Size::Huge => "huge",
        }
    }

    /// Stroke width of arrows and lines, in logical pixels.
    pub fn stroke(self) -> f64 {
        match self {
            Size::Small => 3.0,
            Size::Medium => 5.0,
            Size::Large => 8.0,
            Size::Huge => 12.0,
        }
    }

    /// Text size of drawn text, in logical pixels.
    pub fn text_px(self) -> f64 {
        match self {
            Size::Small => 16.0,
            Size::Medium => 22.0,
            Size::Large => 30.0,
            Size::Huge => 42.0,
        }
    }

    /// The next size up or down, stopping at the ends.
    pub fn step(self, up: bool) -> Size {
        let i = self.index();
        let j = if up {
            (i + 1).min(Size::ALL.len() - 1)
        } else {
            i.saturating_sub(1)
        };
        Size::ALL.get(j).copied().unwrap_or(self)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Style {
    pub color: Swatch,
    pub size: Size,
    pub outline: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            color: Swatch::Red,
            size: Size::Medium,
            outline: true,
        }
    }
}

impl Style {
    /// Border width around a stroke of width w (both logical).
    pub fn stroke_outline(stroke: f64) -> f64 {
        (0.4 * stroke).max(2.0)
    }

    /// Border width around text of size px (both logical).
    pub fn text_outline(px: f64) -> f64 {
        (0.1 * px).max(2.0)
    }
}

#[cfg(test)]
mod tests {
    use crate::style::*;

    #[test]
    fn light_colors_get_a_dark_outline_and_the_rest_a_white_one() {
        assert_eq!(Swatch::Yellow.outline_argb(), 0xff18181b);
        assert_eq!(Swatch::White.outline_argb(), 0xff18181b);
        for s in [
            Swatch::Red,
            Swatch::Orange,
            Swatch::Green,
            Swatch::Blue,
            Swatch::Purple,
            Swatch::Black,
        ] {
            assert_eq!(s.outline_argb(), 0xffffffff, "{}", s.name());
        }
    }

    #[test]
    fn size_steps_stop_at_the_ends() {
        assert_eq!(Size::Small.step(false), Size::Small);
        assert_eq!(Size::Small.step(true), Size::Medium);
        assert_eq!(Size::Large.step(true), Size::Huge);
        assert_eq!(Size::Huge.step(true), Size::Huge);
    }

    #[test]
    fn a_size_indexes_its_place_in_the_list() {
        for (i, size) in Size::ALL.into_iter().enumerate() {
            assert_eq!(size.index(), i, "{}", size.name());
        }
    }

    #[test]
    fn sizes_grow_monotonically() {
        for pair in Size::ALL.windows(2) {
            assert!(pair[0].stroke() < pair[1].stroke());
            assert!(pair[0].text_px() < pair[1].text_px());
        }
    }
}
