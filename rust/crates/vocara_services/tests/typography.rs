//! The words the app shows are typeset: curly quotes and apostrophes. One
//! straight apostrophe among them was found by a reader, not by a test.

use std::path::{Path, PathBuf};

use fancy_regex::Regex;

/// The crates whose texts can reach the screen. The store's errors do not:
/// they are for the log, and quote the names of tables.
const CRATES: [&str; 4] = [
    "vocara_app",
    "vocara_engine",
    "vocara_model",
    "vocara_services",
];

/// Texts that look like a sentence and are only ever logged.
const LOGGED: [&str; 2] = [
    "{} ({}): traits {:?}, Skia's style",
    "{reason}: installing it anyway",
];

/// The string literals of a Rust source, each with its line. Comments and
/// character literals are matched too, only to be passed over: a quote in one
/// does not open a string.
fn literals(source: &str) -> Vec<(usize, &str)> {
    let token = Regex::new(
        r##"(?s)//[^\n]*|/\*.*?\*/|'(?:\\[^\n]{1,8}?|[^'\\])'|\bb?r#+"(.*?)"#+|\bb?r"([^"]*)"|"((?:\\.|[^"\\])*)""##,
    )
    .expect("the pattern");
    token
        .captures_iter(source)
        .filter_map(|found| {
            let found = found.expect("the scan");
            let text = found.get(1).or(found.get(2)).or(found.get(3))?;
            let line = source[..text.start()].matches('\n').count() + 1;
            Some((line, text.as_str()))
        })
        .collect()
}

/// Whether a literal reads as a sentence, or starts with a value put into
/// one, and has a straight quote in it. SQL has them by its own rules.
fn has_straight_quote(text: &str) -> bool {
    let sentence = text.starts_with(|c: char| c == '{' || c.is_ascii_uppercase());
    let first = text.split_whitespace().next().unwrap_or_default();
    let sql = ["SELECT", "INSERT", "UPDATE", "DELETE", "CREATE"].contains(&first);
    sentence && !sql && text.contains(['\'', '"'])
}

/// The Rust sources under `dir`, without the tests.
fn sources(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a source folder") {
        let path = entry.expect("its entry").path();
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        if name == "tests" || name == "through_the_app" {
            continue;
        }
        if path.is_dir() {
            sources(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            into.push(path);
        }
    }
}

#[test]
fn the_apps_texts_have_curly_quotes_and_apostrophes() {
    let tests = Regex::new(r"#\[cfg\(test\)\]\s*(?:pub\S* )?mod \w+ \{").expect("the pattern");
    let mut files = Vec::new();
    for name in CRATES {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(name);
        sources(&root.join("src"), &mut files);
    }
    let mut straight = Vec::new();
    for file in files {
        let source = std::fs::read_to_string(&file).expect("a source file");
        let end = tests.find(&source).expect("the scan");
        let shipped = &source[..end.map_or(source.len(), |m| m.start())];
        for (line, text) in literals(shipped) {
            if has_straight_quote(text) && !LOGGED.iter().any(|l| text.starts_with(l)) {
                straight.push(format!("{}:{line}: {text}", file.display()));
            }
        }
    }
    assert!(
        straight.is_empty(),
        "use \u{2018}\u{2019} and \u{201c}\u{201d} in what the app shows:\n{}",
        straight.join("\n")
    );
}

#[test]
fn the_scan_finds_a_straight_quote_and_nothing_else() {
    let source = r##"
        // It's a "Comment's" matter.
        let quote = ['"', '\'', '\u{2019}'];
        fn named<'a>(of: &'a str) {}
        say("Couldn't open it.");
        say("The \"best\" take");
        say(r#"The "raw" take"#);
        say("{name}'s own file");
        say("Couldn\u{2019}t open it.");
        log("the file's gone");
        db("SELECT id FROM t WHERE kind = 'vocal'");
    "##;
    let found: Vec<_> = literals(source)
        .into_iter()
        .filter(|(_, text)| has_straight_quote(text))
        .collect();
    assert_eq!(
        found,
        [
            (5, "Couldn't open it."),
            (6, r#"The \"best\" take"#),
            (7, r#"The "raw" take"#),
            (8, "{name}'s own file"),
        ]
    );
}
