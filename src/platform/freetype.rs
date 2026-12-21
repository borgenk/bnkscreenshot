//! Glyph rasterization through FreeType: a font file opened at a device pixel
//! size gives line metrics, pen advances, and 8-bit gray coverage per
//! character. Placement is per character by advance, with no kerning or
//! shaping.
//!
//! FreeType exposes glyph data as struct fields reached from the face pointer
//! (face->glyph->bitmap, face->size->metrics). The repr(C) structs below mirror
//! those layouts up to the last field read; FreeType allocates the full
//! structs. Fields that only place the read ones at their offsets carry a
//! leading underscore, and the tests pin every read offset against the C
//! headers.
//!
//! A character the face has no glyph for draws and measures as a question
//! mark, so missing text stays visible and measuring agrees with drawing.

use core::ffi::{c_char, c_int, c_long, c_short, c_uint, c_ulong, c_ushort, c_void};
use core::ptr::{self, NonNull};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::rc::Rc;

use crate::platform::error::{Error, Result};
use crate::platform::fontconfig::{self, FontFile, Weight};

type FtError = c_int;
type FtLibrary = *mut c_void;

/// Rasterize to a coverage bitmap as part of the load.
const FT_LOAD_RENDER: i32 = 1 << 2;
/// Take the outline even where the face has an embedded bitmap strike, so
/// every glyph renders to 8-bit gray and measures as it draws.
const FT_LOAD_NO_BITMAP: i32 = 1 << 3;
/// One coverage byte per pixel.
const FT_PIXEL_MODE_GRAY: u8 = 2;

/// How every glyph loads, to measure or to draw: drawing only adds
/// FT_LOAD_RENDER, so the pen moves by the advance of the ink drawn.
const GLYPH_LOAD: i32 = FT_LOAD_NO_BITMAP;

/// What a character the face cannot draw is drawn as.
const MISSING_GLYPH: char = '?';

/// How many advances a face keeps before it empties its cache: far more
/// distinct characters than one frame measures.
const ADVANCE_CAP: usize = 4096;

#[link(name = "freetype")]
unsafe extern "C" {
    fn FT_Init_FreeType(library: *mut FtLibrary) -> FtError;
    fn FT_Done_FreeType(library: FtLibrary) -> FtError;
    fn FT_New_Face(
        library: FtLibrary,
        path: *const c_char,
        face_index: c_long,
        face: *mut *mut FtFaceRec,
    ) -> FtError;
    fn FT_Done_Face(face: *mut FtFaceRec) -> FtError;
    fn FT_Set_Pixel_Sizes(face: *mut FtFaceRec, width: c_uint, height: c_uint) -> FtError;
    fn FT_Load_Char(face: *mut FtFaceRec, char_code: c_ulong, load_flags: i32) -> FtError;
    fn FT_Get_Char_Index(face: *mut FtFaceRec, char_code: c_ulong) -> c_uint;
}

/// FT_Generic.
#[repr(C)]
struct FtGeneric {
    _data: *mut c_void,
    _finalizer: *mut c_void,
}

/// FT_Vector, in 26.6 fixed point where it holds a distance.
#[repr(C)]
struct FtVector {
    x: c_long,
    _y: c_long,
}

/// FT_Bitmap.
#[repr(C)]
struct FtBitmap {
    rows: c_uint,
    width: c_uint,
    /// Bytes from one row to the next; negative when the rows are stored
    /// bottom up, with buffer at the last.
    pitch: c_int,
    buffer: *const u8,
    _num_grays: c_ushort,
    pixel_mode: u8,
    _palette_mode: u8,
    _palette: *mut c_void,
}

impl FtBitmap {
    /// The rows top down, the first row_bytes of each, or None when FreeType
    /// gave no buffer or a row would not fit in the pitch.
    fn rows_top_down(&self, row_bytes: usize) -> Option<impl Iterator<Item = &[u8]>> {
        let stride = self.pitch.unsigned_abs() as usize;
        if self.buffer.is_null() || row_bytes > stride {
            return None;
        }
        let rows = self.rows as usize;
        let bottom_up = self.pitch < 0;
        Some((0..rows).map(move |y| {
            let line = if bottom_up { rows - 1 - y } else { y };
            // SAFETY: FreeType's buffer holds rows lines of |pitch| bytes in
            // memory order, so line starts line * |pitch| bytes in and its
            // first row_bytes <= |pitch| bytes lie inside it. The slice
            // borrows the bitmap, whose buffer lives until the glyph slot's
            // next load.
            unsafe { std::slice::from_raw_parts(self.buffer.add(line * stride), row_bytes) }
        }))
    }
}

/// FT_Size_Metrics. The distances are 26.6 fixed point.
#[repr(C)]
struct FtSizeMetrics {
    _x_ppem: c_ushort,
    _y_ppem: c_ushort,
    _x_scale: c_long,
    _y_scale: c_long,
    ascender: c_long,
    descender: c_long,
    height: c_long,
    _max_advance: c_long,
}

/// The start of FT_GlyphSlotRec, through bitmap_top.
#[repr(C)]
struct FtGlyphSlotRec {
    _library: *mut c_void,
    _face: *mut c_void,
    _next: *mut c_void,
    _glyph_index: c_uint,
    _generic: FtGeneric,
    _metrics: [c_long; 8],
    _linear_hori_advance: c_long,
    _linear_vert_advance: c_long,
    advance: FtVector,
    _format: c_int,
    bitmap: FtBitmap,
    bitmap_left: c_int,
    bitmap_top: c_int,
}

/// The start of FT_SizeRec, through metrics.
#[repr(C)]
struct FtSizeRec {
    _face: *mut c_void,
    _generic: FtGeneric,
    metrics: FtSizeMetrics,
}

/// The start of FT_FaceRec, through size.
#[repr(C)]
struct FtFaceRec {
    _num_faces: c_long,
    _face_index: c_long,
    _face_flags: c_long,
    _style_flags: c_long,
    _num_glyphs: c_long,
    _family_name: *mut c_char,
    _style_name: *mut c_char,
    _num_fixed_sizes: c_int,
    _available_sizes: *mut c_void,
    _num_charmaps: c_int,
    _charmaps: *mut c_void,
    _generic: FtGeneric,
    _bbox: [c_long; 4],
    _units_per_em: c_ushort,
    _ascender: c_short,
    _descender: c_short,
    _height: c_short,
    _max_advance_width: c_short,
    _max_advance_height: c_short,
    _underline_position: c_short,
    _underline_thickness: c_short,
    glyph: *mut FtGlyphSlotRec,
    size: *mut FtSizeRec,
}

/// A rasterized glyph, owned so no reference into FreeType memory escapes.
/// coverage is packed top down, width bytes per row, rows rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    /// From the pen to the bitmap's left edge, in pixels.
    pub left: i32,
    /// From the baseline up to the bitmap's top edge, in pixels.
    pub top: i32,
    pub width: usize,
    pub rows: usize,
    /// How far the pen moves, in pixels.
    pub advance: f32,
    pub coverage: Vec<u8>,
}

impl Glyph {
    fn empty(advance: f32) -> Self {
        Self {
            left: 0,
            top: 0,
            width: 0,
            rows: 0,
            advance,
            coverage: Vec::new(),
        }
    }
}

/// A face's line metrics at its pixel size, in whole pixels.
///
/// baseline is the distance from the top of a line box down to the baseline.
/// The font's line gap (line_height - ascent - descent) goes above the ascent,
/// which seats the descent on the box's bottom edge:
///
/// ```text
///   ┌──────────────┐  top of the line box
///   │              │  line gap
///   │  ┬─┐  ┬      │  ascent
///   │  ├─┘  │ ┌┐   │
///   ├──┴────┴─┴┴───┤  baseline
///   │          ┘   │  descent
///   └──────────────┘  bottom, the next line's top
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Metrics {
    /// From the baseline up to the top of the tallest ink.
    pub ascent: i32,
    /// From the baseline down to the bottom of the lowest ink, positive.
    pub descent: i32,
    /// Baseline to baseline, at least ascent + descent.
    pub line_height: i32,
    pub baseline: i32,
}

/// The font files for each weight of one family.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FontFiles {
    pub regular: FontFile,
    pub medium: FontFile,
    pub bold: FontFile,
}

impl FontFiles {
    /// Resolve family at each weight through fontconfig. A weight the family
    /// lacks gets the nearest cut it has.
    pub fn resolve(family: &str) -> Result<Self> {
        let at = |weight| {
            fontconfig::match_family(family, weight)
                .ok_or_else(|| Error::msg(format!("fontconfig resolves no font for {family}")))
        };
        Ok(Self {
            regular: at(Weight::Regular)?,
            medium: at(Weight::Medium)?,
            bold: at(Weight::Bold)?,
        })
    }

    /// One file for every weight.
    #[cfg(test)]
    pub fn single(file: FontFile) -> Self {
        Self {
            regular: file.clone(),
            medium: file.clone(),
            bold: file,
        }
    }

    fn at(&self, weight: Weight) -> &FontFile {
        match weight {
            Weight::Regular => &self.regular,
            Weight::Medium => &self.medium,
            Weight::Bold => &self.bold,
        }
    }
}

/// Which opened face text draws in: a weight at a device pixel size.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FaceKey {
    pub size: u32,
    pub weight: Weight,
}

/// Owned FreeType library handle shared by every face in one Fonts set.
struct Library {
    raw: NonNull<c_void>,
}

impl Library {
    fn new() -> Result<Rc<Self>> {
        let mut raw: FtLibrary = ptr::null_mut();
        // SAFETY: raw is a live local FreeType writes the handle through;
        // a nonzero return is a failure.
        let err = unsafe { FT_Init_FreeType(&mut raw) };
        let raw = NonNull::new(raw)
            .filter(|_| err == 0)
            .ok_or_else(|| Error::msg("FT_Init_FreeType failed"))?;
        Ok(Rc::new(Self { raw }))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: raw came from FT_Init_FreeType and is released once, after
        // every Face holding an Rc<Library> has dropped its FT_Face.
        unsafe {
            FT_Done_FreeType(self.raw.as_ptr());
        }
    }
}

/// One face of a font file at one pixel size, holding a shared reference to
/// the FreeType library that owns it.
pub struct Face {
    face: NonNull<FtFaceRec>,
    // Kept alive until after Face::drop calls FT_Done_Face.
    _library: Rc<Library>,
    /// Pen advances by character. The advance is fixed for a face at a fixed
    /// size, and layout measures far more often than it draws, so a repeat
    /// measure is a map hit. Emptied at ADVANCE_CAP, since text from outside
    /// can hold any character.
    advances: RefCell<HashMap<char, f32>>,
}

impl Face {
    /// Open face file.index of file.path at pixel_size under a fresh library.
    #[cfg(test)]
    pub fn open(file: &FontFile, pixel_size: u32) -> Result<Self> {
        let library = Library::new()?;
        Self::open_in(&library, file, pixel_size)
    }

    /// Open face file.index of file.path at pixel_size inside library.
    /// FreeType maps the file itself, so its pages are shared with every other
    /// process using the font.
    fn open_in(library: &Rc<Library>, file: &FontFile, pixel_size: u32) -> Result<Self> {
        let path = &file.path;
        if pixel_size == 0 {
            return Err(Error::msg(format!("{} at 0 px", path.display())));
        }
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| Error::msg(format!("font path {} holds a NUL", path.display())))?;

        let mut face: *mut FtFaceRec = ptr::null_mut();
        // SAFETY: library.raw is live; c_path is NUL-terminated and outlives
        // the call; face is a live local FreeType writes the handle through.
        let err = unsafe {
            FT_New_Face(
                library.raw.as_ptr(),
                c_path.as_ptr(),
                c_long::from(file.index),
                &mut face,
            )
        };
        let Some(face) = NonNull::new(face).filter(|_| err == 0) else {
            return Err(Error::msg(format!(
                "FreeType cannot open face {} of {}",
                file.index,
                path.display()
            )));
        };
        // Owned from here, so an error below releases the face while keeping
        // the shared library alive until after FT_Done_Face.
        let face = Self {
            face,
            _library: Rc::clone(library),
            advances: RefCell::new(HashMap::new()),
        };
        // SAFETY: the face is live; a width of 0 follows the height.
        let err = unsafe { FT_Set_Pixel_Sizes(face.face.as_ptr(), 0, pixel_size) };
        if err != 0 {
            return Err(Error::msg(format!(
                "{} cannot be sized to {pixel_size} px",
                path.display()
            )));
        }
        Ok(face)
    }

    /// Whether the face's character map has a glyph for ch. A character it
    /// lacks maps to glyph 0, .notdef.
    pub fn has_glyph(&self, ch: char) -> bool {
        // SAFETY: the face is live; the call is a read-only cmap lookup.
        unsafe { FT_Get_Char_Index(self.face.as_ptr(), c_ulong::from(u32::from(ch))) != 0 }
    }

    /// The character drawn for ch.
    fn drawn(&self, ch: char) -> char {
        if self.has_glyph(ch) {
            ch
        } else {
            MISSING_GLYPH
        }
    }

    /// Load the glyph drawn for ch into the face's glyph slot and read it
    /// with read. None when the load fails.
    fn with_loaded<T>(
        &self,
        ch: char,
        flags: i32,
        read: impl FnOnce(&FtGlyphSlotRec) -> T,
    ) -> Option<T> {
        let code = c_ulong::from(u32::from(self.drawn(ch)));
        // SAFETY: the face is live; the load fills the face's glyph slot.
        if unsafe { FT_Load_Char(self.face.as_ptr(), code, flags) } != 0 {
            return None;
        }
        // SAFETY: after a successful load face->glyph points at the filled
        // slot, which stays valid and unchanged until the next load on this
        // face; the borrow ends inside this call.
        let slot = NonNull::new(unsafe { (*self.face.as_ptr()).glyph })?;
        // SAFETY: as above.
        Some(read(unsafe { slot.as_ref() }))
    }

    /// The glyph for ch, rasterized and copied out. A failed load or a
    /// character without ink yields an empty glyph that still advances.
    pub fn rasterize(&self, ch: char) -> Glyph {
        self.with_loaded(ch, GLYPH_LOAD | FT_LOAD_RENDER, |slot| {
            let advance = slot.advance.x as f32 / 64.0;
            let bitmap = &slot.bitmap;
            let (width, rows) = (bitmap.width as usize, bitmap.rows as usize);
            let coverage = copy_coverage(bitmap);
            // Coverage is one byte per pixel only in the gray mode, and a
            // bitmap the copy could not back has no pixels to give.
            if bitmap.pixel_mode != FT_PIXEL_MODE_GRAY || coverage.len() != width * rows {
                return Glyph::empty(advance);
            }
            Glyph {
                left: slot.bitmap_left,
                top: slot.bitmap_top,
                width,
                rows,
                advance,
                coverage,
            }
        })
        .unwrap_or_else(|| Glyph::empty(0.0))
    }

    /// How far ch moves the pen, in pixels, cached per character. Zero when
    /// the glyph does not load.
    pub fn advance(&self, ch: char) -> f32 {
        if let Some(&advance) = self.advances.borrow().get(&ch) {
            return advance;
        }
        let advance = self
            .with_loaded(ch, GLYPH_LOAD, |slot| slot.advance.x as f32 / 64.0)
            .unwrap_or(0.0);
        let mut advances = self.advances.borrow_mut();
        if advances.len() >= ADVANCE_CAP {
            advances.clear();
        }
        advances.insert(ch, advance);
        advance
    }

    /// The line metrics: ascent and descent rounded up to whole pixels, and a
    /// line height held to at least their sum, since FreeType rounds the
    /// height separately and can report it a pixel short.
    pub fn metrics(&self) -> Metrics {
        // SAFETY: the face is live and sized, so face->size points at its
        // size record; the three values are copied out.
        let size = NonNull::new(unsafe { (*self.face.as_ptr()).size });
        let (ascender, descender, height) = size.map_or((0, 0, 0), |size| {
            // SAFETY: as above.
            let m = unsafe { &size.as_ref().metrics };
            (m.ascender, m.descender, m.height)
        });
        let ascent = (ascender as f32 / 64.0).ceil() as i32;
        let descent = (-(descender as f32 / 64.0)).ceil() as i32;
        let line_height =
            ((height as f32 / 64.0).ceil() as i32).max(ascent.saturating_add(descent));
        Metrics {
            ascent,
            descent,
            line_height,
            baseline: line_height.saturating_sub(descent),
        }
    }
}

impl Drop for Face {
    fn drop(&mut self) {
        // SAFETY: self.face came from FT_New_Face on self._library and is
        // released once; Rust runs Drop::drop before dropping struct fields,
        // so self._library stays alive through FT_Done_Face.
        unsafe {
            FT_Done_Face(self.face.as_ptr());
        }
    }
}

/// Copy a gray bitmap into packed top-down coverage of width * rows bytes, or
/// nothing when FreeType gave no buffer.
fn copy_coverage(bitmap: &FtBitmap) -> Vec<u8> {
    let width = bitmap.width as usize;
    let Some(rows) = bitmap.rows_top_down(width) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(width * bitmap.rows as usize);
    for row in rows {
        out.extend_from_slice(row);
    }
    out
}

/// The faces text draws in, opened once per key.
pub struct Fonts {
    /// The first key's face, which also stands in for a key never opened.
    first: (FaceKey, Face),
    rest: Vec<(FaceKey, Face)>,
}

impl Fonts {
    /// Open files at each key under one shared FreeType library; a duplicate
    /// key opens once. At least one key is needed, and every size must be
    /// nonzero.
    pub fn open(files: &FontFiles, keys: &[FaceKey]) -> Result<Self> {
        if keys.is_empty() {
            return Err(Error::msg("fonts need at least one face"));
        }
        let library = Library::new()?;
        let mut opened: Vec<(FaceKey, Face)> = Vec::with_capacity(keys.len());
        for &key in keys {
            if opened.iter().any(|(other, _)| *other == key) {
                continue;
            }
            opened.push((
                key,
                Face::open_in(&library, files.at(key.weight), key.size)?,
            ));
        }
        let mut opened = opened.into_iter();
        let first = opened
            .next()
            .ok_or_else(|| Error::msg("fonts need at least one face"))?;
        Ok(Self {
            first,
            rest: opened.collect(),
        })
    }

    /// The face for key, or the first key's face when key was not opened, so
    /// a lookup cannot fail.
    pub fn face(&self, key: FaceKey) -> &Face {
        let (_, face) = std::iter::once(&self.first)
            .chain(&self.rest)
            .find(|(opened, _)| *opened == key)
            .unwrap_or(&self.first);
        face
    }
}

#[cfg(test)]
mod tests {
    use core::mem::{offset_of, size_of};
    use std::path::PathBuf;

    use crate::platform::freetype::*;

    fn fixture() -> FontFile {
        FontFile {
            path: PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/test-font.ttf"
            )),
            index: 0,
        }
    }

    fn open(size: u32) -> Face {
        Face::open(&fixture(), size).expect("the fixture font opens")
    }

    /// offsetof and sizeof over freetype.h from a C compiler, LP64. The
    /// partial mirrors stop at their last field read, so their sizes are the
    /// end of that field.
    #[test]
    fn struct_layouts_match_the_c_abi() {
        assert_eq!(size_of::<FtGeneric>(), 16);
        assert_eq!(size_of::<FtVector>(), 16);
        assert_eq!(size_of::<FtBitmap>(), 40);
        assert_eq!(offset_of!(FtBitmap, rows), 0);
        assert_eq!(offset_of!(FtBitmap, width), 4);
        assert_eq!(offset_of!(FtBitmap, pitch), 8);
        assert_eq!(offset_of!(FtBitmap, buffer), 16);
        assert_eq!(offset_of!(FtBitmap, pixel_mode), 26);
        assert_eq!(size_of::<FtSizeMetrics>(), 56);
        assert_eq!(offset_of!(FtSizeMetrics, ascender), 24);
        assert_eq!(offset_of!(FtSizeMetrics, descender), 32);
        assert_eq!(offset_of!(FtSizeMetrics, height), 40);
        assert_eq!(offset_of!(FtSizeRec, metrics), 24);
        assert_eq!(size_of::<FtSizeRec>(), 80);
        assert_eq!(offset_of!(FtGlyphSlotRec, advance), 128);
        assert_eq!(offset_of!(FtGlyphSlotRec, bitmap), 152);
        assert_eq!(offset_of!(FtGlyphSlotRec, bitmap_left), 192);
        assert_eq!(offset_of!(FtGlyphSlotRec, bitmap_top), 196);
        assert_eq!(size_of::<FtGlyphSlotRec>(), 200);
        assert_eq!(offset_of!(FtFaceRec, glyph), 152);
        assert_eq!(offset_of!(FtFaceRec, size), 160);
        assert_eq!(size_of::<FtFaceRec>(), 168);
    }

    #[test]
    fn a_letter_rasterizes_to_ink_that_advances() {
        let face = open(16);
        let g = face.rasterize('A');
        assert!(g.rows > 0 && g.width > 0, "A has ink");
        assert_eq!(g.coverage.len(), g.rows * g.width);
        assert!(g.coverage.contains(&255), "some pixels are fully covered");
        assert!(
            g.coverage.iter().any(|&c| c > 0 && c < 255),
            "and some partly"
        );
        assert!(g.advance > 0.0);
    }

    #[test]
    fn rasterizing_is_deterministic() {
        let face = open(16);
        assert_eq!(face.rasterize('g'), face.rasterize('g'));
    }

    #[test]
    fn a_space_is_blank_but_advances() {
        let face = open(16);
        let g = face.rasterize(' ');
        assert_eq!((g.width, g.rows), (0, 0));
        assert!(g.coverage.is_empty());
        assert!(g.advance > 0.0);
    }

    #[test]
    fn every_ascii_glyph_measures_as_it_draws() {
        for size in [10, 13, 16, 21, 32] {
            let face = open(size);
            for ch in ' '..='~' {
                assert_eq!(
                    face.advance(ch),
                    face.rasterize(ch).advance,
                    "{size} px {ch:?}"
                );
            }
            assert_eq!(face.advances.borrow().len(), 95, "one cached entry each");
        }
    }

    #[test]
    fn the_advance_cache_stops_at_its_cap_and_still_measures_the_same() {
        let face = open(13);
        let before = face.advance('A');
        for ch in ('\u{100}'..).take(ADVANCE_CAP + 100) {
            face.advance(ch);
            let cached = face.advances.borrow().len();
            assert!(cached <= ADVANCE_CAP, "{cached} advances");
        }
        assert_eq!(face.advance('A'), before);
    }

    #[test]
    fn ascii_ink_lands_inside_its_line_box_at_every_size() {
        for size in 10u32..=40 {
            let face = open(size);
            let m = face.metrics();
            assert_eq!(m.baseline, m.line_height - m.descent);
            assert!(m.line_height >= m.ascent + m.descent);
            // The fixture's vertical bar is drawn past the font's own descender
            // and pokes a pixel out at some sizes whatever the metrics say.
            for ch in ('!'..='~').filter(|&ch| ch != '|') {
                let g = face.rasterize(ch);
                if g.rows == 0 {
                    continue;
                }
                let top = m.baseline - g.top;
                let bottom = top + g.rows as i32;
                assert!(
                    top >= 0 && bottom <= m.line_height,
                    "{size} px {ch:?}: ink spans {top}..{bottom} outside 0..{}",
                    m.line_height
                );
            }
        }
    }

    #[test]
    fn metrics_grow_with_the_size() {
        let (small, large) = (open(16).metrics(), open(32).metrics());
        assert!(large.line_height > small.line_height);
        assert!(large.ascent > small.ascent);
        assert!(small.ascent > 0 && small.descent > 0);
    }

    #[test]
    fn a_missing_character_draws_and_measures_as_a_question_mark() {
        let face = open(16);
        for missing in ['中', 'é', '\u{e000}'] {
            assert!(!face.has_glyph(missing), "the fixture has no {missing:?}");
            assert_eq!(face.rasterize(missing), face.rasterize('?'));
            assert_eq!(face.advance(missing), face.advance('?'));
        }
        assert!(face.has_glyph('a'));
    }

    #[test]
    fn a_missing_file_or_a_zero_size_is_an_error() {
        let missing = FontFile {
            path: PathBuf::from("/nonexistent/font.ttf"),
            index: 0,
        };
        let err = Face::open(&missing, 16).err().expect("no such file");
        assert!(err.to_string().contains("/nonexistent/font.ttf"), "{err}");
        assert!(Face::open(&fixture(), 0).is_err());
        let bad_index = FontFile {
            index: 7,
            ..fixture()
        };
        assert!(Face::open(&bad_index, 16).is_err(), "a face the file lacks");
    }

    #[test]
    fn a_face_opens_from_a_non_utf8_path() {
        use std::os::unix::ffi::OsStringExt;

        let mut name = format!("bnkscreenshot-font-{}-", std::process::id()).into_bytes();
        name.push(0xff);
        name.extend_from_slice(b".ttf");
        let path = std::env::temp_dir().join(std::ffi::OsString::from_vec(name));
        std::fs::copy(fixture().path, &path).unwrap();
        let opened = Face::open(
            &FontFile {
                path: path.clone(),
                index: 0,
            },
            16,
        );
        std::fs::remove_file(path).unwrap();
        assert!(opened.expect("opens").has_glyph('a'));
    }

    /// A rows bottom-up bitmap has a negative pitch and buffer at its last
    /// row.
    #[test]
    fn coverage_copies_top_down_for_either_pitch_sign() {
        fn over(rows: c_uint, width: c_uint, pitch: c_int, buffer: *const u8) -> FtBitmap {
            FtBitmap {
                rows,
                width,
                pitch,
                buffer,
                _num_grays: 256,
                pixel_mode: FT_PIXEL_MODE_GRAY,
                _palette_mode: 0,
                _palette: ptr::null_mut(),
            }
        }
        // Three rows of three bytes, four bytes apart.
        let down = [1, 1, 1, 0, 2, 2, 2, 0, 3, 3, 3, 0, 0, 0, 0, 0];
        // The same rows bottom up, after two rows of something else.
        let up = [9, 9, 9, 9, 9, 9, 9, 9, 3, 3, 3, 0, 2, 2, 2, 0, 1, 1, 1, 0];
        let expected = [1, 1, 1, 2, 2, 2, 3, 3, 3];
        assert_eq!(copy_coverage(&over(3, 3, 4, down.as_ptr())), expected);
        assert_eq!(copy_coverage(&over(3, 3, -4, up[8..].as_ptr())), expected);
        assert!(copy_coverage(&over(3, 3, 4, ptr::null())).is_empty());
        assert!(
            copy_coverage(&over(3, 5, 4, down.as_ptr())).is_empty(),
            "a row wider than the pitch"
        );
    }

    /// A TrueType font whose 'A' is an outline 500 units wide on a 1000-unit
    /// em (8 px at 16 px), with a 1-bit bitmap strike at 16 px whose 'A'
    /// advances 11 px. No installed font pairs outlines with a strike, so the
    /// test builds one.
    fn font_with_a_bitmap_strike() -> Vec<u8> {
        let u16s = |v: &[u16]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        let i16s = |v: &[i16]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        let u32s = |v: &[u32]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        let head = [
            &u32s(&[0x0001_0000, 0x0001_0000, 0, 0x5F0F_3CF5])[..], // version, revision, checksum, magic
            &u16s(&[0, 1000]),                                      // flags, units per em
            &[0; 16],                                               // created, modified
            &i16s(&[0, 0, 500, 700]),                               // bounding box
            &u16s(&[0, 8]),                                         // style, smallest readable size
            &i16s(&[2, 0, 0]), // direction hint, short loca, glyph data format
        ]
        .concat();
        let hhea = [
            &u32s(&[0x0001_0000])[..],
            &i16s(&[800, -200, 0]), // ascender, descender, line gap
            &u16s(&[500]),          // widest advance
            &i16s(&[0, 0, 500, 1, 0, 0, 0, 0, 0, 0, 0]), // bearings, extent, caret, reserved, format
            &u16s(&[2]),                                 // metrics for both glyphs
        ]
        .concat();
        // Two glyphs, the outline one with 4 points in 1 contour, 2 zones.
        let maxp = [
            &u32s(&[0x0001_0000])[..],
            &u16s(&[2, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]),
        ]
        .concat();
        let hmtx = u16s(&[500, 0, 500, 0]);
        let cmap = [
            &u16s(&[0, 1, 3, 1])[..],       // one encoding, Windows Unicode BMP
            &u32s(&[12]),                   // its subtable
            &u16s(&[4, 32, 0, 4, 4, 1, 0]), // format 4, length, language, 2 segments
            &u16s(&[0x41, 0xFFFF, 0]),      // segment ends, pad
            &u16s(&[0x41, 0xFFFF]),         // segment starts
            &i16s(&[1 - 0x41, 1]),          // 'A' to glyph 1
            &u16s(&[0, 0]),
        ]
        .concat();
        // A rectangle, clockwise from the bottom left, as 16-bit deltas.
        let glyf = [
            &i16s(&[1, 50, 0, 450, 700])[..], // one contour, bounding box
            &u16s(&[3, 0]),                   // last point, no instructions
            &[1, 1, 1, 1],                    // all on the curve
            &i16s(&[50, 0, 400, 0]),
            &i16s(&[0, 700, 0, -700]),
            &[0, 0],
        ]
        .concat();
        let loca = u16s(&[0, 0, 18]); // glyph 0 is empty, glyph 1 is 36 bytes
        // Ascender 13, descender -3, widest 11, caret upright, max before 13,
        // min after -3.
        let line_metrics = [13, 0xFD, 11, 1, 0, 0, 0, 0, 13, 0xFD, 0, 0];
        let eblc = [
            &u32s(&[0x0002_0000, 1])[..], // version, one strike
            &u32s(&[56, 24, 1, 0]),       // index array offset and size, one subtable, color
            &line_metrics,
            &line_metrics,
            &u16s(&[1, 1]),  // glyphs 1 to 1
            &[16, 16, 1, 1], // 16 px, 1 bit, horizontal
            &u16s(&[1, 1]),  // the index array: glyph 1, its subtable 8 bytes on
            &u32s(&[8]),
            &u16s(&[1, 1]),    // index format 1, image format 1
            &u32s(&[4, 0, 7]), // images from EBDT offset 4, glyph 1 spans 0..7
        ]
        .concat();
        // Small metrics (2 rows of 2 pixels, bearings 0 and 2, advance 11),
        // a byte per row.
        let ebdt = [&u32s(&[0x0002_0000])[..], &[2, 2, 0, 2, 11, 0xC0, 0xC0]].concat();

        let tables = [
            (b"EBDT", ebdt),
            (b"EBLC", eblc),
            (b"cmap", cmap),
            (b"glyf", glyf),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
        ];
        let directory = 12 + 16 * tables.len();
        let mut font = [&u32s(&[0x0001_0000])[..], &u16s(&[9, 128, 3, 16])].concat();
        let mut data = Vec::new();
        for (tag, table) in &tables {
            let offset = u32::try_from(directory + data.len()).unwrap();
            let length = u32::try_from(table.len()).unwrap();
            font.extend_from_slice(*tag);
            font.extend(u32s(&[0, offset, length])); // FreeType ignores the checksum
            data.extend_from_slice(table);
            data.resize(data.len().next_multiple_of(4), 0);
        }
        font.extend(data);
        font
    }

    /// Drawing takes a glyph's outline where the face also has a bitmap
    /// strike, so measuring must too: measured from the strike, the pen would
    /// move 11 px past 8 px of ink.
    #[test]
    fn a_bitmap_strike_does_not_change_the_measured_advance() {
        let path = std::env::temp_dir().join(format!(
            "bnkscreenshot-strike-font-{}.ttf",
            std::process::id()
        ));
        std::fs::write(&path, font_with_a_bitmap_strike()).unwrap();
        let face = Face::open(
            &FontFile {
                path: path.clone(),
                index: 0,
            },
            16,
        );
        std::fs::remove_file(&path).unwrap();
        let face = face.expect("the font opens");
        let drawn = face.rasterize('A');
        assert!(drawn.rows > 0, "'A' draws from its outline");
        assert_eq!(drawn.advance, 8.0);
        assert_eq!(face.advance('A'), drawn.advance);
    }

    fn key(size: u32, weight: Weight) -> FaceKey {
        FaceKey { size, weight }
    }

    #[test]
    fn fonts_open_each_key_once_and_answer_an_unopened_one_with_the_first() {
        let files = FontFiles::single(fixture());
        let keys = [
            key(16, Weight::Regular),
            key(32, Weight::Medium),
            key(16, Weight::Regular),
        ];
        let fonts = Fonts::open(&files, &keys).expect("fonts open");
        assert_eq!(fonts.rest.len(), 1, "the duplicate key opened once");
        assert!(
            Rc::ptr_eq(&fonts.first.1._library, &fonts.rest[0].1._library),
            "every face shares one FreeType library"
        );
        assert_eq!(
            Rc::strong_count(&fonts.first.1._library),
            2,
            "only the opened faces hold references"
        );
        let small = fonts.face(key(16, Weight::Regular)).metrics();
        let large = fonts.face(key(32, Weight::Medium)).metrics();
        assert!(
            large.line_height > small.line_height,
            "each key at its size"
        );
        assert_eq!(
            fonts.face(key(99, Weight::Bold)).metrics(),
            small,
            "an unopened key gets the first face"
        );
    }

    #[test]
    fn fonts_refuse_no_keys_and_a_zero_size() {
        let files = FontFiles::single(fixture());
        assert!(Fonts::open(&files, &[]).is_err());
        assert!(Fonts::open(&files, &[key(0, Weight::Regular)]).is_err());
        assert!(Fonts::open(&files, &[key(16, Weight::Regular), key(0, Weight::Bold)]).is_err());
    }

    #[test]
    fn the_system_sans_serif_opens_at_every_weight() {
        let files = FontFiles::resolve("sans-serif").expect("sans-serif resolves");
        let keys = [
            key(16, Weight::Regular),
            key(16, Weight::Medium),
            key(16, Weight::Bold),
        ];
        let fonts = Fonts::open(&files, &keys).expect("the system font opens");
        for k in keys {
            let face = fonts.face(k);
            assert!(face.metrics().line_height > 0, "{k:?}");
            assert!(face.rasterize('m').coverage.iter().any(|&c| c > 0), "{k:?}");
        }
    }
}
