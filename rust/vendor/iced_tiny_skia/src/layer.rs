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
#[derive(Debug)]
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

    pub fn damage(previous: &Self, current: &Self) -> Vec<Rectangle> {
        if previous.bounds != current.bounds {
            return vec![previous.bounds, current.bounds];
        }

        // vocara: a subtree composited as before is drawn again where what
        // it drew has changed; any other effect whole (a backdrop's filter
        // depends on what lies under the shape).
        match (&previous.effect, &current.effect) {
            (None, None) => {}
            (Some(Effect::Group(a)), Some(Effect::Group(b)))
                if a.opacity == b.opacity =>
            {
                return Self::damage_all(
                    a.layers.as_slice(),
                    b.layers.as_slice(),
                );
            }
            _ => return vec![previous.bounds, current.bounds],
        }

        let mut damage = damage::list(
            &previous.quads,
            &current.quads,
            // vocara: with its shadow, which upstream left behind.
            |(quad, _)| {
                shadowed(quad)
                    .expand(1.0)
                    .intersection(&current.bounds)
                    .into_iter()
                    .collect()
            },
            |(quad_a, background_a), (quad_b, background_b)| {
                quad_a == quad_b && background_a == background_b
            },
        );

        let text = damage::diff(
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
                damage::list(
                    text_a.as_slice(),
                    text_b.as_slice(),
                    |text| {
                        text_bounds(text)
                            .into_iter()
                            .map(|bounds| bounds * text_a.transformation())
                            .collect()
                    },
                    same_text,
                )
            },
        );

        let primitives = damage::list(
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
        );

        let images = damage::list(
            &previous.images,
            &current.images,
            |image| vec![image.bounds().expand(1.0)],
            Image::eq,
        );

        damage.extend(text);
        damage.extend(primitives);
        damage.extend(images);
        damage
    }

    /// vocara: what differs between the frames that drew `previous` and
    /// `current`.
    pub fn damage_all(previous: &[Self], current: &[Self]) -> Vec<Rectangle> {
        damage::diff(
            previous,
            current,
            |layer| vec![layer.bounds],
            Self::damage,
        )
    }
}

/// vocara: where `text` may draw, which is where it is drawn again once it
/// changes. Upstream gives its lines' box ([`Text::visible_bounds`]), and a
/// letter reaches out of it: what it shaded there was left behind, or drawn
/// over again, darker each time. A raw text's lacked its transformation,
/// those of a scrolled one being where it was laid out.
fn text_bounds(text: &Text) -> Option<Rectangle> {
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
            align_x,
            align_y,
            clip_bounds,
            ..
        } => {
            let from = bounds.expand(size.0 / 2.0);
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
/// to while a frame holds it, so the same one shows the same.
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
