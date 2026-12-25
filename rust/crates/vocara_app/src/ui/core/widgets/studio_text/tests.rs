use super::testing::{laid, spec};
use super::*;
use crate::ui::core::theme::font;

fn width_of(spec: &Spec<'_>) -> f32 {
    laid(spec, f32::INFINITY).min_bounds.width
}

/// `content` unspaced, as the ellipsis tests set their text.
fn solid_width(content: &str, size: f32) -> f32 {
    width_of(&spec(content, size, font::SEMIBOLD))
}

fn ellipsized<'s>(content: &'s str, size: f32, max_lines: usize) -> Spec<'s> {
    Spec {
        max_lines: Some(max_lines),
        ..spec(content, size, font::SEMIBOLD)
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn spacing_follows_every_glyph_the_last_one_too() {
    // SkParagraph adds the spacing after each glyph, trailing one included.
    for (content, glyphs) in [("PITCH RANGE", 11.0), ("A", 1.0), ("Vocara", 6.0)] {
        let solid = spec(content, 9.0, font::BOLD);
        let spaced = Spec {
            letter_spacing: 0.5,
            ..solid.clone()
        };
        let grown = width_of(&spaced) - width_of(&solid);
        assert!(
            close(grown, 0.5 * glyphs),
            "{content}: grew {grown}, not {}",
            0.5 * glyphs
        );
    }
}

#[test]
fn spacing_keeps_the_shaping_of_non_latin_text() {
    // Cyrillic (Inter has it) is shaped as Latin is, and spaced per glyph.
    let solid = spec("Привет", 12.0, font::REGULAR);
    let spaced = Spec {
        letter_spacing: 1.0,
        ..solid.clone()
    };
    let grown = width_of(&spaced) - width_of(&solid);
    assert!(close(grown, 6.0), "grew {grown}");
    assert!(width_of(&solid) > 0.0);
}

#[test]
fn spacing_keeps_the_line_height() {
    let solid = laid(&spec("CAP", 9.0, font::BOLD), f32::INFINITY);
    let spaced = laid(
        &Spec {
            letter_spacing: 0.8,
            line_height: 9.0,
            ..spec("CAP", 9.0, font::BOLD)
        },
        f32::INFINITY,
    );
    // SkParagraph's whole-pixel line: 9 × 1.3 = 11.7 makes 12.
    assert!(close(solid.min_bounds.height, 12.0));
    assert!(close(spaced.min_bounds.height, 9.0));
}

#[test]
fn a_text_that_fits_has_no_ellipsis() {
    // A text that fits is laid out whole, as wide as it is.
    let title = "Moon River";
    let natural = width_of(&spec(title, 16.0, font::SEMIBOLD));
    let fitted = laid(&ellipsized(title, 16.0, 1), natural + 0.5);
    assert_eq!(fitted.shown, None);
    assert!(close(fitted.min_bounds.width, natural));
    // Exactly as wide as the room still fits.
    let exact = laid(&ellipsized(title, 16.0, 1), natural);
    assert_eq!(exact.shown, None);
    // So does a non-Latin one.
    let title = "Лунная река";
    let natural = width_of(&spec(title, 16.0, font::SEMIBOLD));
    assert_eq!(laid(&ellipsized(title, 16.0, 1), natural).shown, None);
    let cut = laid(&ellipsized(title, 16.0, 1), natural - 1.0);
    let shown = cut.shown.expect("cut");
    assert!(title.starts_with(shown.trim_end_matches(ELLIPSIS)));
    assert!(cut.min_bounds.width <= natural - 1.0 + 0.01);
}

#[test]
fn a_long_line_keeps_the_longest_prefix_that_fits_with_the_ellipsis() {
    let title = "A very long practice title that will not fit";
    for room in [60.0, 97.5, 140.0, 201.0] {
        let cut = laid(&ellipsized(title, 16.0, 1), room);
        let shown = cut.shown.expect("cut");
        let prefix = shown.strip_suffix(ELLIPSIS).expect("ends in …");
        assert!(title.starts_with(prefix), "{shown}");
        assert!(
            solid_width(&shown, 16.0) <= room + 0.01,
            "{shown} overflows {room}"
        );
        let next = title[prefix.len()..].chars().next().expect("text left");
        let longer = format!("{prefix}{next}{ELLIPSIS}");
        assert!(
            solid_width(&longer, 16.0) > room,
            "{longer} fits {room} too"
        );
        assert!(cut.min_bounds.width <= room + 0.01);
        // 16 × 1.3 = 20.8: SkParagraph's line of 21.
        assert!(close(cut.min_bounds.height, 21.0));
    }
}

#[test]
fn the_ellipsis_is_set_without_the_spacing() {
    let label = "SEPARATED VOCALS";
    let spaced = Spec {
        letter_spacing: 0.8,
        ..ellipsized(label, 10.0, 1)
    };
    let cut = laid(&spaced, 70.0);
    let shown = cut.shown.expect("cut");
    let prefix = shown.strip_suffix(ELLIPSIS).expect("ends in …");
    let prefix_width = width_of(&Spec {
        letter_spacing: 0.8,
        ..spec(prefix, 10.0, font::SEMIBOLD)
    });
    let ellipsis_width = width_of(&spec(ELLIPSIS, 10.0, font::SEMIBOLD));
    assert!(
        (cut.min_bounds.width - (prefix_width + ellipsis_width)).abs() < 0.5,
        "{} vs {} + {}",
        cut.min_bounds.width,
        prefix_width,
        ellipsis_width
    );
    assert!(cut.min_bounds.width <= 70.01);
}

#[test]
fn a_hard_break_past_the_last_line_ends_it_in_an_ellipsis() {
    let cut = laid(&ellipsized("verse\nchorus", 13.0, 1), 300.0);
    assert_eq!(cut.shown.as_deref(), Some("verse\u{2026}"));
}

#[test]
fn max_lines_wraps_then_ellipsizes_the_last_line() {
    let text = "Delete the take and every clip recorded into it from this practice";
    let room = 150.0;
    let cut = laid(&ellipsized(text, 13.0, 2), room);
    let shown = cut.shown.expect("cut");
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines.len(), 2, "{shown:?}");
    // The first line is the wrapped one, whole words.
    assert!(text.starts_with(lines[0]));
    assert!(text[lines[0].len()..].starts_with(' '));
    // The second runs on from it, cut to fit with the "…".
    let rest = text[lines[0].len()..].trim_start();
    let prefix = lines[1].strip_suffix(ELLIPSIS).expect("ends in …");
    assert!(rest.starts_with(prefix), "{prefix:?}");
    assert!(solid_width(lines[1], 13.0) <= room + 0.01);
    // Two of SkParagraph's lines of 13 × 1.3 = 16.9: 17 each.
    assert!(close(cut.min_bounds.height, 2.0 * 17.0));
    // Room for all of it: no ellipsis, the lines it needs.
    let whole = laid(&ellipsized(text, 13.0, 2), 1000.0);
    assert_eq!(whole.shown, None);
    assert!(close(whole.min_bounds.height, 17.0));
}

#[test]
fn an_unbounded_width_never_cuts() {
    let long = "x".repeat(400);
    assert_eq!(laid(&ellipsized(&long, 12.0, 1), f32::INFINITY).shown, None);
}

#[test]
fn a_canvas_label_puts_each_cluster_where_the_spaced_line_has_it() {
    super::testing::load_fonts();
    let solid = spec("INSPECTOR", 11.0, font::BOLD);
    let spaced = Spec {
        letter_spacing: 1.5,
        ..solid.clone()
    };
    let mut font_system = font_system().write().expect("Write font system");
    let (plain, plain_width) = line_clusters(font_system.raw(), &solid).expect("one line");
    let (clusters, width) = line_clusters(font_system.raw(), &spaced).expect("one line");
    drop(font_system);
    assert_eq!(clusters.len(), 9);
    assert!(close(width - plain_width, 9.0 * 1.5));
    for (i, ((range, x, _), (plain_range, plain_x, _))) in clusters.iter().zip(&plain).enumerate() {
        assert_eq!(range, plain_range);
        assert_eq!(range.len(), 1);
        assert!(close(x - plain_x, i as f32 * 1.5), "{i}: {x} vs {plain_x}");
    }
}

// Each cluster of a spaced canvas label is drawn from its bytes: in a label
// holding a paragraph separator they counted from each paragraph's start,
// and slicing the whole label at them cut inside a character.
#[test]
fn a_spaced_canvas_label_with_a_paragraph_break_is_drawn_unspaced() {
    use iced::advanced::renderer::Headless;
    use iced::widget::canvas;
    super::testing::load_fonts();
    let label = "Réverbération longue du bus\u{2029}copie";
    let mut font_system = font_system().write().expect("Write font system");
    let one_line = line_clusters(font_system.raw(), &spec(label, 11.0, font::MEDIUM));
    drop(font_system);
    assert!(one_line.is_none(), "{one_line:?}");
    let renderer = iced::futures::executor::block_on(Renderer::new(
        Font::with_name("Inter"),
        Pixels(16.0),
        None,
    ))
    .expect("a headless renderer");
    let mut frame = canvas::Frame::new(&renderer, Size::new(300.0, 40.0));
    fill_spaced_text(
        &mut frame,
        Text {
            content: label.to_string(),
            size: Pixels(11.0),
            ..Text::default()
        },
        1.5,
    );
}

#[test]
fn tabular_figures_give_every_digit_one_advance() {
    // Inter's `tnum`: two numbers with as many digits are as wide, which
    // proportional figures are not ("1" is narrow, "0" wide).
    let tabular = |content: &str| {
        width_of(&Spec {
            tabular: true,
            ..spec(content, 11.0, font::SEMIBOLD)
        })
    };
    let proportional = |content: &str| width_of(&spec(content, 11.0, font::SEMIBOLD));
    assert!(
        (proportional("11:11") - proportional("00:00")).abs() > 0.5,
        "{} vs {}",
        proportional("11:11"),
        proportional("00:00")
    );
    assert!(
        close(tabular("11:11"), tabular("00:00")),
        "{} vs {}",
        tabular("11:11"),
        tabular("00:00")
    );
    // Inter kerns its tabular 4 against what follows by about a hundredth
    // of a pixel at this size (HarfBuzz applied it in Flutter too), so
    // readouts agree to within a twentieth of a pixel, never a whole one.
    assert!(
        (tabular("-14.0 dB") - tabular("-87.3 dB")).abs() < 0.05,
        "{} vs {}",
        tabular("-14.0 dB"),
        tabular("-87.3 dB")
    );
    // (The bundled Inter's tabular 4 measures a hundredth of a pixel short
    // of the other figures here; that is the font's, and Flutter's too.)
    let digits: Vec<f32> = ('0'..='9').map(|d| tabular(&d.to_string())).collect();
    assert!(
        digits.iter().all(|w| (w - digits[0]).abs() < 0.05),
        "{digits:?}"
    );
    // Letters keep their own advances.
    assert!(close(tabular("dB"), proportional("dB")));
}

#[test]
fn a_canvas_label_centres_each_figure_in_its_tabular_advance() {
    super::testing::load_fonts();
    let plain = spec("11", 10.0, font::REGULAR);
    let tabular = Spec {
        tabular: true,
        ..plain.clone()
    };
    let mut font_system = font_system().write().expect("Write font system");
    let (own, _) = line_clusters(font_system.raw(), &plain).expect("one line");
    let (cells, _) = line_clusters(font_system.raw(), &tabular).expect("one line");
    drop(font_system);
    // A tabular "1" is wider than Inter's own "1": the canvas, which draws
    // the "1" it has, centres it in the cell.
    assert!(cells[0].2 > own[0].2 + 0.5, "{cells:?} vs {own:?}");
    assert!(close(cells[1].1, cells[0].2));
}

#[test]
fn text_is_kerned_as_flutter_kerns_it() {
    // "AV" in Inter has a kerning pair: set together, the two letters are
    // narrower than their two advances.
    let pair = width_of(&spec("AV", 40.0, font::REGULAR));
    let apart =
        width_of(&spec("A", 40.0, font::REGULAR)) + width_of(&spec("V", 40.0, font::REGULAR));
    assert!(pair < apart - 1.0, "{pair} vs {apart}");
}

#[test]
fn the_fitting_prefix_stops_at_the_first_cluster_that_overflows() {
    let clusters = [(0, 1, 5.0), (1, 2, 5.0), (2, 5, 7.0), (5, 6, 5.0)];
    assert_eq!(fitting_prefix(&clusters, 0.0), 0);
    assert_eq!(fitting_prefix(&clusters, 9.9), 1);
    assert_eq!(fitting_prefix(&clusters, 10.0), 2);
    // A multi-byte cluster is kept or dropped whole.
    assert_eq!(fitting_prefix(&clusters, 16.0), 2);
    assert_eq!(fitting_prefix(&clusters, 17.0), 5);
    assert_eq!(fitting_prefix(&clusters, 100.0), 6);
}

#[test]
fn the_widget_reports_its_text_and_what_it_shows() {
    use iced::widget::container;
    use iced_test::selector::{Candidate, Target};

    super::testing::load_fonts();
    let title = "A practice with a title far too long for its card";
    let ui = container(studio_text(title).size(16).font(font::SEMIBOLD).ellipsis(1)).width(120);
    let mut ui = iced_test::simulator::<(), _, _>(ui);
    let full = ui.find(title).expect("the full text");
    assert!(full.bounds().width <= 120.0);
    let shown = ui
        .find(|candidate: Candidate<'_>| match candidate {
            Candidate::Text { content, .. } if content.ends_with(ELLIPSIS) => {
                Some((content.to_string(), Target::from(candidate)))
            }
            _ => None,
        })
        .expect("the cut text");
    assert!(title.starts_with(shown.0.trim_end_matches(ELLIPSIS)));
    assert_eq!(shown.1.bounds(), full.bounds());
}

/// Each glyph `spec` lays out: its glyph id and its x.
fn glyphs_of(spec: &Spec<'_>) -> Vec<(u16, f32)> {
    let laid = laid(spec, f32::INFINITY);
    laid.buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter().map(|g| (g.glyph_id, g.x)))
        .collect()
}

// A `TextPainter` with `FontFeature.tabularFigures()` shaped the font's own
// `tnum` figures; a canvas's text takes no features, so `fill_tabular_text`
// sets it in a copy of its face whose every run takes `tnum`.
#[test]
fn a_tabular_copy_of_a_face_shapes_its_own_tabular_figures() {
    super::testing::load_fonts();
    let content = "1:11 -4.0";
    for font in [font::REGULAR, font::SEMIBOLD] {
        let copy = tabular_font(font);
        assert_ne!(copy, font, "a copy under a family of its own");
        assert_eq!(tabular_font(font), copy, "one copy per font");
        let with_feature = glyphs_of(&Spec {
            tabular: true,
            ..spec(content, 10.0, font)
        });
        let in_copy = glyphs_of(&spec(content, 10.0, copy));
        let without = glyphs_of(&spec(content, 10.0, font));
        assert_eq!(
            in_copy, with_feature,
            "the copy shapes the figures `tnum` gives"
        );
        assert_ne!(
            in_copy, without,
            "which are not the proportional figures (Inter's tabular 1 is its own glyph, wider)"
        );
    }
    // A font naming no family is left as it is.
    let generic = Font::DEFAULT;
    assert_eq!(tabular_font(generic), generic);
}

// A word longer than its line breaks inside it, in the app's `text` and in
// `studio_text`, as SkParagraph broke it: iced's wrap at words only, so a
// pasted URL in a note card, a lyric or a technique's prose ran on past its
// card and its panel, its end out of sight.
#[test]
fn a_word_longer_than_its_line_breaks_inside_it() {
    use iced::widget::container;
    super::testing::load_fonts();
    let words = format!(
        "Breath runs out at https://example.com/{} end",
        "A".repeat(300)
    );
    let bounds = |element: Element<'_, ()>| {
        let id = iced::widget::Id::unique();
        let mut ui = iced_test::simulator(Element::from(
            container(container(element).id(id.clone())).width(200),
        ));
        ui.find(id).expect("the text").bounds()
    };
    let app_text = bounds(crate::ui::core::text(&words).size(13).into());
    let studio = bounds(studio_text(&words).size(13.0).into());
    // At words only: three lines, the middle one 2,700 px wide. Broken:
    // the 300 A's alone take a dozen lines of 200 px.
    for (which, bounds) in [("text", app_text), ("studio_text", studio)] {
        assert!(bounds.height >= 10.0 * 13.0, "{which}: {bounds:?}");
    }
}

// A bus and its copy, cut at the end, read alike ("Long Reverb H…"): cut in
// the middle, the end that tells them apart shows.
#[test]
fn a_middle_ellipsis_keeps_the_start_and_the_end() {
    super::testing::load_fonts();
    let name = "Long Reverb Hall Bus Name For Testing Ellipsis copy";
    let middle = |width: f32| {
        let mut font_system = font_system().write().expect("Write font system");
        lay_out_middle(
            font_system.raw(),
            &spec(name, 13.0, font::REGULAR),
            Size::new(width, f32::INFINITY),
        )
    };
    let natural = width_of(&spec(name, 13.0, font::REGULAR));
    assert_eq!(middle(natural + 1.0).shown, None, "it fits");
    let cut = middle(160.0);
    let shown = cut.shown.expect("cut");
    let (head, tail) = shown.split_once(ELLIPSIS).expect("one ellipsis");
    assert!(name.starts_with(head) && !head.is_empty(), "{shown}");
    assert!(name.ends_with(tail) && tail.ends_with("copy"), "{shown}");
    assert!(
        head.ends_with(' ') && tail.starts_with(' '),
        "whole words left out: {shown}"
    );
    assert!(cut.min_bounds.width <= 160.0 + 0.01, "{:?}", cut.min_bounds);
    assert_eq!(
        shown, "Long Reverb Hall \u{2026} copy",
        "as much of it as fits in whole words"
    );
}

// A name holding a paragraph separator ("Bus\u{2029}copy", pasted or synced
// in) laid out as two paragraphs, whose glyphs' byte offsets each start at
// their paragraph's: the middle cut mixed them and sliced inside a
// character, and the mixer, a menu or a strip panicked as it laid out.
#[test]
fn a_middle_ellipsis_over_a_name_with_a_paragraph_break_cuts_it_at_the_end() {
    use crate::ui::core::theme::type_scale;
    super::testing::load_fonts();
    let middle = |name: &str, size: f32, width: f32| {
        let mut font_system = font_system().write().expect("Write font system");
        lay_out_middle(
            font_system.raw(),
            &spec(name, size, font::MEDIUM),
            Size::new(width, f32::INFINITY),
        )
    };
    // Each character that ends a paragraph (bidi class B); a lone CR ends
    // one only in text that is not all ASCII.
    let breaks = ["\u{2029}", "\u{1C}", "\u{1D}", "\u{1E}", "\u{85}", "\n"];
    let names = ["Réverbération longue du bus", "Long Reverb Hall Bus Name"]
        .into_iter()
        .flat_map(|first| breaks.map(|b| (first, format!("{first}{b}copie"))))
        .chain([(
            "Réverbération longue du bus",
            "Réverbération longue du bus\rcopie".to_string(),
        )]);
    // A strip's label (84 px wide) at every width from a few letters to the
    // first paragraph's (62 px cut "Réverbération…" inside its "é"), and a
    // menu's row: the first paragraph, cut at its end.
    let widths = (30..=200).step_by(2).map(|w| (type_scale::LABEL, w as f32));
    let widths: Vec<_> = widths.chain([(type_scale::BODY, 160.0)]).collect();
    for (first, name) in names {
        for &(size, width) in &widths {
            let laid = middle(&name, size, width);
            let shown = laid.shown.expect("cut");
            let head = shown.strip_suffix(ELLIPSIS).expect("cut at the end");
            assert!(
                first.starts_with(head) && !head.is_empty(),
                "{name:?}: {shown:?}"
            );
            assert!(
                laid.min_bounds.width <= width + 0.01,
                "{name:?}: {:?}",
                laid.min_bounds
            );
        }
    }
}

#[test]
fn a_middle_cut_splits_the_room_and_never_a_cluster() {
    // Ten clusters of 10 px, a byte each: the start takes whole clusters
    // within half the room, the end what is left.
    let cut = |text: &str, room: f32| {
        let clusters: Vec<_> = (0..text.len()).map(|i| (i, i + 1, 10.0)).collect();
        middle_cut(text, &clusters, room)
    };
    assert_eq!(cut("abcdefghij", 45.0), (2, 8));
    assert_eq!(cut("abcdefghij", 80.0), (4, 6));
    assert_eq!(cut("abcdefghij", 0.0), (0, 10));
}

// The words that fit either side of the "…", their numbers first, its
// spaces kept; where a cut at words would leave one side of it nearly
// nothing, or none fits, at a letter, and never in a number.
#[test]
fn a_middle_cut_keeps_whole_words_and_numbers_where_it_can() {
    let cut = |text: &str, letters: usize| {
        let clusters: Vec<_> = (0..text.len()).map(|i| (i, i + 1, 10.0)).collect();
        let (head, tail) = middle_cut(text, &clusters, letters as f32 * 10.0);
        format!("{}{ELLIPSIS}{}", &text[..head], &text[tail..])
    };
    assert_eq!(
        cut("Long Reverb Hall Bus Name copy", 22),
        "Long Reverb \u{2026} Name copy"
    );
    // With less room than two words of each take, more of the name's start
    // than "Long … Bus Name copy", which this was.
    assert_eq!(
        cut("Long Reverb Hall Bus Name copy", 20),
        "Long Reverb \u{2026} copy"
    );
    assert_eq!(cut("Take 1 copy 2 copy", 12), "Take \u{2026} 2 copy");
    // Less of it, for a number.
    assert_eq!(cut("Take 1 copy copy", 12), "Take 1 \u{2026} copy");
    // One word; the first and the last too long; a long word between two
    // short ones.
    assert_eq!(cut("Supercalifragilistic", 10), "Super\u{2026}istic");
    assert_eq!(
        cut("Reverberation big Chamberlain", 12),
        "Reverb\u{2026}erlain"
    );
    assert_eq!(cut("A supercalifragilistic B", 12), "A supe\u{2026}stic B");
    // "Take 1…" would be another take.
    assert_eq!(cut("Take 12copies", 12), "Take\u{2026}copies");
    assert_eq!(cut("copies of take12", 10), "copie\u{2026}ake12");
    assert_eq!(cut("copies of ta 123", 6), "cop\u{2026}123");
    assert_eq!(cut("1234567890", 6), "123\u{2026}890", "all it has");
    // At two words' ends, but with no room for their spaces.
    assert_eq!(cut("Bus one two", 7), "Bu\u{2026}two");
}

// Long names keep about as much of their start as of their end: a song's is
// known by its first words, and the cut with the most text left it one of them.
#[test]
fn a_middle_cut_keeps_both_ends_of_a_long_name() {
    for name in [
        "The Phantom of the Opera (duet, Christine\u{2019}s part)",
        "My heart will go on and it will go on, exam piece, grade 8",
        "Fly me to the moon and let me play in 3/4, lesson with Anna",
        "I Will Always Love You (acapella, one semitone down)",
        "A rather long name of a strip 12 copy copy",
        "Supercalifragilisticexpialidocious",
    ] {
        let clusters: Vec<_> = name
            .char_indices()
            .map(|(i, c)| (i, i + c.len_utf8(), 10.0))
            .collect();
        for letters in 9..name.chars().count() {
            let (head, tail) = middle_cut(name, &clusters, letters as f32 * 10.0);
            let (head, tail) = (name[..head].chars().count(), name[tail..].chars().count());
            // A letter-cut drops the space beside the "…" and may not split a
            // number: a letter or three less than a third. Its end may be one
            // word, where no more of them fits.
            let least = (letters / 3).saturating_sub(3).max(1);
            let word = name.len() - name.rfind(' ').unwrap_or_default();
            assert!(
                head >= least && tail >= least.min(word) && head + tail <= letters,
                "{name:?} in {letters}: {head} and {tail}"
            );
        }
    }
}

// "Émission claire" with room for a letter read "…e", its É wider than half
// of it, beside a note's "Lif…".
#[test]
fn a_middle_cut_with_little_room_keeps_the_first_letter() {
    let widths = [7.0, 5.0, 5.0, 4.0];
    let clusters: Vec<_> = widths
        .into_iter()
        .enumerate()
        .map(|(i, width)| (i, i + 1, width))
        .collect();
    let cut = |room: f32| middle_cut("Elle", &clusters, room);
    assert_eq!(cut(6.0), (0, 4), "none of it");
    assert_eq!(cut(10.0), (1, 4));
    assert_eq!(cut(11.0), (1, 3));
}

// Inter has no sharp, and what font it came from was the luck of the weight:
// a note's name in Medium ("F ♯ 3", spread out) took it from a monospaced
// font, the only one on the machine with a Medium that has one.
#[test]
fn a_character_the_font_lacks_comes_from_the_listed_font_at_every_weight() {
    use cosmic_text::fontdb::{Database, FaceInfo, Language, Source, Style, Weight};
    use cosmic_text::{Fallback, PlatformFallback};

    let mut fonts = Database::new();
    // The icons' font has no letters; Inter plays the two that have.
    let mut add = |bytes: &'static [u8], family: &str, weight: u16| {
        let [id] = fonts.load_font_source(Source::Binary(Arc::new(bytes)))[..] else {
            panic!("one face");
        };
        let face = fonts.face(id).expect("just loaded").clone();
        fonts.remove_face(id);
        fonts.push_face_info(FaceInfo {
            families: vec![(family.into(), Language::English_UnitedStates)],
            weight: Weight(weight),
            style: Style::Normal,
            ..face
        })
    };
    let icons = crate::ui::core::icons::FONT_BYTES;
    add(icons, "Icons", 400);
    add(icons, "Icons", 500);
    let first = PlatformFallback.common_fallback()[0];
    let listed = add(font::FACES[0], first, 400);
    add(font::FACES[0], "Another", 500);
    let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), fonts);

    let icons = iced::Font::with_name("Icons");
    for weight in [iced::font::Weight::Normal, iced::font::Weight::Medium] {
        let of = iced::Font { weight, ..icons };
        let laid = lay_out(&mut fonts, &spec("A", 12.0, of), Size::INFINITE);
        let from: Vec<_> = laid
            .buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter().map(|g| g.font_id))
            .collect();
        assert_eq!(from, [listed], "{weight:?}");
    }
}
