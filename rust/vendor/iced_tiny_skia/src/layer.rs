use crate::Primitive;
use crate::core::alignment; // vocara
use crate::core::renderer::Quad;
use crate::core::text::Alignment; // vocara
use crate::core::{
    self, Background, Color, Point, Rectangle, Svg, Transformation,
};
use crate::graphics::damage;
use crate::graphics::layer;
use crate::graphics::text::{Editor, Paragraph, Text};
use crate::graphics::{self, Image};

use std::sync::Arc;

use crate::effect::HardClip; // vocara
use crate::engine::shadowed; // vocara
use crate::text::ink_bounds; // vocara

pub type Stack = layer::Stack<Layer>;

#[derive(Debug, Clone)]
pub struct Layer {
    pub bounds: Rectangle,
    pub quads: Vec<(Quad, Background)>,
    pub primitives: Vec<Item<Primitive>>,
    pub images: Vec<Image>,
    pub text: Vec<Item<Text>>,
    // vocara: what the layer composites instead of primitives of its own
    // (a subtree at an opacity or inside a hard-edged clip, or a filter of
    // its backdrop).
    pub effect: Option<Effect>,
}

/// vocara: a layer that composites what other layers drew, not primitives
/// of its own. Such a layer holds nothing else and merges with nothing.
#[derive(Debug, Clone)]
pub enum Effect {
    /// A subtree drawn offscreen, then composited at an opacity.
    Group(Arc<Group>),
    /// What lies under a shape, filtered.
    Backdrop(Arc<Backdrop>),
    /// A subtree drawn in place, then cut by a hard-edged clip.
    Clip(Arc<Clip>),
}

/// vocara: a subtree inside a hard-edged clip (Flutter's `ClipPath` with
/// `Clip.hardEdge`): drawn as it would be without the clip, then every
/// pixel whose center the clip does not hold is put back as it was.
#[derive(Debug)]
pub struct Clip {
    /// The clip.
    pub clip: HardClip,
    /// What the subtree drew, layered as at the top level.
    pub layers: Stack,
}

/// vocara: a subtree composited as one layer (Flutter's `Opacity`).
#[derive(Debug)]
pub struct Group {
    /// The opacity the subtree is composited at.
    pub opacity: f32,
    /// What the subtree drew, layered as at the top level.
    pub layers: Stack,
}

/// vocara: a filter of what lies under a shape (Flutter's
/// `BackdropFilter`): a Gaussian blur, then a color matrix, drawn over what
/// was there (source over), inside a hard-edged clip.
#[derive(Debug, PartialEq)]
pub struct Backdrop {
    /// The clip.
    pub clip: HardClip,
    /// The blur's standard deviation, in logical pixels.
    pub blur_sigma: f32,
    /// The color matrix: 4 rows of 5 (red, green, blue, alpha, then an
    /// offset in 0..=1), applied to unpremultiplied colors.
    pub color_matrix: [f32; 20],
}

impl Layer {
    pub fn draw_quad(
        &mut self,
        mut quad: Quad,
        background: Background,
        transformation: Transformation,
    ) {
        quad.bounds = quad.bounds * transformation;
        self.quads.push((quad, background));
    }

    pub fn draw_paragraph(
        &mut self,
        paragraph: &Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        // vocara: clipped as a raw text is, below.
        let Some(clip_bounds) = ink_bounds(paragraph.buffer(), position)
            .and_then(|ink| ink.intersection(&clip_bounds))
        else {
            return;
        };

        let paragraph = Text::Paragraph {
            paragraph: paragraph.downgrade(),
            position,
            color,
            clip_bounds,
            transformation,
        };

        self.text.push(Item::Live(paragraph));
    }

    pub fn draw_editor(
        &mut self,
        editor: &Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        // vocara: clipped as a raw text is, below.
        let Some(clip_bounds) = ink_bounds(editor.buffer(), position)
            .and_then(|ink| ink.intersection(&clip_bounds))
        else {
            return;
        };

        let editor = Text::Editor {
            editor: editor.downgrade(),
            position,
            color,
            clip_bounds,
            transformation,
        };

        self.text.push(Item::Live(editor));
    }

    pub fn draw_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let text = Text::Cached {
            content: text.content,
            bounds: Rectangle::new(position, text.bounds) * transformation,
            color,
            size: text.size * transformation.scale_factor(),
            line_height: text.line_height.to_absolute(text.size)
                * transformation.scale_factor(),
            font: text.font,
            align_x: text.align_x,
            align_y: text.align_y,
            shaping: text.shaping,
            clip_bounds: clip_bounds * transformation,
        };

        self.text.push(Item::Live(text));
    }

    pub fn draw_text_raw(
        &mut self,
        mut raw: graphics::text::Raw,
        transformation: Transformation,
    ) {
        // vocara: clipped to what it may draw on, while its buffer is there
        // to tell: that is what the next frame, which may no longer have
        // the buffer, draws again where the text has changed. Upstream drew
        // the text's whole clip again, for most the page.
        let Some(clip_bounds) = raw
            .buffer
            .upgrade()
            .and_then(|buffer| ink_bounds(&buffer, raw.position))
            .and_then(|ink| ink.intersection(&raw.clip_bounds))
        else {
            return;
        };

        raw.clip_bounds = clip_bounds;

        let raw = Text::Raw {
            raw,
            transformation,
        };

        self.text.push(Item::Live(raw));
    }

    pub fn draw_text_group(
        &mut self,
        text: Vec<Text>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.text
            .push(Item::Group(text, clip_bounds, transformation));
    }

    pub fn draw_text_cache(
        &mut self,
        text: Arc<[Text]>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.text
            .push(Item::Cached(text, clip_bounds, transformation));
    }

    pub fn draw_image(&mut self, image: Image, transformation: Transformation) {
        match image {
            Image::Raster {
                image,
                bounds,
                clip_bounds,
            } => {
                self.draw_raster(image, bounds, clip_bounds, transformation);
            }
            Image::Vector {
                svg,
                bounds,
                clip_bounds,
            } => {
                self.draw_svg(svg, bounds, clip_bounds, transformation);
            }
        }
    }

    pub fn draw_raster(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let image = Image::Raster {
            image: core::Image {
                border_radius: image.border_radius
                    * transformation.scale_factor(),
                ..image
            },
            bounds: bounds * transformation,
            clip_bounds: clip_bounds * transformation,
        };

        self.images.push(image);
    }

    pub fn draw_svg(
        &mut self,
        svg: Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let svg = Image::Vector {
            svg,
            bounds: bounds * transformation,
            clip_bounds: clip_bounds * transformation,
        };

        self.images.push(svg);
    }

    pub fn draw_primitive_group(
        &mut self,
        primitives: Vec<Primitive>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.primitives.push(Item::Group(
            primitives,
            clip_bounds * transformation,
            transformation,
        ));
    }

    pub fn draw_primitive_cache(
        &mut self,
        primitives: Arc<[Primitive]>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        self.primitives.push(Item::Cached(
            primitives,
            clip_bounds * transformation,
            transformation,
        ));
    }

    /// Where two frames' layers draw otherwise.
    ///
    /// vocara: every part's place is its own, wherever it was before: what
    /// takes a part's place in its list need not be of its kind. Upstream
    /// moved the new text by the old one's transformation, so that a chart's
    /// title in place of a label was drawn again where the chart is not, and
    /// stayed out; and it took two canvases' texts for the same though one
    /// had moved.
    pub fn damage(previous: &Self, current: &Self) -> Vec<Rectangle> {
        if previous.bounds != current.bounds {
            return [previous.drawn(), current.drawn()].concat();
        }

        // vocara: a subtree composited as before is drawn again where what
        // it drew has changed, and a filter as before not for itself
        // (`damaged` looks to what lies under it).
        let mut damage = match (&previous.effect, &current.effect) {
            (None, None) => Vec::new(),
            (Some(Effect::Group(a)), Some(Effect::Group(b)))
                if a.opacity == b.opacity =>
            {
                Self::damage_all(a.layers.as_slice(), b.layers.as_slice())
            }
            (Some(Effect::Clip(a)), Some(Effect::Clip(b)))
                if a.clip == b.clip =>
            {
                Self::damage_all(a.layers.as_slice(), b.layers.as_slice())
            }
            (Some(Effect::Backdrop(a)), Some(Effect::Backdrop(b)))
                if a == b =>
            {
                Vec::new()
            }
            _ => return [previous.drawn(), current.drawn()].concat(),
        };

        damage.extend(changed(
            &previous.quads,
            &current.quads,
            // vocara: with its shadow, which upstream left behind.
            |(quad, _)| vec![shadowed(quad).expand(1.0)],
            PartialEq::eq,
        ));

        damage.extend(changed(
            &previous.text,
            &current.text,
            |item| {
                item.as_slice()
                    .iter()
                    .filter_map(text_bounds)
                    .map(|bounds| bounds * item.transformation())
                    .collect()
            },
            |text_a, text_b| {
                text_a.transformation() == text_b.transformation()
                    && match (text_a, text_b) {
                        (Item::Cached(a, ..), Item::Cached(b, ..))
                            if Arc::ptr_eq(a, b) =>
                        {
                            true
                        }
                        _ => {
                            let (a, b) = (text_a.as_slice(), text_b.as_slice());

                            a.len() == b.len()
                                && a.iter().zip(b).all(|(a, b)| same_text(a, b))
                        }
                    }
            },
        ));

        damage.extend(changed(
            &previous.primitives,
            &current.primitives,
            |item| match item {
                Item::Live(primitive) => vec![primitive.visible_bounds()],
                Item::Group(primitives, group_bounds, transformation) => {
                    primitives
                        .as_slice()
                        .iter()
                        .map(Primitive::visible_bounds)
                        .map(|bounds| bounds * *transformation)
                        .filter_map(|bounds| bounds.intersection(group_bounds))
                        .collect()
                }
                Item::Cached(_primitives, bounds, _transformation) => {
                    vec![*bounds]
                }
            },
            |primitive_a, primitive_b| match (primitive_a, primitive_b) {
                (
                    Item::Cached(cache_a, bounds_a, transformation_a),
                    Item::Cached(cache_b, bounds_b, transformation_b),
                ) => {
                    Arc::ptr_eq(cache_a, cache_b)
                        && bounds_a == bounds_b
                        && transformation_a == transformation_b
                }
                // vocara: a canvas drawn anew each frame draws the same as
                // before in most; upstream took each for changed.
                (
                    Item::Group(group_a, bounds_a, transformation_a),
                    Item::Group(group_b, bounds_b, transformation_b),
                ) => {
                    bounds_a == bounds_b
                        && transformation_a == transformation_b
                        && group_a == group_b
                }
                _ => false,
            },
        ));

        damage.extend(changed(
            &previous.images,
            &current.images,
            |image| vec![image.bounds().expand(1.0)],
            Image::eq,
        ));

        // vocara: no part draws out of its layer.
        damage
            .into_iter()
            .filter_map(|drawn| drawn.intersection(&current.bounds))
            .collect()
    }

    /// vocara: what differs between the frames that drew `previous` and
    /// `current`. A layer more or less is what it draws, and not all of its
    /// bounds: a field's caret, blinking, has one as wide as the field.
    fn damage_all(previous: &[Self], current: &[Self]) -> Vec<Rectangle> {
        let (previous, current) =
            differing(previous, current, |previous, current| {
                Self::damage(previous, current).is_empty()
            });

        damage::diff(previous, current, Self::drawn, Self::damage)
    }

    /// vocara: where it draws.
    fn drawn(&self) -> Vec<Rectangle> {
        let layers = match &self.effect {
            Some(Effect::Group(group)) => group.layers.as_slice(),
            Some(Effect::Clip(clip)) => clip.layers.as_slice(),
            Some(Effect::Backdrop(_)) => return vec![self.bounds],
            None => {
                let empty = Self {
                    bounds: self.bounds,
                    ..Self::default()
                };

                return Self::damage(&empty, self);
            }
        };

        layers
            .iter()
            .flat_map(Self::drawn)
            .filter_map(|drawn| drawn.intersection(&self.bounds))
            .collect()
    }

    /// vocara: where a window, `bounds`, that shows `previous` is drawn
    /// again to show `current`: whole points, each region drawn on its own.
    pub fn damaged(
        previous: &[Self],
        current: &[Self],
        bounds: Rectangle,
    ) -> Vec<Rectangle> {
        let mut damage = Vec::new();

        for drawn in Self::damage_all(previous, current) {
            // Out to whole points, or what the edge of a list shows of a row
            // may be less than one of them.
            let (x, y) = (drawn.x.floor(), drawn.y.floor());
            let whole = Rectangle {
                x,
                y,
                width: (drawn.x + drawn.width).ceil() - x,
                height: (drawn.y + drawn.height).ceil() - y,
            };

            if let Some(region) = whole.intersection(&bounds) {
                add(&mut damage, region);
            }
        }

        // All of it at once, where that is no more work.
        if let Some(all) = damage.iter().copied().reduce(|a, b| a.union(&b))
            && work(&all) <= damage.iter().map(work).sum::<f32>()
        {
            damage = vec![all];
        }

        let mut read = Vec::new();

        Self::filtered(current, &mut read);

        // What a filter reads is drawn again up to it, in one go with it:
        // the window holds what lies over it too, and it once more.
        while let Some(reach) = read.iter().find(|reach| {
            let mut touched = damage.iter().filter(|r| r.intersects(reach));

            touched
                .next()
                .is_some_and(|first| !reach.is_within(first))
                || touched.next().is_some()
        }) {
            let (touched, rest): (Vec<_>, Vec<_>) =
                damage.into_iter().partition(|r| r.intersects(reach));

            damage = rest;
            damage.push(touched.iter().fold(*reach, |a, b| a.union(b)));
        }

        damage
    }

    /// vocara: adds to `read` where each of the filters in `layers` reads
    /// what lies under it.
    fn filtered(layers: &[Self], read: &mut Vec<Rectangle>) {
        for layer in layers {
            match &layer.effect {
                Some(Effect::Group(group)) => {
                    Self::filtered(group.layers.as_slice(), read);
                }
                Some(Effect::Clip(clip)) => {
                    Self::filtered(clip.layers.as_slice(), read);
                }
                Some(Effect::Backdrop(backdrop)) => {
                    let reach =
                        3.0 * backdrop.blur_sigma * backdrop.clip.scale(1.0);

                    read.push(layer.bounds.expand(reach + 1.0));
                }
                None => {}
            }
        }
    }
}

/// vocara: how much work a region is to draw again, in points: those in it,
/// and as many as the search for what lies in it takes the time of.
fn work(region: &Rectangle) -> f32 {
    region.area() + 20_000.0
}

/// vocara: adds `region` to those that are drawn again, in one with each of
/// them where that is no more work than the two. Upstream's `damage::group`
/// tries it with one of them alone, the last by its distance from the
/// corner, so that a page sliding out left some two hundred, most of them
/// over one another: four windows' worth.
fn add(damage: &mut Vec<Rectangle>, mut region: Rectangle) {
    while let Some(at) = damage.iter().position(|other| {
        work(&region.union(other)) <= work(&region) + work(other)
    }) {
        region = region.union(&damage.swap_remove(at));
    }

    damage.push(region);
}

/// vocara: what is left of two lists without what both begin with, and what
/// both end with: a part that comes or goes leaves all after it as it was,
/// one further on or back.
fn differing<'a, T>(
    previous: &'a [T],
    current: &'a [T],
    same: impl Fn(&T, &T) -> bool,
) -> (&'a [T], &'a [T]) {
    if previous.len() == current.len() {
        return (previous, current);
    }

    let start = previous
        .iter()
        .zip(current)
        .take_while(|(a, b)| same(a, b))
        .count();
    let (previous, current) = (&previous[start..], &current[start..]);
    let end = previous
        .iter()
        .rev()
        .zip(current.iter().rev())
        .take_while(|(a, b)| same(a, b))
        .count();

    (
        &previous[..previous.len() - end],
        &current[..current.len() - end],
    )
}

/// vocara: where two lists of parts draw otherwise, each of them on its
/// `places`: [`damage::list`], but for what one more or less moves along
/// ([`differing`]).
fn changed<T>(
    previous: &[T],
    current: &[T],
    places: impl Fn(&T) -> Vec<Rectangle>,
    same: impl Fn(&T, &T) -> bool,
) -> Vec<Rectangle> {
    let (previous, current) = differing(previous, current, &same);

    damage::list(previous, current, places, same)
}

/// vocara: where `text` may draw, which is where it is drawn again once it
/// changes. Upstream gives its lines' box ([`Text::visible_bounds`]), and a
/// letter reaches out of it: what it shaded there was left behind, or drawn
/// over again, darker each time. A raw text's lacked its transformation,
/// those of a scrolled one being where it was laid out.
pub(crate) fn text_bounds(text: &Text) -> Option<Rectangle> {
    match text {
        // Clipped to their ink as the layer took them.
        Text::Paragraph {
            clip_bounds,
            transformation,
            ..
        }
        | Text::Editor {
            clip_bounds,
            transformation,
            ..
        } => Some(*clip_bounds * *transformation),
        Text::Raw {
            raw,
            transformation,
        } => Some(raw.clip_bounds * *transformation),
        // Not laid out yet: from the point it is set at on, where it starts
        // there, and anywhere where it ends or is centered there, which
        // upstream took to start there too.
        Text::Cached {
            bounds,
            size,
            line_height,
            align_x,
            align_y,
            clip_bounds,
            ..
        } => {
            // Lines go on past its bounds, one that ends below them and at
            // times another, and a letter may be wider than they are.
            let from = Rectangle {
                width: bounds.width.max(size.0),
                height: bounds.height + 2.0 * line_height.0,
                ..*bounds
            }
            .expand(size.0 / 2.0);
            let (x, width) = match align_x {
                Alignment::Default
                | Alignment::Left
                | Alignment::Justified => (from.x, from.width),
                Alignment::Center | Alignment::Right => {
                    (clip_bounds.x, clip_bounds.width)
                }
            };
            let (y, height) = match align_y {
                alignment::Vertical::Top => (from.y, from.height),
                alignment::Vertical::Center | alignment::Vertical::Bottom => {
                    (clip_bounds.y, clip_bounds.height)
                }
            };

            Rectangle {
                x,
                y,
                width,
                height,
            }
            .intersection(clip_bounds)
        }
    }
}

/// vocara: whether two frames drew the same text. Upstream takes no two raw
/// texts for equal, and the app's labels are raw texts (`studio_text`): any
/// frame of anything drew the whole window again. A buffer is never written
/// to while a frame holds it, so the same one shows the same. Two of iced's
/// own texts it takes for equal when they are as large, whatever they say.
fn same_text(a: &Text, b: &Text) -> bool {
    match (a, b) {
        (
            Text::Raw {
                raw: raw_a,
                transformation: transformation_a,
            },
            Text::Raw {
                raw: raw_b,
                transformation: transformation_b,
            },
        ) => {
            raw_a.buffer.ptr_eq(&raw_b.buffer)
                && raw_a.position == raw_b.position
                && raw_a.color == raw_b.color
                && raw_a.clip_bounds == raw_b.clip_bounds
                && transformation_a == transformation_b
        }
        (
            Text::Paragraph {
                paragraph: paragraph_a,
                ..
            },
            Text::Paragraph {
                paragraph: paragraph_b,
                ..
            },
        ) => {
            a == b
                && paragraph_a.upgrade().zip(paragraph_b.upgrade()).is_some_and(
                    |(a, b)| std::ptr::eq(a.buffer(), b.buffer()),
                )
        }
        (
            Text::Editor {
                editor: editor_a, ..
            },
            Text::Editor {
                editor: editor_b, ..
            },
        ) => {
            a == b
                && editor_a.upgrade().zip(editor_b.upgrade()).is_some_and(
                    |(a, b)| std::ptr::eq(a.buffer(), b.buffer()),
                )
        }
        _ => a == b,
    }
}

impl Default for Layer {
    fn default() -> Self {
        Self {
            bounds: Rectangle::INFINITE,
            quads: Vec::new(),
            primitives: Vec::new(),
            text: Vec::new(),
            images: Vec::new(),
            effect: None,
        }
    }
}

impl graphics::Layer for Layer {
    fn with_bounds(bounds: Rectangle) -> Self {
        Self {
            bounds,
            ..Self::default()
        }
    }

    fn bounds(&self) -> Rectangle {
        self.bounds
    }

    fn flush(&mut self) {}

    fn resize(&mut self, bounds: Rectangle) {
        self.bounds = bounds;
    }

    fn reset(&mut self) {
        self.bounds = Rectangle::INFINITE;

        self.quads.clear();
        self.primitives.clear();
        self.text.clear();
        self.images.clear();
        self.effect = None; // vocara
    }

    fn start(&self) -> usize {
        // vocara: nothing merges into an effect's layer.
        if self.effect.is_some() {
            return 0;
        }

        if !self.quads.is_empty() {
            return 1;
        }

        if !self.primitives.is_empty() {
            return 2;
        }

        if !self.images.is_empty() {
            return 3;
        }

        if !self.text.is_empty() {
            return 4;
        }

        usize::MAX
    }

    fn end(&self) -> usize {
        // vocara: an effect's layer merges into nothing.
        if self.effect.is_some() {
            return usize::MAX;
        }

        if !self.text.is_empty() {
            return 4;
        }

        if !self.images.is_empty() {
            return 3;
        }

        if !self.primitives.is_empty() {
            return 2;
        }

        if !self.quads.is_empty() {
            return 1;
        }

        0
    }

    fn merge(&mut self, layer: &mut Self) {
        self.quads.append(&mut layer.quads);
        self.primitives.append(&mut layer.primitives);
        self.text.append(&mut layer.text);
        self.images.append(&mut layer.images);
    }
}

#[derive(Debug, Clone)]
pub enum Item<T> {
    Live(T),
    Group(Vec<T>, Rectangle, Transformation),
    Cached(Arc<[T]>, Rectangle, Transformation),
}

impl<T> Item<T> {
    pub fn transformation(&self) -> Transformation {
        match self {
            Item::Live(_) => Transformation::IDENTITY,
            Item::Group(_, _, transformation)
            | Item::Cached(_, _, transformation) => *transformation,
        }
    }

    pub fn clip_bounds(&self) -> Rectangle {
        match self {
            Item::Live(_) => Rectangle::INFINITE,
            Item::Group(_, clip_bounds, _)
            | Item::Cached(_, clip_bounds, _) => *clip_bounds,
        }
    }

    pub fn as_slice(&self) -> &[T] {
        match self {
            Item::Live(item) => std::slice::from_ref(item),
            Item::Group(group, _, _) => group.as_slice(),
            Item::Cached(cache, _, _) => cache,
        }
    }
}
