#![allow(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod window;

mod effect; // vocara
mod engine;
mod layer;
mod primitive;
mod settings;
mod text;

#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

#[cfg(feature = "geometry")]
pub mod geometry;

use iced_debug as debug;
pub use iced_graphics as graphics;
pub use iced_graphics::core;

pub use layer::Layer;
pub use effect::{HardClip, PixelBox}; // vocara
pub use layer::{Backdrop, Clip, Effect, Group, Item}; // vocara
pub use tiny_skia; // vocara
pub use primitive::Primitive;
pub use settings::Settings;

#[cfg(feature = "geometry")]
pub use geometry::Geometry;

use crate::core::renderer;
use crate::core::{
    Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation,
};
use crate::engine::{ClipMask, Engine}; // vocara: `ClipMask`
use crate::graphics::Viewport;
use crate::graphics::compositor;
use crate::graphics::text::{Editor, Paragraph};

/// A [`tiny-skia`] graphics renderer for [`iced`].
///
/// [`tiny-skia`]: https://github.com/RazrFalcon/tiny-skia
/// [`iced`]: https://github.com/iced-rs/iced
#[derive(Debug)]
pub struct Renderer {
    default_font: Font,
    default_text_size: Pixels,
    layers: layer::Stack,
    engine: Engine, // TODO: Shared engine
    // vocara: the opacity and clip layers drawing, innermost last: each
    // holds the stack it interrupted (`layers` is the group's own
    // meanwhile).
    groups: Vec<OpenGroup>,
}

/// vocara: an opacity or clip layer being drawn.
#[derive(Debug)]
struct OpenGroup {
    /// The stack the group's layer goes into when it ends.
    parent: layer::Stack,
    /// The group's clip, transformed and inside the layer it is in.
    bounds: Rectangle,
    /// What it is.
    kind: GroupKind,
}

/// vocara: what a group does with what it draws.
#[derive(Debug)]
enum GroupKind {
    /// Composites it at an opacity.
    Opacity(f32),
    /// Cuts it by a hard-edged clip (one that holds nothing: drops it).
    Clip(Option<HardClip>),
}

impl Renderer {
    pub fn new(default_font: Font, default_text_size: Pixels) -> Self {
        Self {
            default_font,
            default_text_size,
            layers: layer::Stack::new(),
            engine: Engine::new(),
            groups: Vec::new(),
        }
    }

    /// vocara: starts a group that is drawn offscreen and, when
    /// [`end_opacity_layer`](Self::end_opacity_layer) ends it, composited
    /// as one layer at `opacity` inside `bounds` (Flutter's `Opacity`):
    /// what overlaps inside it shows the topmost part, not a blend of
    /// translucent parts. Clips and transformations go on working inside,
    /// and the clip of the layer it is drawn in clips it too.
    pub fn start_opacity_layer(&mut self, bounds: Rectangle, opacity: f32) {
        let transformation = self.layers.current_mut().1;

        self.start_group(bounds * transformation, GroupKind::Opacity(opacity));
    }

    /// vocara: ends the group [`start_opacity_layer`] started; it is
    /// composited above what was drawn before it, like a layer started
    /// there.
    ///
    /// [`start_opacity_layer`]: Self::start_opacity_layer
    pub fn end_opacity_layer(&mut self) {
        self.end_group();
    }

    /// vocara: starts a group that is drawn as it would be without it and,
    /// when [`end_clip_layer`](Self::end_clip_layer) ends it, cut by `clip`
    /// with a hard edge (Flutter's `ClipPath` with `Clip.hardEdge`): every
    /// pixel whose center `clip` does not hold keeps what was there before
    /// the group. Clips and transformations go on working inside, and the
    /// clip of the layer it is drawn in clips it too.
    #[cfg(feature = "geometry")]
    pub fn start_clip_layer(&mut self, clip: &graphics::geometry::Path) {
        let transformation = self.layers.current_mut().1;
        let clip = HardClip::new(clip, transformation);
        let bounds = clip
            .as_ref()
            .map(HardClip::bounds)
            .unwrap_or_default();

        self.start_group(bounds, GroupKind::Clip(clip));
    }

    /// vocara: ends the group [`start_clip_layer`] started; it is drawn
    /// above what was drawn before it, like a layer started there.
    ///
    /// [`start_clip_layer`]: Self::start_clip_layer
    pub fn end_clip_layer(&mut self) {
        self.end_group();
    }

    /// vocara: starts a group inside `bounds` (transformed).
    fn start_group(&mut self, bounds: Rectangle, kind: GroupKind) {
        let (layer, transformation) = self.layers.current_mut();
        let bounds = bounds.intersection(&layer.bounds).unwrap_or_default();
        let mut group = layer::Stack::new();

        group.reset(bounds);
        group.push_transformation(transformation);

        let parent = std::mem::replace(&mut self.layers, group);

        self.groups.push(OpenGroup {
            parent,
            bounds,
            kind,
        });
    }

    /// vocara: ends the innermost group, whatever it is.
    fn end_group(&mut self) {
        let Some(open) = self.groups.pop() else {
            return;
        };

        let mut group = std::mem::replace(&mut self.layers, open.parent);
        group.flush();

        let effect = match open.kind {
            GroupKind::Opacity(opacity) => {
                layer::Effect::Group(std::sync::Arc::new(layer::Group {
                    opacity,
                    layers: group,
                }))
            }
            GroupKind::Clip(Some(clip)) => {
                layer::Effect::Clip(std::sync::Arc::new(layer::Clip {
                    clip,
                    layers: group,
                }))
            }
            GroupKind::Clip(None) => return,
        };

        self.layers.push_clip(Rectangle::default());
        self.layers.current_mut().0.bounds = open.bounds;
        self.layers.current_mut().0.effect = Some(effect);
        self.layers.pop_clip();
    }

    /// vocara: filters what was drawn before under `clip` (Flutter's
    /// `BackdropFilter`, in a `Clip.hardEdge`): a Gaussian blur of standard
    /// deviation `blur_sigma` (logical pixels; beyond the window's edge the
    /// nearest pixel), then `color_matrix` (4 rows of 5, applied to
    /// unpremultiplied colors, the offsets in 0..=1), drawn over it on the
    /// pixels whose centers `clip` holds. It is a layer of its own: what is
    /// drawn over it must be drawn in a later layer.
    #[cfg(feature = "geometry")]
    pub fn draw_backdrop_filter(
        &mut self,
        clip: &graphics::geometry::Path,
        blur_sigma: f32,
        color_matrix: [f32; 20],
    ) {
        let (layer, transformation) = self.layers.current_mut();
        let Some(clip) = HardClip::new(clip, transformation) else {
            return;
        };
        let bounds = clip
            .bounds()
            .intersection(&layer.bounds)
            .unwrap_or_default();

        self.layers.push_clip(Rectangle::default());
        self.layers.current_mut().0.bounds = bounds;
        self.layers.current_mut().0.effect =
            Some(layer::Effect::Backdrop(std::sync::Arc::new(layer::Backdrop {
                clip,
                blur_sigma,
                color_matrix,
            })));
        self.layers.pop_clip();
    }

    pub fn layers(&mut self) -> &[Layer] {
        self.layers.flush();
        self.layers.as_slice()
    }

    pub fn draw(
        &mut self,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut tiny_skia::Mask,
        viewport: &Viewport,
        damage: &[Rectangle],
        background_color: Color,
    ) {
        let scale_factor = viewport.scale_factor();

        self.layers.flush();

        // vocara: set to the clip of what it cuts, as it is drawn.
        clip_mask.clear();
        let mut clip_mask = ClipMask::new(clip_mask);

        for &damage_bounds in damage {
            // vocara: out to whole pixels: what lies inside is drawn
            // unmasked, and one it shades in part at the damage's edge was
            // shaded again without having been cleared.
            let damage_bounds = {
                let bounds = damage_bounds * scale_factor;
                let (x, y) = (bounds.x.floor(), bounds.y.floor());

                Rectangle {
                    x,
                    y,
                    width: (bounds.x + bounds.width).ceil() - x,
                    height: (bounds.y + bounds.height).ceil() - y,
                }
            };

            let path = tiny_skia::PathBuilder::from_rect(
                tiny_skia::Rect::from_xywh(
                    damage_bounds.x,
                    damage_bounds.y,
                    damage_bounds.width,
                    damage_bounds.height,
                )
                .expect("Create damage rectangle"),
            );

            pixels.fill_path(
                &path,
                &tiny_skia::Paint {
                    shader: tiny_skia::Shader::SolidColor(engine::into_color(
                        background_color,
                    )),
                    anti_alias: false,
                    blend_mode: tiny_skia::BlendMode::Source,
                    ..Default::default()
                },
                tiny_skia::FillRule::default(),
                tiny_skia::Transform::identity(),
                None,
            );

            // vocara: the layers are drawn by `draw_layers` (upstream's
            // loop), which composites the effects' layers too.
            draw_layers(
                &mut self.engine,
                self.layers.as_slice(),
                scale_factor,
                pixels,
                &mut clip_mask,
                damage_bounds,
            );
        }

        self.engine.trim();
    }
}

/// vocara: draws `layers` inside `clip_bounds` (physical, whole pixels),
/// compositing the effects' layers: upstream's drawing loop, moved out of
/// `Renderer::draw` so that a group's layers can be drawn offscreen with it.
fn draw_layers(
    engine: &mut Engine,
    layers: &[Layer],
    scale_factor: f32,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: &mut ClipMask<'_>,
    clip_bounds: Rectangle,
) {
    for layer in layers {
        let Some(layer_bounds) =
            engine::within(clip_bounds, layer.bounds * scale_factor)
        else {
            continue;
        };

        match &layer.effect {
            Some(layer::Effect::Group(group)) => {
                // Drawn offscreen, as at the top level, then composited.
                let (width, height) = (pixels.width(), pixels.height());

                if let (Some(mut offscreen), Some(mut mask)) = (
                    tiny_skia::Pixmap::new(width, height),
                    tiny_skia::Mask::new(width, height),
                ) {
                    draw_layers(
                        engine,
                        group.layers.as_slice(),
                        scale_factor,
                        &mut offscreen.as_mut(),
                        &mut ClipMask::new(&mut mask),
                        layer_bounds,
                    );

                    effect::composite(
                        pixels,
                        &offscreen,
                        group.opacity,
                        layer_bounds,
                    );
                }

                continue;
            }
            Some(layer::Effect::Backdrop(backdrop)) => {
                effect::draw_backdrop(
                    backdrop,
                    scale_factor,
                    pixels,
                    layer_bounds,
                );

                continue;
            }
            Some(layer::Effect::Clip(group)) => {
                // Drawn in place, as at the top level, then cut.
                effect::draw_clipped(
                    &group.clip,
                    scale_factor,
                    pixels,
                    layer_bounds,
                    |pixels, bounds| {
                        draw_layers(
                            engine,
                            group.layers.as_slice(),
                            scale_factor,
                            pixels,
                            clip_mask,
                            bounds,
                        );
                    },
                );

                continue;
            }
            None => {}
        }

        if !layer.quads.is_empty() {
            let render_span = debug::render(debug::Primitive::Quad);
            for (quad, background) in &layer.quads {
                engine.draw_quad(
                    quad,
                    background,
                    Transformation::scale(scale_factor),
                    pixels,
                    clip_mask,
                    layer_bounds,
                );
            }
            render_span.finish();
        }

        if !layer.primitives.is_empty() {
            let render_span = debug::render(debug::Primitive::Triangle);

            for group in &layer.primitives {
                let Some(group_bounds) = engine::within(
                    layer_bounds,
                    group.clip_bounds() * scale_factor,
                ) else {
                    continue;
                };

                for primitive in group.as_slice() {
                    engine.draw_primitive(
                        primitive,
                        Transformation::scale(scale_factor)
                            * group.transformation(),
                        pixels,
                        clip_mask,
                        group_bounds,
                    );
                }
            }

            render_span.finish();
        }

        if !layer.images.is_empty() {
            let render_span = debug::render(debug::Primitive::Image);

            for image in &layer.images {
                engine.draw_image(
                    image,
                    Transformation::scale(scale_factor),
                    pixels,
                    clip_mask,
                    layer_bounds,
                );
            }

            render_span.finish();
        }

        if !layer.text.is_empty() {
            let render_span = debug::render(debug::Primitive::Image);

            for group in &layer.text {
                for text in group.as_slice() {
                    engine.draw_text(
                        text,
                        Transformation::scale(scale_factor)
                            * group.transformation(),
                        pixels,
                        clip_mask,
                        layer_bounds,
                    );
                }
            }

            render_span.finish();
        }
    }
}

impl core::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn fill_quad(
        &mut self,
        quad: renderer::Quad,
        background: impl Into<Background>,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_quad(quad, background.into(), transformation);
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        // vocara: a group left open is dropped with what it drew.
        if let Some(open) = self.groups.drain(..).next() {
            self.layers = open.parent;
        }

        self.layers.reset(new_bounds);
    }

    fn allocate_image(
        &mut self,
        _handle: &core::image::Handle,
        callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>)
        + Send
        + 'static,
    ) {
        #[cfg(feature = "image")]
        #[allow(unsafe_code)]
        // TODO: Concurrency
        callback(self.engine.raster_pipeline.load(_handle));

        #[cfg(not(feature = "image"))]
        callback(Err(core::image::Error::Unsupported));
    }
}

impl core::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = Font::with_name("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn default_font(&self) -> Self::Font {
        self.default_font
    }

    fn default_size(&self) -> Pixels {
        self.default_text_size
    }

    fn fill_paragraph(
        &mut self,
        text: &Self::Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();

        layer.draw_paragraph(
            text,
            position,
            color,
            clip_bounds,
            transformation,
        );
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                primitives,
                images,
                text,
                clip_bounds,
            } => {
                layer.draw_primitive_group(
                    primitives,
                    clip_bounds,
                    transformation,
                );

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, clip_bounds, transformation);
            }
            Geometry::Cache(cache) => {
                layer.draw_primitive_cache(
                    cache.primitives,
                    cache.clip_bounds,
                    transformation,
                );

                for image in cache.images.iter() {
                    layer.draw_image(image.clone(), transformation);
                }

                layer.draw_text_cache(
                    cache.text,
                    cache.clip_bounds,
                    transformation,
                );
            }
        }
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, _mesh: graphics::Mesh) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }

    fn draw_mesh_cache(&mut self, _cache: iced_graphics::mesh::Cache) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }
}

#[cfg(feature = "image")]
impl core::image::Renderer for Renderer {
    type Handle = core::image::Handle;

    fn load_image(
        &self,
        handle: &Self::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        self.engine.raster_pipeline.load(handle)
    }

    fn measure_image(
        &self,
        handle: &Self::Handle,
    ) -> Option<crate::core::Size<u32>> {
        self.engine.raster_pipeline.dimensions(handle)
    }

    fn draw_image(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(
        &self,
        handle: &core::svg::Handle,
    ) -> crate::core::Size<u32> {
        self.engine.vector_pipeline.viewport_dimensions(handle)
    }

    fn draw_svg(
        &mut self,
        svg: core::Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl compositor::Default for Renderer {
    type Compositor = window::Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        if backend.is_some_and(|backend| {
            !["tiny-skia", "tiny_skia"].contains(&backend)
        }) {
            return None;
        }

        Some(Self::new(default_font, default_text_size))
    }

    fn name(&self) -> String {
        "tiny-skia".to_owned()
    }

    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8> {
        let viewport = Viewport::with_physical_size(size, scale_factor);

        window::compositor::screenshot(self, &viewport, background_color)
    }
}
