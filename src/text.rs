//! Folding names and titles to the form they are compared in, so "Beyoncé",
//! "BEYONCE" and "ＢＥＹＯＮＣＥ" read as one name.
//!
//! Every fold does the same base work, one character at a time:
//!
//! 1. Fullwidth ASCII (`U+FF01..=U+FF5E`) becomes the ASCII it stands for, and
//!    the ideographic space `U+3000` a plain space.
//! 2. Apostrophes are dropped, not spaced, so "don't" reads as "dont".
//! 3. The character is lowercased, and a Latin letter with diacritics becomes
//!    the plain letter or letters it is read as: `é` is `e`, `ß` is `ss`.
//!
//! [`FoldOptions`] then says what happens to what is left: `$` and `&` read as
//! words, punctuation turned into spaces, and spaces tidied.
//!
//! `downloads::matching` keeps the base fold in step with `fold` in
//! `services/edge/src/matcher.mjs`; change both together.

use std::sync::LazyLock;

/// What a fold does beyond the base fold. All off keeps every symbol, emoji and
/// space as it is, so `$`, `&` and emoji still separate words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FoldOptions {
    /// `$` is the S it stands for: `$uicideboy$` reads as `suicideboys`.
    pub dollar_as_s: bool,
    /// `&` is the word "and", with a space either side: "Rock & Roll" reads as
    /// "rock and roll".
    pub amp_as_and: bool,
    /// Anything that isn't a letter or digit becomes a space, one per character
    /// unless `collapse_spaces` is on.
    pub non_alnum_to_space: bool,
    /// One space between words and none at the ends.
    pub collapse_spaces: bool,
}

impl FoldOptions {
    /// The base fold alone: symbols, emoji and spaces kept as they are.
    pub const KEEP_SYMBOLS: Self = Self {
        dollar_as_s: false,
        amp_as_and: false,
        non_alnum_to_space: false,
        collapse_spaces: false,
    };
}

/// Fold `text` to the form it is compared in. See the module docs for the base
/// fold every option set shares.
pub fn fold(text: &str, options: FoldOptions) -> String {
    let mut out = Folded {
        text: String::with_capacity(text.len()),
        options,
    };
    for c in text.chars() {
        let c = fullwidth_to_ascii(c);
        if is_apostrophe(c) {
            continue;
        }
        for lower in c.to_lowercase() {
            match accent_base(lower) {
                Some(base) => out.text.push_str(base),
                None => out.push(lower),
            }
        }
    }
    out.finish()
}

/// Dropped by every fold: "don't" is one word, "dont".
fn is_apostrophe(c: char) -> bool {
    matches!(
        c,
        '\'' | '\u{2018}' | '\u{2019}' | '\u{02BC}' | '\u{00B4}' | '`'
    )
}

/// The ASCII a fullwidth form stands for, a plain space for the ideographic
/// one, and every other character as it is.
fn fullwidth_to_ascii(c: char) -> char {
    match c {
        '\u{FF01}'..='\u{FF5E}' => char::from((c as u32 - 0xFEE0) as u8),
        '\u{3000}' => ' ',
        _ => c,
    }
}

/// Accented letters grouped under the letter they are read as, so an upload
/// that drops the diacritics still says the same name. Covers the Latin
/// blocks; letters from other scripts are left alone. Only lowercase letters
/// are looked up, since the fold lowercases first.
const ACCENT_GROUPS: &[(&str, &str)] = &[
    ("a", "àáâãäåāăąǎǟǡǻȁȃȧḁạảấầẩẫậắằẳẵặɑ"),
    ("ae", "æ"),
    ("b", "ḃḅḇƀ"),
    ("c", "çćĉċčḉ"),
    ("d", "ďḋḍḏḑḓđð"),
    ("e", "èéêëēĕėęěȅȇȩḕḗḙḛḝẹẻẽếềểễệ"),
    ("f", "ḟ"),
    ("g", "ĝğġģǧǵḡ"),
    ("h", "ĥȟḣḥḧḩḫẖħ"),
    ("i", "ìíîïĩīĭįİǐȉȋḭḯỉịıɨ"),
    ("j", "ĵǰ"),
    ("k", "ķǩḱḳḵ"),
    ("l", "ĺļľḷḹḻḽł"),
    ("m", "ḿṁṃ"),
    ("n", "ñńņňǹṅṇṉṋŋ"),
    ("o", "òóôõöōŏőơǒǫǭȍȏȫȭȯȱṍṏṑṓọỏốồổỗộớờởỡợø"),
    ("oe", "œ"),
    ("p", "ṕṗ"),
    ("r", "ŕŗřȑȓṙṛṝṟ"),
    ("s", "śŝşšșṡṣṥṧṩʂ"),
    ("ss", "ß"),
    ("t", "ţťțṫṭṯṱẗŧ"),
    ("th", "þ"),
    ("u", "ùúûüũūŭůűųưǔǖǘǚǜȕȗṳṵṷṹṻụủứừửữựʉ"),
    ("v", "ṽṿ"),
    ("w", "ŵẁẃẅẇẉẘ"),
    ("x", "ẋẍ"),
    ("y", "ýÿŷȳẏẙỳỵỷỹ"),
    ("z", "źżžẑẓẕƶ"),
];

/// `ACCENT_GROUPS` as one table sorted by letter, for a binary search.
static ACCENT_BASES: LazyLock<Vec<(char, &'static str)>> = LazyLock::new(|| {
    let mut bases: Vec<(char, &'static str)> = ACCENT_GROUPS
        .iter()
        .flat_map(|&(base, letters)| letters.chars().map(move |letter| (letter, base)))
        .collect();
    bases.sort_unstable_by_key(|&(letter, _)| letter);
    bases
});

/// The plain letters an accented Latin letter is read as, `None` for anything
/// else.
fn accent_base(c: char) -> Option<&'static str> {
    if c.is_ascii() {
        return None;
    }
    ACCENT_BASES
        .binary_search_by_key(&c, |&(letter, _)| letter)
        .ok()
        .map(|index| ACCENT_BASES[index].1)
}

/// A fold's output as it is written, applying the options to each character.
struct Folded {
    text: String,
    options: FoldOptions,
}

impl Folded {
    fn push(&mut self, c: char) {
        match c {
            '$' if self.options.dollar_as_s => self.text.push('s'),
            '&' if self.options.amp_as_and => {
                self.space();
                self.text.push_str("and");
                self.space();
            }
            c if c.is_alphanumeric() => self.text.push(c),
            _ if self.options.non_alnum_to_space => self.space(),
            c if c.is_whitespace() && self.options.collapse_spaces => self.space(),
            c => self.text.push(c),
        }
    }

    fn space(&mut self) {
        if self.options.collapse_spaces
            && (self.text.is_empty() || self.text.ends_with(char::is_whitespace))
        {
            return;
        }
        self.text.push(' ');
    }

    fn finish(mut self) -> String {
        if self.options.collapse_spaces {
            let end = self.text.trim_end().len();
            self.text.truncate(end);
        }
        self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPACED: FoldOptions = FoldOptions {
        non_alnum_to_space: true,
        ..FoldOptions::KEEP_SYMBOLS
    };
    const TIDY: FoldOptions = FoldOptions {
        non_alnum_to_space: true,
        collapse_spaces: true,
        ..FoldOptions::KEEP_SYMBOLS
    };

    fn keep(text: &str) -> String {
        fold(text, FoldOptions::KEEP_SYMBOLS)
    }

    #[test]
    fn default_options_keep_symbols() {
        assert_eq!(FoldOptions::default(), FoldOptions::KEEP_SYMBOLS);
    }

    #[test]
    fn lowercases_and_drops_latin_diacritics() {
        assert_eq!(keep("Beyoncé"), "beyonce");
        assert_eq!(keep("SIGUR RÓS"), "sigur ros");
        assert_eq!(keep("Mötley Crüe"), "motley crue");
        assert_eq!(keep("Āēīōū"), "aeiou");
        assert_eq!(keep("Ýÿ"), "yy");
        assert_eq!(keep("Ñandú Ça"), "nandu ca");
        assert_eq!(keep("Øresund ø"), "oresund o");
        assert_eq!(keep("Łódź"), "lodz");
        assert_eq!(keep("Đorđe"), "dorde");
    }

    #[test]
    fn letters_read_as_two_letters() {
        assert_eq!(keep("Straße"), "strasse");
        assert_eq!(keep("Æon Œuvre"), "aeon oeuvre");
        assert_eq!(keep("Þór"), "thor");
    }

    #[test]
    fn every_accented_letter_has_one_base() {
        let letters: usize = ACCENT_GROUPS
            .iter()
            .map(|(_, letters)| letters.chars().count())
            .sum();
        assert_eq!(ACCENT_BASES.len(), letters);
        for pair in ACCENT_BASES.windows(2) {
            assert!(pair[0].0 < pair[1].0, "{:?} listed twice", pair[1].0);
        }
        for &(letter, base) in ACCENT_BASES.iter() {
            assert!(!letter.is_ascii());
            assert!(base.chars().all(|c| c.is_ascii_lowercase()));
        }
    }

    #[test]
    fn leaves_other_scripts_alone() {
        assert_eq!(keep("Тату"), "тату");
        assert_eq!(keep("宇多田ヒカル"), "宇多田ヒカル");
        assert_eq!(keep("ΣΑΣ"), "σασ");
    }

    #[test]
    fn fullwidth_forms_read_as_ascii() {
        assert_eq!(keep("ＢＴＳ"), "bts");
        assert_eq!(keep("ｖａｐｏｒ　ｗａｖｅ"), "vapor wave");
        assert_eq!(keep("Ａ＄ＡＰ！"), "a$ap!");
        assert_eq!(keep("～"), "~");
        assert_eq!(fold("ＡＢ＆Ｃ", SPACED), "ab c");
    }

    #[test]
    fn drops_every_apostrophe() {
        for apostrophe in ['\'', '\u{2018}', '\u{2019}', '\u{02BC}', '\u{00B4}', '`'] {
            let text = format!("Don{apostrophe}t");
            assert_eq!(keep(&text), "dont", "{apostrophe:?}");
            assert_eq!(fold(&text, TIDY), "dont", "{apostrophe:?}");
        }
        // Fullwidth apostrophes too, as NFKC in the phone's matcher does.
        assert_eq!(keep("Don＇t ｀"), "dont ");
    }

    #[test]
    fn keeps_symbols_emoji_and_spaces_by_default() {
        assert_eq!(keep("A$AP Rocky"), "a$ap rocky");
        assert_eq!(keep("Simon & Garfunkel"), "simon & garfunkel");
        assert_eq!(keep("Fire 🔥 Song"), "fire 🔥 song");
        assert_eq!(keep("  a\tb  "), "  a\tb  ");
        assert_eq!(keep(""), "");
    }

    #[test]
    fn dollar_reads_as_s() {
        let options = FoldOptions {
            dollar_as_s: true,
            ..FoldOptions::KEEP_SYMBOLS
        };
        assert_eq!(fold("$uicideboy$", options), "suicideboys");
        assert_eq!(fold("＄uicideboy＄", options), "suicideboys");
        assert_eq!(fold("A$AP & co", options), "asap & co");
    }

    #[test]
    fn ampersand_reads_as_and() {
        let options = FoldOptions {
            amp_as_and: true,
            ..TIDY
        };
        assert_eq!(fold("Rock & Roll", options), "rock and roll");
        assert_eq!(fold("Rock&Roll", options), "rock and roll");
        assert_eq!(fold("&", options), "and");
        assert_eq!(
            fold(
                "R&B",
                FoldOptions {
                    amp_as_and: true,
                    ..FoldOptions::KEEP_SYMBOLS
                }
            ),
            "r and b"
        );
    }

    #[test]
    fn spaces_every_other_character() {
        assert_eq!(fold("AC/DC", SPACED), "ac dc");
        assert_eq!(fold("Hello, World!", SPACED), "hello  world ");
        assert_eq!(fold("Fire🔥", SPACED), "fire ");
        assert_eq!(fold("A$AP", SPACED), "a ap");
        assert_eq!(fold(" ", SPACED), " ");
    }

    #[test]
    fn collapses_spaces_between_words() {
        assert_eq!(fold("  Hello,   World!  ", TIDY), "hello world");
        assert_eq!(fold("Song (Live)", TIDY), "song live");
        assert_eq!(fold("...", TIDY), "");
        assert_eq!(fold("", TIDY), "");
        let keep_symbols = FoldOptions {
            collapse_spaces: true,
            ..FoldOptions::KEEP_SYMBOLS
        };
        assert_eq!(fold("  a  &\tb  ", keep_symbols), "a & b");
    }

    #[test]
    fn lowercasing_can_add_a_mark() {
        // İ lowercases to i and a combining dot, which isn't alphanumeric.
        assert_eq!(keep("İ"), "i\u{307}");
        assert_eq!(fold("İstanbul", TIDY), "i stanbul");
    }
}
