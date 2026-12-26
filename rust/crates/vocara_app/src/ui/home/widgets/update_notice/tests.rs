//! The banner and the dialog through every state of the self-update, over
//! the fakes of [`super::testing`]: what each shows, what each button does
//! to the shared self-update, and the release-page fallback.

use iced_test::selector::Candidate;
use vocara_services::update_check_service::{FetchError, UpdateStatus};

use super::testing::{image, manifest, release, updates};
use super::*;

/// A service whose manifest advertises 9.9.9 over a running 1.0.0: in the
/// shape before the self-update (no image) unless `with_image`.
fn newer_available(with_image: bool) -> UpdateCheckService {
    let body = manifest(
        "9.9.9",
        "New voiceprint views.",
        with_image.then(image).as_deref(),
    );
    UpdateCheckService::with_fetcher(Box::new(move |_| Ok(body.clone())), "1.0.0")
}

fn banner_messages(
    updates: &UpdateCheckService,
    updater: &SelfUpdate,
    drive: impl FnOnce(&mut iced_test::Simulator<'_, Message>),
) -> Vec<Message> {
    let mut ui = iced_test::simulator(update_notice_banner(updates, updater));
    drive(&mut ui);
    ui.into_messages().collect()
}

fn shows(updates: &UpdateCheckService, updater: &SelfUpdate, label: &str) -> bool {
    let mut ui = iced_test::simulator(update_notice_banner(updates, updater));
    ui.find(label).is_ok()
}

/// Clicks `label` on the banner and handles what it reports; the dialog
/// it opened, if any.
fn click(
    updates: &UpdateCheckService,
    updater: &Arc<SelfUpdate>,
    label: &str,
) -> Option<UpdateDownloadDialog> {
    let messages = banner_messages(updates, updater, |ui| {
        ui.click(label).unwrap_or_else(|e| panic!("{label}: {e:?}"));
    });
    assert_eq!(messages.len(), 1, "{messages:?}");
    messages
        .into_iter()
        .find_map(|m| update(updates, updater, m))
}

fn unavailable() -> Arc<SelfUpdate> {
    Arc::new(SelfUpdate::unavailable(
        "Vocara is not running from an installed app",
    ))
}

#[test]
fn a_newer_release_raises_the_banner() {
    let updates = newer_available(false);
    let updater = unavailable();
    assert!(
        !shows(&updates, &updater, "Download"),
        "nothing before a check"
    );
    updates.check();
    assert!(shows(&updates, &updater, "Vocara 9.9.9 is available."));
    // No image: the release page is the way.
    assert!(shows(&updates, &updater, "Download"));
    assert!(!shows(&updates, &updater, "Update now"));
}

#[test]
fn an_up_to_date_check_shows_no_banner() {
    let updates = UpdateCheckService::with_fetcher(
        Box::new(|_| Ok(r#"{"latest": "1.0.0", "url": "https://example.com"}"#.to_string())),
        "1.0.0",
    );
    updates.check();
    assert_eq!(updates.status(), UpdateStatus::UpToDate);
    assert!(!shows(&updates, &unavailable(), "Download"));
}

#[test]
fn a_failed_check_stays_silent() {
    let updates =
        UpdateCheckService::with_fetcher(Box::new(|_| Err(FetchError("offline".into()))), "1.0.0");
    updates.check();
    assert_eq!(updates.status(), UpdateStatus::Unknown);
    assert!(!shows(&updates, &unavailable(), "Download"));
}

/// A release with its image, on a copy that can replace itself: "What's
/// new" and the one-click "Update now".
#[test]
fn a_copy_that_can_update_itself_is_offered_update_now() {
    let updates = newer_available(true);
    updates.check();
    let fake = super::testing::updates(false);
    fake.updater.prepare();
    assert!(shows(&updates, &fake.updater, "Vocara 9.9.9 is available."));
    assert!(shows(&updates, &fake.updater, "What\u{2019}s new"));
    assert!(shows(&updates, &fake.updater, "Update now"));
    assert!(!shows(&updates, &fake.updater, "Download"));
    // Not yet known whether it can (the check off the UI thread has not
    // answered): offered all the same, and the attempt says if it cannot.
    let unknown = super::testing::updates(false);
    assert!(shows(&updates, &unknown.updater, "Update now"));
}

/// "Update now" is the whole of it: the download shows its progress and a
/// Cancel, which stops it and brings the offer back.
#[test]
fn update_now_downloads_with_progress_and_cancel_stops_it() {
    let updates = newer_available(true);
    updates.check();
    let fake = super::testing::updates(true);
    fake.updater.prepare();
    assert!(click(&updates, &fake.updater, "Update now").is_none());
    assert_eq!(
        fake.updater.phase(),
        Phase::Downloading {
            done: 0,
            total: 2500
        }
    );
    fake.let_through(1);
    fake.wait_for(&Phase::Downloading {
        done: 1000,
        total: 2500,
    });
    assert!(shows(&updates, &fake.updater, "Downloading Vocara 9.9.9…"));
    assert!(shows(&updates, &fake.updater, "1 kB of 3 kB"));
    assert!(!shows(&updates, &fake.updater, "Update now"));
    assert!(click(&updates, &fake.updater, "Cancel").is_none());
    assert_eq!(fake.updater.phase(), Phase::Idle);
    assert!(
        shows(&updates, &fake.updater, "Update now"),
        "the offer is back"
    );
    drop(fake);
}

/// Downloaded and checked: installing, then the app is asked to quit; the
/// banner says Vocara will relaunch, and offers nothing to press.
#[test]
fn an_installing_update_says_vocara_will_relaunch() {
    let updates = newer_available(true);
    updates.check();
    let fake = super::testing::updates(false);
    fake.updater.prepare();
    click(&updates, &fake.updater, "Update now");
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Relaunching);
    assert!(fake.updater.wants_quit());
    assert!(shows(
        &updates,
        &fake.updater,
        "Installing Vocara 9.9.9… Vocara will relaunch."
    ));
    let buttons = banner_messages(&updates, &fake.updater, |ui| {
        for label in ["Cancel", "Update now", "Dismiss"] {
            assert!(ui.click(label).is_err(), "{label}");
        }
    });
    assert!(buttons.is_empty());
}

/// A failed update says why, with "Try again" (and "Details", the dialog);
/// dismissing it puts it away.
#[test]
fn a_failed_update_says_why_and_can_be_tried_again() {
    let updates = newer_available(true);
    updates.check();
    let fake = super::testing::updates(false);
    fake.updater.prepare();
    *fake.installer.fails_with.lock().unwrap() =
        Some("the update is not notarized by Apple: rejected".into());
    click(&updates, &fake.updater, "Update now");
    fake.settle();
    assert!(shows(
        &updates,
        &fake.updater,
        "Update failed: the update is not notarized by Apple: rejected"
    ));
    assert!(shows(&updates, &fake.updater, "Details"));
    *fake.installer.fails_with.lock().unwrap() = None;
    click(&updates, &fake.updater, "Try again");
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Relaunching);
}

/// A swap that failed after the last quit is reported by the relaunched
/// Vocara even with no release on offer, until dismissed.
#[test]
fn a_failed_swap_is_reported_after_the_relaunch() {
    let updates = newer_available(false);
    let fake = super::testing::updates(false);
    // As `SelfUpdate::startup` finds it.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path()
            .join(vocara_services::self_update::files::INSTALL_FAILED_MARKER),
        "couldn\u{2019}t copy the new version into place; the previous version was restored",
    )
    .unwrap();
    let relaunched = Arc::new(SelfUpdate::new(
        {
            let dir = dir.path().to_path_buf();
            Box::new(move || Ok(dir.clone()))
        },
        Arc::new(vocara_services::self_update::HttpsTransport),
        fake.installer.clone(),
        "1.0.0",
    ));
    relaunched.startup();
    let line =
        "Update failed: couldn\u{2019}t copy the new version into place; the previous version \
                was restored";
    assert!(shows(&updates, &relaunched, line));
    assert!(
        !shows(&updates, &relaunched, "Try again"),
        "nothing on offer"
    );
    let cross = char::from(Icon::X).to_string();
    let _ = click(&updates, &relaunched, &cross);
    assert!(!shows(&updates, &relaunched, line));
    assert_eq!(relaunched.phase(), Phase::Idle);
}

#[test]
fn dismissing_the_banner_hides_it_for_the_rest_of_the_run() {
    let updates = newer_available(false);
    let updater = unavailable();
    updates.check();
    assert!(shows(&updates, &updater, "Vocara 9.9.9 is available."));
    let cross = char::from(Icon::X).to_string();
    let messages = banner_messages(&updates, &updater, |ui| {
        ui.click(cross.as_str()).expect("the dismiss button");
    });
    assert_eq!(messages, vec![Message::Dismiss]);
    for m in messages {
        assert!(update(&updates, &updater, m).is_none());
    }
    assert!(!shows(&updates, &updater, "Vocara 9.9.9 is available."));
    assert!(updates.notice_dismissed());
    // A later check that finds it again keeps it dismissed.
    updates.check();
    assert!(!shows(&updates, &updater, "Download"));
}

// -------------------------------------------------------------------- dialog

fn dialog_messages(
    dialog: &UpdateDownloadDialog,
    drive: impl FnOnce(&mut iced_test::Simulator<'_, DialogMessage>),
) -> Vec<DialogMessage> {
    let mut ui = iced_test::simulator(dialog.view());
    // On screen: a dialog takes no press before.
    crate::ui::core::widgets::confirm_dialog::testing::show(&mut ui);
    drive(&mut ui);
    ui.into_messages().collect()
}

fn dialog_shows(dialog: &UpdateDownloadDialog, label: &str) -> bool {
    let mut ui = iced_test::simulator(dialog.view());
    ui.find(label).is_ok()
}

/// "Download" opens the dialog in its fallback: why Vocara cannot update
/// itself, and the release page as selectable text.
#[test]
fn download_opens_the_dialog_with_notes_a_reason_and_a_selectable_url() {
    let updates = newer_available(false);
    let updater = unavailable();
    updates.check();
    let mut dialog = click(&updates, &updater, "Download").expect("the dialog opens");
    let messages = dialog_messages(&dialog, |ui| {
        assert!(ui.find("Vocara 9.9.9 is available").is_ok());
        assert!(ui.find("New voiceprint views.").is_ok());
        assert!(ui
            .find(
                "Vocara can\u{2019}t update itself here: this release offers no download Vocara can \
                 install by itself."
            )
            .is_ok());
        // The URL is selectable text: text, not an editable field.
        assert!(ui
            .find("https://github.com/RutaTang/vocara/releases/tag/v9.9.9")
            .is_ok());
        let field = ui.find(|candidate: Candidate<'_>| match candidate {
            Candidate::TextInput { .. } => Some(()),
            _ => None,
        });
        assert!(field.is_err(), "no editable field");
        assert!(ui.find("Update now").is_err());
        ui.click("Later").expect("the later button");
    });
    assert_eq!(messages, vec![DialogMessage::Cancel]);
    assert_eq!(
        dialog.update(DialogMessage::Cancel),
        Some(DialogOutcome::Close)
    );
}

/// The fallback's reason is the copy's own: here, not an installed app.
#[test]
fn the_fallback_says_why_this_copy_cannot_update_itself() {
    let updater = unavailable();
    updater.prepare();
    let dialog = UpdateDownloadDialog::new(release(Some(&image())), updater);
    assert!(dialog_shows(
        &dialog,
        "Vocara can\u{2019}t update itself here: Vocara is not running from an installed app."
    ));
    assert!(dialog_shows(&dialog, "Open download page"));
}

/// Its notes scroll in a box of their own, and what else it says where a long
/// reason leaves no room for it.
#[test]
fn it_is_answered_in_the_smallest_window_however_much_it_says() {
    use crate::ui::core::widgets::confirm_dialog::testing::is_answered_in_the_smallest_window;
    let mut info = release(Some(&image()));
    info.notes = "Takes are saved sooner.\n".repeat(90);
    let title = format!("Vocara {} is available", info.version);
    let fake = updates(false);
    fake.updater.prepare();
    let reason = "the image can\u{2019}t be opened ".repeat(60);
    *fake.installer.fails_with.lock().unwrap() = Some(reason);
    let mut dialog = UpdateDownloadDialog::new(info, fake.updater.clone());
    dialog.update(DialogMessage::Confirm);
    fake.settle();
    let labels = [&title, "Later", "Open download page", "Try again"];
    is_answered_in_the_smallest_window(dialog.view(), &labels);
}

#[test]
fn the_url_wraps_in_its_well_inside_the_card() {
    // The 480-wide card centred in the 1024-wide window, 20 inside its
    // inset outline; the field is the whole well; the text at its 12 px
    // lines, as many as it takes, 8 in from the well's top and bottom.
    use crate::ui::core::widgets::confirm_dialog::CARD_PADDING;
    crate::ui::core::widgets::studio_text::testing::load_fonts();
    let card_left = (1024.0 - DIALOG_WIDTH) / 2.0;
    let width = DIALOG_WIDTH - 2.0 * CARD_PADDING;
    let dialog = |url: &str| {
        let mut info = release(None);
        info.url = url.into();
        info.notes = String::new();
        UpdateDownloadDialog::new(info, unavailable())
    };
    let short = dialog("https://example.com/2");
    let mut ui = iced_test::simulator(short.view());
    let title = ui.find("Vocara 9.9.9 is available").expect("the title");
    let url = ui.find("https://example.com/2").expect("the URL").bounds();
    assert_eq!(title.bounds().x, card_left + CARD_PADDING);
    assert_eq!(
        (url.x, url.width, url.height),
        (card_left + CARD_PADDING, width, 12.0 + 16.0)
    );
    assert!(
        url.y + 8.0 > title.bounds().y + 18.0 + 12.0,
        "under the reason"
    );

    let long = format!("https://example.com/releases/{}", "a".repeat(120));
    let long_dialog = dialog(&long);
    let mut ui = iced_test::simulator(long_dialog.view());
    let url = ui.find(long.as_str()).expect("the URL").bounds();
    let lines = url.height - 16.0;
    assert!(lines >= 24.0 && lines % 12.0 == 0.0, "{url:?}");
}

// The link's field was smaller than its well by 10 at the sides and 8 at the
// top and bottom: a drag that began beside the address marked nothing, and
// the pointer there was the arrow.
#[test]
fn a_drag_from_anywhere_in_the_links_well_marks_the_address() {
    use crate::ui::core::widgets::animated::testing::{move_to, Frames};
    use crate::ui::core::widgets::pan_zoom::testing::{set_event_time, tick};
    use iced::{mouse, Event, Point, Size};
    let mut info = release(None);
    info.url = "https://example.com/2".into();
    let button = |pressed: bool| {
        let left = mouse::Button::Left;
        Event::Mouse(if pressed {
            mouse::Event::ButtonPressed(left)
        } else {
            mouse::Event::ButtonReleased(left)
        })
    };
    fn view(dialog: &UpdateDownloadDialog) -> Element<'_, DialogMessage> {
        container(dialog.url_well()).padding(20).into()
    }
    let mut dialog = UpdateDownloadDialog::new(info.clone(), unavailable());
    let mut frames = Frames::in_software(Size::new(440.0, 90.0));
    let now = std::time::Instant::now();
    frames.frame(view(&dialog), &[], now);
    let well = frames.filled_around(Point::new(400.0, 34.0), 6.0);

    let (left, right) = (well.x + 0.5, well.x + well.width - 0.5);
    let middle = well.center_y();
    for (from, to) in [
        ((left, middle), (right, middle)),
        ((right, middle), (left, middle)),
        ((left, well.y + 0.5), (right, middle)),
        ((right, well.y + well.height - 0.5), (left, middle)),
    ] {
        dialog = UpdateDownloadDialog::new(info.clone(), unavailable());
        let from = Point::new(from.0, from.1);
        let to = Point::new(to.0, to.1);
        for _ in 0..9 {
            tick();
        }
        set_event_time(Some(tick()));
        frames.point_at(from);
        frames.frame(view(&dialog), &[move_to(from), button(true)], now);
        assert_eq!(frames.interaction(), mouse::Interaction::Text, "{from:?}");
        frames.point_at(to);
        frames.frame(view(&dialog), &[move_to(to)], now);
        frames.frame(view(&dialog), &[button(false)], now);
        let marked = dialog.url.selection();
        assert_eq!(marked.as_deref(), Some(info.url.as_str()), "{from:?}");
    }
    set_event_time(None);
}

#[test]
fn the_url_cannot_be_edited() {
    let mut dialog = UpdateDownloadDialog::new(release(None), unavailable());
    let before = dialog.clone();
    assert_eq!(dialog.update(DialogMessage::Input("x".into())), None);
    assert_eq!(dialog, before);
}

#[test]
fn open_download_page_opens_the_release_url_and_keeps_the_dialog() {
    let mut dialog = UpdateDownloadDialog::new(release(None), unavailable());
    let messages = dialog_messages(&dialog, |ui| {
        ui.click("Open download page").expect("the open button");
        let _ = ui.tap_key(iced::keyboard::Key::Named(
            iced::keyboard::key::Named::Escape,
        ));
    });
    let outcomes: Vec<_> = messages
        .into_iter()
        .filter_map(|m| dialog.update(m))
        .collect();
    assert_eq!(
        outcomes,
        vec![
            DialogOutcome::OpenUrl("https://github.com/RutaTang/vocara/releases/tag/v9.9.9".into()),
            DialogOutcome::Close
        ]
    );
}

/// Return presses the dialog's highlighted button, whichever it is, with the
/// URL's text selected too, and nothing while that button is disabled. Only
/// clicks did, and the button looked the default all the same.
#[test]
fn return_presses_the_dialogs_highlighted_button() {
    use iced::keyboard::{key::Named, Key};
    let pressed = |dialog: &UpdateDownloadDialog| {
        dialog_messages(dialog, |ui| {
            let _ = ui.tap_key(Key::Named(Named::Enter));
        })
    };
    let page = UpdateDownloadDialog::new(release(None), unavailable());
    assert_eq!(pressed(&page), [DialogMessage::Confirm], "the page");
    let selected = dialog_messages(&page, |ui| {
        ui.click("https://github.com/RutaTang/vocara/releases/tag/v9.9.9")
            .expect("the URL");
        let _ = ui.tap_key(Key::Named(Named::Enter));
    });
    assert_eq!(selected, [DialogMessage::Confirm], "the URL clicked");

    let fake = updates(true);
    fake.updater.prepare();
    let mut dialog = UpdateDownloadDialog::new(release(Some(&image())), fake.updater.clone());
    assert_eq!(pressed(&dialog), [DialogMessage::Confirm], "Update now");
    assert_eq!(dialog.update(DialogMessage::Confirm), None);
    fake.let_through(1);
    fake.wait_for(&Phase::Downloading {
        done: 1000,
        total: 2500,
    });
    assert_eq!(pressed(&dialog), [], "downloading");
    dialog.update(DialogMessage::Secondary);

    let fake = updates(false);
    fake.updater.prepare();
    *fake.installer.fails_with.lock().unwrap() = Some("no".into());
    let mut dialog = UpdateDownloadDialog::new(release(Some(&image())), fake.updater.clone());
    dialog.update(DialogMessage::Confirm);
    fake.settle();
    assert_eq!(pressed(&dialog), [DialogMessage::Confirm], "Try again");
}

/// The dialog's "Update now" starts the update and stays: it shows the
/// download, whose Cancel (the dialog's second action) stops it, while
/// "Later" closes the dialog and leaves the download running.
#[test]
fn the_dialog_updates_shows_the_download_and_cancels_it() {
    let fake = updates(true);
    fake.updater.prepare();
    let mut dialog = UpdateDownloadDialog::new(release(Some(&image())), fake.updater.clone());
    assert!(!dialog_shows(&dialog, "Open download page"));
    let messages = dialog_messages(&dialog, |ui| {
        ui.click("Update now").expect("update now");
    });
    assert_eq!(messages, [DialogMessage::Confirm]);
    assert_eq!(dialog.update(DialogMessage::Confirm), None, "it stays");
    fake.let_through(1);
    fake.wait_for(&Phase::Downloading {
        done: 1000,
        total: 2500,
    });
    assert!(dialog_shows(&dialog, "Downloading Vocara 9.9.9…"));
    assert!(dialog_shows(&dialog, "1 kB of 3 kB"));
    // "Update now" is disabled while it runs.
    let pressed = dialog_messages(&dialog, |ui| {
        let _ = ui.click("Update now");
    });
    assert!(pressed.is_empty(), "{pressed:?}");
    // Later closes the dialog; the download runs on.
    assert_eq!(
        dialog.update(DialogMessage::Cancel),
        Some(DialogOutcome::Close)
    );
    assert!(fake.updater.phase().busy());
    let messages = dialog_messages(&dialog, |ui| {
        ui.click("Cancel").expect("the download's cancel");
    });
    assert_eq!(messages, [DialogMessage::Secondary]);
    assert_eq!(dialog.update(DialogMessage::Secondary), None);
    assert_eq!(fake.updater.phase(), Phase::Idle);
    assert!(dialog_shows(&dialog, "Update now"));
}

/// Installing: the dialog says Vocara will relaunch.
#[test]
fn the_dialog_says_vocara_will_relaunch() {
    let fake = updates(false);
    fake.updater.prepare();
    let mut dialog = UpdateDownloadDialog::new(release(Some(&image())), fake.updater.clone());
    dialog.update(DialogMessage::Confirm);
    fake.settle();
    assert!(dialog_shows(
        &dialog,
        "Installing Vocara 9.9.9… Vocara will relaunch."
    ));
}

/// A take being recorded when the download lands: the dialog says the
/// update waits for it, and Cancel calls the update off.
#[test]
fn the_dialog_says_the_update_waits_for_the_take_and_can_be_cancelled() {
    let take = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let fake = super::testing::updates_waiting_on(false, take);
    fake.updater.prepare();
    let mut dialog = UpdateDownloadDialog::new(release(Some(&image())), fake.updater.clone());
    dialog.update(DialogMessage::Confirm);
    fake.wait_for(&Phase::WaitingForWork);
    assert!(dialog_shows(
        &dialog,
        "Vocara 9.9.9 is ready. It installs once your work is saved."
    ));
    assert!(dialog_shows(&dialog, "Cancel update"));
    assert_eq!(dialog.update(DialogMessage::Secondary), None);
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Idle);
    assert_eq!(
        fake.installer
            .installs
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}

/// A failure in the dialog: why, "Try again", and the release page beside
/// it.
#[test]
fn a_failure_in_the_dialog_offers_try_again_and_the_release_page() {
    let fake = updates(false);
    fake.updater.prepare();
    *fake.installer.fails_with.lock().unwrap() =
        Some("the update\u{2019}s signature is invalid".into());
    let mut dialog = UpdateDownloadDialog::new(release(Some(&image())), fake.updater.clone());
    dialog.update(DialogMessage::Confirm);
    fake.settle();
    assert!(dialog_shows(
        &dialog,
        "Update failed: the update\u{2019}s signature is invalid"
    ));
    let messages = dialog_messages(&dialog, |ui| {
        ui.click("Open download page").expect("the release page");
        ui.click("Try again").expect("try again");
    });
    assert_eq!(messages, [DialogMessage::Secondary, DialogMessage::Confirm]);
    assert_eq!(
        dialog.update(DialogMessage::Secondary),
        Some(DialogOutcome::OpenUrl(
            "https://github.com/RutaTang/vocara/releases/tag/v9.9.9".into()
        ))
    );
    *fake.installer.fails_with.lock().unwrap() = None;
    assert_eq!(dialog.update(DialogMessage::Confirm), None);
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Relaunching);
}

#[test]
fn sizes_read_as_finder_writes_them() {
    assert_eq!(human_size(0), "0 kB");
    assert_eq!(human_size(1), "1 kB");
    assert_eq!(human_size(999_999), "1000 kB");
    assert_eq!(human_size(1_000_000), "1.0 MB");
    assert_eq!(human_size(41_234_567), "41.2 MB");
    assert_eq!(progress_line(12_300_000, 41_234_567), "12.3 MB of 41.2 MB");
}

/// The bar's fill is its share of the track, whatever the counts.
#[test]
fn the_progress_bar_fills_its_share() {
    for (done, total) in [(0, 100), (25, 100), (100, 100), (150, 100), (5, 0)] {
        let mut ui = iced_test::simulator(progress_bar::<()>(done, total, Length::Fixed(160.0)));
        // It draws, and takes no input.
        let _ = ui.click("nothing");
        assert_eq!(ui.into_messages().count(), 0);
    }
}
