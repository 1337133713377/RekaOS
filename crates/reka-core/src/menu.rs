//! Menus: what they contain, and how to go through them with the keyboard.

use crate::bar::Command;
use crate::symbols::Symbol;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Separator,
    Choice(Choice),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub label: String,
    pub symbol: Option<Symbol>,
    /// The shortcut that does the same.
    pub keys: Option<String>,
    /// Whether the option is on, if it is one.
    pub checked: Option<bool>,
    /// Without any, it cannot be chosen now, unless it opens another menu.
    pub command: Option<Command>,
    pub children: Vec<Item>,
}

impl Item {
    pub fn new(label: impl Into<String>, command: Command) -> Self {
        Self::Choice(Choice { label: label.into(), command: Some(command), ..Choice::default() })
    }

    /// Only something to read.
    pub fn label(label: impl Into<String>) -> Self {
        Self::Choice(Choice { label: label.into(), ..Choice::default() })
    }

    /// Opens another menu.
    pub fn menu(label: impl Into<String>, children: Vec<Self>) -> Self {
        Self::Choice(Choice { label: label.into(), children, ..Choice::default() })
    }

    fn with(self, change: impl FnOnce(&mut Choice)) -> Self {
        match self {
            Self::Choice(mut choice) => {
                change(&mut choice);
                Self::Choice(choice)
            }
            Self::Separator => self,
        }
    }

    pub fn symbol(self, symbol: Symbol) -> Self {
        self.with(|choice| choice.symbol = Some(symbol))
    }

    pub fn keys(self, keys: Option<String>) -> Self {
        self.with(|choice| choice.keys = keys)
    }

    pub fn checked(self, checked: bool) -> Self {
        self.with(|choice| choice.checked = Some(checked))
    }

    /// Grayed when it makes no sense for now.
    pub fn only_if(self, enabled: bool) -> Self {
        self.with(|choice| choice.command = choice.command.take().filter(|_| enabled))
    }

    pub fn choice(&self) -> Option<&Choice> {
        match self {
            Self::Choice(choice) => Some(choice),
            Self::Separator => None,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.choice().is_some_and(|choice| choice.command.is_some() || !choice.children.is_empty())
    }
}

/// Removes the separators that separate nothing.
pub fn tidy(items: Vec<Item>) -> Vec<Item> {
    let mut tidied: Vec<Item> = Vec::with_capacity(items.len());
    for item in items {
        let is_useless =
            item == Item::Separator && tidied.last().is_none_or(|last| *last == Item::Separator);
        if !is_useless {
            tidied.push(item);
        }
    }
    if tidied.last() == Some(&Item::Separator) {
        tidied.pop();
    }
    tidied
}

/// The next item that can be chosen in one direction, starting over at the end.
pub fn step(items: &[Item], from: Option<usize>, forward: bool) -> Option<usize> {
    let count = items.len();
    let start = match (from, forward) {
        (Some(row), _) => row,
        (None, true) => count.checked_sub(1)?,
        (None, false) => 0,
    };
    let next = |by: usize| (start + if forward { by } else { count - by }) % count;
    (1..=count).map(next).find(|row| items[*row].is_enabled())
}

/// The next item whose label starts with a letter.
pub fn find(items: &[Item], from: Option<usize>, letter: char) -> Option<usize> {
    let wanted: Vec<char> = letter.to_lowercase().collect();
    let starts = |row: &usize| {
        let label = items[*row].choice().map_or("", |choice| choice.label.as_str());
        let first = label.chars().next().into_iter().flat_map(char::to_lowercase);
        first.eq(wanted.iter().copied()) && items[*row].is_enabled()
    };
    let count = items.len();
    let start = from.map_or(0, |row| row + 1);
    (start..start + count).map(|row| row % count.max(1)).find(starts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str) -> Item {
        Item::new(label, Command::PlayPause)
    }

    #[test]
    fn separators_separate() {
        let line = || Item::Separator;
        let items = vec![line(), item("a"), line(), line(), item("b"), line()];
        assert_eq!(tidy(items), [item("a"), line(), item("b")]);
        assert_eq!(tidy(vec![line(), line()]), []);
    }

    #[test]
    fn going_through_a_menu() {
        let items = [
            Item::label("Title"),
            item("Élan"),
            Item::Separator,
            item("b"),
            Item::menu("Bis", vec![]),
        ];
        assert_eq!(step(&items, None, true), Some(1));
        assert_eq!(step(&items, Some(1), true), Some(3));
        assert_eq!(step(&items, Some(3), true), Some(1));
        assert_eq!(step(&items, None, false), Some(3));
        assert_eq!(step(&items, Some(1), false), Some(3));
        assert_eq!(step(&[], None, true), None);
        assert_eq!(step(&[Item::Separator], None, false), None);
        assert_eq!(find(&items, None, 'é'), Some(1));
        assert_eq!(find(&items, Some(1), 'B'), Some(3));
        // An empty menu cannot be opened.
        assert_eq!(find(&items, Some(3), 'b'), Some(3));
        assert_eq!((find(&items, None, 'z'), find(&[], None, 'a')), (None, None));
    }

    #[test]
    fn what_cannot_be_chosen() {
        assert!(!Item::label("a").is_enabled() && !Item::Separator.is_enabled());
        assert!(!item("a").only_if(false).is_enabled() && item("a").only_if(true).is_enabled());
        assert!(Item::menu("a", vec![item("b")]).is_enabled());
        let full = item("a").symbol(Symbol::Gear).checked(true).keys(Some("⌘A".into()));
        let choice = full.choice().unwrap();
        assert_eq!((choice.symbol, choice.checked), (Some(Symbol::Gear), Some(true)));
    }
}
