//! The notice over the recordings a launch could not put back where they
//! were made (`Persistence::take_set_aside`): what each was, and where its
//! file is.

use vocara_model::util::dart_date_time::DateTime;
use vocara_services::set_aside::{Recorded, SetAside};

use super::practice_project_card::relative_time;
use crate::ui::core::widgets::confirm_dialog::ConfirmDialog;
use crate::util::finder::SHOW_IN_FINDER;

/// The button that only closes it.
pub const CLOSE: &str = "Close";

/// The most recordings it names one by one.
const NAMED: usize = 5;

/// The notice over [kept] (at least one), told at [now], its times written
/// with twenty-four hours or twelve.
pub fn recovered_notice(kept: &[SetAside], now: &DateTime, hours24: bool) -> ConfirmDialog {
    let (title, body) = match kept {
        [one] => (
            "A recording couldn\u{2019}t be put back".to_string(),
            told_alone(one, now, hours24),
        ),
        _ => (
            format!("{} recordings couldn\u{2019}t be put back", kept.len()),
            told_together(kept, now, hours24),
        ),
    };
    ConfirmDialog::new(title)
        .body(body)
        .confirm_label(SHOW_IN_FINDER)
        .cancel_label(CLOSE)
        .destructive(false)
}

fn told_alone(one: &SetAside, now: &DateTime, hours24: bool) -> String {
    let when = relative_time(&one.recorded_at, now, hours24);
    let what = match (one.made_as, &one.title) {
        (Recorded::Take, Some(song)) => format!("the take you recorded in \u{201c}{song}\u{201d}"),
        (Recorded::Take, None) => "a take you recorded".to_string(),
        (Recorded::Example, Some(technique)) => {
            format!("the example you recorded for \u{201c}{technique}\u{201d}")
        }
        (Recorded::Example, None) => "an example you recorded".to_string(),
    };
    let why = match (one.homeless, one.made_as) {
        (false, _) => "couldn\u{2019}t recover it afterward",
        (true, Recorded::Take) => "its song isn\u{2019}t in your library",
        (true, Recorded::Example) => "its technique isn\u{2019}t in your library",
    };
    format!(
        "Vocara closed before {what} ({when}) was saved, and {why}. The recording is kept in \
         Vocara\u{2019}s library folder."
    )
}

fn told_together(kept: &[SetAside], now: &DateTime, hours24: bool) -> String {
    let mut body = "Vocara closed before these recordings were saved, and they couldn\u{2019}t \
                    be put back. They are kept in Vocara\u{2019}s library folder:"
        .to_string();
    for one in kept.iter().take(NAMED) {
        let title = match (&one.title, one.made_as) {
            (Some(title), _) => format!("\u{201c}{title}\u{201d}"),
            (None, Recorded::Take) => "Unknown song".to_string(),
            (None, Recorded::Example) => "Unknown technique".to_string(),
        };
        body += &format!(
            "\n{title}, {}",
            relative_time(&one.recorded_at, now, hours24)
        );
    }
    if kept.len() > NAMED {
        body += &format!("\nand {} more", kept.len() - NAMED);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(made_as: Recorded, title: Option<&str>, homeless: bool, day: i64) -> SetAside {
        SetAside {
            path: format!("/l/recovered/{day}.wav").into(),
            made_as,
            title: title.map(str::to_string),
            homeless,
            recorded_at: DateTime::local(2026, 11, day, 9, 5, 0, 0, 0).expect("a time"),
        }
    }

    fn now() -> DateTime {
        DateTime::local_ymd(2026, 12, 24)
    }

    #[test]
    fn one_recording_is_named_with_where_it_was_made_and_when() {
        let take = kept(Recorded::Take, Some("Halo"), false, 24);
        let notice = recovered_notice(std::slice::from_ref(&take), &now(), false);
        assert_eq!(notice.title, "A recording couldn’t be put back");
        assert_eq!(
            notice.body.as_deref(),
            Some(
                "Vocara closed before the take you recorded in “Halo” (Nov 24, 9:05 AM) was saved, \
                 and couldn’t recover it afterward. The recording is kept in Vocara’s library folder."
            )
        );
        // A system that writes twenty-four hours.
        let body = recovered_notice(&[take], &now(), true).body;
        let body = body.expect("a body");
        assert!(body.contains("(Nov 24, 9:05) was saved"), "{body}");
        for (example, says) in [
            (
                kept(Recorded::Example, Some("Twang"), false, 24),
                "the example you recorded for “Twang” (Nov 24, 9:05 AM) was saved, and couldn’t \
                 recover it afterward.",
            ),
            (
                kept(Recorded::Take, None, true, 24),
                "a take you recorded (Nov 24, 9:05 AM) was saved, and its song isn’t in your \
                 library.",
            ),
            (
                kept(Recorded::Example, None, true, 24),
                "an example you recorded (Nov 24, 9:05 AM) was saved, and its technique isn’t in \
                 your library.",
            ),
        ] {
            let body = recovered_notice(&[example], &now(), false)
                .body
                .expect("a body");
            assert!(body.contains(says), "{body}");
        }
    }

    #[test]
    fn several_are_listed_and_a_long_list_is_cut() {
        let example = kept(Recorded::Example, None, true, 2);
        let two = [kept(Recorded::Take, Some("Halo"), false, 1), example];
        let two = recovered_notice(&two, &now(), false);
        assert_eq!(two.title, "2 recordings couldn’t be put back");
        let body = two.body.expect("a body");
        assert!(body.ends_with("\n“Halo”, Nov 1, 9:05 AM\nUnknown technique, Nov 2, 9:05 AM"));

        let many = (1..=8).map(|day| kept(Recorded::Take, Some("Halo"), false, day));
        let body = recovered_notice(&many.collect::<Vec<_>>(), &now(), true).body;
        let body = body.expect("a body");
        assert!(
            body.ends_with("\n“Halo”, Nov 5, 9:05\nand 3 more"),
            "{body}"
        );
    }
}
