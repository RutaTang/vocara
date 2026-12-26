//! Who has the keyboard once a question over a text field is answered: the
//! field that had it as the question came up, its caret and its selection
//! where they were. Each is told by what is typed next.

use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{Id, Operation};
use iced::keyboard::{key::Named, Key, Modifiers};
use iced::{Event, Point, Rectangle};
use iced_test::simulator::press_key;
use vocara_model::models::lyric_line::LyricLine;
use vocara_model::models::song_practice::SongPractice;

use super::click_runs::{as_it_is, opened, song, techniques, trash, Screen, WIDTH};
use super::*;
use crate::ui::core::widgets::animated::testing::MS;
use crate::ui::core::widgets::pan_zoom::testing::handled_at;
use crate::ui::song_practice_detail::widgets::track_row::ADD_NOTE;
use crate::ui::technique_library::technique_library_screen::{self, SEARCH};
use crate::ui::technique_library::widgets::technique_detail_screen::{LineField, ProseField};

/// The app in its window, and somebody at its keyboard and its mouse, a
/// second between one thing they do and the next.
pub(super) struct User {
    pub(super) screen: Screen,
    pub(super) at: Instant,
}

impl User {
    pub(super) fn of(app: App) -> Self {
        let screen = Screen::new(app, Size::new(WIDTH, 900.0), true);
        let at = screen.now;
        Self { screen, at }
    }

    pub(super) fn later(&mut self) -> Instant {
        self.at += 1000 * MS;
        self.at
    }

    pub(super) fn press(&mut self, key: Key, shift: bool) {
        let at = self.later();
        self.screen.drawn(at);
        let text = match &key {
            Key::Character(typed) => Some(typed.clone()),
            _ => None,
        };
        let mut event = press_key(key, text);
        if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut event {
            modifiers.set(Modifiers::SHIFT, shift);
        }
        self.screen.feed_in(&[event], at);
    }

    pub(super) fn tap(&mut self, key: Named) {
        self.press(Key::Named(key), false);
    }

    /// Selects the character before the caret.
    fn select_back(&mut self) {
        let held = |modifiers| Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers));
        self.screen.feed_in(&[held(Modifiers::SHIFT)], self.at);
        self.press(Key::Named(Named::ArrowLeft), true);
        self.screen.feed_in(&[held(Modifiers::empty())], self.at);
    }

    pub(super) fn types(&mut self, text: &str) {
        for typed in text.chars() {
            self.press(Key::Character(typed.to_string().into()), false);
        }
    }

    pub(super) fn clicks_at(&mut self, to: Point) {
        let at = self.later();
        self.screen.click(to, at);
    }

    /// Clicks the first `label`.
    pub(super) fn clicks(&mut self, label: &str) {
        let shown = self.screen.all(label);
        let on = shown.first().unwrap_or_else(|| panic!("no {label}"));
        self.clicks_at(on.center());
    }

    /// Clicks past the end of the text of field `id`.
    fn clicks_into(&mut self, id: Id) {
        struct Find(Id, Option<Rectangle>);
        impl Operation for Find {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
                if id == Some(&self.0) {
                    self.1 = Some(bounds);
                }
            }
        }
        let mut find = Find(id, None);
        self.screen.operate(&mut find);
        let bounds = find.1.expect("the field");
        self.clicks_at(Point::new(
            bounds.x + bounds.width - 40.0,
            bounds.y + bounds.height / 2.0,
        ));
    }

    pub(super) fn top(&self) -> &Page {
        self.screen.app.top().expect("a page").1
    }

    /// The name in the technique editor.
    fn name(&self) -> &str {
        match self.top() {
            Page::Technique(page) => page.form().expect("editing").name(),
            _ => panic!("not on a technique"),
        }
    }

    /// What the technique library is searched for.
    fn query(&self) -> &str {
        match self.top() {
            Page::Techniques(page) => page.view_model().query(),
            _ => panic!("not on the library"),
        }
    }
}

/// Something the user does.
type Does = fn(&mut User);

/// How the unsaved-changes question comes up.
const ASKS: [(&str, Does); 4] = [
    ("Escape", |user| user.tap(Named::Escape)),
    ("Cancel", |user| user.clicks("Cancel")),
    ("Back", |user| user.clicks("Back")),
    ("quit", |user| {
        user.screen.take_in(vec![Message::QuitRequested]);
    }),
];

/// And how the edits are kept.
const KEEPS: [Does; 2] = [
    |user| user.clicks("Keep editing"),
    |user| user.tap(Named::Escape),
];

/// "Keep editing" gave the keyboard to the field last typed in: typed in the
/// summary, then on to the name with a click or Shift+Tab, nothing typed
/// there yet, what was typed after the question went into the summary.
#[test]
fn keep_editing_gives_the_technique_field_that_had_the_keyboard_its_caret_back() {
    for (asked, ask) in [ASKS[0], ASKS[1], ASKS[3]] {
        for keep in KEEPS {
            let mut user = User::of(techniques(crate::router::technique_detail).app);
            user.clicks("Edit");
            user.clicks_into(ProseField::Summary.id());
            user.types("s");
            // Clicked into, the caret then before its last two characters,
            // one of them selected.
            user.clicks_into(LineField::Name.id());
            user.tap(Named::ArrowLeft);
            user.select_back();
            ask(&mut user);
            assert_eq!(user.screen.app.dialogs(), 1, "{asked} asks");
            keep(&mut user);
            assert_eq!(user.screen.app.dialogs(), 0, "{asked}: kept");
            user.types("x");
            assert_eq!(user.name(), "Technique x0", "clicked into, {asked}");

            // Tabbed into, all of it selected.
            user.clicks_into(LineField::Aliases.id());
            user.types("a");
            user.press(Key::Named(Named::Tab), true);
            ask(&mut user);
            keep(&mut user);
            user.types("y");
            assert_eq!(user.name(), "y", "tabbed into, {asked}");
        }
    }
}

/// The technique library searched for "tech", the caret then before the last
/// character of it and the one before that selected; `left`, by a click on
/// the page.
fn searched(left: bool) -> User {
    let library = techniques(|_| crate::router::TECHNIQUE_LIBRARY.to_string());
    let mut user = User::of(library.app);
    user.clicks_into(SEARCH);
    user.types("tech");
    user.tap(Named::ArrowLeft);
    user.select_back();
    if left {
        user.clicks_at(Point::new(8.0, 880.0));
    }
    user
}

/// What an "x" typed next makes of that search, if it has the keyboard.
fn typed_on(mut user: User) -> String {
    user.types("x");
    user.query().to_string()
}

/// The press on what asks takes the keyboard out of the search, and the
/// field of a dialog does: it has it again after either. Left before, by a
/// click on the page, it had none for the question to give back.
#[test]
fn a_question_over_the_technique_library_gives_its_search_the_keyboard_back() {
    let trash = trash();
    let asks: [(&str, &str); 2] = [("the trash", &trash), ("a new technique", "New technique")];
    for (asked, label) in asks {
        // Answered no by the key, or by the button.
        let answers: [Does; 2] = [|u| u.tap(Named::Escape), |u| u.clicks("Cancel")];
        for answer in answers {
            for left in [false, true] {
                let mut user = searched(left);
                user.clicks(label);
                assert_eq!(user.screen.app.dialogs(), 1, "{asked}");
                answer(&mut user);
                assert_eq!(user.screen.app.dialogs(), 0, "{asked}");
                let query = if left { "tech" } else { "texh" };
                assert_eq!(typed_on(user), query, "{asked}, left before: {left}");
            }
        }
    }
}

/// So it goes for a dialog no click or key has just asked for: the search
/// left well before it came up is not given the keyboard.
#[test]
fn a_dialog_that_comes_up_on_its_own_gives_the_keyboard_back_too() {
    for left in [false, true] {
        let mut user = searched(left);
        let page = user.screen.app.top().expect("a page").0;
        let at = user.later();
        let asked = Message::Techniques(page, technique_library_screen::Message::NewTechnique);
        handled_at(at, || user.screen.take_in(vec![asked]));
        assert_eq!(user.screen.app.dialogs(), 1);
        user.tap(Named::Escape);
        assert_eq!(user.screen.app.dialogs(), 0);
        let query = if left { "tech" } else { "texh" };
        assert_eq!(typed_on(user), query, "left before: {left}");
    }
}

/// Kept, the note editor's one field and the lyrics' have their caret and
/// selection again.
#[test]
fn keep_editing_gives_the_note_and_the_lyrics_their_caret_back() {
    for (asked, ask) in [ASKS[0], ASKS[1], ASKS[3]] {
        for keep in KEEPS {
            let mut user = User::of(song(10_000, as_it_is, |_| 0).app);
            user.clicks(ADD_NOTE);
            user.types("note");
            user.tap(Named::ArrowLeft);
            user.select_back();
            ask(&mut user);
            assert_eq!(user.screen.app.dialogs(), 1, "{asked} asks");
            keep(&mut user);
            user.types("x");
            let Page::Song(page) = user.top() else {
                panic!("the song");
            };
            let note = page.note_editor().expect("kept").text();
            assert_eq!(note.trim_end(), "noxe", "{asked}");
        }
    }
    for (asked, ask) in ASKS {
        for keep in KEEPS {
            let library = Arc::new(Library::in_memory());
            let created = library.song_repo.create_practice("Song").expect("created");
            let practice = SongPractice {
                lyrics: vec![LyricLine::new("First line", None)],
                ..created
            };
            library.song_repo.save_practice(&practice).expect("saved");
            let mut user = User::of(opened(library, &crate::router::song_practice(&practice.id)));
            user.clicks("Edit lyrics");
            user.types("one");
            user.tap(Named::ArrowLeft);
            user.select_back();
            ask(&mut user);
            assert_eq!(user.screen.app.dialogs(), 1, "{asked} asks");
            keep(&mut user);
            user.types("x");
            let Page::Song(page) = user.top() else {
                panic!("the song");
            };
            let draft = page.view_model().lyrics_draft().expect("kept");
            assert_eq!(draft.lines().next(), Some("oxeFirst line"), "{asked}");
        }
    }
}
