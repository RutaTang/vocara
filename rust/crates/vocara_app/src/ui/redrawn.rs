//! What a frame draws again. Something small that moves for as long as work
//! runs (a spinner, most of all) must cost little: the software renderer
//! draws only what changed since the last frame, and a canvas whose picture
//! has not changed hands the renderer the one it has, where one drawn anew
//! has the Mac's cut into triangles again, sixty times a second.

use iced::time::Instant;
use iced::{Element, Point, Rectangle, Renderer, Size};
use iced_renderer::fallback;
use iced_renderer::graphics::Viewport;
use iced_renderer::tiny_skia::tiny_skia::{Mask, PixmapMut};
use iced_renderer::tiny_skia::{self as software, Effect, Item, Layer, Primitive};

use crate::ui::core::widgets::animated::testing::{Frames, BACKGROUND};

/// The software renderer in `renderer`, a window's drawn in software.
fn software(renderer: &mut Renderer) -> &mut software::Renderer {
    match renderer {
        fallback::Renderer::Secondary(renderer) => renderer,
        fallback::Renderer::Primary(_) => {
            panic!("a window drawn by a GPU: `Frames::in_software` has it drawn without")
        }
    }
}

/// A window's pixels, kept from one frame to the next as the window's own
/// surface keeps them.
pub(crate) struct Surface {
    size: Size,
    pixels: Vec<u8>,
    /// What they show; nothing yet at first.
    layers: Option<Vec<Layer>>,
}

impl Surface {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            pixels: vec![0; size.width as usize * size.height as usize * 4],
            layers: None,
        }
    }

    /// Draws the last of `frames` where it differs from the one before, as
    /// the window does (`iced_tiny_skia::window::compositor::present`):
    /// where that is.
    pub fn draw(&mut self, frames: &mut Frames) -> Vec<Rectangle> {
        let renderer = software(frames.renderer());
        let window = Rectangle::with_size(self.size);
        let layers = renderer.layers().to_vec();
        let differs = match &self.layers {
            Some(last) => Layer::damaged(last, &layers, window),
            None => vec![window],
        };
        self.layers = Some(layers);
        let (width, height) = (self.size.width as u32, self.size.height as u32);
        renderer.draw(
            &mut PixmapMut::from_bytes(&mut self.pixels, width, height).expect("a window's worth"),
            &mut Mask::new(width, height).expect("a mask"),
            &Viewport::with_physical_size(Size::new(width, height), 1.0),
            &differs,
            BACKGROUND,
        );
        differs
    }

    /// Where the pixels differ from `whole`: the same frame drawn all over
    /// again ([`Frames::pixels`]).
    pub fn unlike(&self, whole: &[u8]) -> Option<Rectangle> {
        // The surface's pixels are blue first; one drawn through a clip has
        // its blends rounded another way.
        apart(&self.pixels, whole, self.size, |a, b| {
            a[2].abs_diff(b[0]) > 4 || a[1].abs_diff(b[1]) > 4 || a[0].abs_diff(b[2]) > 4
        })
    }
}

/// Where the pixels of two windows, both `size`, `differ`.
pub(crate) fn apart(
    a: &[u8],
    b: &[u8],
    size: Size,
    differ: impl Fn(&[u8; 4], &[u8; 4]) -> bool,
) -> Option<Rectangle> {
    let width = size.width as usize;
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (a, b))| differ(a, b))
        .map(|(i, _)| {
            let at = Point::new((i % width) as f32, (i / width) as f32);
            Rectangle::new(at, Size::new(1.0, 1.0))
        })
        .reduce(|a, b| a.union(&b))
}

/// What a view shows: its first frame, in a window of its own.
pub(crate) struct Picture {
    size: Size,
    pixels: Vec<u8>,
}

impl Picture {
    pub fn of<'a, M: 'a>(view: Element<'a, M>, size: Size, at: Instant) -> Self {
        let mut frames = Frames::in_software(size);
        frames.record(view, at);
        frames.shoot();
        Self {
            size,
            pixels: frames.pixels().to_vec(),
        }
    }

    /// Where it differs from `other`, of the same size.
    pub fn unlike(&self, other: &Picture) -> Option<Rectangle> {
        apart(&self.pixels, &other.pixels, self.size, |a, b| a != b)
    }
}

/// Where the last of `frames` drew a canvas anew, not from its cache.
pub(crate) fn drawn_anew(frames: &mut Frames) -> Vec<Rectangle> {
    fn collect(layers: &[Layer], into: &mut Vec<Rectangle>) {
        for layer in layers {
            match &layer.effect {
                Some(Effect::Group(group)) => collect(group.layers.as_slice(), into),
                Some(Effect::Clip(clip)) => collect(clip.layers.as_slice(), into),
                Some(Effect::Backdrop(_)) | None => {}
            }
            into.extend(layer.primitives.iter().filter_map(|item| match item {
                Item::Group(drawn, bounds, _) if !drawn.is_empty() => {
                    bounds.intersection(&layer.bounds)
                }
                _ => None,
            }));
        }
    }
    let mut anew = Vec::new();
    collect(software(frames.renderer()).layers(), &mut anew);
    anew
}

/// How many points each path has that the last of `frames` shows, drawn anew
/// or from its cache.
pub(crate) fn points_drawn(frames: &mut Frames) -> Vec<usize> {
    fn collect(layers: &[Layer], into: &mut Vec<usize>) {
        for layer in layers {
            match &layer.effect {
                Some(Effect::Group(group)) => collect(group.layers.as_slice(), into),
                Some(Effect::Clip(clip)) => collect(clip.layers.as_slice(), into),
                Some(Effect::Backdrop(_)) | None => {}
            }
            for item in &layer.primitives {
                into.extend(item.as_slice().iter().map(|primitive| {
                    let (Primitive::Fill { path, .. } | Primitive::Stroke { path, .. }) = primitive;
                    path.len()
                }));
            }
        }
    }
    let mut points = Vec::new();
    collect(software(frames.renderer()).layers(), &mut points);
    points
}

#[cfg(test)]
mod tests {
    use iced::advanced::text::Alignment;
    use iced::alignment::Vertical;
    use iced::time::Instant;
    use iced::widget::text_editor::{self, Action, Edit};
    use iced::widget::{canvas, column, container, row, stack, text, Space};
    use iced::{mouse, Color, Element, Event, Length, Padding, Pixels, Shadow, Theme, Vector};

    use super::*;
    use crate::ui::core::theme::{type_scale, Studio};
    use crate::ui::core::widgets::animated::testing::MS;
    use crate::ui::core::widgets::opacity_layer::opacity_layer;
    use crate::ui::core::widgets::studio_hint::{spinner, studio_hint};
    use crate::ui::core::widgets::studio_text::studio_text;
    use crate::ui::core::widgets::text_field::{self, text_input, Content};
    use crate::ui::random_pages::{self, Page, Random};

    const SIZE: Size = Size::new(400.0, 300.0);

    /// A window of labels (one longer than its box, some half shown), a card
    /// that casts a shadow, and a spinner 16 px in from the bottom right.
    fn window<'a>(label: &'a str, down: f32) -> Element<'a, ()> {
        let card = container(studio_text(label))
            .width(60)
            .height(24)
            .clip(true)
            .style(|_| container::Style {
                background: Some(Color::from_rgb8(0x30, 0x30, 0x38).into()),
                shadow: Shadow {
                    color: Color::BLACK,
                    offset: Vector::new(0.0, 4.0),
                    blur_radius: 12.0,
                },
                ..container::Style::default()
            });
        container(column![
            studio_text("A title").size(Pixels(20.0)),
            opacity_layer(0.5, studio_text("Half shown")),
            Space::new().height(down),
            card,
            Space::new().height(Length::Fill),
            row![
                Space::new().width(Length::Fill),
                spinner(24.0, 2.0, Color::WHITE)
            ],
        ])
        .padding(16)
        .style(|_| container::Style {
            background: Some(Color::from_rgb8(0x60, 0x40, 0x40).into()),
            ..container::Style::default()
        })
        .into()
    }

    /// The spinner's box, with its stroke and what is shaded beside it.
    const SPINNER: Rectangle = Rectangle {
        x: 400.0 - 16.0 - 24.0 - 4.0,
        y: 300.0 - 16.0 - 24.0 - 4.0,
        width: 24.0 + 8.0,
        height: 24.0 + 8.0,
    };

    // Any label in the window had all of it painted again, sixty times a
    // second while a spinner turned.
    #[test]
    fn a_spinners_frame_draws_its_own_box_again_and_no_more() {
        let mut frames = Frames::in_software(SIZE);
        let mut surface = Surface::new(SIZE);
        frames.record(window("Card", 0.0), Instant::now());
        surface.draw(&mut frames);
        // It turns from when it came up, in that frame.
        let start = Instant::now();
        for i in 1..10 {
            frames.record(window("Card", 0.0), start + 16 * i * MS);
            let drew = surface.draw(&mut frames);
            assert!(!drew.is_empty(), "it turns");
            for drawn in drew.into_iter().chain(drawn_anew(&mut frames)) {
                assert!(drawn.is_within(&SPINNER), "{drawn:?}");
            }
        }
    }

    // The caret has a layer of its own, which its blink took from the list or
    // put back: all the layers after it, and all of its field, were painted
    // again, twice a second for as long as a field had the keyboard.
    #[test]
    fn a_carets_blink_draws_the_caret_again_and_no_more() {
        let content = Content::with_text("one\ntwo");
        let field = |multi_line: bool| -> Element<'_, ()> {
            if multi_line {
                let field = text_field::text_editor(&content).on_action(|_| ());
                return field.height(60).into();
            }
            text_input("Search", "one two").on_input(|_| ()).into()
        };
        for multi_line in [false, true] {
            let view = || {
                let under = opacity_layer(0.5, studio_text("Half shown"));
                column![field(multi_line), studio_text("A label"), under]
            };
            let mut frames = Frames::in_software(SIZE);
            let mut surface = Surface::new(SIZE);
            let button = mouse::Button::Left;
            let click = [
                mouse::Event::ButtonPressed(button),
                mouse::Event::ButtonReleased(button),
            ];
            frames.point_at(Point::new(30.0, 14.0));
            frames.frame(view(), &click.map(Event::Mouse), Instant::now());
            // Its blink starts at the click.
            let start = Instant::now();
            let mut shown = 0;
            let blinks = (0..5).map(|blink| start + (100 + 500 * blink) * MS);
            frames.record_each(view(), blinks, |frames| {
                let drew = surface.draw(frames);
                shown += 1;
                if shown == 1 {
                    return;
                }
                let [caret] = drew[..] else {
                    panic!("one caret, not {drew:?}, multi-line {multi_line}");
                };
                // 2 by 19 points, and what is shaded beside it.
                assert!(caret.width <= 6.0 && caret.height <= 24.0, "{caret:?}");
                frames.shoot();
                assert_eq!(surface.unlike(frames.pixels()), None);
            });
            assert_eq!(shown, 5);
        }
    }

    // Drawn only where it changed, a window still shows what it would drawn
    // whole: what moved leaves nothing behind (a shadow, a stroke's edge),
    // and what is under or beside it is there.
    #[test]
    fn a_window_drawn_where_it_changed_is_the_window_drawn_whole() {
        let mut frames = Frames::in_software(SIZE);
        let mut surface = Surface::new(SIZE);
        let start = Instant::now();
        let changes = [
            ("Card", 0.0),
            ("Card", 10.5),
            ("Another card", 10.5),
            ("Another card", 60.0),
            ("Card", 0.0),
        ];
        for (i, (label, down)) in changes.into_iter().enumerate() {
            frames.record(window(label, down), start + 40 * i as u32 * MS);
            surface.draw(&mut frames);
            frames.shoot();
            assert_eq!(surface.unlike(frames.pixels()), None, "{label} at {down}");
        }
    }

    /// Draws each of `views` over the one before it, where they differ, and
    /// checks that the window shows what it would drawn whole.
    fn shows_each_as_drawn_whole<'a>(what: &str, views: impl IntoIterator<Item = Element<'a, ()>>) {
        let mut frames = Frames::in_software(SIZE);
        let mut surface = Surface::new(SIZE);
        let at = Instant::now();
        for (i, view) in views.into_iter().enumerate() {
            frames.record(view, at);
            surface.draw(&mut frames);
            frames.shoot();
            assert_eq!(surface.unlike(frames.pixels()), None, "{what}, frame {i}");
        }
    }

    // In a line as tall as its letters a "g" shades the row under the line's
    // box. Drawn again within that box alone, a label was painted over what
    // was left of it there, darker at every change.
    #[test]
    fn a_label_drawn_again_is_not_drawn_over_itself() {
        let label = |color: Color, down: f32| {
            let label = text("Analyzing…")
                .size(type_scale::AXIS)
                .line_height(1.0)
                .color(color);
            column![Space::new().height(down), label].into()
        };
        for down in [10.0, 10.25, 10.5, 10.75] {
            let colors = [Studio::TEXT_FAINT, Color::WHITE, Studio::TEXT_FAINT];
            shows_each_as_drawn_whole(
                &format!("down {down}"),
                colors.map(|color| label(color, down)),
            );
        }
    }

    /// A text in the middle of a canvas.
    struct Centered(&'static str, Alignment, Vertical);

    impl canvas::Program<()> for Centered {
        type State = ();

        fn draw(
            &self,
            _: &(),
            renderer: &Renderer,
            _: &Theme,
            bounds: Rectangle,
            _: mouse::Cursor,
        ) -> Vec<canvas::Geometry> {
            let mut frame = canvas::Frame::new(renderer, bounds.size());
            frame.fill_text(canvas::Text {
                content: self.0.into(),
                position: frame.center(),
                color: Color::WHITE,
                align_x: self.1,
                align_y: self.2,
                ..canvas::Text::default()
            });
            vec![frame.into_geometry()]
        }
    }

    // Only what lies right of and under the point a text is set at was drawn
    // again, whatever side of it the text is on.
    #[test]
    fn a_canvas_text_that_changes_leaves_nothing_of_itself_behind() {
        for x in [Alignment::Left, Alignment::Center, Alignment::Right] {
            for y in [Vertical::Top, Vertical::Center, Vertical::Bottom] {
                shows_each_as_drawn_whole(
                    &format!("{x:?} {y:?}"),
                    ["going", "7", "going"].map(|content| {
                        canvas(Centered(content, x, y))
                            .width(300)
                            .height(200)
                            .into()
                    }),
                );
            }
        }
    }

    #[test]
    fn a_field_typed_in_is_not_drawn_over_itself() {
        for down in [10.0, 10.25, 10.5, 10.75] {
            let mut content = text_editor::Content::<Renderer>::new();
            let mut frames = Frames::in_software(SIZE);
            let mut surface = Surface::new(SIZE);
            for letter in "gyg jq".chars() {
                content.perform(Action::Edit(Edit::Insert(letter)));
                let field = iced::widget::text_editor(&content)
                    .size(type_scale::AXIS)
                    .line_height(1.0)
                    .padding(0);
                let view: Element<'_, ()> = column![Space::new().height(down), field].into();
                frames.record(view, Instant::now());
                surface.draw(&mut frames);
                frames.shoot();
                assert_eq!(
                    surface.unlike(frames.pixels()),
                    None,
                    "{letter}, down {down}"
                );
            }
        }
    }

    // Each of the parts of a page that slides was painted where it had been
    // and where it was, those beside them with them: the window four times
    // over, a second for a frame of a song's page.
    #[test]
    fn a_page_that_slides_is_not_drawn_many_times_over() {
        const WINDOW: Size = Size::new(1200.0, 800.0);
        let page = |across: f32| -> Element<'_, ()> {
            let rows = (0..24).map(|i| {
                let cells = (0..6).map(|j| {
                    let cell = container(studio_text(format!("Cell {i}, {j}")));
                    let cell = cell.width(150).height(24).padding(4);
                    cell.style(container::bordered_box).into()
                });
                row(cells).spacing(24).into()
            });
            row![Space::new().width(across), column(rows).spacing(8)].into()
        };
        let mut frames = Frames::in_software(WINDOW);
        let mut surface = Surface::new(WINDOW);
        for across in [0.0, 25.0, 60.0, 110.0] {
            frames.record(page(across), Instant::now());
            let drew = surface.draw(&mut frames);
            let windows =
                drew.iter().map(Rectangle::area).sum::<f32>() / WINDOW.width / WINDOW.height;
            assert!(windows <= 1.0, "{windows} windows, {across} across");
            frames.shoot();
            assert_eq!(surface.unlike(frames.pixels()), None, "{across} across");
        }
    }

    // Where a label's place in the list was taken by a chart's title, the
    // title was drawn again where the label's own place would have it, not
    // on its chart: it stayed out until something there was drawn again.
    #[test]
    fn a_chart_in_place_of_a_label_shows_its_title() {
        let page = |shown: Element<'static, ()>| {
            let beside = Space::new().width(40);
            container(row![beside, shown]).padding(Padding::ZERO.top(120))
        };
        let label = || studio_text("Analyzing…").into();
        let chart = || {
            canvas(Centered("Sung range", Alignment::Left, Vertical::Top))
                .width(300)
                .height(100)
                .into()
        };
        shows_each_as_drawn_whole(
            "a label, a chart, a label",
            [label(), chart(), label()].map(|shown| page(shown).into()),
        );
    }

    // Likewise a hint that took a shorter one's place, and the place in the
    // list of its spinner, a canvas without a text: its middle alone was
    // drawn, as wide as the shorter one had been.
    #[test]
    fn a_hint_in_place_of_a_shorter_one_shows_all_of_itself() {
        let hint = |text: &str, spinner| studio_hint(text).spinner(spinner).into();
        let long = "Analysis is available for recorded takes (WAV).\nSwitch to Live.";
        shows_each_as_drawn_whole(
            "a hint, a longer one, the first",
            [
                hint("Analyzing…", true),
                hint(long, false),
                hint("Analyzing…", true),
            ],
        );
    }

    // A canvas moved with the same texts on it had them stay where they were.
    #[test]
    fn a_canvas_that_moves_takes_its_text_along() {
        let at = |down: f32| {
            let chart = canvas(Centered("Vibrato", Alignment::Left, Vertical::Top));
            column![Space::new().height(down), chart.width(300).height(100)]
        };
        shows_each_as_drawn_whole("moved", [0.0, 60.0, 90.0].map(|down| at(down).into()));
    }

    /// A waveform as loud as they come, all over its canvas.
    struct Loud;

    impl canvas::Program<()> for Loud {
        type State = ();

        fn draw(
            &self,
            _: &(),
            renderer: &Renderer,
            _: &Theme,
            bounds: Rectangle,
            _: mouse::Cursor,
        ) -> Vec<canvas::Geometry> {
            let mut frame = canvas::Frame::new(renderer, bounds.size());
            let all = canvas::Path::rectangle(Point::ORIGIN, bounds.size());
            frame.fill(&all, Color::WHITE);
            vec![frame.into_geometry()]
        }
    }

    // A take's clip ends inside a pixel. Drawn again in part, its waveform
    // lost what it shades of that pixel, and drawn whole it did not.
    #[test]
    fn what_ends_inside_a_pixel_ends_there_however_much_is_drawn() {
        for end in [200.1, 200.3, 200.5, 200.7, 200.9] {
            let view = |shade: f32| -> Element<'_, ()> {
                let wave = canvas(Loud).width(Length::Fill).height(20);
                let clip = container(wave).width(end - 10.0).clip(true);
                let over = container(Space::new().width(60).height(20))
                    .style(move |_| Color::from_rgba(0.0, 0.0, 0.0, shade).into());
                stack![
                    row![Space::new().width(10), opacity_layer(0.6, clip)],
                    row![Space::new().width(170), over],
                ]
                .into()
            };
            shows_each_as_drawn_whole(&format!("to {end}"), [0.0, 0.2, 0.0].map(view));
        }
    }

    // Whatever a page was before, drawn over it where the two differ it
    // shows what it would drawn whole.
    #[test]
    fn random_pages_drawn_over_one_another_are_those_drawn_whole() {
        for seed in 0..60 {
            let mut random = Random::new(seed);
            let mut page = Page::new(&mut random);
            let mut frames = Frames::in_software(random_pages::SIZE);
            let mut surface = Surface::new(random_pages::SIZE);
            for turned in 0..12 {
                frames.record(page.view(), Instant::now());
                surface.draw(&mut frames);
                frames.shoot();
                let unlike = surface.unlike(frames.pixels());
                assert_eq!(
                    unlike, None,
                    "page {seed}, turned {turned} times: {page:#?}"
                );
                page.turn(&mut random);
            }
        }
    }
}
