//! Font discovery through libfontconfig: a family name and a weight resolve to
//! a font file under the system's fontconfig rules, the same rules every other
//! client follows.
//!
//! All fontconfig types used here are opaque handles.

use std::ffi::{CStr, CString, OsString};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr;

use core::ffi::{c_char, c_int, c_uchar};

/// An opaque fontconfig pattern: a bag of properties, both the query and the
/// answer.
#[repr(C)]
struct FcPattern {
    _opaque: [u8; 0],
}

/// An opaque fontconfig configuration. Every call passes null, the current
/// configuration.
#[repr(C)]
struct FcConfig {
    _opaque: [u8; 0],
}

// Property names from fontconfig.h, NUL-terminated for the C API.
const FC_FILE: &CStr = c"file";
const FC_INDEX: &CStr = c"index";
const FC_FAMILY: &CStr = c"family";
const FC_WEIGHT: &CStr = c"weight";
const FC_SLANT: &CStr = c"slant";

const FC_SLANT_ROMAN: c_int = 0;
/// FcMatchPattern: apply the substitutions meant for a query. The first value
/// of FcMatchKind.
const FC_MATCH_PATTERN: c_int = 0;
/// FcResultMatch: the property was found. The first value of FcResult.
const FC_RESULT_MATCH: c_int = 0;
const FC_TRUE: c_int = 1;

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcInit() -> c_int;
    fn FcPatternCreate() -> *mut FcPattern;
    fn FcPatternDestroy(pattern: *mut FcPattern);
    fn FcPatternAddString(
        pattern: *mut FcPattern,
        object: *const c_char,
        value: *const c_uchar,
    ) -> c_int;
    fn FcPatternAddInteger(pattern: *mut FcPattern, object: *const c_char, value: c_int) -> c_int;
    fn FcPatternGetString(
        pattern: *const FcPattern,
        object: *const c_char,
        index: c_int,
        value: *mut *mut c_uchar,
    ) -> c_int;
    fn FcPatternGetInteger(
        pattern: *const FcPattern,
        object: *const c_char,
        index: c_int,
        value: *mut c_int,
    ) -> c_int;
    fn FcConfigSubstitute(config: *mut FcConfig, pattern: *mut FcPattern, kind: c_int) -> c_int;
    fn FcDefaultSubstitute(pattern: *mut FcPattern);
    fn FcFontMatch(
        config: *mut FcConfig,
        pattern: *mut FcPattern,
        result: *mut c_int,
    ) -> *mut FcPattern;
}

/// The weights text is drawn in, on fontconfig's weight scale.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    Medium,
    Bold,
}

impl Weight {
    /// FC_WEIGHT_REGULAR, FC_WEIGHT_MEDIUM and FC_WEIGHT_BOLD.
    fn fc_weight(self) -> c_int {
        match self {
            Weight::Regular => 80,
            Weight::Medium => 100,
            Weight::Bold => 200,
        }
    }
}

/// A font file and the index of the face in it: 0 for a plain font, the face
/// of a collection or a named instance of a variable font otherwise.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct FontFile {
    pub path: PathBuf,
    pub index: i32,
}

/// The file fontconfig picks for family at weight, upright. A family the
/// system lacks, or a weight the family lacks, resolves to the nearest match
/// the rules allow, so a generic family such as sans-serif resolves on any
/// system with a font. None when fontconfig cannot load its configuration,
/// has no fonts, or family holds a NUL.
pub fn match_family(family: &str, weight: Weight) -> Option<FontFile> {
    // SAFETY: FcInit takes no arguments and is idempotent; it returns FcFalse
    // when the configuration cannot be loaded.
    if unsafe { FcInit() } != FC_TRUE {
        return None;
    }
    let family = CString::new(family).ok()?;
    let query = Pattern::new()?;
    // SAFETY: query is live; the property names are NUL-terminated literals,
    // and fontconfig copies family. The two
    // substitutions are the standard steps before a match: the system's rules,
    // then defaults for what they left unset.
    unsafe {
        if FcPatternAddString(query.0, FC_FAMILY.as_ptr(), family.as_ptr().cast()) != FC_TRUE
            || FcPatternAddInteger(query.0, FC_WEIGHT.as_ptr(), weight.fc_weight()) != FC_TRUE
            || FcPatternAddInteger(query.0, FC_SLANT.as_ptr(), FC_SLANT_ROMAN) != FC_TRUE
        {
            return None;
        }
        FcConfigSubstitute(ptr::null_mut(), query.0, FC_MATCH_PATTERN);
        FcDefaultSubstitute(query.0);
    }
    let mut result: c_int = 0;
    // SAFETY: query is live and substituted; a null config is the current
    // one; result is a live local. The returned pattern is the caller's to
    // free, so it is wrapped before anything is checked.
    let matched = Pattern(unsafe { FcFontMatch(ptr::null_mut(), query.0, &mut result) });
    if matched.0.is_null() || result != FC_RESULT_MATCH {
        return None;
    }
    Some(FontFile {
        path: matched.path(FC_FILE)?,
        // A font without an index property is a single face: face 0.
        index: matched.integer(FC_INDEX).unwrap_or(0),
    })
}

/// An owned FcPattern, freed on drop.
struct Pattern(*mut FcPattern);

impl Pattern {
    fn new() -> Option<Self> {
        // SAFETY: takes no arguments; returns null when allocation fails.
        let pattern = unsafe { FcPatternCreate() };
        (!pattern.is_null()).then_some(Pattern(pattern))
    }

    /// A string property as a path, copied without reading the bytes as
    /// UTF-8: a Unix path is bytes.
    fn path(&self, object: &CStr) -> Option<PathBuf> {
        let mut value: *mut c_uchar = ptr::null_mut();
        // SAFETY: the pattern is live, object is NUL-terminated, and value is
        // a live local fontconfig writes a borrowed pointer through.
        let result = unsafe { FcPatternGetString(self.0, object.as_ptr(), 0, &mut value) };
        if result != FC_RESULT_MATCH || value.is_null() {
            return None;
        }
        // SAFETY: on a match, value points at a NUL-terminated string owned by
        // the pattern, which outlives this copy.
        let bytes = unsafe { CStr::from_ptr(value.cast::<c_char>()) }.to_bytes();
        Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
    }

    fn integer(&self, object: &CStr) -> Option<i32> {
        let mut value: c_int = 0;
        // SAFETY: the pattern is live, object is NUL-terminated, and value is
        // a live local fontconfig writes through.
        let result = unsafe { FcPatternGetInteger(self.0, object.as_ptr(), 0, &mut value) };
        (result == FC_RESULT_MATCH).then_some(value)
    }
}

impl Drop for Pattern {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pattern came from FcPatternCreate or FcFontMatch and
            // is freed once.
            unsafe { FcPatternDestroy(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::platform::fontconfig::*;

    #[test]
    fn sans_serif_resolves_to_a_file_at_every_weight() {
        for weight in [Weight::Regular, Weight::Medium, Weight::Bold] {
            let file = match_family("sans-serif", weight)
                .unwrap_or_else(|| panic!("sans-serif resolves at {weight:?}"));
            assert!(
                file.path.exists(),
                "{weight:?} named a missing file: {}",
                file.path.display()
            );
            assert!(file.index >= 0, "{weight:?}: {file:?}");
        }
    }

    #[test]
    fn a_family_the_system_lacks_still_resolves_to_a_font() {
        let file = match_family("NoSuchFamilyExistsAnywhere", Weight::Regular)
            .expect("fontconfig substitutes a nearby font");
        assert!(file.path.exists());
    }

    #[test]
    fn a_family_name_with_an_interior_nul_is_refused() {
        assert!(match_family("sans\0serif", Weight::Regular).is_none());
    }

    #[test]
    fn a_file_property_keeps_non_utf8_path_bytes() {
        use std::os::unix::ffi::OsStrExt;

        let pattern = Pattern::new().expect("a fontconfig pattern");
        let path = b"/tmp/font-\xff.ttf\0";
        // SAFETY: the pattern is live, both strings are NUL-terminated, and
        // fontconfig copies the value.
        let added = unsafe { FcPatternAddString(pattern.0, FC_FILE.as_ptr(), path.as_ptr()) };
        assert_eq!(added, FC_TRUE);
        let resolved = pattern.path(FC_FILE).expect("the file property");
        assert_eq!(resolved.as_os_str().as_bytes(), &path[..path.len() - 1]);
        assert_eq!(pattern.integer(FC_INDEX), None, "no index property");
    }
}
