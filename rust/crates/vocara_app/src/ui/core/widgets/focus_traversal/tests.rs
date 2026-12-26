//! Tab and Shift+Tab through a scope's fields.

use iced::advanced::clipboard;
use iced::advanced::renderer::Headless;
use iced::event;
use iced::keyboard::{self, key::Named};
use iced::time::Instant;
use iced::widget::{column, container, scrollable, stack, Space};
use iced::{window, Point};
use iced_test::runtime::user_interface::{self, UserInterface};

use super::*;
use crate::ui::core::theme::{font, DEFAULT_TEXT_SIZE};
use crate::ui::core::widgets::studio_text::testing::load_fonts;
use crate::ui::core::widgets::text_field::{text_editor, text_input, Content};

#[derive(Debug, Clone, PartialEq)]
enum Msg {
    Input(usize, String),
    Edit,
}

/// A window running a view as the app does, its pointer outside it.
struct Window {
    renderer: Renderer,
    cache: user_interface::Cache,
    size: Size,
}

impl Window {
    fn new() -> Self {
        load_fonts();
        let renderer = iced_test::futures::futures::executor::block_on(
            <Renderer as Headless>::new(font::REGULAR, DEFAULT_TEXT_SIZE.into(), None),
        )
        .expect("a headless renderer");
        Self {
            renderer,
            cache: user_interface::Cache::default(),
            size: Size::new(400.0, 300.0),
        }
    }

    fn ui<'a>(&mut self, view: Element<'a, Msg>) -> UserInterface<'a, Msg, Theme, Renderer> {
        UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        )
    }

    /// Feeds `view` `events` and a frame: what it published, and whether
    /// each event was captured.
    fn run<'a>(
        &mut self,
        view: Element<'a, Msg>,
        events: &[Event],
    ) -> (Vec<Msg>, Vec<event::Status>) {
        let mut ui = self.ui(view);
        let mut messages = Vec::new();
        let cursor = mouse::Cursor::Available(Point::new(-10.0, -10.0));
        let (_, statuses) = ui.update(
            events,
            cursor,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        let _ = ui.update(
            &[Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            cursor,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        self.cache = ui.into_cache();
        (messages, statuses)
    }

    /// Runs `operation` over `view`.
    fn operate<'a>(&mut self, view: Element<'a, Msg>, operation: &mut dyn Operation) {
        let mut ui = self.ui(view);
        ui.operate(&self.renderer, operation);
        self.cache = ui.into_cache();
    }

    /// Which of the fields in `view` has the focus, counting them all.
    fn focused<'a>(&mut self, view: Element<'a, Msg>) -> Option<usize> {
        let mut survey = Survey::default();
        self.operate(view, &mut survey);
        survey.focused()
    }
}

fn tab(shift: bool) -> Event {
    let key = keyboard::Key::Named(Named::Tab);
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: if shift {
            keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::default()
        },
        repeat: false,
        text: None,
    })
}

fn typed(text: &str) -> Event {
    iced_test::simulator::press_key(keyboard::Key::Character(text.into()), Some(text.into()))
}

/// A single-line field `index` holding `value`, editable or not.
fn line(index: usize, value: &str, enabled: bool) -> Element<'_, Msg> {
    let field = text_input("", value).size(14).line_height(1.0);
    if enabled {
        field.on_input(move |text| Msg::Input(index, text)).into()
    } else {
        field.into()
    }
}

/// Three single-line fields, the middle one disabled or not, in a scope.
fn form<'a>(middle_enabled: bool) -> Element<'a, Msg> {
    focus_scope(column![
        line(0, "alpha", true),
        line(1, "beta", middle_enabled),
        line(2, "gamma", true),
    ])
}

#[test]
fn tab_moves_through_the_fields_and_goes_round_shift_tab_back() {
    let mut window = Window::new();
    assert_eq!(window.focused(form(true)), None);
    // Nothing focused: Tab takes the first, Shift+Tab the last.
    let (_, statuses) = window.run(form(true), &[tab(false)]);
    assert_eq!(statuses, vec![event::Status::Captured], "the scope's key");
    assert_eq!(window.focused(form(true)), Some(0));
    window.run(form(true), &[tab(false)]);
    assert_eq!(window.focused(form(true)), Some(1));
    window.run(form(true), &[tab(false)]);
    assert_eq!(window.focused(form(true)), Some(2));
    window.run(form(true), &[tab(false)]);
    assert_eq!(window.focused(form(true)), Some(0), "round to the first");
    window.run(form(true), &[tab(true)]);
    assert_eq!(
        window.focused(form(true)),
        Some(2),
        "back round to the last"
    );
    window.run(form(true), &[tab(true)]);
    assert_eq!(window.focused(form(true)), Some(1));

    let mut window = Window::new();
    window.run(form(true), &[tab(true)]);
    assert_eq!(window.focused(form(true)), Some(2), "Shift+Tab: the last");
}

#[test]
fn a_disabled_field_takes_no_focus() {
    let mut window = Window::new();
    window.run(form(false), &[tab(false)]);
    assert_eq!(window.focused(form(false)), Some(0));
    window.run(form(false), &[tab(false)]);
    assert_eq!(
        window.focused(form(false)),
        Some(2),
        "past the disabled one"
    );
}

#[test]
fn a_single_line_field_tab_lands_on_selects_all_its_text() {
    let mut window = Window::new();
    window.run(form(true), &[tab(false), tab(false)]);
    // Typing replaces the whole text.
    let (messages, _) = window.run(form(true), &[typed("x")]);
    assert_eq!(messages, vec![Msg::Input(1, "x".into())]);
}

#[test]
fn tab_with_the_only_field_focused_keeps_it_as_it_was() {
    let mut window = Window::new();
    let view = || focus_scope(column![line(0, "alpha", true)]);
    window.run(view(), &[tab(false)]);
    // Its text selected; a key moves the caret to its end.
    window.run(
        view(),
        &[iced_test::simulator::press_key(
            keyboard::Key::Named(Named::ArrowRight),
            None,
        )],
    );
    // Tab again: the focus stays, nothing is selected anew.
    let (_, statuses) = window.run(view(), &[tab(false)]);
    assert_eq!(statuses, vec![event::Status::Captured]);
    let (messages, _) = window.run(view(), &[typed("x")]);
    assert_eq!(messages, vec![Msg::Input(0, "alphax".into())]);
}

#[test]
fn a_multi_line_field_keeps_its_selection_and_counts_in_the_order() {
    fn view(content: &Content) -> Element<'_, Msg> {
        focus_scope(column![
            line(0, "alpha", true),
            text_editor(content).on_action(|_| Msg::Edit),
        ])
    }
    let content = Content::with_text("prose");
    let mut window = Window::new();
    window.run(view(&content), &[tab(false), tab(false)]);
    assert_eq!(window.focused(view(&content)), Some(1));
    // Typing edits at its caret (the start of a fresh content), with
    // nothing selected to replace.
    let (messages, _) = window.run(view(&content), &[typed("x")]);
    assert_eq!(messages, vec![Msg::Edit]);
    assert_eq!(content.text(), "prose", "the owner applies the edit");
}

#[test]
fn an_inner_scope_keeps_tab_to_itself() {
    // A page's fields under a dialog with one of its own.
    let view = || -> Element<'_, Msg> {
        focus_scope(stack![
            column![line(0, "page", true), line(1, "page too", true)],
            focus_scope(container(line(2, "dialog", true)).padding(100)),
        ])
    };
    let mut window = Window::new();
    window.run(view(), &[tab(false)]);
    assert_eq!(window.focused(view()), Some(2), "the dialog's field");
    window.run(view(), &[tab(false)]);
    assert_eq!(window.focused(view()), Some(2), "round within the dialog");
}

/// Reads the first scrollable's offset down.
#[derive(Default)]
struct Offset(Option<f32>);

impl Operation for Offset {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        _content: Rectangle,
        translation: Vector,
        _state: &mut dyn ScrollableState,
    ) {
        self.0.get_or_insert(translation.y);
    }
}

#[test]
fn the_view_scrolls_to_show_the_field_tab_lands_on() {
    // A 100 px view over three fields 150 px apart (14 px text boxes, no
    // padding).
    let view = || -> Element<'_, Msg> {
        let field = |i: usize| line(i, "text", true);
        focus_scope(
            scrollable(column![
                field(0),
                Space::new().height(150),
                field(1),
                Space::new().height(150),
                field(2),
            ])
            .height(100),
        )
    };
    let mut window = Window::new();
    let offset = |window: &mut Window| {
        let mut read = Offset::default();
        window.operate(view(), &mut read);
        read.0.expect("a scrollable")
    };
    let pad = text_field::input::DEFAULT_PADDING;
    let line = 14.0;
    let field_height = line + pad.top + pad.bottom;
    window.run(view(), &[tab(false)]);
    assert_eq!(offset(&mut window), 0.0, "in view already");
    // Forward: the second field's text box ends at the view's bottom.
    window.run(view(), &[tab(false)]);
    let box_bottom = field_height + 150.0 + pad.top + line;
    assert_eq!(offset(&mut window), box_bottom - 100.0);
    window.run(view(), &[tab(false)]);
    let box_bottom = 2.0 * (field_height + 150.0) + pad.top + line;
    assert_eq!(offset(&mut window), box_bottom - 100.0);
    // Back: the second's text box starts at the view's top.
    window.run(view(), &[tab(true)]);
    assert_eq!(offset(&mut window), field_height + 150.0 + pad.top);
}

use crate::ui::core::widgets::text_field;

// ------------------------------------------------------ controls and cards

mod controls {

    use iced::advanced::widget::operation::scrollable::scroll_to;
    use iced::widget::{column, row, Column};

    use super::*;
    use crate::ui::core::widgets::animated::testing::MS;
    use crate::ui::core::widgets::button::button;
    use crate::ui::core::widgets::focus_ring::testing::{key, repeat, shift, up, with};
    use crate::ui::core::widgets::focus_ring::{self, stop, Steps, RING_COLOR, RUN_END};
    use crate::ui::core::widgets::focus_traversal::strip_of;
    use crate::ui::core::widgets::focus_traversal::testing::Window;

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Press(usize),
        Typed(String),
        Level(f64),
        Save,
        Trash(usize),
        Page,
    }

    /// A window of 400 × 300 that shows `view`.
    fn window<F: Fn() -> Element<'static, Msg>>(view: F) -> Window<F> {
        Window::new(Size::new(400.0, 300.0), view)
    }

    fn press() -> Event {
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
    }

    fn release() -> Event {
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
    }

    /// A 50 × 20 button.
    fn small(index: usize) -> Element<'static, Msg> {
        button(Space::new().width(50).height(20))
            .padding(0)
            .on_press(Msg::Press(index))
            .into()
    }

    /// `page`, over the whole window.
    fn fill(page: Element<'static, Msg>) -> Element<'static, Msg> {
        container(page)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn at(x: f32, y: f32) -> Option<Rectangle> {
        Some(Rectangle::new(Point::new(x, y), Size::new(50.0, 20.0)))
    }

    /// Buttons 0 and 2, a disabled one between them and a field after them,
    /// 100 apart.
    fn form() -> Element<'static, Msg> {
        page_scope(column![
            container(small(0)).height(100),
            container(button(Space::new().width(50).height(20)).padding(0)).height(100),
            container(small(2)).height(60),
            text_input("", "text").on_input(Msg::Typed),
        ])
    }

    #[test]
    fn tab_stops_on_buttons_and_fields_and_space_and_return_press_what_has_the_ring() {
        let mut app = window(form);
        assert_eq!(app.ring(), None, "none until the keyboard is used");
        assert_eq!(app.does(key(Named::Space)), [], "Space is not a button's");
        assert_eq!(app.to(tab(false)), at(0.0, 0.0));
        assert_eq!(app.does(key(Named::Space)), [Msg::Press(0)]);
        assert_eq!(app.does(key(Named::Enter)), [Msg::Press(0)]);
        // Past the disabled one, then into the field, which types: no control
        // has the ring.
        assert_eq!(app.to(tab(false)), at(0.0, 200.0));
        assert_eq!(app.does(key(Named::Space)), [Msg::Press(2)]);
        assert_eq!(app.to(tab(false)), None);
        assert_eq!(app.does(typed("x")), [Msg::Typed("x".into())]);
        assert_eq!(app.to(tab(false)), at(0.0, 0.0), "round to the first");
        assert_eq!(app.does(typed("x")), [], "the field let go");
        assert_eq!(app.to(tab(true)), None, "and back round");
        assert_eq!(app.does(typed("x")), [Msg::Typed("x".into())]);
    }

    // Held down, Space or Return is one press: its repeats would have
    // answered what the first one opened, or pressed it over and over.
    #[test]
    fn a_key_held_down_presses_once() {
        let mut app = window(form);
        app.does(tab(false));
        assert_eq!(app.does(key(Named::Space)), [Msg::Press(0)]);
        assert_eq!(app.does(repeat(Named::Space)), []);
        assert_eq!(app.does(repeat(Named::Enter)), []);
        assert_eq!(app.does(up(Named::Space)), []);
        // With a modifier it is another key.
        let alt = with(Named::Space, keyboard::Modifiers::ALT, false);
        assert_eq!(app.does(alt), []);
    }

    #[test]
    fn the_ring_goes_at_a_press_of_the_pointer_and_at_escape_and_a_click_gives_none() {
        let mut app = window(form);
        app.does(tab(false));
        assert!(app.ring().is_some());
        app.frames.point_at(Point::new(300.0, 250.0));
        app.does(press());
        assert_eq!(app.ring(), None, "wherever it comes down");
        app.does(release());

        app.does(tab(false));
        assert!(app.ring().is_some());
        app.does(key(Named::Escape));
        assert_eq!(app.ring(), None);

        app.frames.point_at(Point::new(10.0, 10.0));
        app.does(press());
        assert_eq!(app.does(release()), [Msg::Press(0)]);
        assert_eq!(app.ring(), None, "a click gives none");
        assert_eq!(app.does(key(Named::Space)), [], "and no key");
    }

    // On a Mac whose "Keyboard navigation" is off, Tab goes between text
    // fields, as in its other apps.
    #[test]
    fn tab_keeps_to_text_fields_where_the_system_says_so() {
        let mut app = window(form);
        focus_ring::set_navigates(false);
        assert_eq!(app.to(tab(false)), None);
        assert_eq!(app.does(typed("x")), [Msg::Typed("x".into())]);
        assert_eq!(app.to(tab(false)), None);
        assert_eq!(app.does(typed("y")).len(), 1, "still the field's");
    }

    #[test]
    fn the_ring_is_drawn_round_what_has_it() {
        let view = || page_scope(container(small(0)).padding(20));
        let mut app = window(view);
        let ringed = |app: &Window<_>| {
            // Left of the button, above it, and over its middle.
            [(18.0, 30.0), (40.0, 18.0), (40.0, 30.0)].map(|(x, y)| {
                let drawn = app.frames.pixel(Point::new(x, y));
                crate::ui::core::widgets::animated::testing::near(drawn, RING_COLOR)
            })
        };
        assert_eq!(ringed(&app), [false, false, false]);
        app.does(tab(false));
        assert_eq!(ringed(&app), [true, true, false]);
        app.does(key(Named::Escape));
        assert_eq!(ringed(&app), [false, false, false]);
    }

    // Drawn along the inside of a colour's swatch, as of a menu's row, the
    // ring could not be told from the swatch.
    #[test]
    fn a_menus_ring_is_inside_its_rows_and_round_its_swatches() {
        let row = || {
            button(Space::new().width(120).height(20))
                .padding(0)
                .on_press(Msg::Press(0))
        };
        let menu = || {
            let menu = menu_scope(column![row(), container(small(1)).padding(10)]);
            fill(container(menu).padding(20).into())
        };
        let mut app = window(menu);
        // Of each, its left edge from outside and from inside.
        let ringed = |app: &Window<_>, y: f32, x: f32| {
            [x - 2.0, x + 2.0].map(|x| {
                let drawn = app.frames.pixel(Point::new(x, y));
                crate::ui::core::widgets::animated::testing::near(drawn, RING_COLOR)
            })
        };
        app.does(key(Named::ArrowDown));
        assert_eq!(ringed(&app, 30.0, 20.0), [false, true], "the row");
        app.does(key(Named::ArrowDown));
        assert_eq!(ringed(&app, 60.0, 30.0), [true, false], "the swatch");
    }

    #[test]
    fn a_control_out_of_view_is_scrolled_into_it_both_ways() {
        // Eight buttons 100 apart down a 100 px view, each at the far end of
        // a 600 px row, in a view of its own that is 200 wide.
        let line = |i: usize| {
            scrollable(row![Space::new().width(550), small(i)])
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::hidden(),
                ))
                .width(200)
                .height(100)
        };
        let view = move || {
            page_scope(
                scrollable(Column::with_children((0..8).map(|i| line(i).into())))
                    .width(200)
                    .height(100),
            )
        };
        let mut app = window(view);
        let window = Rectangle::with_size(Size::new(200.0, 100.0));
        for (event, name) in [(tab(false), "on"), (tab(true), "back")] {
            for i in 0..9 {
                let ring = app.to(event.clone()).expect("a ring");
                assert!(ring.is_within(&window), "{name} {i}: {ring:?}");
            }
        }
    }

    /// The lyrics scroll by themselves as the song plays: the Space that was to
    /// pause it went back to a line long out of sight.
    #[test]
    fn what_is_scrolled_out_of_sight_has_no_keys() {
        // Eight buttons 100 apart down a 100 px view.
        const LIST: &str = "list";
        let mut app = window(|| {
            let line = |i: usize| container(small(i)).height(100).into();
            let list = Column::with_children((0..8).map(line));
            page_scope(scrollable(list).id(LIST).width(200).height(100))
        });
        app.does(tab(false));
        app.does(tab(false));
        assert_eq!(app.does(key(Named::Space)), [Msg::Press(1)]);
        let scroll = |app: &mut Window<_>, y: f32| {
            let to = scrollable::AbsoluteOffset { x: 0.0, y };
            app.operate(&mut scroll_to::<()>(LIST.into(), to.into()));
        };
        scroll(&mut app, 400.0);
        for named in [Named::Space, Named::Enter] {
            assert_eq!(app.does(key(named)), [], "{named:?}");
        }
        scroll(&mut app, 110.0);
        assert_eq!(app.does(key(Named::Space)), [Msg::Press(1)], "part shows");
        // Tab goes on from it.
        scroll(&mut app, 400.0);
        app.does(tab(false));
        assert_eq!(app.does(key(Named::Space)), [Msg::Press(2)]);
    }

    /// Whether a dialog over the page is up, or the page's first button gone.
    #[derive(Clone, Copy, PartialEq)]
    enum Over {
        Nothing,
        Dialog,
        Gone,
    }

    #[test]
    fn what_comes_up_takes_the_ring_and_gives_it_back_as_it_goes() {
        let over = std::rc::Rc::new(std::cell::Cell::new(Over::Nothing));
        let shown = over.clone();
        let mut app = window(move || {
            let first = if shown.get() == Over::Gone {
                Space::new().into()
            } else {
                small(0)
            };
            let page = fill(page_scope(column![first, small(1), small(2)]));
            let dialog: Element<'_, Msg> = if shown.get() == Over::Dialog {
                focus_scope(container(row![small(8), small(9)]).padding(100))
            } else {
                Space::new().into()
            };
            stack![page, dialog].into()
        });
        assert_eq!(app.to(tab(false)), at(0.0, 0.0));
        assert_eq!(app.to(tab(false)), at(0.0, 20.0));
        over.set(Over::Dialog);
        app.wait(MS);
        assert_eq!(app.ring(), None, "nothing in it has the ring yet");
        assert_eq!(app.does(key(Named::Space)), [], "nor what it covers");
        assert_eq!(app.to(tab(false)), at(100.0, 100.0), "only its own");
        assert_eq!(app.to(tab(false)), at(150.0, 100.0));
        assert_eq!(app.to(tab(false)), at(100.0, 100.0));
        // Escape is the dialog's, not the ring's.
        app.does(key(Named::Escape));
        assert_eq!(app.ring(), at(100.0, 100.0));
        over.set(Over::Nothing);
        app.wait(MS);
        app.wait(MS);
        assert_eq!(app.ring(), at(0.0, 20.0), "back where it was");

        // Not once the pointer has been pressed.
        over.set(Over::Dialog);
        app.wait(MS);
        app.does(press());
        app.does(release());
        over.set(Over::Nothing);
        app.wait(MS);
        app.wait(MS);
        assert_eq!(app.ring(), None);
    }

    #[test]
    fn tab_goes_on_from_the_place_of_what_is_gone() {
        let over = std::rc::Rc::new(std::cell::Cell::new(4));
        let shown = over.clone();
        let mut app =
            window(move || page_scope(Column::with_children((0..shown.get()).map(small))));
        for _ in 0..3 {
            app.does(tab(false));
        }
        assert_eq!(app.ring(), at(0.0, 40.0), "the third");
        // It goes, and the one after it.
        over.set(2);
        app.wait(MS);
        assert_eq!(app.ring(), None);
        assert_eq!(app.to(tab(true)), at(0.0, 20.0));
    }

    // --------------------------------------------------------------- values

    /// A slider of 0 to 10, at `value`, in steps of 0.5 and 3.
    fn slider(value: f64) -> Element<'static, Msg> {
        let steps = Steps::even(value, (0.0, 10.0), (0.5, 3.0), Msg::Level).on_end(Msg::Save);
        stop(Space::new().width(50).height(20)).steps(steps).into()
    }

    #[test]
    fn the_keys_step_a_value_that_has_the_ring_and_save_it_once_at_the_end() {
        let value = std::rc::Rc::new(std::cell::Cell::new(4.2));
        let shown = value.clone();
        let mut app = window(move || page_scope(slider(shown.get())));
        // Not without the ring, whatever the pointer is over.
        app.frames.point_at(Point::new(10.0, 10.0));
        assert_eq!(app.does(key(Named::ArrowRight)), []);
        app.does(tab(false));
        let mut keys = |event: Event| {
            let sent = app.does(event);
            if let Some(Msg::Level(to)) = sent.first() {
                value.set(*to);
            }
            sent
        };
        // To a whole step first, then on by one.
        assert_eq!(keys(key(Named::ArrowRight)), [Msg::Level(4.5)]);
        assert_eq!(keys(repeat(Named::ArrowUp)), [Msg::Level(5.0)]);
        assert_eq!(keys(key(Named::ArrowLeft)), [Msg::Level(4.5)]);
        assert_eq!(keys(key(Named::ArrowDown)), [Msg::Level(4.0)]);
        assert_eq!(keys(shift(Named::ArrowRight)), [Msg::Level(6.0)]);
        assert_eq!(keys(key(Named::PageUp)), [Msg::Level(9.0)]);
        assert_eq!(keys(key(Named::PageUp)), [Msg::Level(10.0)]);
        assert_eq!(keys(key(Named::PageUp)), [], "at its end");
        assert_eq!(keys(shift(Named::ArrowDown)), [Msg::Level(9.0)]);
        assert_eq!(keys(key(Named::PageDown)), [Msg::Level(6.0)]);
        assert_eq!(keys(key(Named::Home)), [Msg::Level(0.0)]);
        assert_eq!(keys(key(Named::End)), [Msg::Level(10.0)]);
        // A shortcut's, with ⌘, and the page's; the run is saved before it.
        let command = with(Named::ArrowLeft, keyboard::Modifiers::LOGO, false);
        assert_eq!(keys(command), [Msg::Save]);
        assert_eq!(keys(key(Named::Space)), []);
        // Saved once, when the run is over.
        assert_eq!(keys(key(Named::ArrowLeft)), [Msg::Level(9.5)]);
        assert_eq!(keys(key(Named::ArrowRight)), [Msg::Level(10.0)]);
        app.does(up(Named::ArrowRight));
        assert_eq!(app.wait(RUN_END - MS), []);
        assert_eq!(app.wait(MS), [Msg::Save]);
        assert_eq!(app.wait(RUN_END), []);
        // A run that moved nothing saves nothing.
        app.does(key(Named::End));
        app.does(up(Named::End));
        assert_eq!(app.wait(RUN_END), []);
    }

    #[test]
    fn a_run_of_keys_ends_as_the_ring_goes() {
        let mut app = window(|| page_scope(column![slider(4.0), small(1)]));
        app.does(tab(false));
        assert_eq!(app.does(key(Named::ArrowRight)), [Msg::Level(4.5)]);
        assert_eq!(app.does(tab(false)), [Msg::Save]);
        app.does(tab(true));
        assert_eq!(app.does(key(Named::ArrowRight)), [Msg::Level(4.5)]);
        let away = Event::Window(window::Event::Unfocused);
        assert_eq!(app.does(away), [Msg::Save]);
        // Another key may be a shortcut that takes the slider away; ⇧ only
        // says how far the next goes.
        assert_eq!(app.does(key(Named::ArrowRight)), [Msg::Level(4.5)]);
        assert_eq!(app.does(key(Named::Shift)), []);
        assert_eq!(app.does(shift(Named::ArrowRight)), [Msg::Level(6.0)]);
        assert_eq!(app.does(key(Named::F5)), [Msg::Save]);
    }

    // Two keys handled before the view has come round with the first one's
    // value are two steps.
    #[test]
    fn two_keys_in_one_frame_are_two_steps() {
        let mut app = window(|| page_scope(slider(4.0)));
        app.does(tab(false));
        let both = [key(Named::ArrowRight), repeat(Named::ArrowRight)];
        let sent = app.all(&both);
        assert_eq!(sent, [Msg::Level(4.5), Msg::Level(5.0)]);
    }

    // --------------------------------------------------------------- cards

    /// Seven 50 × 20 cards in rows of three, 60 and 100 apart, each with a
    /// trash can on it, in a view 150 px tall under a field and a button.
    fn cards() -> Element<'static, Msg> {
        let card = |i: usize| {
            let trash = stop(Space::new().width(10).height(10)).press(vec![Msg::Trash(i)]);
            stop(container(trash).width(50).height(20))
                .press(vec![Msg::Press(i)])
                .key([Named::Backspace, Named::Delete], Msg::Trash(i))
                .card(Id::from(format!("card {i}")))
        };
        let rows = (0..3).map(|r| {
            let cards = (3 * r..(3 * r + 3).min(7)).map(|i| card(i).into());
            container(row(cards).spacing(10)).height(100).into()
        });
        let page = column![
            text_input("", "find").on_input(Msg::Typed).width(100),
            small(90),
            scrollable(Column::with_children(rows)).height(150),
        ];
        card_grid(crate::ui::core::widgets::wrap::Wrap::<Msg, ()>::new(
            page,
            Box::new(|(), event, _, _, shell| {
                let space = matches!(
                    event,
                    Event::Keyboard(keyboard::Event::KeyPressed {
                        key: keyboard::Key::Named(Named::Space),
                        ..
                    })
                );
                if space && !shell.is_event_captured() {
                    shell.publish(Msg::Page);
                }
            }),
        ))
    }

    fn carded() -> Element<'static, Msg> {
        page_scope(cards())
    }

    /// Which card has the ring.
    fn card<F: Fn() -> Element<'static, Msg>>(app: &mut Window<F>) -> Option<usize> {
        let sent = app.does(key(Named::Enter));
        match sent.as_slice() {
            [] => None,
            [Msg::Press(card)] => Some(*card),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_arrow_keys_move_between_cards_by_rows_and_columns() {
        // Whatever the system says of Tab.
        for navigates in [true, false] {
            let mut app = window(carded);
            focus_ring::set_navigates(navigates);
            assert_eq!(app.ring(), None, "none is chosen");
            assert_eq!(app.does(key(Named::Space)), [Msg::Page]);
            let mut go = |named: Named| {
                app.does(key(named));
                card(&mut app)
            };
            use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
            assert_eq!(go(ArrowRight), Some(0), "the first key chooses the first");
            assert_eq!(go(ArrowRight), Some(1));
            assert_eq!(go(ArrowDown), Some(4));
            assert_eq!(go(ArrowDown), Some(6), "the last row is short");
            assert_eq!(go(ArrowDown), Some(6), "no further");
            assert_eq!(go(ArrowRight), Some(6));
            assert_eq!(go(ArrowUp), Some(3), "over it");
            assert_eq!(go(ArrowLeft), Some(2), "on to the row before");
            assert_eq!(go(ArrowUp), Some(2));
            assert_eq!(app.does(key(Named::Backspace)), [Msg::Trash(2)]);
            assert_eq!(app.does(key(Named::Delete)), [Msg::Trash(2)]);
            assert_eq!(app.does(repeat(Named::Delete)), []);
            app.does(key(Named::Escape));
            assert_eq!(app.ring(), None);
            app.does(key(ArrowUp));
            assert_eq!(card(&mut app), Some(6), "back: the last");
            let ring = app.ring().expect("a ring");
            assert!(ring.y + ring.height <= 300.0, "scrolled to it: {ring:?}");
        }
    }

    #[test]
    fn the_arrow_keys_go_on_from_the_trash_of_a_card_and_are_a_fields_while_it_is_typed_in() {
        let mut app = window(carded);
        app.does(tab(false));
        app.does(key(Named::ArrowDown));
        assert_eq!(app.does(typed("x")).len(), 1, "the field's still");
        app.does(tab(false));
        assert_eq!(app.does(key(Named::Enter)), [Msg::Press(90)]);
        app.does(key(Named::ArrowRight));
        assert_eq!(card(&mut app), Some(0), "from outside the cards: the first");
        app.does(tab(false));
        assert_eq!(app.does(key(Named::Enter)), [Msg::Trash(0)]);
        app.does(key(Named::ArrowRight));
        assert_eq!(card(&mut app), Some(1));
    }

    // ----------------------------------------------- rows, columns and panels

    /// Three panels, 20 high the row: 0; a row of 1, a slider and 2, then 3 by
    /// itself, then a row of 4, a disabled one and 6; two columns of a button (7
    /// and 8) over a slider.
    fn grouped() -> Element<'static, Msg> {
        let greyed = button(Space::new().width(50).height(20)).padding(0);
        let first = row_of("row", row![small(1), slider(5.0), small(2)]);
        let second = row_of("row", row![small(4), greyed, small(6)]);
        let effect = |n| column_of("effect", column![small(n), slider(5.0)]);
        page_scope(column![
            panel("top", small(0)),
            panel("middle", column![first, small(3), second]),
            panel("bottom", column![effect(7), effect(8)]),
        ])
    }

    /// The whole of a row was so many stops of Tab's that the page had 282 of
    /// them.
    #[test]
    fn a_row_or_a_column_is_one_stop_and_the_arrow_keys_go_on_in_it() {
        use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, End, Escape, Home};
        let mut app = window(grouped);
        let stops = [0.0, 20.0, 40.0, 60.0, 80.0, 120.0];
        for y in stops.into_iter().chain([0.0]) {
            assert_eq!(app.to(tab(false)), at(0.0, y));
        }
        for y in stops.into_iter().rev() {
            assert_eq!(app.to(tab(true)), at(0.0, y));
        }

        // Along the first row, past its slider, and across to the second.
        app.does(tab(false));
        for (named, x, y) in [
            (ArrowLeft, 0.0, 20.0),
            (ArrowRight, 50.0, 20.0),
            (ArrowRight, 100.0, 20.0),
            (ArrowRight, 100.0, 20.0),
            (ArrowDown, 100.0, 60.0),
            (ArrowLeft, 0.0, 60.0),
            (ArrowDown, 0.0, 60.0),
            (End, 100.0, 60.0),
            (Home, 0.0, 60.0),
            (ArrowUp, 0.0, 20.0),
            (ArrowUp, 0.0, 20.0),
        ] {
            assert_eq!(app.to(key(named)), at(x, y), "{named:?}");
        }
        // The slider has the keys across the row.
        app.does(key(ArrowRight));
        assert_eq!(app.does(key(ArrowUp)), [Msg::Level(5.5)]);
        assert_eq!(app.does(key(ArrowDown)), [Msg::Level(4.5)]);
        assert_eq!(app.does(key(ArrowRight)), [Msg::Save], "on, the run over");
        assert_eq!(app.ring(), at(100.0, 20.0));

        // Tab leaves it from anywhere in it, and after Escape too.
        assert_eq!(app.to(tab(false)), at(0.0, 40.0));
        app.does(tab(true));
        app.does(key(ArrowRight));
        assert_eq!(app.to(key(Escape)), None);
        assert_eq!(app.to(key(ArrowRight)), None, "the page's");
        assert_eq!(app.to(tab(false)), at(0.0, 40.0));
        app.does(tab(false));
        app.does(key(ArrowRight));
        assert_eq!(app.to(tab(true)), at(0.0, 40.0));

        // Down one column, past its slider, and on to the next.
        app.does(tab(false));
        app.does(tab(false));
        assert_eq!(app.to(key(ArrowRight)), at(0.0, 80.0));
        assert_eq!(app.to(key(ArrowDown)), at(0.0, 100.0));
        assert_eq!(app.does(key(ArrowRight)), [Msg::Level(5.5)]);
        assert_eq!(app.does(key(ArrowLeft)), [Msg::Level(4.5)]);
        for (named, y) in [
            (ArrowDown, 120.0),
            (ArrowDown, 140.0),
            (ArrowDown, 140.0),
            (ArrowUp, 120.0),
            (ArrowUp, 100.0),
        ] {
            assert_eq!(app.to(key(named)), at(0.0, y), "{named:?}");
        }
    }

    /// Three strips side by side: over a slider and a button (11, 12, 13 and
    /// 21, 22, 23), two more beside one another, in one 100 wide and in one of
    /// 140; and one with a slider alone.
    fn strips() -> Element<'static, Msg> {
        let strip = |width: f32, content: Column<'static, Msg>| {
            let content = container(content.align_x(iced::Center)).center_x(width);
            strip_of("strip", stop(content).rests())
        };
        let full = |n: usize| {
            let buttons = row![small(n + 1), small(n + 2)];
            column![buttons, slider(5.0), small(n + 3)]
        };
        let last = column![Space::new().height(20), slider(5.0)];
        page_scope(row![
            strip(100.0, full(10)),
            strip(140.0, full(20)),
            strip(100.0, last),
        ])
    }

    /// Each strip of the mixer was six stops of Tab's, and no key went from one
    /// to the next.
    #[test]
    fn a_strip_is_one_stop_and_the_keys_across_it_go_to_the_same_in_the_next() {
        use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, End, Home};
        let whole = |x: f32, width: f32, height: f32| {
            Some(Rectangle::new(Point::new(x, 0.0), Size::new(width, height)))
        };
        let of = [
            whole(0.0, 100.0, 60.0),
            whole(100.0, 140.0, 60.0),
            whole(240.0, 100.0, 40.0),
        ];
        let mut app = window(strips);
        for ring in of.into_iter().chain([of[0]]) {
            assert_eq!(app.to(tab(false)), ring);
        }
        // Along the first, past its slider.
        for (named, x, y) in [
            (ArrowDown, 0.0, 0.0),
            (ArrowDown, 50.0, 0.0),
            (ArrowDown, 25.0, 20.0),
            (ArrowDown, 25.0, 40.0),
            (ArrowDown, 25.0, 40.0),
            // Across, to the same in the next and back.
            (ArrowRight, 145.0, 40.0),
            (ArrowLeft, 25.0, 40.0),
            (ArrowUp, 25.0, 20.0),
            (ArrowUp, 50.0, 0.0),
            (ArrowRight, 170.0, 0.0),
            (ArrowLeft, 50.0, 0.0),
            (ArrowUp, 0.0, 0.0),
            (ArrowRight, 120.0, 0.0),
        ] {
            assert_eq!(app.does(key(named)), [], "{named:?} sets nothing");
            assert_eq!(app.ring(), at(x, y), "{named:?}");
        }
        // To the ends, from a slider too.
        assert_eq!(app.to(key(End)), at(145.0, 40.0));
        app.does(key(ArrowUp));
        assert_eq!(app.does(key(Home)), []);
        assert_eq!(app.ring(), of[1]);
        // The slider has the keys across the strip.
        app.does(key(End));
        app.does(key(ArrowUp));
        assert_eq!(app.does(key(ArrowRight)), [Msg::Level(5.5)]);
        assert_eq!(app.does(key(ArrowLeft)), [Msg::Level(4.5)]);
        assert_eq!(app.does(key(ArrowDown)), [Msg::Save], "on, the run over");
        assert_eq!(app.ring(), at(145.0, 40.0));
        // The keys come to no slider from the next strip: they would set it.
        for _ in 0..3 {
            assert_eq!(app.does(key(ArrowRight)), []);
            assert_eq!(app.ring(), of[2]);
        }
        assert_eq!(app.to(key(ArrowLeft)), of[1]);
    }

    /// Review 26, 4: they set the slider in a row to its least and its most,
    /// where from any other control of the row they go to its ends: Home
    /// silenced a take from its header.
    #[test]
    fn home_and_end_go_to_the_ends_of_a_row_from_its_slider_too() {
        for (named, x) in [(Named::Home, 0.0), (Named::End, 100.0)] {
            let mut app = window(grouped);
            app.does(tab(false));
            app.does(tab(false));
            assert_eq!(app.to(key(Named::ArrowRight)), at(50.0, 20.0));
            assert_eq!(app.does(key(named)), [], "{named:?} sets nothing");
            assert_eq!(app.ring(), at(x, 20.0), "{named:?}");
        }
    }

    /// A take's notes come after its clips in the tree, wherever they are.
    #[test]
    fn what_lies_on_a_timeline_is_gone_through_from_left_to_right() {
        use iced::widget::pin;
        let mut app = window(|| {
            let lane = stack![
                pin(small(1)).x(200),
                pin(small(2)).x(0),
                pin(small(3)).x(100)
            ];
            page_scope(column![timeline_of("lane", lane.height(20)), small(4)])
        });
        assert_eq!(app.to(tab(false)), at(0.0, 0.0));
        for (named, x) in [
            (Named::ArrowRight, 100.0),
            (Named::ArrowRight, 200.0),
            (Named::ArrowRight, 200.0),
            (Named::ArrowLeft, 100.0),
        ] {
            assert_eq!(app.to(key(named)), at(x, 0.0));
        }
        assert_eq!(app.to(tab(false)), at(0.0, 20.0));
        assert_eq!(app.to(tab(true)), at(0.0, 0.0));
    }

    /// From the lanes to the panel under them Tab went through all of them, and
    /// back.
    #[test]
    fn f6_goes_from_panel_to_panel_and_back_to_where_one_was() {
        use crate::ui::core::widgets::focus_ring::testing::shift;
        // Whatever the system says of Tab.
        for navigates in [true, false] {
            let mut app = window(grouped);
            focus_ring::set_navigates(navigates);
            let (on, back) = (|| key(Named::F6), || shift(Named::F6));
            assert_eq!(app.to(on()), at(0.0, 0.0), "from nothing: the first");
            assert_eq!(app.to(on()), at(0.0, 20.0));
            assert_eq!(app.to(key(Named::End)), at(100.0, 20.0));
            assert_eq!(app.to(on()), at(0.0, 80.0));
            assert_eq!(app.to(on()), at(0.0, 0.0), "round");
            assert_eq!(app.to(back()), at(0.0, 80.0));
            assert_eq!(app.to(back()), at(100.0, 20.0), "where it was");
            app.does(key(Named::Escape));
            assert_eq!(app.to(back()), at(0.0, 0.0), "from where Escape took it");
        }
        // Nobody's on a page that has none.
        let mut app = window(form);
        assert_eq!(app.to(key(Named::F6)), None);
    }

    /// A long text had no key that showed the rest of it.
    #[test]
    fn a_text_is_scrolled_by_the_keys_while_it_has_the_ring() {
        use crate::ui::core::widgets::focus_ring::testing::shift;
        let view = || {
            let text = scrollable(Space::new().width(50).height(1000));
            page_scope(column![small(0), read_by_keys(text.height(200))])
        };
        let mut app = window(view);
        let scrolled = |app: &mut Window<_>| {
            let mut read = Offset::default();
            app.frames.operate(view(), &mut read);
            read.0.expect("a view")
        };
        app.does(tab(false));
        app.does(key(Named::ArrowDown));
        assert_eq!(scrolled(&mut app), 0.0, "the button has the ring");
        app.does(tab(false));
        for (event, to) in [
            (key(Named::ArrowDown), 48.0),
            (key(Named::PageDown), 48.0 + 168.0),
            (key(Named::ArrowUp), 168.0),
            (key(Named::Space), 336.0),
            (shift(Named::Space), 168.0),
            (key(Named::PageUp), 0.0),
            (key(Named::PageUp), 0.0),
            (key(Named::End), 800.0),
            (key(Named::ArrowDown), 800.0),
            (key(Named::Home), 0.0),
        ] {
            app.does(event.clone());
            assert_eq!(scrolled(&mut app), to, "{event:?}");
        }
        assert_eq!(app.to(tab(false)), at(0.0, 0.0));
    }

    // --------------------------------------------------------------- menus

    #[test]
    fn a_menu_opened_from_the_keyboard_has_the_ring_on_its_first_row_and_takes_the_arrows() {
        let open = std::rc::Rc::new(std::cell::Cell::new(false));
        let shown = open.clone();
        let mut app = window(move || {
            let menu: Element<'_, Msg> = if shown.get() {
                // A row, two swatches side by side, a row.
                menu_scope(
                    container(column![small(1), row![small(2), small(3)], small(4)]).padding(100),
                )
            } else {
                Space::new().into()
            };
            stack![fill(page_scope(small(0))), menu].into()
        });
        // Opened by a click: on none.
        open.set(true);
        app.wait(MS);
        assert_eq!(app.ring(), None);
        app.does(key(Named::ArrowDown));
        assert_eq!(app.ring(), at(100.0, 100.0));
        open.set(false);
        app.wait(MS);
        app.wait(MS);

        app.does(tab(false));
        assert_eq!(app.ring(), at(0.0, 0.0));
        open.set(true);
        app.wait(MS);
        focus_ring::set_navigates(false);
        let mut go = |named: Named| app.to(key(named));
        assert_eq!(go(Named::Shift), at(100.0, 100.0), "the first at once");
        assert_eq!(go(Named::ArrowDown), at(100.0, 120.0));
        assert_eq!(go(Named::ArrowRight), at(150.0, 120.0));
        assert_eq!(
            go(Named::ArrowRight),
            at(150.0, 120.0),
            "not to the next row"
        );
        assert_eq!(go(Named::ArrowDown), at(100.0, 140.0));
        assert_eq!(go(Named::ArrowDown), at(100.0, 140.0));
        assert_eq!(go(Named::Home), at(100.0, 100.0));
        assert_eq!(go(Named::End), at(100.0, 140.0));
        open.set(false);
        app.wait(MS);
        app.wait(MS);
        assert_eq!(app.ring(), at(0.0, 0.0), "back on what opened it");
    }
}
