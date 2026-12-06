//! Names as they are saved: a take's, a bus's, a practice's, an
//! interpretation's, a technique's. Each is shown on one line, so none
//! keeps a line or paragraph break: a U+2029 passes the text fields' paste
//! (which drops control characters only), a file name may hold any, and
//! the text layout split such a name in two wherever it showed it.

use std::borrow::Cow;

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

/// A typed name as it is saved: [`without_breaks`], then trimmed as Dart
/// trims (`dart_string::trim`).
pub fn one_line(s: &str) -> String {
    dart_string::trim(&without_breaks(s)).to_string()
}

/// The name of a copy of what is named `source`, beside the names `taken`:
/// "`source` copy", then "`source` copy 2", "`source` copy 3" and on, the
/// first not taken (a duplicated bus's, a duplicated take's). Two
/// duplicates of one take were both "Take 1 copy", one header and one
/// strip indistinguishable from the other.
pub fn copy_name<'a>(source: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: std::collections::HashSet<&str> = taken.into_iter().collect();
    let name = |n: usize| match n {
        1 => format!("{source} copy"),
        n => format!("{source} copy {n}"),
    };
    (1..)
        .map(name)
        .find(|candidate| !taken.contains(candidate.as_str()))
        .unwrap_or_else(|| name(taken.len() + 1))
}

/// Whether `name` is one [`copy_name`] gives a copy of what is named
/// `source` ("`source` copy", "`source` copy 2"), or one the app makes of
/// such a copy: its copy ("`source` copy copy", "`source` copy 2 copy 3")
/// or a split's second half ("`source` copy (2)"). A duplicated take's
/// place is after its source's copies, so the copies read in the order
/// they were made. Only these forms count: any "`source` copy …" did, and
/// a take the user named "Take 1 copy of the chorus" was taken for a copy
/// of Take 1, the next copy going under it.
pub fn is_copy_name(source: &str, name: &str) -> bool {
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
        } else if let Some(after) = rest.strip_prefix(" (2)").filter(|_| copied) {
            // A split copy's second half.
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
        }
        assert!(matches!(without_breaks("Take 1"), Cow::Borrowed("Take 1")));
        // Tabs and other spaces stay inside; only the ends are trimmed.
        assert_eq!(one_line("\u{FEFF}Lead\tvox "), "Lead\tvox");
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
        // A copy of a copy is that copy's copy.
        assert_eq!(
            copy_name("Take 1 copy", ["Take 1", "Take 1 copy"]),
            "Take 1 copy copy"
        );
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
