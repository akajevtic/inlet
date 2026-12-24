use std::ops::Range;

pub struct Editor {
    text: Vec<char>,
    caret: usize,
    anchor: usize,
    limit: usize,
    multiline: bool,
}

#[derive(Clone, Copy)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
    To(usize),
}

impl Editor {
    pub fn new(limit: usize, multiline: bool) -> Self {
        Self { text: Vec::new(), caret: 0, anchor: 0, limit, multiline }
    }

    pub fn text(&self) -> String {
        self.text.iter().collect()
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn is_blank(&self) -> bool {
        self.text.iter().all(|letter| letter.is_whitespace())
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn selected(&self) -> String {
        self.text[self.selection()].iter().collect()
    }

    pub fn set(&mut self, text: &str) {
        self.select_all();
        self.insert(text);
    }

    pub fn clear(&mut self) {
        self.set("");
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    pub fn insert(&mut self, text: &str) {
        let range = self.selection();
        let room = self.limit - (self.text.len() - range.len());
        let line_break = if self.multiline { '\n' } else { ' ' };
        let letters: Vec<char> = text
            .replace("\r\n", "\n")
            .chars()
            .map(|letter| if matches!(letter, '\r' | '\n') { line_break } else { letter })
            .map(|letter| if letter == '\t' { ' ' } else { letter })
            .filter(|letter| *letter == '\n' || !letter.is_control())
            .take(room)
            .collect();
        self.caret = range.start + letters.len();
        self.anchor = self.caret;
        self.text.splice(range, letters);
    }

    pub fn erase(&mut self, toward: Move) {
        if self.selection().is_empty() {
            self.go(toward, true);
        }
        self.insert("");
    }

    pub fn go(&mut self, to: Move, select: bool) {
        let range = self.selection();
        self.caret = match to {
            Move::Left if !select && !range.is_empty() => range.start,
            Move::Right if !select && !range.is_empty() => range.end,
            Move::Left => self.caret.saturating_sub(1),
            Move::Right => self.caret + 1,
            Move::WordLeft => {
                let before = &self.text[..self.caret];
                let end = before.iter().rposition(|letter| !letter.is_whitespace());
                end.and_then(|end| before[..end].iter().rposition(|letter| letter.is_whitespace()))
                    .map_or(0, |space| space + 1)
            }
            Move::WordRight => {
                let after = &self.text[self.caret..];
                let space = after.iter().position(|letter| letter.is_whitespace());
                space
                    .and_then(|space| {
                        let next = after[space..].iter().position(|letter| !letter.is_whitespace());
                        next.map(|next| self.caret + space + next)
                    })
                    .unwrap_or(self.text.len())
            }
            Move::Start => 0,
            Move::End => self.text.len(),
            Move::To(index) => index,
        }
        .min(self.text.len());
        if !select {
            self.anchor = self.caret;
        }
    }

    pub fn to_utf16(&self, index: usize) -> u32 {
        self.text[..index].iter().map(|letter| letter.len_utf16() as u32).sum()
    }

    pub fn index_at_utf16(&self, position: u32) -> usize {
        let mut passed = 0;
        self.text
            .iter()
            .position(|letter| {
                passed += letter.len_utf16() as u32;
                passed > position
            })
            .unwrap_or(self.text.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: &str) -> Editor {
        let mut editor = Editor::new(20, false);
        editor.insert(text);
        editor
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut editor = with("hello");
        editor.select_all();
        editor.insert("bye");
        assert_eq!(editor.text(), "bye");
        assert_eq!(editor.caret(), 3);
    }

    #[test]
    fn erases_letters_words_and_nothing() {
        let mut editor = with("one two");
        editor.erase(Move::Left);
        assert_eq!(editor.text(), "one tw");
        editor.erase(Move::WordLeft);
        assert_eq!(editor.text(), "one ");
        editor.erase(Move::Right);
        assert_eq!(editor.text(), "one ");
        editor.clear();
        editor.erase(Move::Left);
        assert_eq!(editor.text(), "");
    }

    #[test]
    fn respects_the_limit() {
        let mut editor = with(&"x".repeat(50));
        assert_eq!(editor.len(), 20);
        editor.insert("y");
        assert_eq!(editor.len(), 20);
    }

    #[test]
    fn single_line_has_no_line_breaks() {
        assert_eq!(with("a\r\nb\u{7}\tc").text(), "a b c");
        let mut editor = Editor::new(20, true);
        editor.insert("a\r\nb");
        assert_eq!(editor.text(), "a\nb");
    }

    #[test]
    fn moves_by_words_and_selects() {
        let mut editor = with("one two three");
        editor.go(Move::Start, false);
        editor.go(Move::WordRight, true);
        assert_eq!(editor.selected(), "one ");
        editor.go(Move::Right, false);
        assert_eq!(editor.caret(), 4);
        editor.go(Move::To(99), false);
        assert_eq!(editor.caret(), 13);
    }

    #[test]
    fn emoji_positions_round_trip() {
        let editor = with("a😀b");
        assert_eq!(editor.to_utf16(2), 3);
        assert_eq!(editor.index_at_utf16(3), 2);
        assert_eq!(editor.index_at_utf16(4), 3);
    }
}
