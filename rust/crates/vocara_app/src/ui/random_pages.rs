//! Pages of whatever a renderer draws, put together at random and turned
//! into one another a few parts at a time: what a frame keeps of the one
//! before it is told right only if it is for every such pair. The software
//! renderer's are in `ui::redrawn`, the Mac's in `ui::gpu`.

use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::graphics::text::cosmic_text::Buffer;
use iced::advanced::image::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{Quad, Style};
use iced::advanced::text::{
    self, Alignment, LineHeight, Paragraph as _, Renderer as _, Shaping, Wrapping,
};
use iced::advanced::widget::Tree;
use iced::advanced::{image, Renderer as _, Widget};
use iced::alignment::Vertical;
use iced::border::Radius;
use iced::gradient::{ColorStop, Linear};
use iced::widget::canvas::{self, Frame, LineCap, LineJoin, Path, Stroke};
use iced::{
    mouse, Background, Border, Color, Element, Length, Pixels, Point, Radians, Rectangle, Renderer,
    Shadow, Size, Theme, Transformation, Vector,
};

use crate::ui::core::theme::font;
use crate::ui::core::widgets::opacity_layer::{BackdropFilter, Effects as _};
use crate::ui::core::widgets::studio_text::{draw_line, line};

/// The window the pages are for.
pub(crate) const SIZE: Size = Size::new(240.0, 180.0);

/// The same numbers for the same seed, on every machine.
pub(crate) struct Random {
    state: u64,
    pictures: bool,
}

impl Random {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed,
            pictures: true,
        }
    }

    /// For pages without pictures, boxes in their place.
    pub fn without_pictures(seed: u64) -> Self {
        Self {
            pictures: false,
            ..Self::new(seed)
        }
    }

    /// SplitMix64.
    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Below `n`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// Once in `n` times.
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    /// In `from..to`, on a quarter of a point as often as on a whole one.
    fn length(&mut self, from: f32, to: f32) -> f32 {
        let steps = ((to - from) * 4.0) as usize;
        let at = from + self.below(steps) as f32 / 4.0;
        if self.one_in(2) {
            at.floor().max(from)
        } else {
            at
        }
    }

    pub fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    fn point(&mut self) -> Point {
        Point::new(
            self.length(-20.0, SIZE.width),
            self.length(-20.0, SIZE.height),
        )
    }

    fn bounds(&mut self) -> Rectangle {
        let size = Size::new(self.length(2.0, 120.0), self.length(2.0, 90.0));
        Rectangle::new(self.point(), size)
    }

    fn color(&mut self) -> Color {
        Color {
            a: self.of(&[1.0, 1.0, 1.0, 0.6]),
            ..Color::from_rgb8(
                self.below(256) as u8,
                self.below(256) as u8,
                self.below(256) as u8,
            )
        }
    }

    fn gradient(&mut self) -> [ColorStop; 2] {
        [0.0, 1.0].map(|offset| ColorStop {
            offset,
            color: self.color(),
        })
    }

    fn words(&mut self) -> &'static str {
        self.of(&[
            "Sung range",
            "gjy",
            "7",
            "Vibrato",
            "Take 1",
            "Take 2",
            "fj",
        ])
    }
}

/// A part of a page: what one widget has its renderer draw.
#[derive(Debug, Clone)]
enum Part {
    /// A box.
    Quad(Quad, Background),
    /// The app's own label, a raw text.
    Label(Kept<Buffer>, Point, Color, Rectangle),
    /// One of iced's.
    Paragraph(Kept<Paragraph>, Point, Color, Rectangle),
    /// A text the renderer lays out itself.
    Text(iced::advanced::Text, Point, Color, Rectangle),
    /// A canvas at a place, its picture kept from frame to frame or not.
    Canvas(Vector, Size, Rc<Vec<Mark>>, Option<Rc<canvas::Cache>>),
    Picture(image::Image, Rectangle),
    /// Its parts cut to a box (a scrolled view).
    Within(Rectangle, Vec<Part>),
    /// Its parts moved, or drawn larger or smaller.
    Moved(Transformation, Vec<Part>),
    /// Its parts shown as one, half through.
    Opacity(Rectangle, f32, Vec<Part>),
    /// Its parts cut to a round shape.
    Cut(Point, f32, Vec<Part>),
    /// What was drawn so far, blurred under a box.
    Blurred(Rectangle, f32),
}

type Paragraph = <Renderer as text::Renderer>::Paragraph;

/// A text laid out once and held, as a widget's state holds it, for every
/// frame it is on.
struct Kept<T>(Arc<T>, &'static str);

impl<T> Clone for Kept<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), self.1)
    }
}

impl<T> fmt::Debug for Kept<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} {:p}", self.1, self.0)
    }
}

/// What a canvas draws.
#[derive(Debug, Clone)]
enum Mark {
    Box(Rectangle, canvas::Style),
    Disc(Point, f32, canvas::Style),
    Line(Vec<Point>, canvas::Style, f32, LineCap, LineJoin),
    Dashes(Vec<Point>, Color, f32),
    Text(canvas::Text),
    Picture(image::Image, Rectangle),
    /// The marks inside a region of the canvas.
    Within(Rectangle, Vec<Mark>),
    /// The marks turned, moved and scaled.
    Turned(f32, Vector, f32, Vec<Mark>),
}

/// See the module docs.
#[derive(Debug, Clone)]
pub(crate) struct Page(Vec<Part>);

impl Page {
    pub fn new(random: &mut Random) -> Self {
        let parts = 2 + random.below(7);
        Self(parts_of(random, parts, 0))
    }

    /// The page some of its parts later: changed, gone, come in between, or
    /// in another order.
    pub fn turn(&mut self, random: &mut Random) {
        for _ in 0..1 + random.below(3) {
            turn(random, &mut self.0, 0);
        }
    }

    pub fn view<'a>(&self) -> Element<'a, ()> {
        Element::new(self.clone())
    }
}

fn parts_of(random: &mut Random, count: usize, deep: usize) -> Vec<Part> {
    (0..count).map(|_| part(random, deep)).collect()
}

fn part(random: &mut Random, deep: usize) -> Part {
    // One in three holds others, not too deep.
    let kinds = if deep < 2 { 18 } else { 12 };
    let some = |random: &mut Random| {
        let count = 1 + random.below(3);
        parts_of(random, count, deep + 1)
    };
    match random.below(kinds) {
        0..=2 => {
            let background = if random.one_in(4) {
                Linear::new(random.length(0.0, 6.0))
                    .add_stops(random.gradient())
                    .into()
            } else {
                random.color().into()
            };
            Part::Quad(quad(random), background)
        }
        3..=4 => {
            let words = random.words();
            let size = random.of(&[9.0, 13.0, 20.0]);
            let height = LineHeight::Relative(random.of(&[1.0, 1.4]));
            let (buffer, _) = line(words, size, height, font::REGULAR, false);
            Part::Label(
                Kept(buffer, words),
                random.point(),
                random.color(),
                clip(random),
            )
        }
        5 => {
            let words = random.words();
            let paragraph = Paragraph::with_text(text::Text {
                content: words,
                ..set(random, 60.0)
            });
            let kept = Kept(Arc::new(paragraph), words);
            Part::Paragraph(kept, random.point(), random.color(), clip(random))
        }
        6 => {
            let width = random.length(20.0, 90.0);
            let text = text::Text {
                content: random.words().to_owned(),
                align_x: aligned(random),
                align_y: random.of(&[Vertical::Top, Vertical::Center, Vertical::Bottom]),
                ..set(random, width)
            };
            Part::Text(text, random.point(), random.color(), clip(random))
        }
        7..=10 => {
            let size = Size::new(random.length(20.0, 120.0), random.length(20.0, 90.0));
            let count = 1 + random.below(4);
            let marks = marks(random, size, count, 0);
            let kept = random.one_in(2).then(Rc::default);
            let at = random.point() - Point::ORIGIN;
            Part::Canvas(at, size, Rc::new(marks), kept)
        }
        11 if random.pictures => Part::Picture(picture(random), random.bounds()),
        11 => Part::Quad(quad(random), random.color().into()),
        12..=13 => Part::Within(random.bounds(), some(random)),
        14 => {
            let to = Vector::new(random.length(-30.0, 30.0), random.length(-30.0, 30.0));
            let moved = Transformation::translate(to.x, to.y);
            let scaled = Transformation::scale(random.of(&[1.0, 1.0, 1.5, 0.75]));
            Part::Moved(moved * scaled, some(random))
        }
        15 => {
            let opacity = random.of(&[0.25, 0.5, 0.8]);
            Part::Opacity(random.bounds(), opacity, some(random))
        }
        16 => Part::Cut(random.point(), random.length(10.0, 60.0), some(random)),
        _ => Part::Blurred(random.bounds(), random.of(&[1.0, 3.0])),
    }
}

/// Where a text may be drawn: anywhere, or in a box that cuts it.
fn clip(random: &mut Random) -> Rectangle {
    if random.one_in(2) {
        Rectangle::with_size(SIZE)
    } else {
        random.bounds()
    }
}

fn aligned(random: &mut Random) -> Alignment {
    random.of(&[Alignment::Default, Alignment::Center, Alignment::Right])
}

/// A text's setting, in lines `width` long.
fn set<T: Default>(random: &mut Random, width: f32) -> text::Text<T> {
    text::Text {
        content: T::default(),
        bounds: Size::new(width, 60.0),
        size: Pixels(random.of(&[9.0, 13.0, 20.0])),
        line_height: LineHeight::Relative(random.of(&[1.0, 1.4])),
        font: font::REGULAR,
        align_x: Alignment::Default,
        align_y: Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::Word,
    }
}

fn quad(random: &mut Random) -> Quad {
    let shadow = Shadow {
        color: Color::BLACK,
        offset: Vector::new(random.length(-4.0, 4.0), random.length(-4.0, 8.0)),
        blur_radius: random.length(0.0, 12.0),
    };
    Quad {
        bounds: random.bounds(),
        border: Border {
            color: random.color(),
            width: random.of(&[0.0, 0.0, 1.0, 1.5]),
            radius: Radius::from(random.of(&[0.0, 0.0, 6.0, 9.5])),
        },
        shadow: if random.one_in(4) {
            shadow
        } else {
            Shadow::default()
        },
        snap: true,
    }
}

fn picture(random: &mut Random) -> image::Image {
    thread_local! {
        /// Three pictures, the same in every page: one drawn is known by
        /// the handle it came by.
        static PICTURES: [image::Handle; 3] = [40, 120, 220].map(|shade| {
            let pixels = (0..8 * 8u32)
                .flat_map(|i| [shade, (i * 4) as u8, 255 - shade, 255])
                .collect::<Vec<u8>>();
            image::Handle::from_rgba(8, 8, pixels)
        });
    }
    let which = random.below(3);
    image::Image::new(PICTURES.with(|pictures| pictures[which].clone()))
        .rotation(Radians(random.of(&[0.0, 0.0, 0.7])))
        .opacity(random.of(&[1.0_f32, 1.0, 0.5]))
}

fn marks(random: &mut Random, size: Size, count: usize, deep: usize) -> Vec<Mark> {
    (0..count).map(|_| mark(random, size, deep)).collect()
}

fn mark(random: &mut Random, size: Size, deep: usize) -> Mark {
    fn at(random: &mut Random, size: Size) -> Point {
        Point::new(
            random.length(0.0, size.width),
            random.length(0.0, size.height),
        )
    }
    let style = |random: &mut Random| -> canvas::Style {
        if random.one_in(4) {
            let (from, to) = (at(random, size), at(random, size));
            let line = canvas::gradient::Linear::new(from, to + Vector::new(1.0, 1.0));
            let line = line.add_stops(random.gradient());
            canvas::Style::Gradient(line.into())
        } else {
            random.color().into()
        }
    };
    let bounds = |random: &mut Random| {
        let size = Size::new(random.length(2.0, 60.0), random.length(2.0, 40.0));
        Rectangle::new(at(random, size), size)
    };
    match random.below(if deep < 1 { 12 } else { 8 }) {
        0 => Mark::Box(bounds(random), style(random)),
        1 => Mark::Disc(at(random, size), random.length(1.0, 20.0), style(random)),
        2..=3 => Mark::Line(
            (0..2 + random.below(3)).map(|_| at(random, size)).collect(),
            style(random),
            random.of(&[0.5, 1.0, 2.0, 5.0]),
            random.of(&[LineCap::Butt, LineCap::Round, LineCap::Square]),
            random.of(&[LineJoin::Miter, LineJoin::Round, LineJoin::Bevel]),
        ),
        4 => Mark::Dashes(
            vec![at(random, size), at(random, size)],
            random.color(),
            1.0,
        ),
        5..=6 => Mark::Text(canvas::Text {
            content: random.words().to_owned(),
            position: at(random, size),
            color: random.color(),
            size: Pixels(random.of(&[9.0, 13.0, 20.0])),
            font: font::REGULAR,
            align_x: aligned(random),
            align_y: random.of(&[Vertical::Top, Vertical::Center, Vertical::Bottom]),
            ..canvas::Text::default()
        }),
        7 if random.pictures => Mark::Picture(picture(random), bounds(random)),
        7 => Mark::Box(bounds(random), style(random)),
        8..=9 => Mark::Within(bounds(random), marks(random, size, 2, deep + 1)),
        _ => Mark::Turned(
            random.of(&[0.0, 0.0, 0.4]),
            Vector::new(random.length(-20.0, 20.0), random.length(-20.0, 20.0)),
            random.of(&[1.0, 1.0, 1.5]),
            marks(random, size, 2, deep + 1),
        ),
    }
}

/// Makes one change among `parts`.
fn turn(random: &mut Random, parts: &mut Vec<Part>, deep: usize) {
    if parts.is_empty() || random.one_in(6) {
        let at = random.below(parts.len() + 1);
        parts.insert(at, part(random, deep));
        return;
    }
    let at = random.below(parts.len());
    match random.below(8) {
        0 => drop(parts.remove(at)),
        1 => {
            let other = random.below(parts.len());
            parts.swap(at, other);
        }
        2..=3 => parts[at] = part(random, deep),
        _ => change(random, &mut parts[at], deep),
    }
}

/// Changes one thing about `part`, or among those it holds.
fn change(random: &mut Random, part: &mut Part, deep: usize) {
    let by = Vector::new(random.length(-6.0, 6.0), random.length(-6.0, 6.0));
    let place = random.one_in(2);
    match part {
        Part::Quad(quad, _) if place => quad.bounds = quad.bounds + by,
        Part::Quad(quad, _) => *quad = self::quad(random),
        Part::Label(_, at, ..) | Part::Paragraph(_, at, ..) | Part::Text(_, at, ..) if place => {
            *at += by;
        }
        Part::Label(_, _, color, _)
        | Part::Paragraph(_, _, color, _)
        | Part::Text(_, _, color, _) => *color = random.color(),
        Part::Canvas(at, ..) if place => *at += by,
        Part::Canvas(_, size, marks, kept) => {
            let count = 1 + random.below(4);
            *marks = Rc::new(self::marks(random, *size, count, 0));
            if let Some(cache) = kept {
                cache.clear();
            }
        }
        Part::Picture(_, bounds) if place => *bounds = *bounds + by,
        Part::Picture(picture, _) => *picture = self::picture(random),
        Part::Within(_, parts)
        | Part::Moved(_, parts)
        | Part::Opacity(_, _, parts)
        | Part::Cut(_, _, parts)
            if place =>
        {
            turn(random, parts, deep + 1);
        }
        Part::Within(bounds, _) => *bounds = *bounds + by,
        Part::Moved(moved, _) => {
            *moved = Transformation::translate(by.x, by.y) * *moved;
        }
        Part::Opacity(_, opacity, _) => *opacity = random.of(&[0.25, 0.5, 0.8]),
        Part::Cut(center, ..) => *center += by,
        Part::Blurred(bounds, _) => *bounds = *bounds + by,
    }
}

impl Part {
    fn draw(&self, renderer: &mut Renderer) {
        let all = |renderer: &mut Renderer, parts: &[Part]| {
            for part in parts {
                part.draw(renderer);
            }
        };
        match self {
            Part::Quad(quad, background) => renderer.fill_quad(*quad, *background),
            Part::Label(buffer, at, color, clip) => {
                draw_line(renderer, &buffer.0, *at, *color, *clip);
            }
            Part::Paragraph(paragraph, at, color, clip) => {
                renderer.fill_paragraph(&paragraph.0, *at, *color, *clip);
            }
            Part::Text(text, at, color, clip) => {
                renderer.fill_text(text.clone(), *at, *color, *clip);
            }
            Part::Canvas(at, size, marks, kept) => {
                let paint = |frame: &mut Frame| {
                    for mark in marks.iter() {
                        mark.draw(frame);
                    }
                };
                let picture = match kept {
                    Some(cache) => cache.draw(renderer, *size, paint),
                    None => {
                        let mut frame = Frame::new(renderer, *size);
                        paint(&mut frame);
                        frame.into_geometry()
                    }
                };
                renderer.with_translation(*at, |renderer| renderer.draw_geometry(picture));
            }
            Part::Picture(picture, bounds) => {
                renderer.draw_image(picture.clone(), *bounds, *bounds);
            }
            Part::Within(bounds, parts) => {
                renderer.with_layer(*bounds, |renderer| all(renderer, parts));
            }
            Part::Moved(moved, parts) => {
                renderer.with_transformation(*moved, |renderer| all(renderer, parts));
            }
            Part::Opacity(bounds, opacity, parts) => {
                renderer.with_opacity_layer(*bounds, *opacity, |renderer| all(renderer, parts));
            }
            Part::Cut(center, radius, parts) => {
                let shape = Path::circle(*center, *radius);
                renderer.with_clip_layer(&shape, |renderer| all(renderer, parts));
            }
            Part::Blurred(bounds, sigma) => {
                let shape = Path::rectangle(bounds.position(), bounds.size());
                renderer.draw_backdrop_filter(&shape, BackdropFilter::blur(*sigma));
            }
        }
    }
}

impl Mark {
    fn draw(&self, frame: &mut Frame) {
        let through = |points: &[Point]| {
            Path::new(|b| {
                b.move_to(points[0]);
                points[1..].iter().for_each(|to| b.line_to(*to));
            })
        };
        let fill = |style: &canvas::Style| canvas::Fill {
            style: *style,
            ..canvas::Fill::default()
        };
        match self {
            Mark::Box(bounds, style) => {
                frame.fill_rectangle(bounds.position(), bounds.size(), fill(style));
            }
            Mark::Disc(center, radius, style) => {
                frame.fill(&Path::circle(*center, *radius), fill(style));
            }
            Mark::Line(points, style, width, cap, join) => {
                let stroke = Stroke {
                    style: *style,
                    width: *width,
                    line_cap: *cap,
                    line_join: *join,
                    ..Stroke::default()
                };
                frame.stroke(&through(points), stroke);
            }
            Mark::Dashes(points, color, width) => {
                let line_dash = canvas::LineDash {
                    segments: &[3.0, 2.0],
                    offset: 0,
                };
                let stroke = Stroke {
                    line_dash,
                    ..Stroke::default().with_color(*color).with_width(*width)
                };
                frame.stroke(&through(points), stroke);
            }
            Mark::Text(text) => frame.fill_text(text.clone()),
            Mark::Picture(picture, bounds) => frame.draw_image(*bounds, picture.clone()),
            Mark::Within(region, marks) => frame.with_clip(*region, |frame| {
                marks.iter().for_each(|mark| mark.draw(frame));
            }),
            Mark::Turned(angle, to, scale, marks) => frame.with_save(|frame| {
                frame.translate(*to);
                frame.rotate(*angle);
                frame.scale(*scale);
                marks.iter().for_each(|mark| mark.draw(frame));
            }),
        }
    }
}

impl<M> Widget<M, Theme, Renderer> for Page {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &Style,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        // A page of nothing shows something, too.
        let mark = Quad {
            bounds: Rectangle::with_size(Size::new(4.0, 4.0)),
            ..Quad::default()
        };
        renderer.fill_quad(mark, Color::WHITE);
        for part in &self.0 {
            part.draw(renderer);
        }
    }
}
