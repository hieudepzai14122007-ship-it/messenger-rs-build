//! Spell check for the message box. English and Vietnamese Hunspell dictionaries
//! are bundled into the app (see `assets/dict/`) and read on a background thread
//! the first time they are needed. Nothing leaves the computer.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use spellbook::Dictionary;

const EN_AFF: &str = include_str!("../assets/dict/en_US.aff");
const EN_DIC: &str = include_str!("../assets/dict/en_US.dic");
const VI_AFF: &str = include_str!("../assets/dict/vi_VN.aff");
const VI_DIC: &str = include_str!("../assets/dict/vi_VN.dic");

/// The most suggestions offered for one word.
pub const MAX_SUGGESTIONS: usize = 5;

/// Which dictionaries count. A word is right if any chosen one knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Langs {
    pub english: bool,
    pub vietnamese: bool,
}

impl Langs {
    pub fn any(self) -> bool {
        self.english || self.vietnamese
    }
}

struct Dicts {
    en: Option<Dictionary>,
    vi: Option<Dictionary>,
}

impl Dicts {
    fn load() -> Self {
        let read = |name: &str, aff: &str, dic: &str| match Dictionary::new(aff, dic) {
            Ok(d) => Some(d),
            Err(e) => {
                tracing::warn!(error = %e, dictionary = name, "could not read a spelling dictionary");
                None
            }
        };
        Self {
            en: read("en_US", EN_AFF, EN_DIC),
            vi: read("vi_VN", VI_AFF, VI_DIC),
        }
    }

    fn chosen(&self, langs: Langs) -> impl Iterator<Item = &Dictionary> {
        let en = self.en.as_ref().filter(|_| langs.english);
        let vi = self.vi.as_ref().filter(|_| langs.vietnamese);
        en.into_iter().chain(vi)
    }
}

/// The checker: the dictionaries (once read), a per-word cache and the words
/// ignored until the app quits.
#[derive(Default)]
pub struct Speller {
    dicts: Arc<OnceLock<Dicts>>,
    loading: bool,
    cache: HashMap<String, bool>,
    /// What the cache was filled with: the languages and the personal dictionary's size.
    cache_for: Option<(Langs, usize)>,
    ignored: HashSet<String>,
}

impl Speller {
    /// Starts reading the dictionaries on a background thread (once); `ready` runs
    /// when they are in, to redraw.
    pub fn load(&mut self, ready: impl FnOnce() + Send + 'static) {
        if self.loading {
            return;
        }
        self.loading = true;
        let dicts = self.dicts.clone();
        let spawned = std::thread::Builder::new()
            .name("spell-dictionaries".into())
            .spawn(move || {
                let _ = dicts.set(Dicts::load());
                ready();
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not start reading the spelling dictionaries");
        }
    }

    /// The dictionaries are read.
    pub fn ready(&self) -> bool {
        self.dicts.get().is_some()
    }

    /// Whether `word` is spelled right: in a chosen dictionary, the personal one,
    /// or ignored. Always true until the dictionaries are read.
    pub fn is_right(&mut self, word: &str, langs: Langs, personal: &[String]) -> bool {
        let Some(dicts) = self.dicts.get() else {
            return true;
        };
        if self.cache_for != Some((langs, personal.len())) {
            self.cache.clear();
            self.cache_for = Some((langs, personal.len()));
        }
        if let Some(&right) = self.cache.get(word) {
            return right;
        }
        let right = self.ignored.contains(&normalize(word))
            || in_personal(word, personal)
            || dicts.chosen(langs).any(|d| known(d, word));
        self.cache.insert(word.to_string(), right);
        right
    }

    /// Up to [`MAX_SUGGESTIONS`] spellings for `word`, from the chosen dictionaries.
    pub fn suggest(&self, word: &str, langs: Langs) -> Vec<String> {
        let Some(dicts) = self.dicts.get() else {
            return Vec::new();
        };
        let word = normalize(word);
        let mut all: Vec<String> = Vec::new();
        for d in dicts.chosen(langs) {
            let mut out = Vec::new();
            d.suggest(&word, &mut out);
            for s in out {
                if !all.contains(&s) {
                    all.push(s);
                }
            }
        }
        all.truncate(MAX_SUGGESTIONS);
        all
    }

    /// A checker with the dictionaries read already (for tests).
    #[cfg(test)]
    pub fn loaded() -> Self {
        let s = Self::default();
        let _ = s.dicts.set(Dicts::load());
        s
    }

    /// Stops flagging `word` until the app quits.
    pub fn ignore(&mut self, word: &str) {
        self.ignored.insert(normalize(word));
        self.cache.insert(word.to_string(), true);
    }
}

/// Typographic apostrophes as the dictionaries spell them.
/// Words as the dictionaries spell them: composed letters ("à", not "a" and a
/// combining grave accent, as some keyboards and macOS file names give it) and
/// plain apostrophes.
fn normalize(word: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    word.nfc()
        .map(|c| if c == '\u{2019}' { '\'' } else { c })
        .collect()
}

fn known(d: &Dictionary, word: &str) -> bool {
    d.check(&normalize(word))
}

/// The personal dictionary ignores case: "Hằng" also allows "hằng".
fn in_personal(word: &str, personal: &[String]) -> bool {
    let lower = normalize(word).to_lowercase();
    personal
        .iter()
        .any(|p| normalize(p).to_lowercase() == lower)
}

/// Adds `word` to the personal dictionary, unless it is there already.
pub fn add_word(personal: &mut Vec<String>, word: &str) -> bool {
    if in_personal(word, personal) {
        return false;
    }
    personal.push(normalize(word));
    true
}

/// The words of `text` to check, as byte ranges. Left out: links, email
/// addresses, @mentions and #tags, anything touching a digit, single letters,
/// acronyms and mixed-case names ("NASA", "iPhone"), and the `skip` ranges.
pub fn words(text: &str, skip: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for chunk in text.split_whitespace() {
        let at = start + text[start..].find(chunk).unwrap_or(0);
        start = at + chunk.len();
        if is_not_prose(chunk) {
            continue;
        }
        for r in chunk_words(chunk) {
            let r = r.start + at..r.end + at;
            let word = &text[r.clone()];
            if word.chars().count() < 2
                || is_odd_case(word)
                || skip.iter().any(|s| s.start < r.end && r.start < s.end)
            {
                continue;
            }
            out.push(r);
        }
    }
    out
}

fn is_not_prose(chunk: &str) -> bool {
    let lower = chunk.to_lowercase();
    lower.contains("://")
        || lower.starts_with("www.")
        || chunk.contains('@')
        || chunk.starts_with('#')
        || chunk.contains('/')
        || chunk.contains('\\')
        || chunk.contains('_')
}

fn is_apostrophe(c: char) -> bool {
    c == '\'' || c == '\u{2019}'
}

/// Runs of letters in one whitespace-free chunk, apostrophes inside a word kept
/// ("don't"). A run that touches a digit is dropped ("3rd", "mp3").
fn chunk_words(chunk: &str) -> Vec<Range<usize>> {
    let chars: Vec<(usize, char)> = chunk.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].1.is_alphabetic() {
            i += 1;
            continue;
        }
        let begin = i;
        let mut end = i + 1;
        while end < chars.len() {
            let c = chars[end].1;
            let inner_apostrophe =
                is_apostrophe(c) && chars.get(end + 1).is_some_and(|(_, n)| n.is_alphabetic());
            if c.is_alphabetic() || is_mark(c) || inner_apostrophe {
                end += 1;
            } else {
                break;
            }
        }
        let touches_digit = (begin > 0 && chars[begin - 1].1.is_ascii_digit())
            || chars.get(end).is_some_and(|(_, c)| c.is_ascii_digit());
        if !touches_digit {
            let from = chars[begin].0;
            let to = chars.get(end).map_or(chunk.len(), |(b, _)| *b);
            out.push(from..to);
        }
        i = end;
    }
    out
}

/// Combining marks (a Vietnamese word typed in decomposed form).
fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036f}')
}

/// All caps ("NASA") or a capital after the first letter ("iPhone", "McDonald").
fn is_odd_case(word: &str) -> bool {
    word.chars().skip(1).any(char::is_uppercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts<'a>(text: &'a str, skip: &[Range<usize>]) -> Vec<&'a str> {
        words(text, skip).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn splits_words_keeping_apostrophes_and_vietnamese_letters() {
        assert_eq!(
            texts("Hello, don't go! Xin chào, bạn khỏe không?", &[]),
            [
                "Hello", "don't", "go", "Xin", "chào", "bạn", "khỏe", "không"
            ]
        );
        assert_eq!(texts("it’s 'quoted'", &[]), ["it’s", "quoted"]);
        assert_eq!(texts("well-known", &[]), ["well", "known"]);
        // A decomposed word stays whole, its accents with it.
        assert_eq!(
            texts("cha\u{300}o ba\u{323}n", &[]),
            ["cha\u{300}o", "ba\u{323}n"]
        );
    }

    #[test]
    fn leaves_out_links_mentions_numbers_and_names() {
        assert_eq!(
            texts(
                "see https://exmple.com www.tset.org a@b.cm @Hằng #tagg 3rd mp3 NASA iPhone x ok",
                &[]
            ),
            ["see", "ok"]
        );
    }

    #[test]
    fn leaves_out_skipped_ranges() {
        let text = "hi @Trần Thị Hằng thanks";
        let at = text.find('@').unwrap();
        let end = at + "@Trần Thị Hằng".len();
        assert_eq!(
            texts(text, std::slice::from_ref(&(at..end))),
            ["hi", "thanks"]
        );
    }

    #[test]
    fn byte_ranges_point_at_the_words() {
        let text = "  Một  hai ";
        let r = words(text, &[]);
        assert_eq!(&text[r[0].clone()], "Một");
        assert_eq!(&text[r[1].clone()], "hai");
    }

    #[test]
    fn personal_dictionary_ignores_case_and_duplicates() {
        let mut personal = Vec::new();
        assert!(add_word(&mut personal, "Coucou"));
        assert!(!add_word(&mut personal, "coucou"));
        assert!(in_personal("COUCOU", &personal));
        assert_eq!(personal, ["Coucou"]);
    }

    #[test]
    fn checks_english_and_vietnamese() {
        let mut s = Speller::loaded();
        let both = Langs {
            english: true,
            vietnamese: true,
        };
        for w in ["hello", "Hello", "don't", "don’t", "chào", "không", "Việt"] {
            assert!(s.is_right(w, both, &[]), "{w}");
        }
        assert!(!s.is_right("helllo", both, &[]));
        let en = Langs {
            english: true,
            vietnamese: false,
        };
        assert!(!s.is_right("không", en, &[]));
        assert!(s.is_right("helllo", en, &["Helllo".to_string()]));
        // Decomposed letters (a combining accent after the letter) count too.
        let decomposed = "cha\u{300}o";
        assert_ne!(decomposed, "chào");
        assert!(s.is_right(decomposed, both, &[]));
        assert!(s.is_right("kho\u{302}ng", both, &[]));
        assert!(s.is_right("xi\u{301}n", en, &["xín".to_string()]));
        s.ignore("zzyzx");
        assert!(s.is_right("zzyzx", en, &[]));
    }

    #[test]
    fn suggests_a_few_spellings() {
        let s = Speller::loaded();
        let en = Langs {
            english: true,
            vietnamese: false,
        };
        let got = s.suggest("helo", en);
        assert!(!got.is_empty() && got.len() <= MAX_SUGGESTIONS);
        assert!(got.iter().any(|w| w == "hello"), "{got:?}");
    }

    #[test]
    fn everything_is_right_before_the_dictionaries_load() {
        let mut s = Speller::default();
        let en = Langs {
            english: true,
            vietnamese: false,
        };
        assert!(s.is_right("helllo", en, &[]));
        assert!(s.suggest("helllo", en).is_empty());
    }
}
