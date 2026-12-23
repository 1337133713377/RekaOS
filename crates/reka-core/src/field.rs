//! A line of text being typed.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    text: String,
    /// In bytes, always between two characters.
    caret: usize,
}

/// What the keyboard does besides typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Left,
    Right,
    Start,
    End,
    WordLeft,
    WordRight,
    Backspace,
    Delete,
    DeleteWord,
    Clear,
}

impl Field {
    /// Longer texts are cut: nobody types them.
    const LONGEST: usize = 1000;

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The text before the caret.
    pub fn before(&self) -> &str {
        &self.text[..self.caret]
    }

    /// Adds a text at the caret, on a single line.
    pub fn insert(&mut self, text: &str) {
        for c in text.chars().take(Self::LONGEST) {
            let c = if c.is_whitespace() { ' ' } else { c };
            if !c.is_control() && self.text.len() < Self::LONGEST {
                self.text.insert(self.caret, c);
                self.caret += c.len_utf8();
            }
        }
    }

    /// Returns whether something changed.
    pub fn edit(&mut self, edit: Edit) -> bool {
        let before = self.clone();
        match edit {
            Edit::Left => self.caret = self.previous(),
            Edit::Right => self.caret = self.next(),
            Edit::Start => self.caret = 0,
            Edit::End => self.caret = self.text.len(),
            Edit::WordLeft => self.caret = self.word_start(),
            Edit::WordRight => {
                let rest = &self.text[self.caret..];
                let word = rest.len() - rest.trim_start().len();
                let end = rest[word..].find(char::is_whitespace).map_or(rest.len(), |i| word + i);
                self.caret += end;
            }
            Edit::Backspace => self.remove(self.previous(), self.caret),
            Edit::Delete => self.remove(self.caret, self.next()),
            Edit::DeleteWord => self.remove(self.word_start(), self.caret),
            Edit::Clear => self.remove(0, self.text.len()),
        }
        *self != before
    }

    fn remove(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.caret = from;
    }

    fn previous(&self) -> usize {
        self.before().char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.caret + self.text[self.caret..].chars().next().map_or(0, char::len_utf8)
    }

    fn word_start(&self) -> usize {
        let trimmed = self.before().trim_end();
        trimmed
            .rfind(char::is_whitespace)
            .map_or(0, |i| i + trimmed[i..].chars().next().map_or(0, char::len_utf8))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// With a bar at the caret.
    fn show(field: &Field) -> String {
        format!("{}|{}", field.before(), &field.text()[field.caret..])
    }

    #[test]
    fn typing() {
        let mut f = Field::default();
        f.insert("été à\tNice\r\n");
        assert_eq!(show(&f), "été à Nice  |");
        for (edit, expected) in [
            (Edit::DeleteWord, "été à |"),
            (Edit::WordLeft, "été |à "),
            (Edit::Left, "été| à "),
            (Edit::Backspace, "ét| à "),
            (Edit::Delete, "ét|à "),
            (Edit::Start, "|étà "),
            (Edit::Delete, "|tà "),
            (Edit::Right, "t|à "),
            (Edit::WordRight, "tà| "),
            (Edit::WordRight, "tà |"),
            (Edit::End, "tà |"),
            (Edit::Clear, "|"),
        ] {
            let changed = f.edit(edit);
            assert_eq!((show(&f).as_str(), changed), (expected, edit != Edit::End), "{edit:?}");
        }
        assert!(!f.edit(Edit::Backspace) && !f.edit(Edit::Delete) && !f.edit(Edit::DeleteWord));
        f.insert("\u{1b}\u{8}");
        assert_eq!(f.text(), "");
        f.insert(&"é".repeat(5000));
        assert!(f.text().len() <= Field::LONGEST + 2);
    }

    proptest! {
        #[test]
        fn the_caret_is_always_between_characters(
            steps in prop::collection::vec((prop::option::of("\\PC{0,4}"), 0usize..10), 0..40),
        ) {
            const EDITS: [Edit; 10] = [
                Edit::Left, Edit::Right, Edit::Start, Edit::End, Edit::WordLeft, Edit::WordRight,
                Edit::Backspace, Edit::Delete, Edit::DeleteWord, Edit::Clear,
            ];
            let mut f = Field::default();
            for (text, edit) in steps {
                match text {
                    Some(text) => f.insert(&text),
                    None => { f.edit(EDITS[edit]); }
                }
                prop_assert!(f.text().is_char_boundary(f.caret));
            }
        }
    }
}
