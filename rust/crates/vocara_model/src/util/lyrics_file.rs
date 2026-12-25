//! A lyrics file as singers find them: whatever it is encoded in, with the
//! tags about the song that a `.lrc` opens with, and the times some files
//! give each word. What its lines say, and when, is [`lyrics_format`]'s,
//! which reads an `.lrc` as the Dart app did.
//!
//! [`lyrics_format`]: super::lyrics_format

use std::cmp::Ordering;

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{Encoding, MACINTOSH, UTF_16BE, UTF_16LE, WINDOWS_1252};

use super::dart_string;
use super::lyrics_format::{
    is_lrc_document, is_meta_tag, looks_like_lrc, parse_lrc_keeping, parse_plain_lyrics,
    split_lines, time_mark_at,
};
use super::name::is_line_break;
use crate::models::lyric_line::LyricLine;
use crate::Result;

/// The text of a lyrics file's `bytes`; `None` for a file that holds none (a
/// picture named `.txt`).
///
/// UTF-8 and UTF-16 are told by their byte order mark, or without one by
/// their bytes. Anything else is in one of the encodings from before Unicode
/// (many Chinese, Korean and Russian `.lrc` files are), which nothing in the
/// file names: `chardetng` tells it by the letters it gives, as Firefox does
/// for a page that names none, but for those of Western Europe ([`western`]).
///
/// The zeros some programs leave at the end of a file are not part of it.
pub fn decode(bytes: &[u8]) -> Option<String> {
    let end = bytes
        .iter()
        .rposition(|&b| b != 0)
        .map_or(0, |last| last + 1);
    let text = if let Some((encoding, mark)) = Encoding::for_bom(bytes) {
        encoding.decode_without_bom_handling(&bytes[mark..]).0
    } else if let Some((encoding, bytes)) = utf16(bytes, end) {
        encoding.decode_without_bom_handling_and_without_replacement(bytes)?
    } else if mostly_utf8(&bytes[..end]) {
        String::from_utf8_lossy(&bytes[..end])
    } else {
        let bytes = &bytes[..end];
        western(bytes)
            .unwrap_or_else(|| told_by_its_letters(bytes))
            .decode_without_bom_handling_and_without_replacement(bytes)?
    };
    let text = text.trim_end_matches('\0');
    (!text.contains('\0')).then(|| text.to_string())
}

/// Whether `text` is rich text, which TextEdit saves unless it is told not to,
/// and which a file named `.txt` can hold: its codes are no lyrics.
pub fn is_rich_text(text: &str) -> bool {
    text.trim_start().starts_with(r"{\rtf")
}

/// `bytes`, which have no mark, up to their `end` without the zeros after it,
/// and which UTF-16 they are, if they are: the other byte of a plain letter
/// is 0. At a quarter of the letters that is plain text; and in Chinese, which
/// has few plain letters, each line's end is one (the last may be a zero that
/// is no part of the text). Told by any zero, a file of plain text with a
/// stray one came in as Chinese.
fn utf16(bytes: &[u8], end: usize) -> Option<(&'static Encoding, &[u8])> {
    let bytes = &bytes[..end.next_multiple_of(2).min(bytes.len())];
    let (letters, _) = bytes.as_chunks::<2>();
    let plain = |other: usize| {
        let plain = |letter: &&[u8; 2]| letter[other] == 0;
        let line_end = |letter: &&[u8; 2]| plain(letter) && b"\r\n".contains(&letter[1 - other]);
        let but_the_last = letters.iter().take(letters.len().saturating_sub(1));
        (
            letters.iter().filter(plain).count(),
            but_the_last.filter(line_end).count(),
        )
    };
    let (little, big) = (plain(1), plain(0));
    let ((plain, line_ends), encoding) = match little.0.cmp(&big.0) {
        Ordering::Greater => (little, UTF_16LE),
        Ordering::Less => (big, UTF_16BE),
        Ordering::Equal => return None,
    };
    let chinese = 64 * line_ends >= letters.len() && !mostly_utf8(bytes);
    (4 * plain >= letters.len() || chinese).then_some((encoding, bytes))
}

/// Whether `bytes` are UTF-8, a few of them gone bad at most (a letter cut in
/// two at the end of a download): read as another encoding, each accent in
/// them came out as two letters.
fn mostly_utf8(bytes: &[u8]) -> bool {
    let (mut letters, mut bad) = (0, 0);
    for chunk in bytes.utf8_chunks() {
        letters += chunk.valid().chars().filter(|c| !c.is_ascii()).count();
        bad += usize::from(!chunk.invalid().is_empty());
    }
    bad == 0 || letters > 8 * bad
}

/// The letters that languages written in Windows-1252 have beside the plain
/// ones: French, Spanish, German, Italian, Portuguese, Swedish and Finnish,
/// Danish and Norwegian.
const WESTERN_LETTERS: [&str; 7] = [
    "àâæçéèêëîïôœùûüÿ",
    "áéíñóúü",
    "äöüß",
    "àèéìíîïòóù",
    "àáâãçéêíóôõúü",
    "åäöé",
    "æøåé",
];

/// Which of the two encodings of Western Europe `bytes` are in, if one of
/// them gives them words of one of its languages: Windows-1252, or the Mac's
/// own from before OS X, Mac Roman. `chardetng` does not know the latter
/// ("Bésame" came in as "BŽsame"), and took a French or a Portuguese verse in
/// the former for Polish ("fęte").
///
/// They have the same letters at other places, so in the wrong one of the two
/// most are symbols, or capitals, inside a word ([`fits`]). Where both fit as
/// well it is Windows-1252, which nearly every such file is in: a dash or a
/// quote there is the Mac's ñ, ó, í or ì. Of 32 verses in the first five
/// languages, 31 are read right as Mac Roman and all as Windows-1252.
fn western(bytes: &[u8]) -> Option<&'static Encoding> {
    let misfits = |encoding: &'static Encoding| {
        let text = encoding.decode_without_bom_handling(bytes).0;
        let text: Vec<char> = text.chars().collect();
        let foreign: Vec<usize> = (0..text.len()).filter(|&i| !text[i].is_ascii()).collect();
        let misfits = |letters: &&str| {
            foreign
                .iter()
                .filter(|&&i| !fits(&text, i, letters))
                .count()
        };
        let misfits = WESTERN_LETTERS.iter().map(misfits).min().unwrap_or(0);
        (misfits, foreign.len())
    };
    let (windows, mac) = (misfits(WINDOWS_1252), misfits(MACINTOSH));
    let ((misfits, foreign), encoding) = if mac.0 < windows.0 {
        (mac, MACINTOSH)
    } else {
        (windows, WINDOWS_1252)
    };
    // A word of another language here and there.
    (foreign >= 9 * misfits).then_some(encoding)
}

/// Whether the character of `text` at `at`, no plain one, is where a language
/// with these `letters` has it: a letter of its own, no capital after a small
/// letter nor a small one among capitals, or a symbol that is not inside a
/// word.
fn fits(text: &[char], at: usize, letters: &str) -> bool {
    let small = |c: char| c.to_lowercase().next().unwrap_or(c);
    let letter = |c: &char| c.is_ascii_alphabetic() || letters.contains(small(*c));
    let capital = |c: &char| c.is_uppercase();
    let (before, c, after) = (&text[..at], text[at], &text[at + 1..]);
    let (prev, next) = (before.last(), after.first());
    let (follows, leads) = (prev.is_some_and(letter), next.is_some_and(letter));
    if !letter(&c) {
        let dash = "–—".contains(c);
        return match (follows, leads) {
            // Between two words ("love—hate"), not in one ("coraz—n").
            (true, true) if dash => {
                let consonant = |c: &char| "bcdfghjklmnpqrstvwxz".contains(small(*c));
                !after.iter().take_while(|c| letter(c)).all(consonant)
            }
            (true, true) => c == '’',
            (true, false) if dash => !next.is_some_and(|c| ".,;:!?".contains(*c)),
            (true, false) => "’‘”“…»«º°\u{a0}®™".contains(c),
            (false, true) => "’‘“„‚”«»¿¡…–—\u{a0}".contains(c),
            (false, false) => "’‘“”„«»¿¡…–—\u{a0}°º€£§•·×©®".contains(c),
        };
    }
    let cased = if capital(&c) {
        !(follows && prev.is_some_and(|c| c.is_lowercase()))
    } else {
        let mut before = before.iter().rev().filter(|c| letter(c));
        let after = after.iter().find(|c| letter(c));
        let among = before.next().is_some_and(capital) && before.next().is_none_or(capital);
        !(among && after.is_none_or(capital))
    };
    // Two of them stand before few others: cœur, œil; corações, põe.
    let follower = match small(c) {
        'œ' => "ui",
        'õ' => "e",
        _ => return cased,
    };
    cased && next.is_some_and(|c| follower.contains(small(*c)))
}

/// The encoding of `bytes`, by how often each gives letters that stand
/// together.
fn told_by_its_letters(bytes: &[u8]) -> &'static Encoding {
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(bytes, true);
    detector.guess(None, Utf8Detection::Deny)
}

/// Whether `text` is an LRC document, as [`is_lrc_document`] has it, but for
/// the tags about the song, which may hold a bracket of their own
/// (`[ti:Song [Live]]`).
pub fn is_lrc(text: &str) -> bool {
    let rest: Vec<&str> = split_lines(text)
        .into_iter()
        .filter(|line| !is_song_tag(line))
        .collect();
    is_lrc_document(&rest.join("\n"))
}

/// The lines of an LRC document's `text`, the times of its words left out.
///
/// [`parse_lrc`] drops what has no time, and with it the words of a second
/// voice (`[bg: <00:02.00>ooh]`), a heading ("[Verse 1: Drake]") or a line its
/// maker left untimed. Only the tags about the song are no words of it: any
/// other line is kept, timed by its first word where that has a time.
///
/// [`parse_lrc`]: super::lyrics_format::parse_lrc
pub fn lrc_lines(text: &str) -> Result<Vec<LyricLine>> {
    let timed = |line| {
        let words = without_word_times(line);
        let of_a_word =
            |at| time_mark_at(line, at, b'<', b'>').map(|mark| &line[at + 1..mark.end - 1]);
        match (0..line.len()).find_map(of_a_word) {
            Some(time) if !looks_like_lrc(&words) => format!("[{time}]{words}"),
            _ => words,
        }
    };
    let lines: Vec<String> = split_lines(text).into_iter().map(timed).collect();
    parse_lrc_keeping(&lines.join("\n"), |line| !is_song_tag(line))
}

/// The lyrics in the `text` of a file; no line where it holds none, only
/// tags about the song. A file named `.lrc` (`lrc`) is LRC wherever its time
/// tags are; a text file only when every line is timed ([`is_lrc`]): one
/// "Guitar solo [2:30]" is part of a `.txt`'s words, not its time.
pub fn lyric_lines(text: &str, lrc: bool) -> Result<Vec<LyricLine>> {
    // The line ends of a text editor or a word processor too.
    let text = text.replace("\r\n", "\n").replace(is_line_break, "\n");
    let blank = |line: &str| dart_string::trim(line).is_empty();
    let tag = |line: &str| is_song_tag(line) || is_meta_tag(dart_string::trim(line));
    if text.split('\n').all(|line| blank(line) || tag(line)) {
        return Ok(Vec::new());
    }
    let timed = if lrc {
        looks_like_lrc(&text)
    } else {
        is_lrc(&text)
    };
    if timed {
        return lrc_lines(&text);
    }
    // Without the tags, and the blank lines that set them off from the words.
    let (mut lines, mut tagged) = (Vec::new(), false);
    for line in text.split('\n') {
        if is_song_tag(line) {
            tagged = true;
        } else if !(tagged && lines.is_empty() && blank(line)) {
            lines.push(line);
        }
    }
    Ok(parse_plain_lyrics(&lines.join("\n")))
}

/// What the tags about a song are called: the `.lrc` format's own, and those
/// its editors and the sites that offer such files add.
const SONG_TAGS: [&str; 45] = [
    "al",
    "album",
    "ar",
    "artist",
    "au",
    "author",
    "by",
    "comment",
    "composer",
    "copyright",
    "date",
    "disc",
    "duration",
    "encoding",
    "genre",
    "hash",
    "id",
    "isrc",
    "kana",
    "la",
    "label",
    "lang",
    "language",
    "length",
    "lr",
    "ly",
    "lyricist",
    "mu",
    "offset",
    "qq",
    "re",
    "sign",
    "source",
    "ti",
    "title",
    "tool",
    "total",
    "track",
    "url",
    "ve",
    "version",
    "website",
    "writer",
    "year",
    "#",
];

/// A whole line of tags about the song (`[ti:Halo]`, `[ar:…][al:…]`), by
/// their names: a heading in brackets ("[Verse 1: Drake]") has the form of
/// one and is part of the lyrics.
fn is_song_tag(line: &str) -> bool {
    let line = dart_string::trim(line);
    let name = line
        .strip_prefix('[')
        .filter(|_| line.ends_with(']'))
        .and_then(|rest| rest.split_once(':'));
    name.is_some_and(|(name, _)| {
        let name = dart_string::trim(name);
        SONG_TAGS.iter().any(|tag| tag.eq_ignore_ascii_case(name))
    })
}

/// `line` without the times of its words: `<00:12.30>` before each of them,
/// or in brackets like the line's own (`[00:12.00]When [00:12.30]the`),
/// where the first are the line's times, one for each time it is sung, and
/// one after its words is a word's, or their end. Read as the line's too,
/// they repeated the whole line at each of its words.
fn without_word_times(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let (mut at, mut worded) = (0, false);
    // Where words come before the first time, each is the line's.
    let timed_first = time_mark_at(dart_string::trim(line), 0, b'[', b']').is_some();
    while let Some(c) = line[at..].chars().next() {
        let of_word = time_mark_at(line, at, b'<', b'>')
            .or_else(|| time_mark_at(line, at, b'[', b']').filter(|_| timed_first && worded));
        if let Some(mark) = of_word {
            at = mark.end;
            // One space where the mark stood between two.
            if out.ends_with(dart_string::is_whitespace) {
                at += line[at..].len()
                    - line[at..]
                        .trim_start_matches(dart_string::is_whitespace)
                        .len();
            }
            continue;
        }
        if let Some(mark) = time_mark_at(line, at, b'[', b']') {
            out.push_str(&line[at..mark.end]);
            at = mark.end;
            continue;
        }
        worded |= !dart_string::is_whitespace(c);
        out.push(c);
        at += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of a file as `[time] words`, a blank one's words empty.
    fn read(text: &str, lrc: bool) -> Vec<String> {
        let line = |l: &LyricLine| match l.time_ms {
            Some(ms) => format!("[{ms}] {}", l.text),
            None => l.text.clone(),
        };
        let lines = lyric_lines(text, lrc).expect("lyrics");
        lines.iter().map(line).collect()
    }

    #[test]
    fn rich_text_is_told_by_how_it_starts() {
        let rich = r"{\rtf1\ansi\ansicpg1252\cocoartf2822 \f0\fs24 \cf0 First line\";
        assert!(is_rich_text(&decode(rich.as_bytes()).expect("text")));
        assert!(is_rich_text(&format!("\n{rich}")));
        for words in ["First line", "{Verse}", r"Sing {\rtf1", ""] {
            assert!(!is_rich_text(words), "{words}");
        }
    }

    const TAGS: &str = "[ti:My Song]\n[ar:Me]\n[al:]\n[by:someone]\n[length: 03:12]\n[offset:+500]";

    // A file of nothing but tags about the song was read as plain lyrics,
    // each tag a line, and put over the lyrics there were.
    #[test]
    fn a_file_of_tags_holds_no_lyrics() {
        for text in [
            TAGS.to_string(),
            format!("\u{FEFF}{TAGS}\n\n"),
            TAGS.replace('\n', "\r\n"),
            "[ti:My Song][ar:Me]\n[ti:Halo [Live]]".to_string(),
            "[Written on: a train]".to_string(),
            String::new(),
            " \n\t\n".to_string(),
        ] {
            for lrc in [true, false] {
                assert!(read(&text, lrc).is_empty(), "{text:?}");
            }
        }
    }

    // In a file with lyrics they are not lines either, times or none; what
    // only looks like one is.
    #[test]
    fn the_tags_about_the_song_are_no_lines_of_it() {
        for lrc in [true, false] {
            assert_eq!(
                read(&format!("{TAGS}\n\nfirst\n\nsecond\n[re:Editor 2.0]"), lrc),
                ["first", "", "second"]
            );
            assert_eq!(
                read(&format!("{TAGS}\n[ti:Halo [Live]]\n\n[00:01.00]first"), lrc),
                ["[500] first"]
            );
            assert_eq!(
                read("[Verse 1: Drake]\nfirst\n[Chorus]\nsecond", lrc),
                ["[Verse 1: Drake]", "first", "[Chorus]", "second"]
            );
        }
        // Without tags, a blank line at the top stays.
        assert_eq!(read("\nfirst", false), ["", "first"]);
    }

    #[test]
    fn each_way_of_writing_the_times_is_read() {
        for (text, lines) in [
            ("[01:02]a", vec!["[62000] a"]),
            ("[01:02.3]a", vec!["[62300] a"]),
            ("[01:02.34]a", vec!["[62340] a"]),
            ("[1:02.345]a", vec!["[62345] a"]),
            ("[01:02:34]a", vec!["[62340] a"]),
            // Sung twice, and out of order.
            (
                "[00:30.00][00:10.00] chorus\n[00:20]b",
                vec!["[10000] chorus", "[20000] b", "[30000] chorus"],
            ),
            ("[00:30] [00:10]\ta", vec!["[10000] a", "[30000] a"]),
            // A pause.
            (
                "[00:01]a\n\n[00:05]\n[00:09]b",
                vec!["[1000] a", "[5000] ", "[9000] b"],
            ),
            ("[offset:-500]\n[00:01]a", vec!["[1500] a"]),
            ("[Offset: 2000 ]\n[00:01]a", vec!["[0] a"]),
        ] {
            for ends in ["\n", "\r\n", "\r", "\u{2028}"] {
                let text = text.replace('\n', ends);
                for lrc in [true, false] {
                    assert_eq!(read(&text, lrc), lines, "{text:?}");
                }
            }
        }
    }

    // The times of the words were left in the lines, and one in brackets
    // repeated the whole line at each word of it.
    #[test]
    fn the_times_of_words_are_no_part_of_the_line() {
        for (text, lines) in [
            (
                "[00:12.00] <00:12.04> When <00:12.50> the <00:13.1> truth <00:14.00>",
                vec!["[12000] When the truth"],
            ),
            ("[00:12.00]<00:12>hal<00:12.5>lo", vec!["[12000] hallo"]),
            (
                "[00:12.00]When [00:12.50]the [00:13.00]truth[00:14.00]",
                vec!["[12000] When the truth"],
            ),
            ("[00:01]Guitar <3", vec!["[1000] Guitar <3"]),
            // The time after its line, as before.
            (
                "one [00:01.00]\ntwo [00:02.00]",
                vec!["[1000] one", "[2000] two"],
            ),
        ] {
            for lrc in [true, false] {
                assert_eq!(read(text, lrc), lines, "{text:?}");
            }
        }
    }

    #[test]
    fn a_text_file_with_a_time_in_one_line_keeps_the_others() {
        let text = "Guitar solo [2:30]\nfirst";
        assert_eq!(read(text, false), ["Guitar solo [2:30]", "first"]);
        assert_eq!(read(text, true), ["[150000] Guitar solo", "first"]);
    }

    // Each line without a time of its own was dropped without a word: the
    // second voice's, a heading, or one its maker had not timed.
    #[test]
    fn a_line_without_a_time_stays_after_the_one_it_follows() {
        for (text, lines) in [
            (
                "[00:01.00]v1: <00:01.00>Dance <00:01.50>with me\n[bg: <00:02.00>ooh]\n\
                 [00:04.00]v2: Hello",
                vec![
                    "[1000] v1: Dance with me",
                    "[2000] [bg: ooh]",
                    "[4000] v2: Hello",
                ],
            ),
            (
                "[ti:Song]\n[Verse 1: Drake]\n[00:03]one\n[bg: ooh]\n[00:05]two\n[by: me]",
                vec!["[Verse 1: Drake]", "[3000] one", "[bg: ooh]", "[5000] two"],
            ),
            // The line it follows is sung twice, and stands out of order.
            (
                "[00:20][00:40]chorus\n[bg: la]\n[00:10]verse",
                vec![
                    "[10000] verse",
                    "[20000] chorus",
                    "[bg: la]",
                    "[40000] chorus",
                ],
            ),
            (
                "[offset:500]\n[00:01]a\n[bg: <00:02.00>b]",
                vec!["[500] a", "[1500] [bg: b]"],
            ),
        ] {
            for lrc in [true, false] {
                assert_eq!(read(text, lrc), lines, "{text:?}");
            }
        }
        assert_eq!(
            read("[00:01]a\nno time yet\n\n[00:05]b", true),
            ["[1000] a", "no time yet", "[5000] b"]
        );
    }

    /// `text` in `encoding`.
    fn written(text: &str, encoding: &'static Encoding) -> Vec<u8> {
        let (bytes, _, lost) = encoding.encode(text);
        assert!(!lost, "{}", encoding.name());
        bytes.into_owned()
    }

    fn utf16(text: &str, little: bool, mark: bool) -> Vec<u8> {
        let mark = mark.then_some(0xFEFF);
        let units = mark.into_iter().chain(text.encode_utf16());
        units
            .flat_map(|u| {
                if little {
                    u.to_le_bytes()
                } else {
                    u.to_be_bytes()
                }
            })
            .collect()
    }

    // Every file not in UTF-8 was turned away.
    #[test]
    fn a_file_is_read_in_the_encoding_it_was_written_in() {
        use encoding_rs::{BIG5, EUC_KR, GBK, SHIFT_JIS, WINDOWS_1250, WINDOWS_1251};
        let song = |lines: [&str; 4]| {
            let mut text = "[ti:Song]\r\n".to_string();
            for (i, line) in lines.iter().enumerate() {
                text += &format!("[00:{:02}.00]{line}\r\n", 10 + i);
            }
            text
        };
        let french = song([
            "Je t’aime, moi non plus",
            "Où est passé l’été",
            "Garçon, ça va ?",
            "Noël",
        ]);
        let chinese = song([
            "你问我爱你有多深",
            "我爱你有几分",
            "一条大河波浪宽",
            "月亮代表我的心",
        ]);
        for (text, encoding) in [
            (french.clone(), WINDOWS_1252),
            (
                song([
                    "Život je lijep",
                    "Čekaj me noćas",
                    "Ďalej už nie",
                    "Łatwo powiedzieć",
                ]),
                WINDOWS_1250,
            ),
            (
                song([
                    "Подмосковные вечера",
                    "Не слышны в саду",
                    "даже шорохи",
                    "Всё здесь замерло",
                ]),
                WINDOWS_1251,
            ),
            (chinese.clone(), GBK),
            (
                song([
                    "你問我愛你有多深",
                    "我愛你有幾分",
                    "輕輕的一個吻",
                    "月亮代表我的心",
                ]),
                BIG5,
            ),
            (
                song([
                    "上を向いて歩こう",
                    "涙がこぼれないように",
                    "思い出す春の日",
                    "一人ぼっちの夜",
                ]),
                SHIFT_JIS,
            ),
            (
                song([
                    "너를 사랑해",
                    "비가 오는 날엔",
                    "잊지 말아요",
                    "그대의 이름을",
                ]),
                EUC_KR,
            ),
        ] {
            assert_eq!(
                decode(&written(&text, encoding)),
                Some(text),
                "{}",
                encoding.name()
            );
        }
        for text in [french, chinese] {
            assert_eq!(decode(text.as_bytes()), Some(text.clone()));
            assert_eq!(
                decode(format!("\u{FEFF}{text}").as_bytes()),
                Some(text.clone())
            );
            for little in [true, false] {
                for mark in [true, false] {
                    assert_eq!(decode(&utf16(&text, little, mark)), Some(text.clone()));
                }
            }
            // Its last letter cut in two.
            let cut = decode(&format!("{text}é").as_bytes()[..text.len() + 1]);
            assert_eq!(cut, Some(format!("{text}\u{FFFD}")));
        }
        assert_eq!(decode(b""), Some(String::new()));
    }

    // Chardetng knows no Mac Roman ("BŽsame mucho, ÀquŽ ser‡?"), and took the
    // Portuguese and the second French verse in Windows-1252 for Polish.
    #[test]
    fn a_verse_is_told_from_the_same_in_mac_roman_by_its_words() {
        use encoding_rs::{ISO_8859_2, WINDOWS_1250};
        let verses = [
            "Demain, dès l’aube, à l’heure où blanchit la campagne,\nJe partirai.",
            "Seront tous en fête !\nLes belles auront la folie en tête\n\
             Et les amoureux du soleil au cœur !",
            "Volverán las oscuras golondrinas\nen tu balcón sus nidos a colgar…",
            "¿Qué es poesía?, dices mientras clavas\nen mi pupila tu pupila azul.",
            "mira que ya amaneció,\nya los pajarillos cantan",
            "Ein Märchen aus alten Zeiten\nUnd ruhig fließt der Rhein\n„Mein Sohn“",
            "Tant’ è amara che poco è più morte\nLa donna è mobile",
            "Nosso céu tem mais estrelas,\nNossos bosques têm mais vida\nNão, corações",
            "’Twas brillig… “Beware, my son!”\nI’m the café queen—it’s me",
            "Som en blå himmel\nfjällhöga nord",
        ];
        for verse in verses {
            for text in [
                verse.to_string(),
                verse.to_uppercase(),
                format!("[00:10.00]{}", verse.replace('\n', "\r[00:15.00]")),
            ] {
                for encoding in [WINDOWS_1252, MACINTOSH] {
                    let read = decode(&written(&text, encoding));
                    assert_eq!(read.as_ref(), Some(&text), "{}", encoding.name());
                }
            }
        }
        // By one word, where it has a symbol inside or letters that do not go
        // together in Windows-1252 ("coraz—n", "tœ", "DÕune").
        for text in ["mi corazón", "te amó, te amó.", "eres tú", "D’une langueur"] {
            assert_eq!(decode(&written(text, MACINTOSH)).as_deref(), Some(text));
        }
        // What may be either is Windows-1252: here ’, œ, — and “ are í, ú, ó
        // and ì in the other.
        for text in [
            "I don’t know, singin’ all night",
            "Mon cœur, ma sœur",
            "Love—hate, hate—love",
            "The words “love” and “hate”",
        ] {
            let read = decode(&written(text, WINDOWS_1252));
            assert_eq!(read.as_deref(), Some(text));
        }
        // Of others that share its letters.
        for text in [
            "Litwo! Ojczyzno moja! ty jesteś jak zdrowie.\nIle cię trzeba cenić",
            "Isten, áldd meg a magyart\nHozz rá víg esztendőt\nősz, űr, tűz, jövő",
            "Kde domov můj, kde domov můj?\nVoda hučí po lučinách",
        ] {
            for encoding in [WINDOWS_1250, ISO_8859_2] {
                let read = decode(&written(text, encoding));
                assert_eq!(read.as_deref(), Some(text), "{}", encoding.name());
            }
        }
    }

    // One zero at the end of a plain file made it Chinese ("せ㨰…"), or no
    // text at all.
    #[test]
    fn the_zeros_after_a_text_are_left_out() {
        let text = "[00:01.00]Hello there\n[00:05.00]Worlds\n";
        let accents = "[00:01.00]Où est passé l’été\n";
        for zeros in 0..5 {
            let ended = |mut bytes: Vec<u8>| {
                bytes.resize(bytes.len() + zeros, 0);
                bytes
            };
            for text in [text, accents] {
                let mut files = vec![
                    text.as_bytes().to_vec(),
                    format!("\u{FEFF}{text}").into_bytes(),
                    written(text, WINDOWS_1252),
                ];
                if zeros % 2 == 0 {
                    for (little, mark) in
                        [(true, true), (true, false), (false, true), (false, false)]
                    {
                        files.push(utf16(text, little, mark));
                    }
                }
                for file in files {
                    let read = decode(&ended(file.clone()));
                    assert_eq!(read.as_deref(), Some(text), "{zeros} after {file:?}");
                }
            }
        }
    }

    // A stray zero inside the text is none of UTF-16's either; those of the
    // line ends alone are, in Chinese without times.
    #[test]
    fn utf_16_is_told_by_a_share_of_zeros_not_by_one() {
        let text = "[00:01.00]Hello there\n[00:05.00]Worlds\n";
        // Each line's end at an even and at an odd place, in as many bytes.
        for (first, last) in [("", ""), (" ", ""), ("", " "), (" ", " ")] {
            let text = format!("{first}{text}{last}");
            for at in 0..text.len() {
                let mut bytes = text.clone().into_bytes();
                bytes.insert(at, 0);
                assert_eq!(decode(&bytes), None, "a zero at {at}");
            }
        }
        let chinese = "月亮代表我的心\r\n你问我爱你有多深我爱你有几分\r\n";
        for little in [true, false] {
            assert_eq!(
                decode(&utf16(chinese, little, false)).as_deref(),
                Some(chinese)
            );
        }
    }

    #[test]
    fn a_file_of_no_text_is_not_read() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\x01\0\x08\x06\0\0\0";
        assert_eq!(decode(png), None);
        assert_eq!(decode(b"abc\0\0def"), None);
    }
}
