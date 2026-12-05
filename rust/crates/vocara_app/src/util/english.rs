//! Counts and lists as English writes them in the app's questions: "1
//! note", "3 notes"; "A and B", "A, B and C".

/// `n` of a thing, the noun singular at one: "1 note", "0 notes".
pub fn count_of(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `items` joined as a list: "A", "A and B", "A, B and C", with one "and"
/// before the last (a delete's question read "its audio file and its 31
/// notes and 3 technique markers").
pub fn and_list<S: AsRef<str>>(items: &[S]) -> String {
    match items {
        [] => String::new(),
        [only] => only.as_ref().to_string(),
        [init @ .., last] => {
            let init: Vec<&str> = init.iter().map(AsRef::as_ref).collect();
            format!("{} and {}", init.join(", "), last.as_ref())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_has_one_and_before_its_last_item() {
        assert_eq!(and_list::<&str>(&[]), "");
        assert_eq!(and_list(&["A"]), "A");
        assert_eq!(and_list(&["A", "B"]), "A and B");
        assert_eq!(and_list(&["A", "B", "C"]), "A, B and C");
        assert_eq!(and_list(&["A", "B", "C", "D"]), "A, B, C and D");
    }

    #[test]
    fn a_count_is_singular_at_one() {
        assert_eq!(count_of(0, "note", "notes"), "0 notes");
        assert_eq!(count_of(1, "note", "notes"), "1 note");
        assert_eq!(count_of(2, "bus", "buses"), "2 buses");
    }
}
