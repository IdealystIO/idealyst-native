//! The editing model on its own: each key a field handles, on the Mac's
//! conventions and the others', with no window or renderer.

use super::*;
use render_api::{Key, KeyModifiers};

const MAC: Field = Field { multiline: false, secure: false, mac: true };
const PC: Field = Field { multiline: false, secure: false, mac: false };
const MAC_AREA: Field = Field { multiline: true, secure: false, mac: true };
const PC_AREA: Field = Field { multiline: true, secure: false, mac: false };

fn mods(spec: &str) -> KeyModifiers {
    KeyModifiers {
        shift: spec.contains('S'),
        ctrl: spec.contains('C'),
        alt: spec.contains('A'),
        meta: spec.contains('M'),
    }
}

/// A field under test: its value, its edit state, a clipboard.
struct Ed {
    value: String,
    state: EditState,
    field: Field,
    clip: LocalClipboard,
}

impl Ed {
    fn new(value: &str, field: Field) -> Self {
        Ed { value: value.into(), state: EditState::at_end(value), field, clip: LocalClipboard::default() }
    }

    /// Caret at `index`, nothing selected.
    fn at(mut self, index: usize) -> Self {
        self.state.place(index, false);
        self
    }

    fn run(&mut self, cmd: Command) -> Outcome {
        // Hard lines stand in for a text area's laid-out ones.
        let lines = HardLines(self.value.clone());
        let lines: &dyn Lines = if self.field.multiline { &lines } else { &OneLine(self.value.len()) };
        let out = self.state.apply(&self.value, cmd, self.field, lines, &self.clip);
        if let Some(v) = &out.value {
            self.value = v.clone();
        }
        out
    }

    /// Press `key` with modifiers `m` ("S" shift, "C" ctrl, "A" alt, "M"
    /// meta), as a key with no text (a named key or a chord).
    fn key(&mut self, key: Key, m: &str) -> Option<Outcome> {
        let cmd = command_for_key(&key, "", None, mods(m), self.field)?;
        Some(self.run(cmd))
    }

    /// A shortcut chord on a letter key.
    fn chord(&mut self, letter: &str, m: &str) -> Option<Outcome> {
        let cmd = command_for_key(&Key::Character, letter, None, mods(m), self.field)?;
        Some(self.run(cmd))
    }

    fn typ(&mut self, text: &str) {
        for c in text.chars() {
            let s = c.to_string();
            let cmd = command_for_key(&Key::Character, &s, Some(&s), KeyModifiers::default(), self.field)
                .expect("a plain character types");
            self.run(cmd);
        }
    }

    fn sel(&self) -> &str {
        &self.value[self.state.selection()]
    }
}

/// Lines split at `\n`, with x as the column: a stand-in for a laid-out
/// text area in tests that need no fonts.
struct HardLines(String);

impl Lines for HardLines {
    fn line_range(&self, index: usize) -> Range<usize> {
        paragraph_at(&self.0, index)
    }
    fn caret_x(&self, index: usize) -> f32 {
        (index - paragraph_at(&self.0, index).start) as f32
    }
    fn vertical(&self, index: usize, x: f32, down: bool) -> Option<usize> {
        let line = paragraph_at(&self.0, index);
        let target = if down {
            let start = line.end + 1;
            (start <= self.0.len()).then(|| paragraph_at(&self.0, start))?
        } else {
            let end = line.start.checked_sub(1)?;
            paragraph_at(&self.0, end)
        };
        Some((target.start + x as usize).min(target.end))
    }
}

// ---- typing, deleting, replacing --------------------------------------

#[test]
fn typing_inserts_at_the_caret_not_the_end() {
    let mut e = Ed::new("hllo", MAC).at(1);
    e.typ("e");
    assert_eq!(e.value, "hello");
    assert_eq!(e.state.caret, 2);
}

#[test]
fn typing_over_a_selection_replaces_it() {
    let mut e = Ed::new("hello world", MAC);
    e.state.select(6..11);
    e.typ("there");
    assert_eq!(e.value, "hello there");
    assert_eq!(e.state.selection(), 11..11);
}

#[test]
fn backspace_and_delete_remove_around_the_caret() {
    let mut e = Ed::new("abc", PC).at(1);
    e.key(Key::Backspace, "");
    assert_eq!((e.value.as_str(), e.state.caret), ("bc", 0));
    e.key(Key::Delete, "");
    assert_eq!((e.value.as_str(), e.state.caret), ("c", 0));
    let out = e.key(Key::Backspace, "").unwrap();
    assert!(out.value.is_none() && out.handled, "backspace at the start changes nothing but is used up");
}

#[test]
fn backspace_deletes_a_whole_grapheme() {
    // 👍🏽 is a thumb and a skin tone: one cluster, 8 bytes.
    let mut e = Ed::new("a👍🏽", MAC);
    e.key(Key::Backspace, "");
    assert_eq!(e.value, "a");
}

#[test]
fn backspace_deletes_the_selection() {
    let mut e = Ed::new("hello world", PC);
    e.state.select(0..6);
    e.key(Key::Backspace, "");
    assert_eq!(e.value, "world");
}

#[test]
fn a_chord_types_nothing_but_altgr_does() {
    assert_eq!(command_for_key(&Key::Character, "k", Some("k"), mods("M"), MAC), None);
    assert_eq!(command_for_key(&Key::Character, "k", Some("k"), mods("C"), PC), None);
    assert_eq!(
        command_for_key(&Key::Character, "€", Some("€"), mods("CA"), PC),
        Some(Command::Insert("€".into())),
        "Control+Alt is AltGr"
    );
    assert_eq!(
        command_for_key(&Key::Character, "å", Some("å"), mods("A"), MAC),
        Some(Command::Insert("å".into())),
        "Option types the Mac's alternate characters"
    );
}

#[test]
fn enter_types_a_line_break_only_in_a_text_area() {
    let mut e = Ed::new("ab", MAC_AREA).at(1);
    e.key(Key::Enter, "S");
    assert_eq!(e.value, "a\nb", "Shift+Enter too");
    assert_eq!(command_for_key(&Key::Enter, "", None, mods(""), MAC), None, "an input has no newline");
    assert_eq!(command_for_key(&Key::Enter, "", None, mods("M"), MAC_AREA), None, "Cmd+Enter is the app's");
}

// ---- select all, clipboard ---------------------------------------------

#[test]
fn select_all_uses_the_platforms_shortcut_modifier() {
    let mut e = Ed::new("hello", MAC).at(2);
    assert!(e.chord("a", "C").is_none(), "Control+A is not select-all on a Mac");
    e.chord("a", "M");
    assert_eq!(e.state.selection(), 0..5);
    let mut e = Ed::new("hello", PC).at(2);
    assert!(e.chord("a", "M").is_none());
    e.chord("a", "C");
    assert_eq!(e.state.selection(), 0..5);
}

#[test]
fn copy_cut_and_paste_go_through_the_clipboard() {
    let mut e = Ed::new("hello world", MAC);
    e.state.select(0..5);
    e.chord("c", "M");
    assert_eq!(e.clip.read_text().as_deref(), Some("hello"));
    assert_eq!(e.value, "hello world", "copy leaves the text");
    e.state.select(5..11);
    e.chord("x", "M");
    assert_eq!(e.value, "hello");
    assert_eq!(e.clip.read_text().as_deref(), Some(" world"));
    e.state.place(0, false);
    e.chord("v", "M");
    assert_eq!(e.value, " worldhello");
    assert_eq!(e.state.caret, 6, "the caret lands after the pasted text");
}

#[test]
fn paste_replaces_the_selection() {
    let mut e = Ed::new("one two", PC);
    e.clip.write_text("2");
    e.state.select(4..7);
    e.chord("v", "C");
    assert_eq!(e.value, "one 2");
}

#[test]
fn paste_into_an_input_drops_line_breaks() {
    let mut e = Ed::new("", PC);
    e.clip.write_text("a\r\nb\nc");
    e.chord("v", "C");
    assert_eq!(e.value, "abc");
    let mut e = Ed::new("", PC_AREA);
    e.clip.write_text("a\nb");
    e.chord("v", "C");
    assert_eq!(e.value, "a\nb", "a text area keeps them");
}

#[test]
fn a_password_cannot_be_copied_or_cut() {
    let mut e = Ed::new("secret", Field { secure: true, ..MAC });
    e.clip.write_text("before");
    e.chord("a", "M");
    e.chord("c", "M");
    e.chord("x", "M");
    assert_eq!(e.clip.read_text().as_deref(), Some("before"));
    assert_eq!(e.value, "secret");
}

#[test]
fn windows_insert_and_delete_clipboard_keys() {
    let mut e = Ed::new("abc", PC);
    e.state.select(0..1);
    e.key(Key::Insert, "C");
    assert_eq!(e.clip.read_text().as_deref(), Some("a"));
    e.key(Key::Delete, "S");
    assert_eq!(e.value, "bc", "Shift+Delete cuts");
    e.key(Key::Insert, "S");
    assert_eq!(e.value, "abc", "Shift+Insert pastes");
}

// ---- undo / redo --------------------------------------------------------

#[test]
fn undo_takes_back_a_run_of_typing_at_once() {
    let mut e = Ed::new("", MAC);
    e.typ("hello");
    e.key(Key::ArrowLeft, "");
    e.typ("X");
    assert_eq!(e.value, "hellXo");
    e.chord("z", "M");
    assert_eq!(e.value, "hello", "the X after the caret moved is its own step");
    e.chord("z", "M");
    assert_eq!(e.value, "", "the first run is one step");
    e.chord("z", "SM");
    assert_eq!(e.value, "hello");
    e.chord("z", "SM");
    assert_eq!((e.value.as_str(), e.state.caret), ("hellXo", 5));
}

#[test]
fn redo_shortcuts_per_platform() {
    let mut e = Ed::new("", PC);
    e.typ("a");
    e.chord("z", "C");
    assert_eq!(e.value, "");
    e.chord("y", "C");
    assert_eq!(e.value, "a", "Control+Y redoes off the Mac");
    e.chord("z", "C");
    e.chord("z", "SC");
    assert_eq!(e.value, "a", "so does Control+Shift+Z");
    assert!(Ed::new("", MAC).chord("y", "M").is_none(), "Cmd+Y is not redo on a Mac");
}

#[test]
fn a_new_edit_clears_redo() {
    let mut e = Ed::new("", MAC);
    e.typ("ab");
    e.chord("z", "M");
    e.typ("c");
    e.chord("z", "SM");
    assert_eq!(e.value, "c");
}

#[test]
fn undo_restores_a_paste_and_a_cut_as_their_own_steps() {
    let mut e = Ed::new("abc", MAC);
    e.state.select(0..1);
    e.chord("x", "M");
    e.state.place(2, false);
    e.chord("v", "M");
    assert_eq!(e.value, "bca");
    e.chord("z", "M");
    assert_eq!(e.value, "bc");
    e.chord("z", "M");
    assert_eq!((e.value.as_str(), e.sel()), ("abc", "a"), "undoing the cut brings its selection back");
}

#[test]
fn replacing_the_value_drops_the_history() {
    let mut e = Ed::new("", MAC);
    e.typ("abc");
    e.state.value_replaced("xyz");
    e.value = "xyz".into();
    assert_eq!(e.state.caret, 3);
    e.chord("z", "M");
    assert_eq!(e.value, "xyz");
}

// ---- caret movement -------------------------------------------------------

#[test]
fn arrows_move_and_shift_arrows_extend() {
    let mut e = Ed::new("abcd", PC).at(1);
    e.key(Key::ArrowRight, "");
    assert_eq!(e.state.caret, 2);
    e.key(Key::ArrowRight, "S");
    e.key(Key::ArrowRight, "S");
    assert_eq!(e.sel(), "cd");
    e.key(Key::ArrowLeft, "S");
    assert_eq!(e.sel(), "c", "shrinks from the moving end");
}

#[test]
fn an_arrow_collapses_a_selection_to_its_side() {
    let mut e = Ed::new("abcd", MAC);
    e.state.select(1..3);
    e.key(Key::ArrowLeft, "");
    assert_eq!(e.state.selection(), 1..1);
    e.state.select(1..3);
    e.key(Key::ArrowRight, "");
    assert_eq!(e.state.selection(), 3..3);
}

#[test]
fn mac_option_arrows_move_by_word_ends() {
    let mut e = Ed::new("one two, three", MAC).at(0);
    e.key(Key::ArrowRight, "A");
    assert_eq!(e.state.caret, 3, "to the end of 'one'");
    e.key(Key::ArrowRight, "A");
    assert_eq!(e.state.caret, 7, "to the end of 'two', skipping the space");
    e.key(Key::ArrowRight, "A");
    assert_eq!(e.state.caret, 14);
    e.key(Key::ArrowLeft, "A");
    assert_eq!(e.state.caret, 9, "to the start of 'three'");
    e.key(Key::ArrowLeft, "A");
    assert_eq!(e.state.caret, 4);
    e.key(Key::ArrowLeft, "AS");
    assert_eq!(e.sel(), "one ");
    // Control alone is not word movement on a Mac.
    let mut e = Ed::new("one two", MAC).at(0);
    e.key(Key::ArrowRight, "C");
    assert_eq!(e.state.caret, 1);
}

#[test]
fn control_arrows_move_to_word_starts_off_the_mac() {
    let mut e = Ed::new("one two, three", PC).at(0);
    e.key(Key::ArrowRight, "C");
    assert_eq!(e.state.caret, 4, "to the start of 'two'");
    e.key(Key::ArrowRight, "C");
    assert_eq!(e.state.caret, 7, "to the comma");
    e.key(Key::ArrowLeft, "C");
    assert_eq!(e.state.caret, 4);
    e.key(Key::ArrowRight, "A");
    assert_eq!(e.state.caret, 5, "Alt is not word movement here");
}

#[test]
fn mac_command_arrows_go_to_line_and_text_ends() {
    let mut e = Ed::new("ab\ncd\nef", MAC_AREA).at(4);
    e.key(Key::ArrowLeft, "M");
    assert_eq!(e.state.caret, 3, "the line's start");
    e.key(Key::ArrowRight, "M");
    assert_eq!(e.state.caret, 5, "the line's end");
    e.key(Key::ArrowUp, "M");
    assert_eq!(e.state.caret, 0, "the text's start");
    e.key(Key::ArrowDown, "SM");
    assert_eq!(e.sel(), "ab\ncd\nef");
}

#[test]
fn home_and_end_per_platform() {
    let mut e = Ed::new("ab\ncd", PC_AREA).at(4);
    e.key(Key::Home, "");
    assert_eq!(e.state.caret, 3, "the line's start off the Mac");
    e.key(Key::End, "");
    assert_eq!(e.state.caret, 5);
    e.key(Key::Home, "C");
    assert_eq!(e.state.caret, 0, "Control+Home is the text's start");
    e.key(Key::End, "S");
    assert_eq!(e.sel(), "ab", "Shift+End selects to the line's end");
    let mut e = Ed::new("ab\ncd", MAC_AREA).at(4);
    e.key(Key::Home, "");
    assert_eq!(e.state.caret, 0, "a Mac's Home is the text's start");
}

#[test]
fn up_and_down_move_between_lines_keeping_the_column() {
    let mut e = Ed::new("abcd\nx\nabcd", PC_AREA).at(3);
    e.key(Key::ArrowDown, "");
    assert_eq!(e.state.caret, 6, "the short line's end");
    e.key(Key::ArrowDown, "");
    assert_eq!(e.state.caret, 10, "back at column 3, not 1");
    e.key(Key::ArrowDown, "");
    assert_eq!(e.state.caret, 11, "past the last line: the end");
    e.key(Key::ArrowUp, "S");
    assert_eq!((e.state.anchor, e.state.caret), (11, 6), "Shift+Up extends from the end");
}

#[test]
fn up_and_down_in_a_single_line_field() {
    let mut e = Ed::new("abc", MAC).at(1);
    e.key(Key::ArrowDown, "");
    assert_eq!(e.state.caret, 3, "a Mac's input goes to its end");
    assert!(Ed::new("abc", PC).key(Key::ArrowUp, "").is_none(), "elsewhere the key is not the field's");
}

// ---- deleting by word and line ----------------------------------------

#[test]
fn word_and_line_deletion() {
    let mut e = Ed::new("one two three", MAC);
    e.key(Key::Backspace, "A");
    assert_eq!(e.value, "one two ");
    e.key(Key::Backspace, "M");
    assert_eq!(e.value, "", "Cmd+Backspace clears to the line's start");
    let mut e = Ed::new("one two three", PC).at(0);
    e.key(Key::Delete, "C");
    assert_eq!(e.value, "two three", "Control+Delete removes up to the next word");
    e.key(Key::Backspace, "C");
    assert_eq!(e.value, "two three", "nothing before the caret");
    let mut e = Ed::new("one two", MAC).at(0);
    e.key(Key::Delete, "A");
    assert_eq!(e.value, " two", "Option+Delete removes to the word's end");
}

#[test]
fn a_password_moves_by_word_across_the_whole_value() {
    let mut e = Ed::new("my secret pw", Field { secure: true, ..PC }).at(0);
    e.key(Key::ArrowRight, "C");
    assert_eq!(e.state.caret, 12);
    e.key(Key::Backspace, "C");
    assert_eq!(e.value, "");
}

// ---- double- and triple-click ranges --------------------------------------

#[test]
fn word_at_picks_the_word_under_a_double_click() {
    let s = "hello, big world";
    assert_eq!(&s[word_at(s, 1)], "hello");
    assert_eq!(&s[word_at(s, 5)], "hello", "at a word's end, against punctuation: the word");
    assert_eq!(&s[word_at(s, 6)], " ");
    assert_eq!(&s[word_at(s, 9)], "big");
    assert_eq!(&s[word_at(s, s.len())], "world", "past the end: the last word");
}

#[test]
fn paragraph_at_picks_the_line_under_a_triple_click() {
    let s = "one\ntwo two\nthree";
    assert_eq!(&s[paragraph_at(s, 5)], "two two");
    assert_eq!(&s[paragraph_at(s, 0)], "one");
    assert_eq!(&s[paragraph_at(s, s.len())], "three");
}

#[test]
fn utf16_offsets_for_key_handlers() {
    assert_eq!(utf16_offset("é😀x", 6), 3, "é is 1 unit, 😀 is 2");
}

// ---- Input method composition (#2876) ----

impl Ed {
    fn compose(&mut self, text: &str, cursor: Option<Range<usize>>) {
        if let Some(v) = self.state.compose(&self.value, text, cursor) {
            self.value = v;
        }
    }

    fn commit(&mut self, text: &str) {
        if let Some(v) = self.state.commit(&self.value, text) {
            self.value = v;
        }
    }
}

/// Each preedit replaces the last, inside the value; the commit replaces
/// the composition and closes it; and the whole conversion is one undo
/// step, even through the empty preedit winit sends before a commit.
#[test]
fn composition_replaces_itself_and_undoes_as_one_step() {
    let mut ed = Ed::new("ab", MAC);
    ed.compose("k", None);
    assert_eq!((ed.value.as_str(), ed.state.composing()), ("abk", true));
    ed.compose("かな", Some(0.."かな".len()));
    assert_eq!(ed.value, "abかな");
    assert_eq!(ed.state.composition_range(&ed.value), Some(2..2 + "かな".len()));
    assert_eq!(ed.state.selection(), 2..2 + "かな".len(), "the IME's own selection inside its text");
    ed.compose("", None);
    ed.commit("仮名");
    assert_eq!((ed.value.as_str(), ed.state.composing()), ("ab仮名", false));
    assert_eq!(ed.state.caret, ed.value.len(), "the caret after the commit");
    ed.run(Command::Undo);
    assert_eq!(ed.value, "ab", "one undo takes the whole conversion back");
}

/// A composition opens over the selection, an empty preedit removes it
/// again, and a commit with no composition types over the selection.
#[test]
fn composition_over_a_selection_and_cancel() {
    let mut ed = Ed::new("hello", PC);
    ed.state.select(1..4);
    ed.compose("´", None);
    assert_eq!(ed.value, "h´o");
    ed.compose("", None);
    assert_eq!((ed.value.as_str(), ed.state.composing(), ed.state.caret), ("ho", false, 1));
    ed.commit("é");
    assert_eq!(ed.value, "héo");
}

/// Any editing command ends the composition, leaving its text: the next
/// preedit opens a new one rather than replacing the old.
#[test]
fn a_command_ends_the_composition() {
    let mut ed = Ed::new("", MAC);
    ed.compose("に", None);
    ed.key(Key::ArrowLeft, "");
    assert!(!ed.state.composing());
    ed.compose("ほ", None);
    assert_eq!(ed.value, "ほに");
}
