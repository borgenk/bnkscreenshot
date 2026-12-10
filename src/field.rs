//! A one-paragraph text field: its text, a caret, and a selection anchored
//! where it started. The caret and anchor are byte offsets on grapheme cluster
//! boundaries, so a step or a delete never splits a character a person sees as
//! one. A word is a run of alphanumerics and underscores, and a word step skips
//! the separators before the word it crosses.
//!
//! The field holds at most MAX_FIELD_CHARS scalars. Inserted text is sanitized:
//! line breaks and tabs become one space, other control characters are dropped,
//! and what does not fit is cut at a grapheme boundary.

use crate::platform::grapheme;

/// The longest text a field holds, in Unicode scalars.
pub const MAX_FIELD_CHARS: usize = 280;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextField {
    text: String,
    /// Where typing goes.
    caret: usize,
    /// The selection's fixed end; equal to the caret when nothing is selected.
    anchor: usize,
}

impl TextField {
    /// An empty field.
    pub fn new() -> Self {
        Self {
            text: String::new(),
            caret: 0,
            anchor: 0,
        }
    }

    /// A field holding text (sanitized and cut to the cap) with the caret at
    /// its end.
    pub fn with_text(text: &str) -> Self {
        let mut field = Self::new();
        field.insert(text);
        field
    }

    /// The text length in scalars.
    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selected byte range, start before end, or None when nothing is selected.
    pub fn selection(&self) -> Option<(usize, usize)> {
        (self.anchor != self.caret)
            .then(|| (self.anchor.min(self.caret), self.anchor.max(self.caret)))
    }

    /// Replace the selection, or insert at the caret, with s. Line breaks and
    /// tabs become one space and other control characters are dropped, since
    /// the field is one paragraph. What would run past the cap is left out
    /// whole grapheme clusters at a time.
    pub fn insert(&mut self, s: &str) {
        self.delete_selection();
        let clean = sanitize(s);
        let mut room = MAX_FIELD_CHARS.saturating_sub(self.char_count());
        let mut end = 0;
        for (at, cluster) in grapheme::graphemes(&clean) {
            let n = cluster.chars().count();
            if n > room {
                break;
            }
            room -= n;
            end = at + cluster.len();
        }
        let piece = clean.get(..end).unwrap_or("");
        self.text.insert_str(self.caret, piece);
        self.caret += piece.len();
        self.anchor = self.caret;
    }

    /// Delete the selection, or the cluster before the caret.
    pub fn backspace(&mut self) {
        if !self.delete_selection() {
            let to = grapheme::prev_boundary(&self.text, self.caret);
            self.delete_back_to(to);
        }
    }

    /// Delete the selection, or the cluster after the caret.
    pub fn delete(&mut self) {
        if !self.delete_selection() {
            let to = self.next_boundary(self.caret);
            self.delete_forward_to(to);
        }
    }

    /// Delete the selection, or back to the start of the word before the caret.
    pub fn delete_word_back(&mut self) {
        if !self.delete_selection() {
            let to = self.prev_word(self.caret);
            self.delete_back_to(to);
        }
    }

    /// Delete the selection, or on to the end of the word after the caret.
    pub fn delete_word_forward(&mut self) {
        if !self.delete_selection() {
            let to = self.next_word(self.caret);
            self.delete_forward_to(to);
        }
    }

    /// One cluster left. Without extend, a selection collapses to its start.
    pub fn left(&mut self, extend: bool) {
        match self.selection() {
            Some((start, _)) if !extend => self.place(start, false),
            _ => self.place(grapheme::prev_boundary(&self.text, self.caret), extend),
        }
    }

    /// One cluster right. Without extend, a selection collapses to its end.
    pub fn right(&mut self, extend: bool) {
        match self.selection() {
            Some((_, end)) if !extend => self.place(end, false),
            _ => self.place(self.next_boundary(self.caret), extend),
        }
    }

    pub fn word_left(&mut self, extend: bool) {
        self.place(self.prev_word(self.caret), extend);
    }

    pub fn word_right(&mut self, extend: bool) {
        self.place(self.next_word(self.caret), extend);
    }

    pub fn home(&mut self, extend: bool) {
        self.place(0, extend);
    }

    pub fn end(&mut self, extend: bool) {
        self.place(self.text.len(), extend);
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Put the caret at the cluster boundary nearest at or before offset, as a click
    /// does, extending the selection from its anchor when extend is set.
    pub fn place(&mut self, offset: usize, extend: bool) {
        let offset = self.boundary_at_or_before(offset);
        self.caret = offset;
        if !extend {
            self.anchor = offset;
        }
    }

    /// Select the word, or the run of separators, the cluster at offset belongs to,
    /// as a double-click does. At the text's end it is the last cluster's run.
    pub fn select_word_at(&mut self, offset: usize) {
        let offset = self.boundary_at_or_before(offset);
        let probe = if offset == self.text.len() {
            grapheme::prev_boundary(&self.text, offset)
        } else {
            offset
        };
        let Some(word) = self.cluster_is_word(probe) else {
            return;
        };
        let mut start = probe;
        while start > 0 {
            let before = grapheme::prev_boundary(&self.text, start);
            if self.cluster_is_word(before) != Some(word) {
                break;
            }
            start = before;
        }
        let mut end = probe;
        while end < self.text.len() && self.cluster_is_word(end) == Some(word) {
            end = self.next_boundary(end);
        }
        self.anchor = start;
        self.caret = end;
    }

    fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            return false;
        };
        if self.text.get(start..end).is_none() {
            return false;
        }
        self.text.replace_range(start..end, "");
        self.caret = start;
        self.anchor = start;
        true
    }

    fn delete_back_to(&mut self, to: usize) {
        if to < self.caret && self.text.get(to..self.caret).is_some() {
            self.text.replace_range(to..self.caret, "");
            self.caret = to;
            self.anchor = to;
        }
    }

    fn delete_forward_to(&mut self, to: usize) {
        if to > self.caret && self.text.get(self.caret..to).is_some() {
            self.text.replace_range(self.caret..to, "");
        }
    }

    fn next_boundary(&self, at: usize) -> usize {
        if at >= self.text.len() {
            return self.text.len();
        }
        grapheme::next_boundary(&self.text, at)
    }

    /// The last cluster boundary at or before offset, clamped into the text.
    fn boundary_at_or_before(&self, offset: usize) -> usize {
        if offset >= self.text.len() {
            return self.text.len();
        }
        grapheme::graphemes(&self.text)
            .map(|(at, _)| at)
            .take_while(|&at| at <= offset)
            .last()
            .unwrap_or(0)
    }

    /// Whether the cluster starting at at is part of a word, or None past the end.
    fn cluster_is_word(&self, at: usize) -> Option<bool> {
        self.text
            .get(at..)
            .and_then(|rest| rest.chars().next())
            .map(grapheme::is_word_char)
    }

    /// The end of the word after at, past any separators before it.
    fn next_word(&self, at: usize) -> usize {
        let mut in_word = false;
        for (off, cluster) in grapheme::graphemes(&self.text).filter(|&(off, _)| off >= at) {
            let word = cluster.chars().next().is_some_and(grapheme::is_word_char);
            if in_word && !word {
                return off;
            }
            in_word |= word;
        }
        self.text.len()
    }

    /// The start of the word before at, past any separators after it.
    fn prev_word(&self, at: usize) -> usize {
        let mut start = at;
        let mut in_word = false;
        let mut pos = at;
        while pos > 0 {
            let before = grapheme::prev_boundary(&self.text, pos);
            let word = self.cluster_is_word(before) == Some(true);
            if in_word && !word {
                return start;
            }
            if word {
                in_word = true;
                start = before;
            }
            pos = before;
        }
        if in_word { start } else { 0 }
    }
}

impl Default for TextField {
    fn default() -> Self {
        Self::new()
    }
}

/// s with each run of line breaks and tabs turned into one space and every
/// other control character removed.
fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_break = false;
    for c in s.chars() {
        if matches!(c, '\n' | '\r' | '\t') {
            if !in_break {
                out.push(' ');
            }
            in_break = true;
            continue;
        }
        in_break = false;
        if !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::field::*;

    /// A field holding text with the caret at its end and nothing selected.
    fn at_end(text: &str) -> TextField {
        TextField::with_text(text)
    }

    fn selected(text: &str) -> TextField {
        let mut f = TextField::with_text(text);
        f.select_all();
        f
    }

    fn selected_text(f: &TextField) -> Option<&str> {
        f.selection().map(|(a, b)| &f.text()[a..b])
    }

    #[test]
    fn a_selected_field_is_replaced_by_typing_and_kept_by_an_arrow() {
        let mut f = selected("draft");
        assert_eq!(f.selection(), Some((0, 5)));
        f.insert("x");
        assert_eq!((f.text(), f.caret(), f.selection()), ("x", 1, None));

        let mut f = selected("draft");
        f.left(false);
        assert_eq!(
            (f.caret(), f.selection()),
            (0, None),
            "left collapses to the start"
        );
        let mut f = selected("draft");
        f.right(false);
        assert_eq!(
            (f.caret(), f.selection()),
            (5, None),
            "right collapses to the end"
        );
        let mut f = selected("draft");
        f.backspace();
        assert_eq!(f.text(), "", "backspace clears a selection whole");
    }

    #[test]
    fn edits_land_at_the_caret_mid_text() {
        let mut f = at_end("draft");
        f.left(false);
        f.left(false);
        f.insert("_");
        assert_eq!((f.text(), f.caret()), ("dra_ft", 4));
        f.backspace();
        f.delete();
        assert_eq!((f.text(), f.caret()), ("drat", 3));
        f.home(false);
        f.delete();
        assert_eq!(f.text(), "rat");
        f.end(false);
        f.delete();
        assert_eq!(f.text(), "rat", "nothing after the end to delete");
        f.home(false);
        f.backspace();
        assert_eq!(f.text(), "rat", "nothing before the start to delete");
    }

    #[test]
    fn steps_and_deletes_never_split_a_cluster() {
        // e + combining acute, a flag (two regional indicators), and a ZWJ family.
        let text = "e\u{301}\u{1f1f3}\u{1f1f4}\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        let mut f = at_end(text);
        f.left(false);
        assert_eq!(
            &f.text()[f.caret()..],
            "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}"
        );
        f.backspace();
        assert_eq!(
            f.text(),
            "e\u{301}\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}"
        );
        f.home(false);
        f.delete();
        assert_eq!(f.text(), "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}");
        f.right(false);
        assert_eq!(f.caret(), f.text().len(), "the family is one step");
        // A click inside a cluster lands on its start.
        f.place(3, false);
        assert_eq!(f.caret(), 0);
    }

    #[test]
    fn shift_steps_grow_a_selection_from_its_anchor() {
        let mut f = at_end("one two");
        f.word_left(true);
        assert_eq!(f.selection(), Some((4, 7)));
        assert_eq!(selected_text(&f), Some("two"));
        f.left(true);
        assert_eq!(f.selection(), Some((3, 7)));
        f.home(true);
        assert_eq!(f.selection(), Some((0, 7)));
        f.end(true);
        assert_eq!(f.selection(), None, "back at the anchor selects nothing");
    }

    #[test]
    fn word_motion_skips_separators_then_the_word() {
        let mut f = at_end("meeting notes - 2026");
        f.home(false);
        f.word_right(false);
        assert_eq!(f.caret(), 7);
        f.word_right(false);
        assert_eq!(f.caret(), 13);
        f.word_right(false);
        assert_eq!(f.caret(), 20, "the dash is skipped with the spaces");
        f.word_left(false);
        assert_eq!(f.caret(), 16);
        f.word_left(false);
        assert_eq!(f.caret(), 8);
    }

    #[test]
    fn word_deletes_take_a_word_and_the_separators_beside_it() {
        let mut f = at_end("meeting notes  ");
        f.delete_word_back();
        assert_eq!(f.text(), "meeting ");
        f.home(false);
        f.delete_word_forward();
        assert_eq!(f.text(), " ");
    }

    #[test]
    fn a_double_click_selects_the_word_or_the_separators_under_it() {
        let mut f = at_end("one  two");
        f.select_word_at(1);
        assert_eq!(selected_text(&f), Some("one"));
        f.select_word_at(4);
        assert_eq!(selected_text(&f), Some("  "));
        f.select_word_at(8);
        assert_eq!(
            selected_text(&f),
            Some("two"),
            "past the end takes the last word"
        );
        let mut empty = at_end("");
        empty.select_word_at(0);
        assert_eq!(empty.selection(), None);
    }

    #[test]
    fn line_breaks_and_tabs_become_one_space_and_controls_are_dropped() {
        let mut f = at_end("");
        f.insert("a\nb\tc\u{7f}d\r\n\re");
        assert_eq!(f.text(), "a b cd e");
    }

    #[test]
    fn insert_stops_at_the_cap() {
        let mut f = at_end(&"x".repeat(MAX_FIELD_CHARS - 1));
        f.insert("yz");
        assert_eq!(f.char_count(), MAX_FIELD_CHARS);
        assert!(f.text().ends_with('y'));
        f.insert("z");
        assert!(f.text().ends_with('y'), "a full field takes nothing more");
        // Multi-byte scalars count once each.
        let f = at_end(&"\u{e9}".repeat(300));
        assert_eq!(f.char_count(), MAX_FIELD_CHARS);
    }

    #[test]
    fn a_paste_past_the_cap_is_cut_at_a_grapheme_boundary() {
        // e + combining acute is two scalars and one cluster: with one scalar
        // of room it is left out whole.
        let mut f = at_end(&"x".repeat(MAX_FIELD_CHARS - 1));
        f.insert("e\u{301}");
        assert_eq!(f.char_count(), MAX_FIELD_CHARS - 1);
        let mut f = at_end(&"x".repeat(MAX_FIELD_CHARS - 3));
        f.insert("ae\u{301}e\u{301}");
        assert!(f.text().ends_with("ae\u{301}"));
        assert_eq!(f.char_count(), MAX_FIELD_CHARS);
    }

    #[test]
    fn typing_over_a_selection_in_a_full_field_fits() {
        let mut f = at_end(&"x".repeat(MAX_FIELD_CHARS));
        f.left(true);
        f.insert("y");
        assert!(f.text().ends_with('y'), "the selected scalar makes room");
    }

    #[test]
    fn the_length_counts_scalars() {
        assert_eq!(at_end("\u{e9}t\u{e9}").char_count(), 3);
    }
}
