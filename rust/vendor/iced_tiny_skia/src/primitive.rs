use crate::core::Rectangle;

#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    /// A path filled with some paint.
    Fill {
        /// The path to fill.
        path: tiny_skia::Path,
        /// The paint to use.
        paint: tiny_skia::Paint<'static>,
        /// The fill rule to follow.
        rule: tiny_skia::FillRule,
    },
    /// A path stroked with some paint.
    Stroke {
        /// The path to stroke.
        path: tiny_skia::Path,
        /// The paint to use.
        paint: tiny_skia::Paint<'static>,
        /// The stroke settings.
        stroke: tiny_skia::Stroke,
    },
}

impl Primitive {
    /// Returns the visible bounds of the [`Primitive`].
    ///
    /// vocara: a stroke's reach past its path, and every pixel an edge
    /// shades in part: upstream gave the path's own bounds, so what moved
    /// left the outer half of its stroke behind.
    pub fn visible_bounds(&self) -> Rectangle {
        let (bounds, reach) = match self {
            Primitive::Fill { path, .. } => (path.bounds(), 0.0),
            Primitive::Stroke { path, stroke, .. } => {
                let corner = match stroke.line_join {
                    tiny_skia::LineJoin::Miter
                    | tiny_skia::LineJoin::MiterClip => stroke.miter_limit,
                    _ => 1.0,
                };

                // A square cap's corner lies the farthest from its end.
                (
                    path.bounds(),
                    stroke.width / 2.0 * corner.max(std::f32::consts::SQRT_2),
                )
            }
        };

        Rectangle {
            x: bounds.x(),
            y: bounds.y(),
            width: bounds.width(),
            height: bounds.height(),
        }
        .expand(reach + 1.0)
    }
}
