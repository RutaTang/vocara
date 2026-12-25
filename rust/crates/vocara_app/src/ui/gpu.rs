//! What the renderer a Mac draws with (`iced_wgpu`) makes of a window. The
//! other tests' windows are drawn by the software renderer wherever there is
//! no GPU, and what the two keep from one frame to the next is not alike: a
//! canvas's picture stays prepared here for as long as nothing it was
//! prepared for changes. So a window that has changed is held against a
//! fresh one that shows the same. Without a GPU, or a Vulkan driver that
//! stands in for one, these tests pass having tried nothing
//! ([`Frames::on_a_gpu`] says so).

use std::time::Duration;

use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::renderer::Headless;
use iced::advanced::text::Alignment;
use iced::advanced::Renderer as _;
use iced::alignment::Vertical;
use iced::time::Instant;
use iced::widget::canvas::{LineCap, Path, Program, Stroke};
use iced::widget::{canvas, column, scrollable, Space};
use iced::{mouse, Color, Element, Length, Pixels, Point, Rectangle, Renderer, Size, Theme};

use super::random_pages::{self, Page, Random};
use super::redrawn::apart;
use crate::ui::core::theme::app_theme;
use crate::ui::core::widgets::animated::testing::Frames;
use crate::ui::core::widgets::painter::{draw_dots, KeyedCache};
use crate::ui::core::widgets::studio_hint::studio_hint;

const SIZE: Size = Size::new(400.0, 300.0);

/// A window of `size`, on a display `scale` pixels to the point.
#[derive(Debug, Clone, Copy)]
pub(crate) struct On(pub Size, pub f32);

/// A window drawn by the renderer a Mac draws with, as it changes.
pub(crate) struct Kept {
    frames: Frames,
    /// The most pixels it is ever given.
    largest: Size,
}

impl Kept {
    /// None where nothing here can run that renderer.
    pub fn new(largest: Size) -> Option<Self> {
        let frames = Self::window(largest)?;
        Some(Self { frames, largest })
    }

    /// A window that has shown a shape at its `largest`: the renderer draws
    /// shapes on a surface as large as any it needed so far, and one of
    /// another size rounds a corner here and there another way.
    fn window(largest: Size) -> Option<Frames> {
        let mut frames = Frames::on_a_gpu(largest)?;
        frames.record(labels(280.0), Instant::now());
        frames.shoot();
        Some(frames)
    }

    /// Draws `view` next, the window now `on`, and fails where it is not
    /// what a fresh window shows.
    pub fn shows_what_a_fresh_window_does<'a, M: 'a>(
        &mut self,
        what: &str,
        on: On,
        view: impl Fn() -> Element<'a, M>,
    ) {
        let On(size, scale) = on;
        let start = Instant::now();
        let mut fresh = Self::window(self.largest).expect("a second window");
        for frames in [&mut self.frames, &mut fresh] {
            frames.resize(size, scale);
            // Whatever moves comes to rest first.
            let (mut at, rested) = (start, start + Duration::from_secs(60));
            frames.record(view(), at);
            while let Some(next) = frames.next(at).filter(|next| *next < rested) {
                at = next;
                frames.record(view(), at);
            }
            frames.shoot();
        }
        let shades = fresh.pixels().as_chunks::<4>().0;
        assert!(shades.iter().any(|shade| *shade != shades[0]), "{what}");
        let pixels = Size::new(size.width * scale, size.height * scale);
        let apart = apart(self.frames.pixels(), fresh.pixels(), pixels, |a, b| a != b);
        assert_eq!(apart, None, "{what}, {on:?}");
    }
}

/// Labels down a canvas and dots under each, its picture kept.
struct Labels;

impl Program<()> for Labels {
    type State = KeyedCache<()>;

    fn draw(
        &self,
        kept: &KeyedCache<()>,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        vec![kept.draw(renderer, bounds.size(), (), |frame| {
            for (i, label) in ["20", "100", "1k", "10k"].into_iter().enumerate() {
                for y in [0.0, 90.0, 190.0] {
                    frame.fill_text(canvas::Text {
                        content: label.into(),
                        position: Point::new(20.0 + 90.0 * i as f32, y),
                        color: Color::WHITE,
                        size: Pixels(10.0),
                        align_x: Alignment::Left,
                        align_y: Vertical::Top,
                        ..canvas::Text::default()
                    });
                    let dots =
                        (0..20).map(|x| Point::new(100.0 * i as f32 + 3.0 * x as f32, y + 15.0));
                    draw_dots(frame, dots, 1.4, Color::WHITE);
                }
            }
        })]
    }
}

fn labels<'a>(height: f32) -> Element<'a, ()> {
    canvas(Labels).width(Length::Fill).height(height).into()
}

// The labels a kept picture had past the edge of the view it is in were left
// out when it was prepared, and stayed out once the view had grown over them:
// the equalizer came up from under the dock without its axis.
#[test]
fn a_kept_pictures_labels_come_into_view_with_it() {
    let Some(mut window) = Kept::new(SIZE) else {
        return;
    };
    for height in [30.0, 100.0, 40.0, 250.0] {
        let what = format!("in a view {height} tall");
        window.shows_what_a_fresh_window_does(&what, On(SIZE, 1.0), || {
            scrollable(labels(280.0)).width(400).height(height).into()
        });
    }
}

#[test]
fn a_kept_pictures_labels_come_into_view_as_the_window_grows() {
    let Some(mut frames) = Frames::on_a_gpu(SIZE) else {
        return;
    };
    // What the labels are in reaches past the window, and stays as it is.
    let bounds = Rectangle::with_size(Size::new(400.0, 280.0));
    let mut show = |height: f32, kept: &KeyedCache<()>| {
        let renderer = frames.renderer();
        renderer.reset(bounds);
        let nowhere = mouse::Cursor::Unavailable;
        let picture = Labels.draw(kept, renderer, &app_theme(), bounds, nowhere);
        renderer.with_layer(bounds, |renderer| {
            for drawn in picture {
                renderer.draw_geometry(drawn);
            }
        });
        renderer.screenshot(Size::new(400, height as u32), 1.0, Color::BLACK)
    };
    let kept = KeyedCache::default();
    show(30.0, &kept);
    let (kept, fresh) = (show(280.0, &kept), show(280.0, &KeyedCache::default()));
    assert_eq!(apart(&kept, &fresh, bounds.size(), |a, b| a != b), None);
}

// Moved to a display with other pixels, a window is drawn for those.
#[test]
fn a_kept_picture_is_drawn_for_the_display_it_is_on() {
    let Some(mut window) = Kept::new(SIZE * 2.0) else {
        return;
    };
    for scale in [1.0, 2.0, 1.5, 1.0] {
        let what = format!("{scale} pixels to the point");
        window.shows_what_a_fresh_window_does(&what, On(SIZE, scale), || {
            column![Space::new().height(7), labels(200.0)].into()
        });
    }
}

/// What a canvas's test draws.
struct Drawing<F>(F);

impl<F: Fn(&mut canvas::Frame)> Program<()> for Drawing<F> {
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
        (self.0)(&mut frame);
        vec![frame.into_geometry()]
    }
}

/// Fails where the renderer a Mac draws with makes anything else of a
/// canvas, in a view 100 px tall, by the first of `ways` than by the second.
fn draws_the_same(ways: [&dyn Fn(&mut canvas::Frame); 2]) {
    let mut pictures = Vec::new();
    for way in ways {
        let Some(mut frames) = Frames::on_a_gpu(SIZE) else {
            return;
        };
        let canvas = canvas(Drawing(way)).width(400).height(280);
        let view: Element<'_, ()> = scrollable(canvas).width(400).height(100).into();
        frames.record(view, Instant::now());
        frames.shoot();
        pictures.push(frames.pixels().to_vec());
    }
    let [one, other] = &pictures[..] else {
        unreachable!("two ways");
    };
    assert!(one.iter().any(|&shade| shade > 0 && shade < 0xff));
    assert_eq!(apart(one, other, SIZE, |a, b| a != b), None);
}

// Meshes after one that is out of view were cut into that one's triangles.
#[test]
fn what_follows_a_part_out_of_view_is_drawn_as_it_is_without_it() {
    let part = |frame: &mut canvas::Frame, top: f32, color: Color| {
        let within = Rectangle::new(Point::new(0.0, top), Size::new(200.0, 40.0));
        frame.with_clip(within, |frame| {
            let circle = Path::circle(Point::new(20.0, 20.0), 15.0);
            frame.fill(&circle, color);
            frame.fill_rectangle(Point::new(50.0, 5.0), Size::new(30.0, 30.5), color);
        });
    };
    draws_the_same([
        &|frame| {
            frame.with_clip(
                Rectangle::new(Point::new(0.0, 200.0), Size::new(200.0, 40.0)),
                |frame| {
                    let circle = Path::circle(Point::new(20.0, 20.0), 18.0);
                    frame.fill(&circle, Color::WHITE);
                },
            );
            part(frame, 0.0, Color::WHITE);
            part(frame, 40.0, Color::WHITE);
        },
        &|frame| {
            part(frame, 0.0, Color::WHITE);
            part(frame, 40.0, Color::WHITE);
        },
    ]);
}

// A part cut to a region was drawn under all that is not, whichever came
// first: a level meter's track covered its level.
#[test]
fn a_part_cut_to_a_region_lies_over_what_was_drawn_before_it() {
    let bar = |frame: &mut canvas::Frame, left: f32, width: f32, color: Color| {
        frame.fill_rectangle(Point::new(left, 20.0), Size::new(width, 30.5), color);
    };
    let level = Rectangle::new(Point::ORIGIN, Size::new(60.0, 100.0));
    draws_the_same([
        &|frame| {
            bar(frame, 10.0, 200.0, Color::WHITE);
            frame.with_clip(level, |frame| bar(frame, 10.0, 200.0, Color::BLACK));
            bar(frame, 30.0, 10.0, Color::WHITE);
        },
        &|frame| {
            bar(frame, 60.0, 150.0, Color::WHITE);
            bar(frame, 30.0, 10.0, Color::WHITE);
        },
    ]);
}

// The dots of a take's curves are cut into triangles once for them all
// (`iced_wgpu`'s `stroke_dots`, vendored).
#[test]
fn dots_cut_once_for_all_look_as_those_cut_one_by_one() {
    let centers = || {
        (0..600).map(|i| {
            let i = i as f32;
            Point::new(5.0 + i * 0.63, 50.0 + 40.0 * (i * 0.7).sin())
        })
    };
    let color = Color {
        a: 0.9,
        ..Color::WHITE
    };
    draws_the_same([
        &|frame| draw_dots(frame, centers(), 1.4, color),
        // A line among them, here out of view, has them cut one by one.
        &|frame| {
            let path = Path::new(|b| {
                for center in centers() {
                    b.move_to(center);
                    b.line_to(center);
                }
                b.move_to(Point::new(0.0, 200.0));
                b.line_to(Point::new(9.0, 200.0));
            });
            let stroke = Stroke::default()
                .with_color(color)
                .with_width(2.8)
                .with_line_cap(LineCap::Round);
            frame.stroke(&path, stroke);
        },
    ]);
}

// A hint in place of a shorter one with a spinner, as `ui::redrawn` has it.
#[test]
fn a_hint_in_place_of_a_shorter_one_shows_all_of_itself() {
    let size = Size::new(400.0, 300.0);
    let Some(mut window) = Kept::new(size) else {
        return;
    };
    let analyzing: Element<()> = studio_hint("Analyzing…").spinner(true).into();
    window.frames.resize(size, 1.0);
    window.frames.record(analyzing, Instant::now());
    window.frames.shoot();
    let long = "Analysis is available for recorded takes (WAV).\nSwitch to Live.";
    window.shows_what_a_fresh_window_does(long, On(size, 1.0), || {
        Element::<()>::from(studio_hint(long))
    });
}

// What the software renderer is held to (`ui::redrawn`): whatever a window
// showed before, it shows a page as a fresh one does. But for pictures: where
// one lies among all those the renderer holds shows in it, by a step of a
// color, or by its edge where that cuts a pixel at its very middle.
#[test]
fn random_pages_shown_after_one_another_are_those_of_a_fresh_window() {
    let Some(mut window) = Kept::new(random_pages::SIZE) else {
        return;
    };
    for seed in 0..12 {
        let mut random = Random::without_pictures(seed);
        let mut page = Page::new(&mut random);
        for turned in 0..6 {
            let what = format!("page {seed}, turned {turned} times: {page:#?}");
            let on = On(random_pages::SIZE, 1.0);
            window.shows_what_a_fresh_window_does(&what, on, || page.view());
            page.turn(&mut random);
        }
    }
}
