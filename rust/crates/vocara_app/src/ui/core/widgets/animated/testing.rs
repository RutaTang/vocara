//! A window for animation tests: the view is rebuilt each frame and diffed
//! into the last frame's widget tree, as the app does, the frame's time is
//! the test's, and what was drawn can be read back pixel by pixel.

use std::borrow::Cow;
use std::sync::Once;
use std::time::Duration;

use iced::advanced::clipboard;
use iced::advanced::renderer::{self as core_renderer, Headless};
use iced::time::Instant;
use iced::{mouse, window, Color, Element, Event, Point, Renderer, Size};
use iced_test::runtime::user_interface::{self, UserInterface};
use iced_winit::gesture::{self, Wheel};
use iced_winit::pass;

use crate::ui::core::icons;
use crate::ui::core::theme::{app_theme, font, DEFAULT_TEXT_SIZE};

/// A millisecond.
pub const MS: Duration = Duration::from_millis(1);

/// The window's background, where nothing is drawn.
pub const BACKGROUND: Color = Color::BLACK;

/// A frame at `at` (`RedrawRequested`).
pub fn redraw(at: Instant) -> Event {
    Event::Window(window::Event::RedrawRequested(at))
}

/// The pointer moved to `to`.
pub fn move_to(to: Point) -> Event {
    Event::Mouse(mouse::Event::CursorMoved { position: to })
}

/// See the module docs.
pub struct Frames {
    renderer: Renderer,
    cache: user_interface::Cache,
    size: Size,
    /// The pixels a point is wide.
    scale: f32,
    cursor: Point,
    /// The last frame, drawn, as RGBA rows.
    pixels: Vec<u8>,
    /// The cursor the last frame asked for.
    interaction: mouse::Interaction,
    /// The frame the last frame asked for next.
    asked: window::RedrawRequest,
}

impl Frames {
    /// A `size` window with the app's fonts, the pointer outside it.
    pub fn new(size: Size) -> Self {
        Self::drawn_by(None, size).expect("a headless renderer")
    }

    /// [`Frames::new`], drawn by the software renderer whatever the machine
    /// has: only it tells what a frame drew again (`ui::redrawn`).
    pub fn in_software(size: Size) -> Self {
        Self::drawn_by(Some("tiny-skia"), size).expect("the software renderer")
    }

    /// [`Frames::new`], drawn by the renderer a Mac draws with
    /// (`iced_wgpu`); none, and a line that says so, where nothing here can
    /// run it.
    pub fn on_a_gpu(size: Size) -> Option<Self> {
        let frames = Self::drawn_by(Some("wgpu"), size);
        if frames.is_none() {
            eprintln!(
                "skipped: no GPU here, nor a Vulkan driver in its place \
                 (lavapipe is one: VK_DRIVER_FILES=<its lvp_icd.json>)"
            );
        }
        frames
    }

    fn drawn_by(backend: Option<&str>, size: Size) -> Option<Self> {
        static FONTS: Once = Once::new();
        FONTS.call_once(|| {
            font::install();
            iced_test::renderer::graphics::text::font_system()
                .write()
                .expect("the font system")
                .load_font(Cow::Borrowed(icons::FONT_BYTES));
        });
        let renderer = iced_test::futures::futures::executor::block_on(
            <Renderer as Headless>::new(font::REGULAR, DEFAULT_TEXT_SIZE.into(), backend),
        )?;
        Some(Self {
            renderer,
            cache: user_interface::Cache::default(),
            size,
            scale: 1.0,
            cursor: Point::new(-100.0, -100.0),
            pixels: Vec::new(),
            interaction: mouse::Interaction::None,
            asked: window::RedrawRequest::Wait,
        })
    }

    /// Makes the window `size`, on a display `scale` pixels to the point.
    pub fn resize(&mut self, size: Size, scale: f32) {
        self.size = size;
        self.scale = scale;
    }

    /// Puts the pointer at `at` (moving it there in the next frame's events
    /// too).
    pub fn point_at(&mut self, at: Point) {
        self.cursor = at;
    }

    /// Builds `view`, feeds it `events` then a frame at `at`, and draws it;
    /// whether it asked for another frame.
    pub fn frame<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        events: &[Event],
        at: Instant,
    ) -> bool {
        self.frame_messages(view, events, at).0
    }

    /// [`Frames::frame`], with the messages the view published.
    pub fn frame_messages<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        events: &[Event],
        at: Instant,
    ) -> (bool, Vec<M>) {
        self.run(view, events, &[], at, true, false)
    }

    /// What `events` make `view` publish, and after them the frame at `at`, of
    /// a view built anew: the run loop takes what they publish in before it
    /// draws, so that what only the view that had them knew is gone. Those that
    /// wait for the next pass come to it built anew too.
    pub fn turn<'a, M>(
        &mut self,
        view: impl Fn() -> Element<'a, M>,
        events: &[Event],
        at: Instant,
    ) -> Vec<M> {
        let mut messages = Vec::new();
        let mut waits = vec![move_to(self.cursor)];
        waits.extend(events.iter().cloned());
        while !waits.is_empty() {
            let (sent, rest) = self.pass(view(), &waits, at);
            messages.extend(sent);
            waits = rest;
        }
        messages.extend(self.frame_messages(view(), &[], at).1);
        messages
    }

    /// [`Frames::frame_messages`] for `sent`: events, each wheel event's
    /// with the gesture the run loop hands along with it
    /// (`pan_zoom::testing`), dispatched as the run loop does.
    pub fn frame_sent<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        sent: &[(Event, Option<Wheel>)],
        at: Instant,
    ) -> (bool, Vec<M>) {
        let events: Vec<Event> = sent.iter().map(|(event, _)| event.clone()).collect();
        let wheels: Vec<Option<Wheel>> = sent
            .iter()
            .filter(|(event, _)| matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. })))
            .map(|(_, wheel)| *wheel)
            .collect();
        self.run(view, &events, &wheels, at, true, false)
    }

    /// [`Frames::frame`] with the pointer held still: no move is sent,
    /// though the frame's events see it where it is.
    pub fn frame_still<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        events: &[Event],
        at: Instant,
    ) -> bool {
        self.run(view, events, &[], at, false, false).0
    }

    /// [`Frames::frame_messages`] for `events` as the run loop hands in a
    /// slow frame's batch: the pointer follows each move among them as it
    /// comes and stays where they leave it; a button's, a finger's or a
    /// wheel's event sees it where it was as that event came in, and the
    /// events between them, a run at a time, where the run left it
    /// (`iced_winit::gesture::update_each`).
    pub fn frame_batch<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        events: &[Event],
        at: Instant,
    ) -> (bool, Vec<M>) {
        self.run(view, events, &[], at, true, true)
    }

    /// A frame of `view` at `at`, then one pass of the run loop over
    /// `events`, the pointer still: the messages it published, and the
    /// events that wait for the view they make (`iced_winit::pass`).
    pub fn pass<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        events: &[Event],
        at: Instant,
    ) -> (Vec<M>, Vec<Event>) {
        let untold: Vec<_> = events.iter().map(|event| (event.clone(), None)).collect();
        let (messages, rest) = self.pass_told(view, untold, at);
        (messages, rest.into_iter().map(|(event, _)| event).collect())
    }

    /// [`Frames::pass`], each of `events` with when it happened, where the
    /// platform tells that of a button's.
    pub fn pass_told<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        events: Vec<(Event, Option<Instant>)>,
        at: Instant,
    ) -> (Vec<M>, Vec<(Event, Option<Instant>)>) {
        let cursor = mouse::Cursor::Available(self.cursor);
        let mut ui = UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let (renderer, clipboard) = (&mut self.renderer, &mut clipboard::Null);
        let mut messages = Vec::new();
        let drew = pass::draw(
            &mut ui,
            at,
            false,
            cursor,
            renderer,
            clipboard,
            &mut messages,
        );
        let (events, times): (Vec<Event>, Vec<_>) = events.into_iter().unzip();
        let mut arrivals = gesture::arrivals(cursor, &events);
        for (arrival, time) in arrivals.iter_mut().zip(times) {
            if let Some(arrival) = arrival {
                arrival.time = time;
            }
        }
        let mut batch = pass::Batch {
            events,
            wheels: Vec::new(),
            arrivals,
        };
        let (took, _, rest) = pass::hand_in(
            &mut ui,
            &mut batch,
            cursor,
            renderer,
            clipboard,
            &mut messages,
        );
        self.asked = [drew, took]
            .into_iter()
            .map(|state| match state {
                user_interface::State::Updated { redraw_request, .. } => redraw_request,
                user_interface::State::Outdated => window::RedrawRequest::NextFrame,
            })
            .min()
            .unwrap_or(window::RedrawRequest::Wait);
        self.cache = ui.into_cache();
        let times = rest.arrivals.iter().map(|a| a.and_then(|a| a.time));
        (messages, rest.events.into_iter().zip(times).collect())
    }

    fn run<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        events: &[Event],
        wheels: &[Option<Wheel>],
        at: Instant,
        moved: bool,
        batch: bool,
    ) -> (bool, Vec<M>) {
        let ran = self.run_unshot(view, events, wheels, at, moved, batch);
        self.shoot();
        ran
    }

    /// Draws `view` at `at`, its pointer still, for what the renderer holds
    /// of it: [`Frames::pixels`] shows it only once it is [shot](Self::shoot).
    pub fn record<'a, M>(&mut self, view: impl Into<Element<'a, M>>, at: Instant) {
        let _ = self.run_unshot(view, &[], &[], at, false, false);
    }

    /// [`Frames::record`] at each of `at`, `view` built once, as the run
    /// loop draws the frames that change nothing in the app; `drew` hears of
    /// each.
    pub fn record_each<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        at: impl IntoIterator<Item = Instant>,
        mut drew: impl FnMut(&mut Self),
    ) {
        let cursor = mouse::Cursor::Available(self.cursor);
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(view, self.size, cache, &mut self.renderer);
        for at in at {
            let (renderer, clipboard) = (&mut self.renderer, &mut clipboard::Null);
            let mut messages = Vec::new();
            let _ = pass::draw(
                &mut ui,
                at,
                false,
                cursor,
                renderer,
                clipboard,
                &mut messages,
            );
            assert!(messages.is_empty(), "it changes something");
            let style = core_renderer::Style {
                text_color: Color::WHITE,
            };
            ui.draw(renderer, &app_theme(), &style, cursor);
            drew(self);
        }
        self.cache = ui.into_cache();
    }

    /// Draws all the last frame holds into [`Frames::pixels`].
    pub fn shoot(&mut self) {
        self.pixels = self.renderer.screenshot(
            Size::new(
                (self.size.width * self.scale) as u32,
                (self.size.height * self.scale) as u32,
            ),
            self.scale,
            BACKGROUND,
        );
    }

    fn run_unshot<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        events: &[Event],
        wheels: &[Option<Wheel>],
        at: Instant,
        moved: bool,
        batch: bool,
    ) -> (bool, Vec<M>) {
        // Where the pointer is as the frame's events begin.
        let start = self.cursor;
        if batch {
            for event in events {
                if let Event::Mouse(mouse::Event::CursorMoved { position }) = event {
                    self.cursor = *position;
                }
            }
        }
        let cursor = mouse::Cursor::Available(self.cursor);
        let mut ui = UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut messages = Vec::new();
        let mut events = events.to_vec();
        if moved {
            events.insert(0, move_to(start));
        }
        let renderer = &mut self.renderer;
        // Where the pointer was as each came in.
        let arrivals = gesture::arrivals(mouse::Cursor::Available(start), &events);
        let _ = gesture::update_each(&events, wheels, &arrivals, |events| {
            ui.update(
                events,
                gesture::cursor(cursor),
                renderer,
                &mut clipboard::Null,
                &mut messages,
            )
        });
        let (state, _) = ui.update(
            &[redraw(at)],
            cursor,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        ui.draw(
            &mut self.renderer,
            &app_theme(),
            &core_renderer::Style {
                text_color: Color::WHITE,
            },
            cursor,
        );
        self.cache = ui.into_cache();
        if let user_interface::State::Updated {
            mouse_interaction,
            redraw_request,
            ..
        } = state
        {
            self.interaction = mouse_interaction;
            self.asked = redraw_request;
        }
        let more = matches!(
            state,
            user_interface::State::Updated {
                redraw_request: window::RedrawRequest::NextFrame,
                ..
            }
        );
        (more, messages)
    }

    /// The cursor `view`, as the last frame left it, asks for with the
    /// pointer at each of `points`.
    pub fn interactions<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        points: impl IntoIterator<Item = Point>,
    ) -> Vec<(Point, mouse::Interaction)> {
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(view, self.size, cache, &mut self.renderer);
        let mut asked = Vec::new();
        for at in points {
            let cursor = mouse::Cursor::Available(at);
            let (renderer, clipboard) = (&mut self.renderer, &mut clipboard::Null);
            let (state, _) = ui.update(&[], cursor, renderer, clipboard, &mut Vec::new());
            if let user_interface::State::Updated {
                mouse_interaction, ..
            } = state
            {
                asked.push((at, mouse_interaction));
            }
        }
        self.cache = ui.into_cache();
        asked
    }

    /// Runs `operation` over `view`, as the last frame left it.
    pub fn operate<'a, M>(
        &mut self,
        view: impl Into<Element<'a, M>>,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        let mut ui = UserInterface::build(
            view,
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        ui.operate(&self.renderer, operation);
        self.cache = ui.into_cache();
    }

    /// The cursor the last frame asked for under the pointer.
    pub fn interaction(&self) -> mouse::Interaction {
        self.interaction
    }

    /// When the last frame, or what was handed in after it, asked for the
    /// next (a 60th of a second on, if at once), it having begun at `at`.
    pub fn next(&self, at: Instant) -> Option<Instant> {
        match self.asked {
            window::RedrawRequest::NextFrame => Some(at + 16 * MS),
            window::RedrawRequest::At(next) => Some(next.max(at + MS)),
            window::RedrawRequest::Wait => None,
        }
    }

    /// Draws `view` at `at`, then each frame it asks for (the next a 60th
    /// of a second on), as the window would, up to `until`: when the last
    /// was drawn.
    pub fn drawn<'a, M: 'a>(
        &mut self,
        view: impl Fn() -> Element<'a, M>,
        at: Instant,
        until: Instant,
    ) -> Instant {
        let mut at = at;
        loop {
            let _ = self.frame(view(), &[], at);
            match self.next(at) {
                Some(next) if next <= until => at = next,
                _ => return at,
            }
        }
    }

    /// The renderer, holding what the last frame drew.
    pub fn renderer(&mut self) -> &mut Renderer {
        &mut self.renderer
    }

    /// The last frame, drawn, as RGBA rows.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The color drawn at `at` in the last frame.
    pub fn pixel(&self, at: Point) -> Color {
        let (x, y) = (at.x as usize, at.y as usize);
        let i = (y * self.size.width as usize + x) * 4;
        let p = &self.pixels[i..i + 4];
        Color::from_rgba8(p[0], p[1], p[2], f32::from(p[3]) / 255.0)
    }

    /// The inside of the box filled with one color around `at`, a point of
    /// it with nothing drawn above, below or, `below_its_top` under the box's
    /// top, beside it: a field's well, up to its outline.
    pub fn filled_around(&self, at: Point, below_its_top: f32) -> iced::Rectangle {
        let filled = self.pixel(at);
        let edge = |from: Point, dx: f32, dy: f32| {
            let step = |n: u16| Point::new(from.x + f32::from(n) * dx, from.y + f32::from(n) * dy);
            let last = (0..u16::MAX).take_while(|n| self.pixel(step(*n)) == filled);
            step(last.last().expect("filled at the point"))
        };
        let (top, bottom) = (edge(at, 0.0, -1.0).y, edge(at, 0.0, 1.0).y);
        let row = Point::new(at.x, top + below_its_top);
        let (left, right) = (edge(row, -1.0, 0.0).x, edge(row, 1.0, 0.0).x);
        iced::Rectangle::new(
            Point::new(left, top),
            Size::new(right - left + 1.0, bottom - top + 1.0),
        )
    }

    /// The brightest channel drawn anywhere in `from`..`to` (a glyph's ink).
    pub fn ink(&self, from: Point, to: Point) -> u8 {
        let mut most = 0;
        for y in from.y as usize..to.y as usize {
            for x in from.x as usize..to.x as usize {
                let i = (y * self.size.width as usize + x) * 4;
                most = most.max(
                    self.pixels[i]
                        .max(self.pixels[i + 1])
                        .max(self.pixels[i + 2]),
                );
            }
        }
        most
    }
}

/// `a` drawn over `b` (what a pixel of `a` at its alpha shows on `b`).
pub fn over(a: Color, b: Color) -> Color {
    Color {
        r: a.r * a.a + b.r * (1.0 - a.a),
        g: a.g * a.a + b.g * (1.0 - a.a),
        b: a.b * a.a + b.b * (1.0 - a.a),
        a: 1.0,
    }
}

/// Whether two colors match to within a step or two of 8 bits.
pub fn near(a: Color, b: Color) -> bool {
    let [ar, ag, ab, _] = a.into_rgba8();
    let [br, bg, bb, _] = b.into_rgba8();
    ar.abs_diff(br) <= 2 && ag.abs_diff(bg) <= 2 && ab.abs_diff(bb) <= 2
}
