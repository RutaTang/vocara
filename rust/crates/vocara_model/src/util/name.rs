//! Names as they are saved: a take's, a bus's, a practice's, an
//! interpretation's, a technique's. Each is shown on one line, so none
//! keeps a line or paragraph break: a U+2029 passes the text fields' paste
//! (which drops control characters only), a file name may hold any, and
//! the text layout split such a name in two wherever it showed it.

use std::borrow::Cow;

use super::dart_string;

/// Whether `c` ends a line or a paragraph where text is laid out: the
/// paragraph separators (bidi class B: LF, CR, U+001C–U+001E, NEL and
/// U+2029) and U+2028, the line separator.
pub fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{1C}'..='\u{1E}' | '\u{85}' | '\u{2028}' | '\u{2029}'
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
            "\n", "\r", "\r\n", "\u{1C}", "\u{1D}", "\u{1E}", "\u{85}", "\u{2028}", "\u{2029}",
        ] {
            assert_eq!(one_line(&format!("Bus{b}copy")), "Bus copy", "{b:?}");
            assert_eq!(without_breaks(&format!("Take{b}")), "Take ", "{b:?}");
        }
        assert!(matches!(without_breaks("Take 1"), Cow::Borrowed("Take 1")));
        // Tabs and other spaces stay inside; only the ends are trimmed.
        assert_eq!(one_line("\u{FEFF}Lead\tvox "), "Lead\tvox");
    }
}
