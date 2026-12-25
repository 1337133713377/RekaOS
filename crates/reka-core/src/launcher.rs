//! The launcher: finds programs from a few letters, best guesses first, and remembers
//! which ones are used the most.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::action::{split_command, Action};
use crate::calc;
use crate::wm::WindowId;

/// Something that can be found.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Other words that lead to it, such as the name of the file.
    pub aliases: Vec<String>,
    pub target: Target,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// What the shell opens. Stays the same from one session to the next.
    Program(String),
    /// A window that is already open.
    Window(WindowId),
    Action(Action),
    /// A command line, as in the Run dialog of Windows.
    Command(String),
    /// Something to put in the clipboard.
    Copy(String),
}

/// Something to open: a program, a document, a folder, an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub file: String,
    pub arguments: String,
    /// With the rights of an administrator, which the system asks to confirm.
    pub elevated: bool,
}

impl Launch {
    /// A program that the shell knows.
    pub fn program(id: &str) -> Self {
        Self { file: id.to_owned(), arguments: String::new(), elevated: false }
    }

    /// As in the Run dialog.
    pub fn command(command: &str) -> Self {
        let (file, arguments) = split_command(command);
        Self { file: file.to_owned(), arguments: arguments.to_owned(), elevated: false }
    }
}

impl Entry {
    pub fn program(name: String, id: String) -> Self {
        Self { aliases: alias(&id).into_iter().collect(), name, target: Target::Program(id) }
    }

    /// For [`History`].
    pub fn key(&self) -> Option<String> {
        match &self.target {
            Target::Program(id) => Some(id.clone()),
            Target::Command(command) => Some(command.clone()),
            Target::Action(action) => Some(action.to_string()),
            Target::Window(_) | Target::Copy(_) => None,
        }
    }

    /// Among equally good guesses, programs come before the rest.
    fn handicap(&self) -> f64 {
        match self.target {
            Target::Program(_) | Target::Command(_) | Target::Copy(_) => 0.0,
            Target::Window(_) => 4.0,
            Target::Action(_) => 15.0,
        }
    }
}

/// Programs that remove other ones: nobody wants to start them by mistake.
pub fn is_uninstaller(name: &str, id: &str) -> bool {
    const WORDS: [&str; 6] =
        ["uninstall", "desinstall", "deinstall", "desinstal", "disinstalla", "unins0"];
    let starts = |text: &str| {
        let text: String = text.trim_start().chars().map(fold).collect();
        WORDS.iter().any(|word| text.starts_with(word)) || text == "uninst"
    };
    starts(name) || alias(id).is_some_and(|name| starts(&name))
}

/// The name of the program in what the shell calls it: `Word` is `WINWORD.EXE`, and the
/// package of the calculator is called `Microsoft.WindowsCalculator` in any language.
fn alias(id: &str) -> Option<String> {
    let last = id.rsplit(['\\', '/']).next()?;
    let name = match last.split_once('_') {
        // `Publisher.Name_hash!Application`
        Some((package, _)) if last.contains('!') => {
            package.split_once('.').map_or(package, |(_, name)| name)
        }
        _ => last.rsplit_once('.').map_or(last, |(stem, _)| stem),
    };
    (!name.is_empty()).then(|| name.to_owned())
}

// ----- Search -----

/// An answer: which entry, and the letters of its name that were typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub index: usize,
    /// Positions in characters, in order.
    pub letters: Vec<usize>,
}

/// The entries that go with what was typed, the best ones first. Without anything typed,
/// the favorite programs, then the others in alphabetical order.
pub fn search(query: &str, entries: &[Entry], history: &History, now: u64) -> Vec<Found> {
    let words: Vec<Vec<char>> =
        query.split_whitespace().map(|word| word.chars().map(fold).collect()).collect();
    let mut found: Vec<(f64, String, Found)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let habit = entry.key().map_or(0.0, |key| history.weight(&key, now));
        let (score, letters) = if words.is_empty() {
            if !matches!(entry.target, Target::Program(_) | Target::Command(_)) {
                continue;
            }
            (habit, Vec::new())
        } else {
            let Some((score, letters)) = score(&words, entry) else { continue };
            (score + 8.0 * habit.ln_1p() - entry.handicap(), letters)
        };
        let name = entry.name.chars().map(fold).collect();
        found.push((score, name, Found { index, letters }));
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().map(|(_, _, found)| found).collect()
}

/// How well an entry goes with all of the words, and which letters of its name match.
fn score(words: &[Vec<char>], entry: &Entry) -> Option<(f64, Vec<usize>)> {
    /// What an alias is worth, compared to the name.
    const ALIAS: f64 = 0.8;
    let name = Letters::new(&entry.name);
    let aliases: Vec<Letters> = entry.aliases.iter().map(|alias| Letters::new(alias)).collect();
    let (mut total, mut letters) = (0.0, Vec::new());
    for word in words {
        // Mistakes are for the name only: the rest is not displayed, so nobody would
        // understand why it is there.
        let by_name = name.find(word).or_else(|| name.scattered(word));
        let by_alias = aliases.iter().filter_map(|alias| alias.find(word)).map(|m| m.score * ALIAS);
        let alias = by_alias.fold(0.0, f64::max);
        match by_name {
            Some(found) if found.score >= alias => {
                total += found.score;
                letters.extend(found.letters);
            }
            _ if alias > 0.0 => total += alias,
            _ => return None,
        }
    }
    letters.sort_unstable();
    letters.dedup();
    // Short names are more likely to be the one.
    let length = name.folded.len() as f64;
    Some((total / words.len() as f64 - length.min(60.0) / 20.0, letters))
}

/// A text ready to be searched.
struct Letters {
    folded: Vec<char>,
    /// Where words start: after a space or a sign, at `P` in `PowerPoint`, at digits.
    starts: Vec<usize>,
}

struct Match {
    score: f64,
    letters: Vec<usize>,
}

impl Letters {
    fn new(text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let is_start = |i: &usize| {
            let c = chars[*i];
            let Some(before) = i.checked_sub(1).map(|i| chars[i]) else { return true };
            c.is_alphanumeric()
                && (!before.is_alphanumeric()
                    || c.is_uppercase() && before.is_lowercase()
                    || c.is_numeric() != before.is_numeric())
        };
        let starts = (0..chars.len()).filter(is_start).collect();
        Self { folded: chars.into_iter().map(fold).collect(), starts }
    }

    fn find(&self, word: &[char]) -> Option<Match> {
        let run = |start: usize| (start..start + word.len()).collect::<Vec<_>>();
        if self.folded == word {
            return Some(Match { score: 110.0, letters: run(0) });
        }
        if self.folded.starts_with(word) {
            return Some(Match { score: 95.0, letters: run(0) });
        }
        let at = |start: &&usize| self.folded[**start..].starts_with(word);
        if let Some(rank) = self.starts.iter().position(|start| at(&start)) {
            let score = 85.0 - rank.min(5) as f64;
            return Some(Match { score, letters: run(self.starts[rank]) });
        }
        if let Some(letters) = self.initials(word) {
            return Some(Match { score: 75.0, letters });
        }
        let start = self.folded.windows(word.len().max(1)).position(|w| w == word)?;
        Some(Match { score: 55.0, letters: run(start) })
    }

    /// `vsc` for `Visual Studio Code`, and `vscode` too.
    fn initials(&self, word: &[char]) -> Option<Vec<usize>> {
        fn walk(text: &Letters, word: &[char], from: usize, out: &mut Vec<usize>) -> bool {
            let Some(first) = word.first() else { return true };
            for start in text.starts.iter().filter(|start| **start >= from) {
                if text.folded[*start] != *first {
                    continue;
                }
                // As many letters of this word as possible, then fewer.
                let same = text.folded[*start..].iter().zip(word).take_while(|(a, b)| a == b);
                for length in (1..=same.count()).rev() {
                    let known = out.len();
                    out.extend(*start..start + length);
                    if walk(text, &word[length..], start + length, out) {
                        return true;
                    }
                    out.truncate(known);
                }
            }
            false
        }
        /// Longer ones could take very long, and nobody types them.
        const LONGEST: usize = 12;
        let mut letters = Vec::new();
        (word.len() >= 2 && word.len() <= LONGEST && walk(self, word, 0, &mut letters))
            .then_some(letters)
    }

    /// The same letters in the same order, with others in between, for typing mistakes.
    /// It must begin like a word, or everything would match.
    fn scattered(&self, word: &[char]) -> Option<Match> {
        if word.len() < 3 {
            return None;
        }
        let attempt = |start: &usize| {
            let mut letters = Vec::with_capacity(word.len());
            let mut rest = word.iter();
            let mut next = rest.next();
            for (i, c) in self.folded.iter().enumerate().skip(*start) {
                if next == Some(c) {
                    letters.push(i);
                    next = rest.next();
                    if next.is_none() {
                        return Some(letters);
                    }
                }
            }
            None
        };
        let extent = |letters: &Vec<usize>| letters[letters.len() - 1] - letters[0];
        let starts = self.starts.iter().filter(|start| self.folded.get(**start) == word.first());
        let letters = starts.filter_map(attempt).min_by_key(extent)?;
        let holes = (extent(&letters) + 1 - word.len()) as f64;
        // Letters that are too far apart are a coincidence.
        (holes <= word.len() as f64 * 2.0).then_some(Match { score: 40.0 - holes, letters })
    }
}

/// A name to compare with others, whatever its case and its accents are.
pub fn folded(name: &str) -> String {
    name.chars().map(fold).collect()
}

/// The same letter without its case nor its accents.
fn fold(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'a',
        'ç' | 'Ç' => 'c',
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
        'ñ' | 'Ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
        'ý' | 'ÿ' | 'Ý' | 'Ÿ' => 'y',
        // Typographic apostrophes and dashes.
        '’' => '\'',
        '‑' | '–' | '—' => '-',
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

/// What to write after a text to say which entry it leads to: the end of its name, or all of it.
pub fn completion(text: &str, name: &str) -> String {
    let (typed, folded): (Vec<char>, Vec<char>) =
        (text.chars().map(fold).collect(), name.chars().map(fold).collect());
    if folded.starts_with(&typed) {
        return name.chars().skip(typed.len()).collect();
    }
    format!(" — {name}")
}

// ----- What was typed itself -----

/// What else can be done with the text: a calculation comes first, a command or a search
/// on the web last. `web` is an address in which `{}` stands for the text.
pub fn guesses(query: &str, web: &str) -> (Option<Entry>, Vec<Entry>) {
    let text = query.trim();
    if text.is_empty() {
        return (None, Vec::new());
    }
    let entry = |name: String, target: Target| Entry { name, aliases: Vec::new(), target };
    if let Some(result) = calc::evaluate(text) {
        return (Some(entry(format!("= {result}"), Target::Copy(result))), Vec::new());
    }
    let mut last = Vec::new();
    let address = address(text);
    if address.is_none() {
        last.push(entry(format!("Exécuter « {text} »"), Target::Command(text.to_owned())));
    }
    if !web.is_empty() && address.is_none() {
        let url = web.replace("{}", &percent_encoded(text));
        last.push(entry(format!("Chercher « {text} » sur le web"), Target::Command(url)));
    }
    let first = address.map(|url| entry(format!("Ouvrir {url}"), Target::Command(url)));
    (first, last)
}

/// A page of the web, if that is what the text looks like.
fn address(text: &str) -> Option<String> {
    /// They look like domain names, but are not.
    const FILES: [&str; 14] = [
        "exe", "bat", "cmd", "msc", "cpl", "lnk", "ps1", "txt", "ini", "log", "toml", "dll", "reg",
        "msi",
    ];
    if text.contains(char::is_whitespace) {
        return None;
    }
    if text.starts_with("http://") || text.starts_with("https://") {
        return Some(text.to_owned());
    }
    let host = text.split(['/', '?', '#']).next()?.split(':').next()?;
    let (name, top) = host.rsplit_once('.')?;
    let is_label =
        |label: &str| !label.is_empty() && label.chars().all(|c| c.is_alphanumeric() || c == '-');
    let looks_right = name.split('.').all(is_label)
        && top.len() >= 2
        && top.chars().all(|c| c.is_ascii_alphabetic())
        && !FILES.contains(&top.to_ascii_lowercase().as_str());
    looks_right.then(|| format!("https://{text}"))
}

fn percent_encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ----- Habits -----

/// How often each entry is used, the latest times counting more.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct History {
    uses: BTreeMap<String, Use>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Use {
    /// One for each time, halved after each [`HALF_LIFE`], at the time of `last`.
    weight: f64,
    /// In seconds since 1970.
    last: u64,
}

/// In seconds: two weeks.
const HALF_LIFE: f64 = 14.0 * 86_400.0;
/// Entries remembered.
const MOST: usize = 300;

impl History {
    /// `now` is in seconds since 1970.
    pub fn record(&mut self, key: &str, now: u64) {
        let weight = self.weight(key, now) + 1.0;
        self.uses.insert(key.to_owned(), Use { weight, last: now });
        while self.uses.len() > MOST {
            let least =
                |a: &&String, b: &&String| self.weight(a, now).total_cmp(&self.weight(b, now));
            let Some(key) = self.uses.keys().min_by(least).cloned() else { return };
            self.uses.remove(&key);
        }
    }

    fn weight(&self, key: &str, now: u64) -> f64 {
        self.uses.get(key).map_or(0.0, |known| {
            // The clock may have been wrong.
            let age = now.saturating_sub(known.last) as f64;
            known.weight.clamp(0.0, 1e6) * 0.5f64.powf(age / HALF_LIFE)
        })
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const DAY: u64 = 86_400;

    #[test]
    fn texts_are_completed() {
        assert_eq!(completion("cal", "Calculatrice"), "culatrice");
        assert_eq!(completion("CALCULATRICE", "Calculatrice"), "");
        assert_eq!(completion("param", "Paramètres"), "ètres");
        assert_eq!(completion("vsc", "Visual Studio Code"), " — Visual Studio Code");
        assert_eq!(folded("Éditeur"), "editeur");
    }

    fn programs(names: &[&str]) -> Vec<Entry> {
        names.iter().map(|name| Entry::program((*name).into(), format!("id:{name}"))).collect()
    }

    fn names<'a>(query: &str, entries: &'a [Entry]) -> Vec<&'a str> {
        let found = search(query, entries, &History::default(), 0);
        found.iter().map(|f| entries[f.index].name.as_str()).collect()
    }

    /// The name with the matching letters in brackets.
    fn marked(query: &str, name: &str) -> Option<String> {
        let entries = programs(&[name]);
        let found = search(query, &entries, &History::default(), 0).pop()?;
        let mark = |(i, c): (usize, char)| {
            if found.letters.contains(&i) {
                format!("[{c}]")
            } else {
                c.to_string()
            }
        };
        Some(name.chars().enumerate().map(mark).collect::<String>().replace("][", ""))
    }

    #[test]
    fn best_guesses_come_first() {
        let all = programs(&[
            "Visual Studio Code",
            "Visual Studio 2026",
            "Code::Blocks",
            "Barcode Reader",
            "Discord",
            "Encodeur",
        ]);
        assert_eq!(
            names("code", &all),
            ["Code::Blocks", "Visual Studio Code", "Encodeur", "Barcode Reader"]
        );
        assert_eq!(names("vsc", &all), ["Visual Studio Code"]);
        assert_eq!(names("studio co", &all), ["Visual Studio Code"]);
        assert_eq!(names("2026 vis", &all), ["Visual Studio 2026"]);
        assert_eq!(names("dsicord", &all), [""; 0]);
        assert_eq!(names("dscord", &all), ["Discord"]);
        assert_eq!(names("zzz", &all), [""; 0]);
    }

    #[test]
    fn matching_letters_are_known() {
        assert_eq!(marked("fire", "Mozilla Firefox").unwrap(), "Mozilla [Fire]fox");
        assert_eq!(marked("parametres", "Paramètres").unwrap(), "[Paramètres]");
        assert_eq!(marked("vscode", "Visual Studio Code").unwrap(), "[V]isual [S]tudio [Code]");
        assert_eq!(marked("pp", "PowerPoint").unwrap(), "[P]ower[P]oint");
        assert_eq!(marked("calc", "Calculatrice").unwrap(), "[Calc]ulatrice");
        assert_eq!(marked("bloc no", "Bloc-notes").unwrap(), "[Bloc]-[no]tes");
        assert_eq!(marked("É", "écran").unwrap(), "[é]cran");
        assert_eq!(marked("xy", "Excel"), None);
    }

    #[test]
    fn files_and_packages_have_other_names() {
        assert_eq!(alias(r"{6D809377-6AF0}\Microsoft Office\WINWORD.EXE").unwrap(), "WINWORD");
        let calculator = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(alias(calculator).unwrap(), "WindowsCalculator");
        assert_eq!(alias("Chrome").unwrap(), "Chrome");
        let all = [
            Entry::program("Calculatrice".into(), calculator.into()),
            Entry::program("Word".into(), r"C:\Office\WINWORD.EXE".into()),
        ];
        assert_eq!(names("calculator", &all), ["Calculatrice"]);
        assert_eq!(names("winw", &all), ["Word"]);
        // They have nothing to show in the name.
        assert_eq!(search("winw", &all, &History::default(), 0)[0].letters, [0usize; 0]);
    }

    #[test]
    fn uninstallers() {
        assert!(is_uninstaller("Désinstaller 7-Zip", ""));
        assert!(is_uninstaller("Remove it", r"C:\Program Files\It\unins000.exe"));
        assert!(is_uninstaller("Remove it", r"C:\Program Files\It\uninst.exe"));
        assert!(!is_uninstaller("Unity Hub", r"C:\Program Files\Unity\Unity Hub.exe"));
        assert!(!is_uninstaller("Désert", r"C:\desert.exe"));
    }

    #[test]
    fn habits_decide_between_equals() {
        let all = programs(&["Paint", "Paramètres", "PowerPoint"]);
        assert_eq!(names("", &all), ["Paint", "Paramètres", "PowerPoint"]);
        let mut history = History::default();
        let list = |history: &History, query: &str, now: u64| {
            let found = search(query, &all, history, now);
            found.iter().map(|f| all[f.index].name.clone()).collect::<Vec<_>>()
        };
        history.record("id:PowerPoint", 0);
        history.record("id:PowerPoint", 0);
        history.record("id:Paramètres", 0);
        assert_eq!(list(&history, "", 0), ["PowerPoint", "Paramètres", "Paint"]);
        assert_eq!(list(&history, "p", 0), ["PowerPoint", "Paramètres", "Paint"]);
        // They do not change the meaning of what is typed.
        assert_eq!(list(&history, "pai", 0)[0], "Paint");
        // Old habits fade.
        for _ in 0..3 {
            history.record("id:Paint", 60 * DAY);
        }
        assert_eq!(list(&history, "p", 60 * DAY)[0], "Paint");

        // Written, read, and never too long.
        let text = serde_json::to_string(&history).unwrap();
        assert_eq!(serde_json::from_str::<History>(&text).unwrap(), history);
        for i in 0..2 * MOST {
            history.record(&format!("{i}"), 61 * DAY);
        }
        assert_eq!(history.uses.len(), MOST);
        assert!(history.uses.contains_key("id:Paint"));
    }

    #[test]
    fn other_kinds_wait_for_a_word() {
        let window = Entry {
            name: "Paint".into(),
            aliases: Vec::new(),
            target: Target::Window(WindowId(1)),
        };
        let all = [window, programs(&["Paint"]).remove(0)];
        let order = |query: &str| -> Vec<usize> {
            search(query, &all, &History::default(), 0).iter().map(|f| f.index).collect()
        };
        assert_eq!(order(""), [1]);
        assert_eq!(order("pain"), [1, 0]);
    }

    #[test]
    fn texts_can_be_run_or_searched() {
        const WEB: &str = "https://example.org/?q={}";
        let names = |text: &str| {
            let (first, last) = guesses(text, WEB);
            first.into_iter().chain(last).map(|e| e.name).collect::<Vec<_>>()
        };
        assert_eq!(names("  "), [""; 0]);
        assert_eq!(names("(2 + 3) * 4"), ["= 20"]);
        assert_eq!(
            names("notepad a.txt"),
            ["Exécuter « notepad a.txt »", "Chercher « notepad a.txt » sur le web"]
        );
        assert_eq!(names("hypr.land/news"), ["Ouvrir https://hypr.land/news"]);
        assert_eq!(names("localhost:8080").len(), 2);
        assert_eq!(names("regedit.exe").len(), 2);
        assert_eq!(names("1.5").len(), 2);
        assert_eq!(names("a..b").len(), 2);
        let (_, last) = guesses("été & co", WEB);
        let url = "https://example.org/?q=%C3%A9t%C3%A9%20%26%20co";
        assert_eq!(last[1].target, Target::Command(url.into()));
        assert_eq!(guesses("a b", "").1.len(), 1);
    }

    proptest! {
        #[test]
        fn anything_can_be_typed(query in "\\PC{0,20}", names in prop::collection::vec("\\PC{0,30}", 0..5)) {
            let entries: Vec<Entry> = names
                .iter()
                .map(|name| Entry::program(name.clone(), name.clone()))
                .collect();
            for found in search(&query, &entries, &History::default(), 0) {
                let length = entries[found.index].name.chars().count();
                prop_assert!(found.letters.iter().all(|l| *l < length));
                prop_assert!(found.letters.windows(2).all(|w| w[0] < w[1]));
            }
            guesses(&query, "{}");
        }

        /// Whatever the name, a part of it finds it.
        #[test]
        fn parts_are_found(name in "[a-zA-Zé ]{1,20}", start in 0usize..20, length in 1usize..20) {
            let part: String = name.chars().skip(start).take(length).collect();
            if part.trim().is_empty() {
                return Ok(());
            }
            let entries = programs(&[&name]);
            prop_assert_eq!(search(&part, &entries, &History::default(), 0).len(), 1);
        }
    }
}
