//! Shared plumbing for the painters: a canvas cache cleared when the
//! painter's inputs change (Flutter's `shouldRepaint`), and identity
//! comparison for shared buffers (Dart compared lists by identity).

use std::cell::RefCell;
use std::sync::Arc;

use iced::widget::canvas::{Cache, Frame, Geometry, LineCap, Path, Stroke};
use iced::{Color, Point, Renderer, Size};
use vocara_model::util::dart_num::floor_to_i64;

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

/// How far apart the points of a drawn curve lie at least: a pixel, where a
/// point is two wide. A long take has a hundred frames and more to each, and
/// all but a few of them drawn over each other: the Mac's renderer took a
/// minute to cut an hour's loudness into triangles, its window frozen, as the
/// time a filled shape takes grows with the square of its points.
pub const CURVE_STEP: f64 = 0.5;

/// Which step ([`CURVE_STEP`]) of a drawing `x` lies in.
pub fn curve_step(x: f64) -> i64 {
    floor_to_i64(x / CURVE_STEP)
}

/// `line`, a line's points in their order across, held to what its pixels can
/// show: of those that lie in one step (each told with it, see
/// [`curve_step`]) the lowest and the highest, in their order.
pub fn thinned_line(line: impl IntoIterator<Item = (i64, (f64, f64))>) -> Vec<(f64, f64)> {
    let mut thinned: Vec<(f64, f64)> = Vec::new();
    // The step the last of them lie in, and how many do.
    let mut last = (None, 0);
    for (step, p) in line {
        match (last, &mut thinned[..]) {
            ((at, 2), [.., a, b]) if at == Some(step) => {
                let (low, high) = (a.1.min(b.1), a.1.max(b.1));
                if (low..=high).contains(&p.1) {
                    continue;
                }
                // It takes the place of the one it lies past.
                if (p.1 < low) == (a.1 < b.1) {
                    *a = *b;
                }
                *b = p;
            }
            ((at, 1), _) if at == Some(step) => {
                thinned.push(p);
                last.1 = 2;
            }
            _ => {
                thinned.push(p);
                last = (Some(step), 1);
            }
        }
    }
    thinned
}

/// A round dot, or the upright bar with round ends that the dots of one step
/// across make where they lie over each other ([`merged_dots`]): the center
/// of its top end, and how far below it the center of its bottom end is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dot {
    pub top: Point,
    pub length: f32,
}

impl From<Point> for Dot {
    fn from(center: Point) -> Self {
        Dot {
            top: center,
            length: 0.0,
        }
    }
}

/// The dots of `radius` at `centers`, in their order across and none below
/// `height`, held to what their pixels can show: those of one step
/// ([`CURVE_STEP`]) that lie half over each other, or closer, are one bar. An
/// hour's pitch and formants are a million dots and more, which the Mac's
/// renderer was handed one by one.
pub fn merged_dots(centers: impl IntoIterator<Item = Point>, radius: f32, height: f32) -> Vec<Dot> {
    /// How many rows a point has: a bar's ends are off by no more than half
    /// of one.
    const ROWS: f32 = 4.0;
    /// The rows of a step that dots lie in, a bit to each.
    struct Step {
        at: i64,
        first: Point,
        more: bool,
        rows: Vec<u64>,
    }
    let reach = (radius * ROWS) as usize;
    let last_row = (height * ROWS).max(0.0) as usize;
    let mut step = Step {
        at: i64::MIN,
        first: Point::ORIGIN,
        more: false,
        rows: vec![0; last_row / 64 + 1],
    };
    let mut merged: Vec<Dot> = Vec::new();
    let mut close = |step: &mut Step| {
        if !step.more {
            merged.push(step.first.into());
            step.rows.fill(0);
            return;
        }
        let mut bar: Option<(usize, usize)> = None;
        let mut draw = |(top, bottom): (usize, usize)| {
            merged.push(Dot {
                top: Point::new(step.first.x, (top as f32 + 0.5) / ROWS),
                length: (bottom - top) as f32 / ROWS,
            });
        };
        for (i, word) in step.rows.iter_mut().enumerate() {
            while *word != 0 {
                let row = i * 64 + word.trailing_zeros() as usize;
                *word &= *word - 1;
                bar = Some(match bar {
                    Some((top, bottom)) if row - bottom <= reach => (top, row),
                    apart => {
                        if let Some(done) = apart {
                            draw(done);
                        }
                        (row, row)
                    }
                });
            }
        }
        if let Some(done) = bar {
            draw(done);
        }
    };
    for center in centers {
        let at = curve_step(f64::from(center.x));
        if at != step.at {
            if step.at != i64::MIN {
                close(&mut step);
            }
            (step.at, step.first, step.more) = (at, center, false);
        } else {
            step.more = true;
        }
        let row = ((center.y * ROWS).max(0.0) as usize).min(last_row);
        step.rows[row / 64] |= 1 << (row % 64);
    }
    if step.at != i64::MIN {
        close(&mut step);
    }
    merged
}

/// Draws `dots` of `radius`, all in `color`.
///
/// Each is a stroke with round ends, as Dart's batches of round points were,
/// not a circle in one fill of them all. The Mac's renderer cuts a fill into
/// triangles by following every outline that crosses each line, and a take's
/// dots lie on top of each other by the thousand: the time grows with nearly
/// the cube of the take's length, to many seconds for one of four minutes. A
/// stroke is cut dot by dot, and a path of nothing but dots once for them all
/// (`iced_wgpu`'s `stroke_dots`, vendored).
pub fn draw_dots(
    frame: &mut Frame,
    dots: impl IntoIterator<Item = impl Into<Dot>>,
    radius: f32,
    color: Color,
) {
    frame.stroke(
        &dots_path(dots),
        Stroke::default()
            .with_color(color)
            .with_width(2.0 * radius)
            .with_line_cap(LineCap::Round),
    );
}

/// What [`draw_dots`] strokes: a line down each of `dots`, from its center to
/// itself where it is round.
fn dots_path(dots: impl IntoIterator<Item = impl Into<Dot>>) -> Path {
    Path::new(|b| {
        for dot in dots {
            let Dot { top, length } = dot.into();
            b.move_to(top);
            b.line_to(Point::new(top.x, top.y + length));
        }
    })
}

/// A color as a comparable key.
pub fn color_key(c: Color) -> [u32; 4] {
    [c.r.to_bits(), c.g.to_bits(), c.b.to_bits(), c.a.to_bits()]
}

#[cfg(test)]
pub(crate) mod testing {
    use std::fmt::Debug;

    /// Asserts that the pixels `got` are those `want`ed: but for a rounding,
    /// as the Mac's renderer cuts what is in view into other triangles than
    /// the whole of it; and where the curve is `thinned`, but for the shading
    /// of an edge here and there.
    pub fn assert_alike(got: &[u8], want: &[u8], thinned: bool, what: impl Debug) {
        assert_eq!(got.len(), want.len(), "{what:?}");
        let (by, few) = if thinned {
            (64, got.len() / 1000)
        } else {
            (4, 0)
        };
        let unlike = got.iter().zip(want).filter(|(a, b)| a.abs_diff(**b) > by);
        let unlike = unlike.count();
        assert!(unlike <= few, "{what:?}: {unlike} bytes differ");
    }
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

    #[test]
    fn of_the_points_that_share_a_pixel_a_line_keeps_the_lowest_and_the_highest() {
        let line = |ys: &[f64], per_step: usize| {
            let points = ys.iter().enumerate();
            let points = points.map(|(i, &y)| ((i / per_step) as i64, (i as f64, y)));
            thinned_line(points)
        };
        let ys = [5.0, 9.0, 1.0, 4.0, 7.0, 7.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0];
        // In their order: up then down, or down then up.
        assert_eq!(
            line(&ys, 4),
            [
                (1.0, 9.0),
                (2.0, 1.0),
                (5.0, 7.5),
                (6.0, 2.0),
                (8.0, 3.0),
                (11.0, 6.0)
            ]
        );
        for few in [1, 2] {
            let all: Vec<_> = (0..12).map(|i| (i as f64, ys[i])).collect();
            assert_eq!(line(&ys, few), all, "{few} to a pixel: all of them");
        }
        assert!(line(&[], 1).is_empty());

        // Of any numbers, each step's lowest and highest.
        for seed in 1..200u64 {
            let ys: Vec<f64> = (0..60u64).map(|i| (i * i * seed % 17) as f64).collect();
            let kept = line(&ys, 7);
            assert!(kept.is_sorted_by(|a, b| a.0 < b.0));
            for (step, ys) in ys.chunks(7).enumerate() {
                let within = |x: f64| x as usize / 7 == step;
                let kept: Vec<f64> = kept.iter().filter(|p| within(p.0)).map(|p| p.1).collect();
                let ends = |ys: &[f64]| {
                    let (low, high) = (f64::INFINITY, f64::NEG_INFINITY);
                    ys.iter()
                        .fold((low, high), |(low, high), &y| (low.min(y), high.max(y)))
                };
                assert!(kept.len() <= 2);
                assert_eq!(ends(&kept), ends(ys), "seed {seed}, step {step}");
            }
        }
    }

    // An hour's formants were a million dots, one over the other.
    #[test]
    fn dots_over_each_other_are_one_bar_and_those_apart_stay_dots() {
        let merged = |centers: &[(f32, f32)]| {
            let centers = centers.iter().map(|&(x, y)| Point::new(x, y));
            let dots = merged_dots(centers, 1.4, 100.0);
            let dots = dots
                .iter()
                .map(|dot| (dot.top.x, dot.top.y, dot.top.y + dot.length));
            dots.collect::<Vec<_>>()
        };
        // A pixel each: as they are.
        let apart = [(0.1, 10.03), (0.6, 10.41), (1.2, 99.98), (7.7, 0.0)];
        assert_eq!(merged(&apart), apart.map(|(x, y)| (x, y, y)));
        // In one: those less than their radius apart make a bar.
        let near = |got: &[(f32, f32, f32)], want: &[(f32, f32, f32)]| {
            let far = |a: f32, b: f32| (a - b).abs() > 0.13;
            assert_eq!(got.len(), want.len(), "{got:?}");
            for (g, w) in got.iter().zip(want) {
                assert!(
                    g.0 == w.0 && !far(g.1, w.1) && !far(g.2, w.2),
                    "{got:?}, not {want:?}"
                );
            }
        };
        near(
            &merged(&[(4.0, 50.0), (4.1, 48.9), (4.2, 51.2), (4.3, 60.0)]),
            &[(4.0, 48.9, 51.2), (4.0, 60.0, 60.0)],
        );
        // Past the drawing's ends, at them.
        near(
            &merged(&[(4.0, -9.0), (4.1, 0.0), (4.2, 500.0)]),
            &[(4.0, 0.0, 0.0), (4.0, 100.0, 100.0)],
        );
        assert!(merged(&[]).is_empty());

        // A hundred to a pixel, over the whole height, are a bar each.
        let many: Vec<(f32, f32)> = (0..100_000)
            .map(|i| (i as f32 / 200.0, (i * 37 % 100) as f32))
            .collect();
        assert_eq!(merged(&many).len(), 1000);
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
        assert!((taken.iter().map(|dot| dot.top)).eq(centers.clone()));
        assert!(taken.iter().all(|dot| dot.length == 0.0));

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

    // The dots over each other in one step across are one bar, its lower end
    // the same triangles moved down.
    #[test]
    fn a_bar_is_cut_into_the_triangles_a_line_down_is() {
        let bars: Vec<Dot> = (0..60)
            .map(|i| Dot {
                top: Point::new(i as f32 * 20.0, 3.0 * i as f32),
                length: i as f32 * 0.5,
            })
            .collect();
        for radius in [1.1, 1.4, 3.0] {
            let stroke = Stroke::default()
                .with_color(RED)
                .with_width(2.0 * radius)
                .with_line_cap(LineCap::Round);
            let once = triangles(&[dots_path(bars.iter().copied())], stroke);
            // A line across after them has them all cut one by one.
            let one_by_one = triangles(
                &[Path::new(|b| {
                    for bar in &bars {
                        b.move_to(bar.top);
                        b.line_to(Point::new(bar.top.x, bar.top.y + bar.length));
                    }
                    b.move_to(Point::new(0.0, 210.0));
                    b.line_to(Point::new(9.0, 210.0));
                })],
                stroke,
            );
            assert!(once.vertices.len() < one_by_one.vertices.len());
            assert_eq!(once.indices, one_by_one.indices[..once.indices.len()]);
            for (a, b) in once.vertices.iter().zip(&one_by_one.vertices) {
                let [x, y] = [0, 1].map(|i| (a.position[i] - b.position[i]).abs());
                assert!(x < 1e-3 && y < 1e-3, "radius {radius}: {a:?}, not {b:?}");
                assert_eq!(a.color, b.color);
            }
        }
    }

    // Swept down, an hour's loudness took the Mac's renderer a minute to cut
    // into triangles: each of its points among every rise and fall beside it.
    #[test]
    fn what_lies_under_a_curve_is_swept_across() {
        use iced_renderer::wgpu::geometry::sweep;
        let under = |size: Size| {
            Path::new(|b| {
                b.move_to(Point::new(0.0, size.height));
                b.line_to(Point::new(size.width / 2.0, 0.0));
                b.line_to(Point::new(size.width, size.height));
                b.close();
            })
        };
        let wide = sweep(under(Size::new(900.0, 60.0)).raw());
        let tall = sweep(under(Size::new(60.0, 900.0)).raw());
        assert_eq!(
            (format!("{wide:?}"), format!("{tall:?}")),
            ("Horizontal".into(), "Vertical".into())
        );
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
