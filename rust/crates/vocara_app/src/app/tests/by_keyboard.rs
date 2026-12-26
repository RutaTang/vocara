//! The app used from the keyboard: which control has the ring
//! (`focus_ring`), where the arrow keys and Tab take it, and what its keys do.

use iced::keyboard::key::Named;
use iced::{Point, Rectangle};

use super::click_runs::{home, techniques, Opened, Screen, WIDTH};
use super::keyboard_back::User;
use super::*;
use crate::ui::core::widgets::animated::testing::MS;
use crate::ui::core::widgets::focus_ring::{self, testing as keys};
use crate::ui::core::widgets::focus_traversal::testing::ring;
use crate::ui::core::widgets::slide;
use crate::ui::home::home_screen;
use crate::ui::song_practice_detail;

impl User {
    /// What the ring goes round.
    fn ring(&mut self) -> Option<Rectangle> {
        let at = self.later();
        self.screen.drawn(at);
        ring(|operation| self.screen.operate(operation))
    }

    /// Whether the ring goes round the first `label`.
    fn is_on(&mut self, label: &str) -> bool {
        let ring = self.ring();
        let shown = self.screen.all(label);
        ring.zip(shown.first().copied())
            .is_some_and(|(ring, label)| ring.contains(label.center()))
    }

    fn holds(&mut self, key: Named) {
        self.tap(key);
        let at = self.later();
        self.screen.feed_in(&[keys::repeat(key)], at);
    }

    fn dialogs(&self) -> usize {
        self.screen.app.dialogs()
    }

    fn routes(&self) -> usize {
        self.screen.app.routes().len()
    }
}

// ------------------------------------------------- Home and the techniques

/// The page of cards `open` opens, its cards `names` in order.
struct Cards {
    open: fn() -> Opened,
    /// The text on the card `n` places after the first.
    name: fn(usize) -> String,
    /// What a key asks as it asks to rename it: in a dialog, or on a page.
    renames_in_a_dialog: bool,
}

const PAGES: [Cards; 2] = [
    Cards {
        open: home,
        name: |n| format!("Practice {}", 16 - n),
        renames_in_a_dialog: true,
    },
    Cards {
        open: || techniques(|_| crate::router::TECHNIQUE_LIBRARY.to_string()),
        name: |n| format!("Technique {}", 69 - n),
        renames_in_a_dialog: false,
    },
];

/// Neither could be used from the keyboard at all: no key chose a card, let
/// alone opened, renamed or deleted one.
#[test]
fn the_arrow_keys_choose_a_card_and_its_keys_do_what_its_menu_does() {
    use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Backspace, Enter, Escape, F2};
    for Cards {
        open,
        name,
        renames_in_a_dialog,
    } in PAGES
    {
        let Opened { app, left } = open();
        let mut user = User::of(app);
        // Whatever the system says of Tab.
        focus_ring::set_navigates(false);
        let all = left();
        assert_eq!(user.ring(), None, "none is chosen");
        for key in [Enter, Backspace, F2] {
            user.tap(key);
            assert_eq!((user.dialogs(), user.routes()), (0, 1), "{key:?}");
        }
        // Four across.
        for (key, n) in [
            (ArrowRight, 0),
            (ArrowRight, 1),
            (ArrowDown, 5),
            (ArrowLeft, 4),
            (ArrowLeft, 3),
            (ArrowUp, 3),
            (ArrowDown, 7),
        ] {
            user.tap(key);
            assert!(user.is_on(&name(n)), "{key:?}: {} has it", name(n));
        }

        // Asked to delete it, as its trash does; held down or pressed twice,
        // the key answers nothing.
        user.holds(Backspace);
        assert_eq!(user.dialogs(), 1);
        user.tap(Backspace);
        user.tap(Named::Space);
        assert_eq!((user.dialogs(), left()), (1, all));
        user.tap(Escape);
        assert_eq!(user.dialogs(), 0);
        assert!(user.is_on(&name(7)), "asked, and kept");

        // Renamed.
        user.tap(F2);
        if renames_in_a_dialog {
            assert_eq!(user.dialogs(), 1);
            user.tap(Escape);
        } else {
            // Out of the form, then of the page.
            assert_eq!(user.routes(), 2);
            user.tap(Escape);
            user.tap(Escape);
        }
        assert_eq!((user.dialogs(), user.routes()), (0, 1));
        assert!(user.is_on(&name(7)), "after its rename");

        // Deleted, and only by the question's own button.
        user.tap(Backspace);
        user.tap(Enter);
        assert_eq!((user.dialogs(), left()), (1, all));
        user.clicks("Delete");
        assert_eq!((user.dialogs(), left()), (0, all - 1));
        assert_eq!(user.ring(), None, "the pointer was pressed");
        user.tap(ArrowRight);
        assert!(user.is_on(&name(0)));

        // Escape lets it go, and is the page's own only then.
        user.tap(Escape);
        assert_eq!((user.ring(), user.routes()), (None, 1));
    }
}

/// Opened with Return, a card has the ring again as its page is left with a
/// key: the next goes on from there. Left with a click, none has.
#[test]
fn a_card_opened_with_return_has_the_ring_again_on_the_way_back() {
    for Cards { open, name, .. } in PAGES {
        for click in [false, true] {
            let mut user = User::of(open().app);
            for _ in 0..3 {
                user.tap(Named::ArrowDown);
            }
            assert!(user.is_on(&name(8)));
            user.tap(Named::Enter);
            // Home's "Loading practice" holds the keyboard for its beat.
            let opening = match user.top() {
                Page::Home(home) => home
                    .timers()
                    .into_iter()
                    .find(|timer| matches!(timer, home_screen::Timer::Opening(_))),
                _ => None,
            };
            if let Some(opening) = opening {
                user.tap(Named::ArrowDown);
                assert_eq!(user.ring(), None);
                let id = user.screen.app.top().expect("Home").0;
                user.screen
                    .take_in(vec![Message::Home(id, opening.message())]);
            }
            assert_eq!(user.routes(), 2);
            assert_eq!(user.ring(), None, "nothing on the page it opened");
            // It has slid in: the cards' widgets are gone.
            let slid = std::time::Instant::now() + slide::PAGE_TRANSITION;
            user.screen.take_in(vec![Message::Frame(slid)]);
            if click {
                user.clicks_at(Point::new(600.0, 890.0));
            }
            // A practice's page has no key for its Back.
            if let Some((id, Page::Song(_))) = user.screen.app.top() {
                user.screen
                    .take_in(vec![Message::Song(id, song_practice_detail::Message::Back)]);
            } else {
                user.tap(Named::Escape);
            }
            assert_eq!(user.routes(), 1);
            assert_eq!(user.ring().is_some(), !click);
            if !click {
                assert!(user.is_on(&name(8)));
            }
        }
    }
}

/// A card out of view is scrolled into it, its ring too.
#[test]
fn the_card_the_arrow_keys_reach_is_scrolled_into_view() {
    for Cards { open, .. } in PAGES {
        let size = Size::new(WIDTH, 640.0);
        let mut screen = Screen::new(open().app, size, true);
        for key in [Named::ArrowDown, Named::ArrowUp] {
            for _ in 0..15 {
                let at = screen.now + 100 * MS;
                screen.drawn(at);
                screen.feed_in(&[keys::key(key)], at);
                screen.drawn(at + 50 * MS);
                let ring = ring(|operation| screen.operate(operation)).expect("a ring");
                assert!(
                    ring.y >= 52.0 + 3.0 && ring.y + ring.height <= size.height - 3.0,
                    "{key:?}: {ring:?}"
                );
            }
        }
    }
}
