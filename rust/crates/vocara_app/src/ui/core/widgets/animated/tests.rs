use std::cell::RefCell;
use std::rc::Rc;

use iced::widget::Space;
use iced::{Color, Point, Size};

use super::testing::{near, over, Frames, BACKGROUND, MS};
use super::*;

/// An [`Animated`] recording each value it builds its content from.
fn recorded<'a>(target: f32, seen: &Rc<RefCell<Vec<f32>>>) -> Element<'a, ()> {
    let seen = Rc::clone(seen);
    animated(target, 120 * MS, Curve::Linear, move |v: f32| {
        seen.borrow_mut().push(v);
        Space::new().width(10).height(10).into()
    })
    .into()
}

fn window() -> Frames {
    Frames::new(Size::new(200.0, 100.0))
}

#[test]
fn an_animated_value_moves_to_its_new_target_and_then_rests() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let last = || *seen.borrow().last().expect("built");
    let mut window = window();
    let t0 = Instant::now();

    // The first target shows at once, and nothing moves.
    assert!(!window.frame(recorded(0.0, &seen), &[], t0));
    assert_eq!(last(), 0.0);

    // A new target: it starts where it was, and asks for frames.
    assert!(window.frame(recorded(1.0, &seen), &[], t0));
    assert_eq!(last(), 0.0, "start");
    assert!(window.frame(recorded(1.0, &seen), &[], t0 + 60 * MS));
    assert!((last() - 0.5).abs() < 1e-3, "middle: {}", last());
    // At its end it rests, and asks for no more frames.
    assert!(!window.frame(recorded(1.0, &seen), &[], t0 + 120 * MS));
    assert_eq!(last(), 1.0, "end");
    assert!(!window.frame(recorded(1.0, &seen), &[], t0 + 500 * MS));
}

#[test]
fn an_animated_value_retargeted_mid_way_turns_from_where_it_is() {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let last = || *seen.borrow().last().expect("built");
    let mut window = window();
    let t0 = Instant::now();
    window.frame(recorded(0.0, &seen), &[], t0);
    window.frame(recorded(1.0, &seen), &[], t0);
    window.frame(recorded(1.0, &seen), &[], t0 + 30 * MS);
    assert!((last() - 0.25).abs() < 1e-3);
    // Back to 0 from 0.25, over the whole 120 ms.
    window.frame(recorded(0.0, &seen), &[], t0 + 30 * MS);
    window.frame(recorded(0.0, &seen), &[], t0 + 90 * MS);
    assert!((last() - 0.125).abs() < 1e-3, "{}", last());
    window.frame(recorded(0.0, &seen), &[], t0 + 150 * MS);
    assert_eq!(last(), 0.0);
}

const REST: Color = Color::from_rgb(0.2, 0.2, 0.2);
const HOVER: Color = Color::from_rgb(1.0, 0.4, 0.2);

/// A 100 × 40 [`AnimatedContainer`] at the window's top left, filled
/// [`REST`], [`HOVER`] while hovered.
fn hover_box<'a>() -> Element<'a, ()> {
    animated_container(Space::new().width(100).height(40), 120 * MS)
        .style(|hovered| Decoration::fill(if hovered { HOVER } else { REST }, 0.0))
        .into()
}

#[test]
fn an_animated_container_follows_the_pointer_over_its_duration() {
    let mut window = window();
    let t0 = Instant::now();
    let inside = Point::new(50.0, 20.0);
    assert!(!window.frame(hover_box(), &[], t0));
    assert!(near(window.pixel(inside), REST));

    window.point_at(inside);
    assert!(window.frame(hover_box(), &[], t0), "it moves");
    assert!(near(window.pixel(inside), REST), "start");
    assert!(window.frame(hover_box(), &[], t0 + 60 * MS));
    assert!(
        near(window.pixel(inside), REST.lerp(HOVER, 0.5)),
        "middle: {:?}",
        window.pixel(inside)
    );
    assert!(!window.frame(hover_box(), &[], t0 + 120 * MS), "and rests");
    assert!(near(window.pixel(inside), HOVER), "end");

    // Out again, back the same way.
    window.point_at(Point::new(150.0, 90.0));
    window.frame(hover_box(), &[], t0 + 200 * MS);
    window.frame(hover_box(), &[], t0 + 260 * MS);
    assert!(near(window.pixel(inside), HOVER.lerp(REST, 0.5)));
    window.frame(hover_box(), &[], t0 + 320 * MS);
    assert!(near(window.pixel(inside), REST));
}

#[test]
fn an_ink_hover_fades_its_highlight_in_over_50_ms() {
    let mut window = window();
    let t0 = Instant::now();
    let inside = Point::new(50.0, 20.0);
    let row = || ink_hover::<()>(Space::new().width(100).height(40), HOVER, 0.0);
    window.frame(row(), &[], t0);
    assert!(near(window.pixel(inside), BACKGROUND), "none at rest");
    window.point_at(inside);
    window.frame(row(), &[], t0);
    assert!(near(window.pixel(inside), BACKGROUND), "start");
    window.frame(row(), &[], t0 + 25 * MS);
    let half = over(Color { a: 0.5, ..HOVER }, BACKGROUND);
    assert!(near(window.pixel(inside), half), "middle: alpha only");
    assert!(!window.frame(row(), &[], t0 + 50 * MS));
    assert!(near(window.pixel(inside), HOVER), "end");
}

#[test]
fn an_ink_press_fades_its_highlight_in_over_200_ms_and_out_from_where_it_got() {
    let mut window = window();
    let t0 = Instant::now();
    let inside = Point::new(50.0, 20.0);
    let row = || ink_hover::<()>(Space::new().width(100).height(40), HOVER, 0.0);
    // Hovered all the way first, so only the pressed highlight moves.
    window.point_at(inside);
    window.frame(row(), &[], t0);
    window.frame(row(), &[], t0 + 50 * MS);
    let hovered = HOVER;
    let pressed = |a: f32| {
        over(
            Color {
                a: INK_HIGHLIGHT.a * a,
                ..INK_HIGHLIGHT
            },
            hovered,
        )
    };
    assert!(
        near(window.pixel(inside), hovered),
        "no press: the hover alone"
    );

    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let t1 = t0 + 100 * MS;
    assert!(
        window.frame(row(), std::slice::from_ref(&press), t1),
        "asks for frames"
    );
    assert!(near(window.pixel(inside), pressed(0.0)), "start");
    window.frame(row(), &[], t1 + 100 * MS);
    assert!(near(window.pixel(inside), pressed(0.5)), "middle");
    window.frame(row(), &[], t1 + 200 * MS);
    assert!(near(window.pixel(inside), pressed(1.0)), "end");
    // Released: back over 200 ms; released halfway in, over half that.
    let t2 = t1 + 300 * MS;
    window.frame(row(), std::slice::from_ref(&release), t2);
    window.frame(row(), &[], t2 + 100 * MS);
    assert!(near(window.pixel(inside), pressed(0.5)), "going");
    assert!(!window.frame(row(), &[], t2 + 200 * MS), "rests");
    assert!(near(window.pixel(inside), hovered), "gone");
    let t3 = t2 + 300 * MS;
    window.frame(row(), std::slice::from_ref(&press), t3);
    window.frame(row(), std::slice::from_ref(&release), t3 + 100 * MS);
    window.frame(row(), &[], t3 + 150 * MS);
    assert!(near(window.pixel(inside), pressed(0.25)), "a quick tap");
    assert!(!window.frame(row(), &[], t3 + 200 * MS));
    assert!(near(window.pixel(inside), hovered));
}

#[test]
fn an_ink_press_that_wanders_off_lets_its_highlight_go() {
    let mut window = window();
    let t0 = Instant::now();
    let inside = Point::new(50.0, 20.0);
    let row = || ink_hover::<()>(Space::new().width(100).height(40), HOVER, 0.0);
    window.point_at(inside);
    window.frame(row(), &[], t0);
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    window.frame(row(), std::slice::from_ref(&press), t0 + 50 * MS);
    window.frame(row(), &[], t0 + 150 * MS);
    assert!(!near(window.pixel(inside), HOVER), "pressed");
    // 20 px away, past the slop: cancelled, as a tap recognizer did.
    window.point_at(Point::new(70.0, 20.0));
    window.frame(row(), &[], t0 + 150 * MS);
    assert!(!window.frame(row(), &[], t0 + 250 * MS));
    assert!(near(window.pixel(Point::new(70.0, 20.0)), HOVER));
}

#[test]
fn a_padding_or_alignment_change_relays_out_over_its_duration() {
    let mut window = window();
    let t0 = Instant::now();
    let view = |right: bool| -> Element<'_, ()> {
        let dot = animated_container(Space::new().width(10).height(10), 120 * MS)
            .decoration(Decoration::fill(HOVER, 0.0));
        animated_container(dot, 120 * MS)
            .width(110)
            .height(10)
            .align((if right { 1.0 } else { -1.0 }, 0.0))
            .into()
    };
    let filled = |window: &Frames, x: f32| near(window.pixel(Point::new(x, 5.0)), HOVER);
    assert!(!window.frame(view(false), &[], t0));
    assert!(filled(&window, 5.0) && !filled(&window, 55.0));
    assert!(window.frame(view(true), &[], t0));
    assert!(filled(&window, 5.0), "start");
    assert!(window.frame(view(true), &[], t0 + 60 * MS));
    assert!(filled(&window, 55.0) && !filled(&window, 5.0), "middle");
    assert!(!window.frame(view(true), &[], t0 + 120 * MS));
    assert!(filled(&window, 105.0) && !filled(&window, 55.0), "end");
}

#[test]
fn a_container_decoration_moves_by_its_curve() {
    let t0 = Instant::now();
    let rest = Decoration::boxed(Color::BLACK, 10.0, REST, 1.0);
    let hover = Decoration::boxed(Color::BLACK, 10.0, HOVER, 2.0);
    let look = |decoration| Look {
        decoration: Some(decoration),
        padding: Padding::ZERO,
        align: (-1.0, -1.0),
    };
    let mut state = State::new(look(rest), 120 * MS, Curve::EaseOut);
    let mut messages: Vec<()> = Vec::new();
    let mut shell = Shell::new(&mut messages);
    state.frame(look(hover), Curve::EaseOut, t0, &mut shell);
    let at = |t: Duration| state.motion.value(t0 + t).decoration.expect("a decoration");
    assert_eq!(at(Duration::ZERO), rest, "start");
    let k = Curve::EaseOut.transform(0.5);
    let mid = at(60 * MS);
    assert!(
        (mid.border.r - REST.r.lerp(HOVER.r, k)).abs() < 1e-3,
        "middle"
    );
    assert!((mid.border_width - 1.0.lerp(2.0, k)).abs() < 1e-3);
    assert_eq!(at(120 * MS), hover, "end");
}

// The pressed highlight of a button that a menu had opened over stayed as
// it was, its release the menu's.
#[test]
fn a_held_highlight_goes_as_its_press_does() {
    use crate::ui::core::widgets::one_button;
    one_button::let_go();
    let button = |button, down| {
        Event::Mouse(if down {
            mouse::Event::ButtonPressed(button)
        } else {
            mouse::Event::ButtonReleased(button)
        })
    };
    let view = || -> Element<'_, ()> {
        let content = Space::new().width(100).height(40);
        crate::ui::core::widgets::held_modifiers::track(ink_well(
            content,
            Color::TRANSPARENT,
            Color::WHITE,
            0.0,
        ))
    };
    let mut window = Frames::new(Size::new(100.0, 40.0));
    let at = Point::new(50.0, 20.0);
    window.point_at(at);
    let t0 = Instant::now();
    window.frame(view(), &[button(mouse::Button::Left, true)], t0);
    window.frame(view(), &[], t0 + 200 * MS);
    let other = [true, false].map(|down| button(mouse::Button::Right, down));
    window.frame(view(), &other, t0 + 210 * MS);
    window.frame(view(), &[], t0 + 500 * MS);
    assert!(near(window.pixel(at), Color::WHITE), "still held");
    let up = button(mouse::Button::Left, false);
    window.frame(view(), &[up], t0 + 510 * MS);
    window.frame(view(), &[], t0 + 800 * MS);
    assert!(near(window.pixel(at), BACKGROUND), "let go");
}
