//! Shared plumbing for the painters: a canvas cache cleared when the
//! painter's inputs change (Flutter's `shouldRepaint`), and identity
//! comparison for shared buffers (Dart compared lists by identity).

use std::cell::RefCell;
use std::sync::Arc;

use iced::widget::canvas::{Cache, Frame, Geometry, LineCap, Path, Stroke};
use iced::{Color, Point, Renderer, Size};

/// A shared buffer compared by identity, not contents: Dart's
/// `old.peaks != peaks`. Holding the `Arc` keeps the buffer alive while it is
/// the cached key, so its address cannot be reused by a different buffer.
#[derive(Debug)]
pub struct Same<T: ?Sized>(pub Arc<T>);

impl<T: ?Sized> Clone for Same<T> {
    fn clone(&self) -> Self {
        Same(Arc::clone(&self.0))
    }
}

impl<T: ?Sized> PartialEq for Same<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A canvas [`Cache`] that is cleared whenever the key it was drawn for
/// changes — the iced counterpart of `CustomPainter.shouldRepaint`. (The
/// cache also redraws by itself when the canvas size changes.)
pub struct KeyedCache<K> {
    cache: Cache,
    key: RefCell<Option<K>>,
}

impl<K> Default for KeyedCache<K> {
    fn default() -> Self {
        Self {
            cache: Cache::default(),
            key: RefCell::new(None),
        }
    }
}

impl<K: PartialEq> KeyedCache<K> {
    /// Draws through the cache, re-running `draw` only when `key` differs
    /// from the last one or the size changed.
    pub fn draw(
        &self,
        renderer: &Renderer,
        size: Size,
        key: K,
        draw: impl FnOnce(&mut Frame),
    ) -> Geometry {
        let mut last = self.key.borrow_mut();
        if last.as_ref() != Some(&key) {
            self.cache.clear();
            *last = Some(key);
        }
        self.cache.draw(renderer, size, draw)
    }
}

/// The state of a canvas that takes input, with the picture it drew last.
pub struct Drawn<S, K> {
    state: S,
    /// The picture (see [`KeyedCache`]).
    pub cache: KeyedCache<K>,
}

impl<S: Default, K> Default for Drawn<S, K> {
    fn default() -> Self {
        Self {
            state: S::default(),
            cache: KeyedCache::default(),
        }
    }
}

impl<S, K> std::ops::Deref for Drawn<S, K> {
    type Target = S;

    fn deref(&self) -> &S {
        &self.state
    }
}

impl<S, K> std::ops::DerefMut for Drawn<S, K> {
    fn deref_mut(&mut self) -> &mut S {
        &mut self.state
    }
}

/// Draws a round dot of `radius` at each of `centers`, all in `color`.
///
/// Each is a stroke of no length with round ends, as Dart's batches of round
/// points were, not a circle in one fill of them all. The Mac's renderer
/// cuts a fill into triangles by following every outline that crosses each
/// line, and a take's dots lie on top of each other by the thousand: the
/// time grows with nearly the cube of the take's length, to many seconds for
/// one of four minutes. A stroke is cut dot by dot, and a path of nothing
/// but dots once for them all (`iced_wgpu`'s `stroke_dots`, vendored).
pub fn draw_dots(
    frame: &mut Frame,
    centers: impl IntoIterator<Item = Point>,
    radius: f32,
    color: Color,
) {
    frame.stroke(
        &dots_path(centers),
        Stroke::default()
            .with_color(color)
            .with_width(2.0 * radius)
            .with_line_cap(LineCap::Round),
    );
}

/// What [`draw_dots`] strokes: a line from each of `centers` to itself.
fn dots_path(centers: impl IntoIterator<Item = Point>) -> Path {
    Path::new(|b| {
        for center in centers {
            b.move_to(center);
            b.line_to(center);
        }
    })
}

/// A color as a comparable key.
pub fn color_key(c: Color) -> [u32; 4] {
    [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()]
}

#[cfg(test)]
mod tests {
    use iced::widget::canvas;
    use iced::{mouse, Element, Rectangle, Theme};
    use iced_renderer::geometry::frame::Backend;
    use iced_renderer::graphics::mesh::{Indexed, Mesh, SolidVertex2D};
    use iced_renderer::wgpu::geometry::{self as gpu, dots};

    use super::*;
    use crate::ui::core::widgets::animated::testing::Frames;

    const RED: Color = Color::from_rgb(1.0, 0.0, 0.0);

    /// Dots of radius 3 in [`RED`].
    struct Dots(Vec<Point>);

    impl canvas::Program<()> for Dots {
        type State = ();

        fn draw(
            &self,
            _: &(),
            renderer: &Renderer,
            _: &Theme,
            bounds: Rectangle,
            _: mouse::Cursor,
        ) -> Vec<Geometry> {
            let mut frame = Frame::new(renderer, bounds.size());
            draw_dots(&mut frame, self.0.iter().copied(), 3.0, RED);
            vec![frame.into_geometry()]
        }
    }

    // A path of circles, filled at once, took the Mac's renderer (which has
    // no part in these tests) longer the more of them lay on top of each
    // other: minutes for a long take's.
    #[test]
    fn dots_are_strokes_of_no_length_not_outlines_to_fill() {
        let centers = [Point::new(10.0, 10.0), Point::new(11.0, 10.0)];
        let path = dots_path(centers);
        let mut events = path.raw().iter();
        for center in centers {
            let begun = events.next().expect("a dot").to();
            assert_eq!((begun.x, begun.y), (center.x, center.y));
            let line = events.next().expect("its line");
            assert!(line.is_edge() && line.to() == begun, "{line:?}");
            let end = events.next().expect("its end");
            assert!(!end.is_edge() && end.to() == begun, "{end:?}");
        }
        assert!(events.next().is_none());
    }

    /// The triangles the Mac's renderer draws strokes of `paths` with.
    fn triangles(paths: &[Path], stroke: Stroke<'_>) -> Indexed<SolidVertex2D> {
        let mut frame = gpu::Frame::new(Rectangle::with_size(Size::new(1400.0, 220.0)));
        for path in paths {
            frame.stroke(path, stroke);
        }
        let gpu::Geometry::Live { mut meshes, .. } = frame.into_geometry() else {
            panic!("a frame just drawn");
        };
        match (meshes.pop(), meshes.len()) {
            (Some(Mesh::Solid { buffers, .. }), 0) => buffers,
            other => panic!("one mesh in one color: {other:?}"),
        }
    }

    // Cut one by one, a ten minute take's formants took the Mac's renderer
    // some ninety milliseconds at every height the dock was dragged to.
    #[test]
    fn dots_are_cut_once_for_all_into_the_triangles_each_would_be_cut_into() {
        let centers = (0..500).map(|i| {
            let i = i as f32;
            Point::new(i * 0.37, 110.0 + 90.0 * (i * 0.7).sin())
        });
        let path = dots_path(centers.clone());
        let taken = dots(&path).expect("a path of dots, which are cut once for all");
        assert!(taken.into_iter().eq(centers.clone()));

        // A line after them has them all cut one by one.
        let line = |b: &mut canvas::path::Builder| {
            b.move_to(Point::ORIGIN);
            b.line_to(Point::new(5.0, 5.0));
        };
        let with_line = Path::new(|b| {
            for center in centers {
                b.move_to(center);
                b.line_to(center);
            }
            line(b);
        });
        assert_eq!(dots(&with_line), None);

        for radius in [1.1, 1.4, 3.0] {
            let stroke = Stroke::default()
                .with_color(Color { a: 0.9, ..RED })
                .with_width(2.0 * radius)
                .with_line_cap(LineCap::Round);
            let once = triangles(&[path.clone(), Path::new(line)], stroke);
            let one_by_one = triangles(std::slice::from_ref(&with_line), stroke);
            assert!(once.indices.len() > 500 * 3);
            assert_eq!(once.vertices, one_by_one.vertices, "radius {radius}");
            assert_eq!(once.indices, one_by_one.indices, "radius {radius}");
        }
    }

    #[test]
    fn a_dot_is_drawn_round_about_its_center_alone_or_among_others() {
        let alone = vec![Point::new(20.0, 10.0)];
        let among = vec![Point::new(20.0, 10.0), Point::new(40.0, 15.0)];
        for dots in [alone, among] {
            let mut window = Frames::new(Size::new(60.0, 20.0));
            window.frame(
                Element::<()>::from(canvas::Canvas::new(Dots(dots.clone())).width(60).height(20)),
                &[],
                iced::time::Instant::now(),
            );
            for center in dots {
                let red = |x: f32, y: f32| window.pixel(Point::new(center.x + x, center.y + y)).r;
                for (x, y) in [(0.0, 0.0), (1.5, 0.5), (-2.5, 0.5), (0.5, 1.5), (0.5, -2.5)] {
                    assert!(red(x, y) > 0.9, "within the radius: {x}, {y}");
                }
                for (x, y) in [
                    (3.5, 0.5),
                    (-4.5, 0.5),
                    (0.5, 3.5),
                    (2.5, 2.5),
                    (-3.5, -3.5),
                ] {
                    assert!(red(x, y) < 0.6, "outside it, a corner too: {x}, {y}");
                }
            }
        }
    }
}
