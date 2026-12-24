//! How well a name answers what was typed: words in any order, unfinished words, and small slips
//! of the keyboard. ⌘K, the Files tab and the shortcuts list share it.

/// How a name matches, worst first, so the greater one goes higher in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// A letter or two is off.
    Typo,
    /// It has the words somewhere inside it, or goes by a word they start.
    Loose,
    /// Its own words start with them, or it goes by them.
    Words,
    /// It starts with what was typed.
    Start,
    /// It is what was typed.
    Same,
}

/// What was typed, ready to try against many names.
pub struct Query {
    whole: String,
    /// Split as names are, so a slip in `composr_menus` is in one of its words.
    words: Vec<(String, Vec<char>)>,
}

impl Query {
    pub fn new(typed: &str) -> Self {
        let whole = typed.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        Query { words: parts(&whole).map(|w| (w.to_owned(), w.chars().collect())).collect(), whole }
    }

    pub fn is_empty(&self) -> bool {
        self.whole.is_empty()
    }

    /// How `name` matches as typed, or by the other words it goes by (`also`, in lowercase).
    pub fn fit(&self, name: &str, also: &str) -> Option<Fit> {
        if self.is_empty() {
            return Some(Fit::Loose);
        }
        let name = name.to_lowercase();
        if name == self.whole {
            return Some(Fit::Same);
        }
        if name.starts_with(&self.whole) {
            return Some(Fit::Start);
        }
        self.whole
            .split(' ')
            .map(|word| {
                if parts(&name).any(|p| p.starts_with(word)) || parts(also).any(|p| p == word) {
                    Some(Fit::Words)
                } else if name.contains(word) || parts(also).any(|p| p.starts_with(word)) {
                    Some(Fit::Loose)
                } else {
                    None
                }
            })
            .min()
            .flatten()
    }

    /// Whether `name` matches with a slip of the keyboard forgiven in each word: one from four
    /// letters, two from eight. The first letter has to be right, or swapped with the second.
    pub fn nearly(&self, name: &str, also: &str) -> bool {
        let name = name.to_lowercase();
        !self.words.is_empty()
            && self
                .words
                .iter()
                .all(|(typed, word)| name.contains(typed) || parts(&name).chain(parts(also)).any(|p| slipped(word, p)))
    }

    /// Whether any word is long enough to forgive a slip in.
    pub fn forgives(&self) -> bool {
        self.words.iter().any(|(_, w)| slips(w) > 0)
    }
}

/// The words of a name: split at spaces and marks (`git-commit`, `composer_menus.rs`).
fn parts(name: &str) -> impl Iterator<Item = &str> {
    name.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty())
}

fn slips(word: &[char]) -> usize {
    match word.len() {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    }
}

/// Whether `typed` is the start of `word`, but for the slips its length allows: a letter wrong,
/// missing, extra, or swapped with the next.
fn slipped(typed: &[char], word: &str) -> bool {
    let most = slips(typed);
    let mut head = word.chars();
    let first = (head.next(), head.next());
    if first.0 != typed.first().copied() && (first.0 != typed.get(1).copied() || first.1 != typed.first().copied()) {
        return false;
    }
    if most == 0 {
        return word.chars().take(typed.len()).eq(typed.iter().copied());
    }
    // More of the word than this is only what's still to be typed.
    let word: Vec<char> = word.chars().take(typed.len() + most).collect();
    if word.len() + most < typed.len() {
        return false;
    }
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=word.len()).collect();
    for (i, &t) in typed.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, &w) in word.iter().enumerate() {
            let mut cost = (last[j] + usize::from(t != w)).min(last[j + 1] + 1).min(row[j] + 1);
            if i > 0 && j > 0 && t == word[j - 1] && typed[i - 1] == w {
                cost = cost.min(before[j - 1] + 1);
            }
            row.push(cost);
        }
        if row.iter().min().is_some_and(|&least| least > most) {
            return false;
        }
        (before, last) = (last, row);
    }
    last.into_iter().min().is_some_and(|least| least <= most)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fit(typed: &str, name: &str) -> Option<Fit> {
        Query::new(typed).fit(name, "")
    }
    fn nearly(typed: &str, name: &str) -> bool {
        Query::new(typed).nearly(name, "")
    }

    #[test]
    fn a_closer_match_is_greater() {
        assert_eq!(fit("open  SETTINGS ", "Open Settings"), Some(Fit::Same));
        assert_eq!(fit("open s", "Open Settings"), Some(Fit::Start));
        assert_eq!(fit("sett op", "Open Settings"), Some(Fit::Words));
        assert_eq!(fit("tings", "Open Settings"), Some(Fit::Loose));
        assert_eq!(fit("open tings", "Open Settings"), Some(Fit::Loose), "as good as its worst word");
        assert_eq!(fit("open chat", "Open Settings"), None);
        assert_eq!(fit("menus", "src/composer_menus.rs"), Some(Fit::Words));
        assert_eq!(fit("登录", "修复登录跳转"), Some(Fit::Loose), "words that aren't spaced apart");
        assert!(Fit::Same > Fit::Start && Fit::Start > Fit::Words && Fit::Words > Fit::Loose && Fit::Loose > Fit::Typo);
        let shell = |typed: &str| Query::new(typed).fit("Open Terminal", "shell console");
        assert_eq!((shell("shell"), shell("cons"), shell("hell")), (Some(Fit::Words), Some(Fit::Loose), None));
    }

    #[test]
    fn small_slips_are_forgiven_and_other_words_are_not() {
        for typed in ["setings", "settigns", "esttings", "settimgs", "open setings", "settt", "setitn"] {
            assert!(nearly(typed, "Open Settings"), "{typed}");
        }
        for (typed, name) in
            [("aparance", "Appearance"), ("keybaord shortcts", "Keyboard shortcuts"), ("réglges", "Réglages")]
        {
            assert!(nearly(typed, name), "{typed}");
        }
        for (typed, name) in [
            ("chat", "What next"),
            ("sat", "Open Settings"),
            ("reviwe", "Preview"),
            ("terminal", "Terms"),
            ("login", "Logout page"),
            ("", "Anything"),
        ] {
            assert!(!nearly(typed, name), "{typed} isn't {name}");
        }
    }

    proptest::proptest! {
        #[test]
        fn what_fits_as_typed_also_fits_with_slips_forgiven(typed in "[a-cé ]{1,9}", name in "[a-cé _]{0,14}") {
            let q = Query::new(&typed);
            if !q.is_empty() && q.fit(&name, "").is_some() { proptest::prop_assert!(q.nearly(&name, "")); }
        }
    }
}
