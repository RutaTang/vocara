//! Names as they are saved: a take's, a bus's, a practice's, an
//! interpretation's, a technique's. Each is shown on one line, so none
//! keeps a line or paragraph break: a U+2029 passes the text fields' paste
//! (which drops control characters only), a file name may hold any, and
//! the text layout split such a name in two wherever it showed it.
//!
//! How two names compare ([`name_key`]), stand in a list ([`NameOrder`])
//! and are found by a search ([`Search`]) are here too, one rule each for
//! the whole app.

use std::borrow::Cow;
use std::collections::HashSet;

use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::UnicodeNormalization;

use super::dart_string;

/// Whether `c` ends a line or a paragraph where text is laid out: the
/// paragraph separators (bidi class B: LF, CR, U+001C–U+001E, NEL and
/// U+2029), U+2028, the line separator, and the line tabulation and the
/// form feed (U+000B, U+000C), which UAX #14 breaks a line after as it
/// does after U+2028 (class BK). Left out, a form feed in a file's name
/// stayed in the name it gave, and a pasted one was dropped with the other
/// control characters: "Bus\u{C}copy" went in as "Buscopy".
pub fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\u{B}' | '\u{C}' | '\r' | '\u{1C}'..='\u{1E}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// `s` with each line or paragraph break in it (a CR LF one) a space, as a
/// one-line field elsewhere takes a pasted break; `s` itself when it has
/// none.
pub fn without_breaks(s: &str) -> Cow<'_, str> {
    if !s.contains(is_line_break) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(s.replace("\r\n", " ").replace(is_line_break, " "))
}

/// `s` with each line or paragraph break in it (a CR LF one) a line feed, the
/// one a text of several lines is kept with: a text editor's or a word
/// processor's others end no line in it. `s` itself when it has none.
pub fn with_line_feeds(s: &str) -> Cow<'_, str> {
    if !s.contains(|c| c != '\n' && is_line_break(c)) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(s.replace("\r\n", "\n").replace(is_line_break, "\n"))
}

/// A typed name as it is saved: [`without_breaks`], then trimmed as Dart
/// trims (`dart_string::trim`); none ("") where nothing in it shows
/// ([`is_blank`]).
pub fn one_line(s: &str) -> String {
    if is_blank(s) {
        return String::new();
    }
    dart_string::trim(&without_breaks(s)).to_string()
}

/// Whether `name` has nothing to read in it: spaces, breaks and characters
/// that show nothing ([`is_unseen`]) at most.
pub fn is_blank(name: &str) -> bool {
    spaced(name).is_empty()
}

/// Whether `c` shows nothing of its own and changes no word: the text and
/// emoji presentation selectors, the zero-width space, the word joiner, the
/// soft hyphen (a hyphen only where a line breaks at it) and the marks of a
/// text's direction (U+200E, U+200F and U+061C, the embeddings and the
/// isolates), which come with pasted text. "Take ❤" with a selector after its heart was a second name
/// that looked like the first. Not U+200C and U+200D, the zero-width
/// non-joiner and joiner: one changes how a Persian word is spelled, the
/// other makes one emoji of several. Nor the overrides U+202D and U+202E,
/// which show the letters after them in another order.
fn is_unseen(c: char) -> bool {
    matches!(
        c,
        '\u{FE0E}'
            | '\u{FE0F}'
            | '\u{200B}'
            | '\u{2060}'
            | '\u{AD}'
            | '\u{61C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202C}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// `text` with its case folded, by Unicode's full case folding: "Straße"
/// and "STRASSE" are one word, as are a Greek word's σ and its final ς.
/// Lower case alone keeps "ß" from "SS" and "ς" from "Σ"; the way up and
/// down again brings them together, for every character as Unicode's table
/// has it but the dotless "ı", a letter of its own whose capital is "I".
fn fold_case(text: impl Iterator<Item = char>) -> String {
    let mut folded = String::new();
    for c in text {
        if c == 'ı' {
            folded.push(c);
        } else {
            folded.extend(
                c.to_lowercase()
                    .flat_map(char::to_uppercase)
                    .flat_map(char::to_lowercase),
            );
        }
    }
    folded
}

/// What `name` is compared by: two names of one key are the same name to a
/// reader ([`same_name`]). On one line as it is saved, trimmed, each run of
/// spaces inside it one space (an ideographic one too), what shows nothing
/// left out ([`is_unseen`]), its case folded ([`fold_case`]) and its
/// characters composed (NFC).
///
/// NFC, not NFKC: a decomposed "é" and a composed one look the same and
/// are one character typed two ways, while NFKC also joins what a reader
/// tells apart ("Take²" and "Take2", "Ⅳ" and "IV"), and a name would be
/// refused for one that reads otherwise.
pub fn name_key(name: &str) -> String {
    fold_case(spaced(name).nfd()).nfc().collect()
}

/// `name` on one line, trimmed, its words one space apart, without the
/// characters that show nothing ([`is_unseen`]).
fn spaced(name: &str) -> String {
    name.replace(is_unseen, "")
        .split(|c| dart_string::is_whitespace(c) || is_line_break(c))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether two names are the same name as a reader takes them
/// ([`name_key`]): the one rule for the interpretations, the buses and the
/// techniques, each picked from a list by its name alone, and for the
/// prompts that name them. Each had a rule of its own, in lower case and
/// trimmed only: "Straße" went in beside "STRASSE", and "Lead  vox" beside
/// "Lead vox".
pub fn same_name(a: &str, b: &str) -> bool {
    name_key(a) == name_key(b)
}

/// Where a name stands in a list read by name, as the Finder lists files:
/// whatever its case and its accents ("Émission" by "Edge", not after
/// "Vocal fry"), its numbers by their value ("Drill 2" before "Drill 10"),
/// the spaces before the punctuation, that before the digits and those
/// before the letters. Names that read alike stand by their very
/// characters, so a list has one order whatever it was read in.
///
/// Ours on every platform rather than the system's own comparison: the
/// order is the same on each device the library syncs to, and the tests see
/// the one the app shows. What it does not know is a language's own
/// alphabet: a Chinese name stands by its characters' code points, after
/// the Latin ones, not by its reading.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NameOrder {
    reads: Vec<Reads>,
    name: String,
}

/// A piece of a name as [`NameOrder`] reads it, in the order they stand.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reads {
    Space,
    /// Punctuation or a symbol.
    Mark(char),
    /// A run of digits without its leading zeros: the longer is the larger
    /// number, and of one length the digits decide.
    Number(usize, String),
    Letter(char),
}

impl NameOrder {
    pub fn of(name: &str) -> NameOrder {
        let mut reads = Vec::new();
        let mut digits: Option<String> = None;
        let number = |digits: String| {
            let value = digits.trim_start_matches('0');
            Reads::Number(value.len(), value.to_string())
        };
        // Compatibility forms too: a full-width "Ａ" stands by "A".
        for c in fold_case(spaced(name).nfkd()).chars() {
            if c.is_ascii_digit() {
                digits.get_or_insert_default().push(c);
                continue;
            }
            // An accent, which its letter stands without.
            if canonical_combining_class(c) != 0 {
                continue;
            }
            reads.extend(digits.take().map(number));
            match c {
                ' ' => reads.push(Reads::Space),
                c if c.is_alphanumeric() => reads.extend(plain_letters(c).map(Reads::Letter)),
                c => reads.push(Reads::Mark(c)),
            }
        }
        reads.extend(digits.map(number));
        NameOrder {
            reads,
            name: name.to_string(),
        }
    }
}

/// The plain letters `c`, in lower case, is read as, where no decomposition
/// gives them: `c` itself for every other character.
fn plain_letters(c: char) -> impl Iterator<Item = char> {
    let (first, second) = match c {
        'ı' => ('i', None),
        'ø' => ('o', None),
        'ł' => ('l', None),
        'đ' => ('d', None),
        'æ' => ('a', Some('e')),
        'œ' => ('o', Some('e')),
        c => (c, None),
    };
    std::iter::once(first).chain(second)
}

/// What the user looks for in a list, as typed in its search field: the one
/// rule for every search in the app. It finds a text that holds it whatever
/// the case, the accents and the width of either ("emis" finds "Émission",
/// and "émis" finds "Emission", as a macOS search does), the spaces between
/// two words, however many, as one. In lower case alone, "emis" found
/// nothing for "Émission claire".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Search(String);

impl Search {
    /// The search `query` asks for; its ends are trimmed.
    pub fn of(query: &str) -> Search {
        Search(search_key(query))
    }

    /// Whether `text` holds it. A search for nothing finds everything.
    pub fn finds(&self, text: &str) -> bool {
        self.0.is_empty() || search_key(text).contains(&self.0)
    }
}

/// What a [`Search`] compares `text` by: its compatibility decomposition
/// (NFKD: a full-width "Ａ" is "A") without the accents (a Japanese voicing
/// mark among them: "は" finds "ば" too, and no text is missed), its case
/// folded ([`fold_case`]), each run of spaces one space, and the letters no
/// decomposition gives plain ones for as [`plain_letters`] reads them,
/// which has "KIR" find the Turkish "kır".
///
/// Left decomposed: a Korean syllable is its letters, so one typed halfway
/// ("하") finds the word it is becoming ("한").
fn search_key(text: &str) -> String {
    let plain = text.nfkd().filter(|&c| canonical_combining_class(c) == 0);
    let folded: String = fold_case(plain).chars().flat_map(plain_letters).collect();
    spaced(&folded)
}

/// `text` as it is read aloud: its words, whatever the case, the accents
/// ([`search_key`]) and the punctuation they are written with. A text with no
/// word in it ("***") is read as it stands.
pub fn as_read(text: &str) -> String {
    let key = search_key(text);
    let words = spaced(&key.replace(|c: char| !(c.is_alphanumeric() || c == ' '), ""));
    if words.is_empty() {
        key
    } else {
        words
    }
}

/// The name of a copy of what is named `source`, beside the names `taken`:
/// "`source` copy", then "`source` copy 2", "`source` copy 3" and on, the
/// first not taken (a duplicated bus's, a duplicated take's). Two
/// duplicates of one take were both "Take 1 copy", one header and one
/// strip indistinguishable from the other. Taken as [`same_name`] has it:
/// beside a "verb copy", a copy of "Verb" is "Verb copy 2", or it would
/// have a name its own rename refuses.
///
/// A copy's copy is another of what it was copied from, as in the Finder:
/// the one after it ("Take 2 copy 2" of "Take 2 copy"). It was "Take 2 copy
/// copy", and the next "Take 2 copy copy copy".
pub fn copy_name<'a>(source: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: HashSet<String> = taken.into_iter().map(name_key).collect();
    let (source, copies) = copied_from(source).unwrap_or((source, 0));
    let name = |n: usize| match n {
        1 => format!("{source} copy"),
        n => format!("{source} copy {n}"),
    };
    let first = copies + 1;
    (first..)
        .map(name)
        .find(|candidate| !taken.contains(&name_key(candidate)))
        .unwrap_or_else(|| name(first))
}

/// The name of the second half of the take named `source`, split:
/// "`source` (2)", numbered past the names `taken` as a copy is
/// ([`copy_name`]). Splitting a take twice made two of "Take 1 (2)". The half
/// of a half is another of the same take: "Take 1 (3)" of "Take 1 (2)".
pub fn second_half_name<'a>(source: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: HashSet<String> = taken.into_iter().map(name_key).collect();
    let (source, halves) = half_of(source).unwrap_or((source, 1));
    let name = |n: usize| format!("{source} ({n})");
    let first = halves + 1;
    (first..)
        .map(name)
        .find(|candidate| !taken.contains(&name_key(candidate)))
        .unwrap_or_else(|| name(first))
}

/// What `name` is a split's half of by it ([`second_half_name`]), and the how
/// manieth.
fn half_of(name: &str) -> Option<(&str, usize)> {
    let (source, number) = name.strip_suffix(')')?.rsplit_once(" (")?;
    let n = number.parse::<u32>().ok()?;
    let ours = n > 1 && n.to_string() == number && !source.trim().is_empty();
    ours.then_some((source, n as usize))
}

/// What `name` is a copy of by it, if by its name it is a copy's
/// ([`copy_name`]), and the how manieth: 1 of "`source` copy", 2 of "`source`
/// copy 2". Of a copy's copy as they were named before ("`source` copy 2
/// copy"), what the first was copied from, and the highest number.
fn copied_from(name: &str) -> Option<(&str, usize)> {
    let once = |name: &'_ str| -> Option<(usize, usize)> {
        if let Some(source) = name.strip_suffix(" copy") {
            return Some((source.len(), 1));
        }
        let (source, number) = name.rsplit_once(" copy ")?;
        let n = number.parse::<u32>().ok()?;
        (n > 1 && n.to_string() == number).then_some((source.len(), n as usize))
    };
    let (mut source, mut copies) = (name, 0);
    while let Some((len, n)) = once(source) {
        if source[..len].trim().is_empty() {
            break;
        }
        (source, copies) = (&source[..len], copies.max(n));
    }
    (copies > 0).then_some((source, copies))
}

/// Whether `name` is one [`copy_name`] gives a copy of what is named
/// `source` ("`source` copy", "`source` copy 2"; "Take 1 copy 3" of "Take 1
/// copy 2"), or one the app makes or made of such a copy: its copy
/// ("`source` copy copy", "`source` copy 2 copy 3") or a split's second half
/// ("`source` copy (2)", [`second_half_name`]). A duplicated take's place is after its source's
/// copies, so the copies read in the order they were made. Only these forms
/// count: any "`source` copy …" did, and a take the user named "Take 1 copy
/// of the chorus" was taken for a copy of Take 1, the next copy going under
/// it.
pub fn is_copy_name(source: &str, name: &str) -> bool {
    if let (Some((of, n)), Some((also_of, m))) = (copied_from(source), copied_from(name)) {
        if of == also_of && m > n {
            return true;
        }
    }
    let Some(mut rest) = name.strip_prefix(source) else {
        return false;
    };
    let mut copied = false;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix(" copy") {
            // " copy", or " copy N" as `copy_name` numbers them (from 2).
            rest = match after.strip_prefix(' ') {
                Some(n) => {
                    let digits = n.find(|c: char| !c.is_ascii_digit()).unwrap_or(n.len());
                    let number = &n[..digits];
                    if number.is_empty() || number.starts_with('0') || number == "1" {
                        // " copy" then something else, as "copy of the chorus".
                        after
                    } else {
                        &n[digits..]
                    }
                }
                None => after,
            };
            copied = true;
        } else if let Some((half, after)) = rest.split_once(')').filter(|_| copied) {
            // A split copy's second half.
            let number = half.strip_prefix(" (").and_then(|n| n.parse::<u32>().ok());
            if number.is_none_or(|n| n < 2 || format!(" ({n}") != half) {
                return false;
            }
            rest = after;
        } else {
            return false;
        }
        // What is left goes on with the next form or ends the name: "copyist"
        // or "copy2" is not a copy.
        if !rest.is_empty() && !rest.starts_with(' ') {
            return false;
        }
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_splits_second_half_is_numbered_past_the_names_there() {
        let half = |source: &str, taken: &[&str]| second_half_name(source, taken.iter().copied());
        assert_eq!(half("Take 1", &["Take 1"]), "Take 1 (2)");
        assert_eq!(half("Take 1", &["Take 1", "take 1 (2)"]), "Take 1 (3)");
        assert_eq!(half("Take 1 (2)", &["Take 1", "Take 1 (2)"]), "Take 1 (3)");
        assert_eq!(half("Take 1 copy", &[]), "Take 1 copy (2)");
        for not_ours in [
            "Verse (1)",
            "Verse (02)",
            "Verse (slow)",
            "(2)",
            " (2)",
            "Verse(2)",
        ] {
            assert_eq!(half(not_ours, &[]), format!("{not_ours} (2)"));
        }
    }

    #[test]
    fn a_names_breaks_are_spaces_and_its_ends_trimmed() {
        assert_eq!(
            one_line(" Réverbération longue du bus\u{2029}copie\n"),
            "Réverbération longue du bus copie"
        );
        for b in [
            "\n", "\u{B}", "\u{C}", "\r", "\r\n", "\u{1C}", "\u{1D}", "\u{1E}", "\u{85}",
            "\u{2028}", "\u{2029}",
        ] {
            assert_eq!(one_line(&format!("Bus{b}copy")), "Bus copy", "{b:?}");
            assert_eq!(without_breaks(&format!("Take{b}")), "Take ", "{b:?}");
            let lines = format!("One{b}two\n{b}three");
            assert_eq!(with_line_feeds(&lines), "One\ntwo\n\nthree", "{b:?}");
        }
        assert!(matches!(with_line_feeds("One\ntwo"), Cow::Borrowed(_)));
        assert!(matches!(without_breaks("Take 1"), Cow::Borrowed("Take 1")));
        // Tabs and other spaces stay inside; only the ends are trimmed.
        assert_eq!(one_line("\u{FEFF}Lead\tvox "), "Lead\tvox");
    }

    #[test]
    fn a_line_is_read_the_same_whatever_its_case_accents_and_punctuation() {
        for (a, b) in [
            ("Oh, I love you!", "oh i  love you"),
            ("DON\u{2019}T GO", "Don't go"),
            ("Zivot je lijep", "Život je lijep…"),
            ("第二行。", "第二行"),
        ] {
            assert_eq!(as_read(a), as_read(b), "{a:?} and {b:?}");
        }
        for (a, b) in [("love me", "love you"), ("***", "—"), ("***", "")] {
            assert_ne!(as_read(a), as_read(b), "{a:?} and {b:?}");
        }
    }

    #[test]
    fn a_name_is_the_same_name_however_it_is_typed() {
        for (a, b) in [
            // Case, folded in full.
            ("Tender", "TENDER"),
            ("Straße", "STRASSE"),
            ("STRAẞE", "strasse"),
            ("ΟΔΟΣ", "οδος"),
            ("οδοσ", "οδος"),
            // Composed and decomposed, in either case.
            ("Caf\u{E9}", "Cafe\u{301}"),
            ("CAF\u{C9}", "cafe\u{301}"),
            // A name's ends and its breaks.
            (" Verse\n", "Verse"),
            ("Verse\u{2029}two", "Verse two"),
            ("Verse\u{1C}two", "Verse two"),
            // The spaces inside it, whichever and however many.
            ("Lead  vox", "Lead vox"),
            ("Lead\u{A0}\tvox", "Lead vox"),
            ("\u{3000}情\u{3000}歌\u{3000}", "情 歌"),
            // What shows nothing: an emoji's presentation, zero widths.
            ("Take ❤", "Take ❤\u{FE0F}"),
            ("Take ❤\u{FE0E}", "Take ❤\u{FE0F}"),
            ("Lead\u{200B} vox\u{2060}", "Lead vox"),
            ("Lead \u{200B} vox", "Lead vox"),
            ("Cafe\u{200B}\u{301}", "Caf\u{E9}"),
            ("War\u{AD}mup", "Warmup"),
            // A text's direction, marked.
            ("Lead vox\u{200E}", "Lead vox"),
            ("\u{200F}שיר\u{61C}", "שיר"),
            ("\u{202A}Lead\u{202C} vox", "Lead vox"),
            ("\u{2068}Lead vox\u{2069}", "Lead vox"),
        ] {
            assert!(same_name(a, b), "{a:?} and {b:?}");
            assert!(same_name(b, a), "{b:?} and {a:?}");
        }
        for (a, b) in [
            ("Verse", "Verses"),
            ("Cafe", "Caf\u{E9}"),
            ("Leadvox", "Lead vox"),
            ("情歌", "情 歌"),
            // Told apart by eye, though NFKC joins them.
            ("Take²", "Take2"),
            ("ＡＢ", "AB"),
            // The Turkish letters.
            ("kır", "kir"),
            // A non-joiner spells a Persian word, a joiner makes one emoji.
            ("نامه\u{200C}ای", "نامهای"),
            ("👩\u{200D}🎤", "👩🎤"),
            // An override shows "xov".
            ("\u{202E}vox", "vox"),
        ] {
            assert!(!same_name(a, b), "{a:?} and {b:?}");
        }
    }

    #[test]
    fn a_name_of_nothing_that_shows_is_blank() {
        for blank in [
            "",
            " \t\u{3000}\n",
            "\u{200B}",
            "\u{FE0E}\u{FE0F}\u{2060}",
            " \u{200B} \u{2060}",
            "\u{200E}\u{200F}\u{AD} \u{2068}\u{2069}",
        ] {
            assert!(is_blank(blank), "{blank:?}");
            assert_eq!(one_line(blank), "", "{blank:?}");
        }
        assert!(!is_blank("\u{200B}1"));
        // A name is otherwise saved as typed, its emoji an emoji.
        assert_eq!(one_line(" Take ❤\u{FE0F}\n"), "Take ❤\u{FE0F}");
    }

    #[test]
    fn names_stand_as_the_finder_lists_them() {
        let listed = [
            "(untitled)",
            "2 octaves",
            "10 octaves",
            "Ａria",
            "Belt",
            "belt",
            "Belt 2",
            "BELT 10",
            "Belt high",
            "Drill",
            // One number, however it is written: by its characters.
            "Drill 02",
            "Drill 2",
            "Drill 10",
            "Drill 10b",
            "Drill 100000000000000000000000",
            "Edge",
            "Émission",
            "E\u{301}mission 2",
            "Falsetto",
            "\u{152}uvre",
            "Ofen",
            "Øre",
            "Straße",
            "Strasse 2",
            "Vocal fry",
            "情歌",
        ];
        let mut sorted = listed;
        sorted.reverse();
        sorted.sort_by_key(|n| NameOrder::of(n));
        assert_eq!(sorted, listed);
    }

    #[test]
    fn a_search_finds_a_text_whatever_its_case_accents_and_width() {
        for (query, text) in [
            // Accents, on either side, composed or not.
            ("emis", "Émission claire"),
            ("émis", "E\u{301}mission claire"),
            ("Émis", "emission"),
            ("cafe\u{301}", "CAF\u{C9}"),
            ("tieng viet", "Tiếng Việt"),
            // Letters no decomposition gives plain ones for.
            ("smorrebrod", "Smørrebrød"),
            ("oeuvre", "Œuvre"),
            ("ŒUVRE", "oeuvre"),
            ("strasse", "Straße"),
            ("οδοσ", "ΟΔΟΣ"),
            // Spaces: the query's ends, and any number of any between words.
            ("  belt mix ", "High belt\u{A0}\u{3000} mixed"),
            ("belt   mix", "belt mix"),
            ("belt\u{200B} mix", "belt mix"),
            // Width.
            ("aria 2", "Ａｒｉａ\u{3000}２"),
            ("ガム", "ｶﾞﾑ"),
            // Turkish, in either case.
            ("kır", "KIR"),
            ("KIR", "kır"),
            ("istanbul", "İSTANBUL"),
            ("İ", "istanbul"),
            ("ışık", "Işık"),
            ("isik", "ışık"),
            // Chinese and Japanese, and Korean composed, decomposed and
            // half typed.
            ("歌", "情歌气声"),
            ("ば", "は\u{3099}っせい"),
            ("발성", "흉성 발성 연습"),
            ("\u{1107}\u{1161}\u{11AF}", "발성"),
            ("바", "발성"),
            ("ㅂ", "발성"),
            // Nothing, or nothing that shows: everything.
            ("", "Belt"),
            (" \u{3000}\u{200B}", "Belt"),
            ("", ""),
        ] {
            assert!(Search::of(query).finds(text), "{query:?} in {text:?}");
        }
        for (query, text) in [
            ("emits", "Émission"),
            ("beltmix", "belt mix"),
            ("belt mix", "beltmix"),
            ("歌情", "情歌"),
            // Another syllable, not one half typed.
            ("발", "바람"),
            ("belt", ""),
        ] {
            assert!(!Search::of(query).finds(text), "{query:?} in {text:?}");
        }
    }

    #[test]
    fn a_copys_name_is_numbered_past_the_names_taken() {
        assert_eq!(copy_name("Take 1", ["Take 1"]), "Take 1 copy");
        assert_eq!(
            copy_name("Take 1", ["Take 1", "Take 1 copy"]),
            "Take 1 copy 2"
        );
        assert_eq!(
            copy_name("Take 1", ["Take 1", "Take 1 copy", "Take 1 copy 2"]),
            "Take 1 copy 3"
        );
        // A gap is filled first, as the bus copies were numbered.
        assert_eq!(
            copy_name("Verb", ["Verb", "Verb copy", "Verb copy 3"]),
            "Verb copy 2"
        );
        // A name is taken as a rename takes it, however it is typed.
        assert_eq!(copy_name("Verb", ["Verb", "verb  COPY"]), "Verb copy 2");
        assert_eq!(
            copy_name("Caf\u{E9}", ["Caf\u{E9}", "Cafe\u{301} copy"]),
            "Caf\u{E9} copy 2"
        );
    }

    // Duplicated again and again, each from the last, a take gave "Take 1
    // copy copy copy".
    #[test]
    fn a_copys_copy_is_the_next_copy() {
        for (source, copy) in [
            ("Take 1 copy", "Take 1 copy 2"),
            ("Take 1 copy 2", "Take 1 copy 3"),
            // Not the number before its own, which reads as an older copy.
            ("Take 1 copy 7", "Take 1 copy 8"),
            // As they were named until now.
            ("Take 1 copy copy", "Take 1 copy 2"),
            ("Take 1 copy 3 copy", "Take 1 copy 4"),
            // Not a number `copy_name` gives, nor a copy of nothing.
            ("Take 1 copy 02", "Take 1 copy 02 copy"),
            ("Take 1 copy 1", "Take 1 copy 1 copy"),
            ("My copy of it", "My copy of it copy"),
            ("copy", "copy copy"),
            (" copy", " copy copy"),
            (
                "Take copy 18446744073709551615",
                "Take copy 18446744073709551615 copy",
            ),
        ] {
            assert_eq!(copy_name(source, ["Take 1", source]), copy, "{source:?}");
        }
        assert_eq!(
            copy_name("Verb copy", ["Verb", "Verb copy", "verb copy 2"]),
            "Verb copy 3"
        );
        assert!(is_copy_name("Take 1 copy", "Take 1 copy 2"));
        assert!(is_copy_name("Take 1 copy 2", "Take 1 copy 12"));
        assert!(!is_copy_name("Take 1 copy 2", "Take 1 copy"), "its source");
        assert!(!is_copy_name("Take 1 copy", "Take 2 copy 2"));
    }

    #[test]
    fn a_copys_name_tells_it_from_a_name_that_only_starts_alike() {
        for copy in [
            "Take 1 copy",
            "Take 1 copy 2",
            "Take 1 copy 12",
            "Take 1 copy copy",
            "Take 1 copy 2 copy 3",
            "Take 1 copy (2)",
            "Take 1 copy (3)",
            "Take 1 copy (2) copy",
        ] {
            assert!(is_copy_name("Take 1", copy), "{copy}");
        }
        for other in [
            "Take 1",
            "Take 12 copy",
            "Take 1 copyist",
            "Take 2 copy",
            // Names a user types, which no copy is given.
            "Take 1 copy of the chorus",
            "Take 1 copy edit",
            "Take 1 copy 2 final",
            "Take 1 copy2",
            "Take 1 copy 1",
            "Take 1 copy 02",
            "Take 1 Copy",
            "Take 1 copy ",
            // A split's second half, and its copy, are the half's own.
            "Take 1 (2)",
            "Take 1 (2) copy",
        ] {
            assert!(!is_copy_name("Take 1", other), "{other}");
        }
        assert!(is_copy_name("Verse", "Verse copy"));
        assert!(!is_copy_name("Verse", "Verse copy edit"));
    }
}
