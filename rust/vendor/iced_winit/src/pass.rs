//! How the run loop hands a window's interface what came in for it
//! (`rust/vendor/README.md`: a Vocara patch): its events, a pass at a time
//! ([`hand_in`]), and its frames ([`draw`]). Here and not in the run loop,
//! which takes a display to run, so that a test's window goes through the
//! same code.

use crate::core::clipboard::Clipboard;
use crate::core::event;
use crate::core::time::Instant;
use crate::core::{Event, mouse, renderer, window};
use crate::gesture::{self, Arrival, Wheel};
use crate::occlusion;
use crate::runtime::user_interface::{self, UserInterface};

/// What came in for a window, in order.
#[derive(Debug, Clone, Default)]
pub struct Batch {
    /// The events.
    pub events: Vec<Event>,
    /// Each wheel event's gesture.
    pub wheels: Vec<Option<Wheel>>,
    /// Each event's arrival.
    pub arrivals: Vec<Option<Arrival>>,
}

/// What waits for the next pass ([`hand_in`]), of every window: its events,
/// their wheels' gestures and their arrivals, each with its window's.
#[derive(Debug, Default)]
pub struct Held {
    events: Vec<(window::Id, Event)>,
    wheels: Vec<(window::Id, Option<Wheel>)>,
    arrivals: Vec<Option<Arrival>>,
}

impl Held {
    /// Adds window `id`'s.
    pub fn push(&mut self, id: window::Id, rest: Batch) {
        self.events
            .extend(rest.events.into_iter().map(|event| (id, event)));
        self.wheels
            .extend(rest.wheels.into_iter().map(|wheel| (id, wheel)));
        self.arrivals.extend(rest.arrivals);
    }

    /// The events, the gestures and the arrivals, as the run loop queues
    /// what comes in.
    pub fn into_parts(
        self,
    ) -> (
        Vec<(window::Id, Event)>,
        Vec<(window::Id, Option<Wheel>)>,
        Vec<Option<Arrival>>,
    ) {
        (self.events, self.wheels, self.arrivals)
    }
}

/// Hands `batch` to `interface`, the pointer now at `cursor`, as far as it
/// can take it before it is built again: each wheel event, button and touch
/// event on its own, with its gesture and where and when it came in, the
/// events between them a run at a time ([`gesture::update_pass`]). Leaves
/// in `batch` what it handled, a status for each, and returns what waits for
/// the next pass, to come first in it ([`gesture::hold_back`]); if anything
/// does, the interface asks for a frame at once, which brings that pass.
pub fn hand_in<Message, Theme, Renderer>(
    interface: &mut UserInterface<'_, Message, Theme, Renderer>,
    batch: &mut Batch,
    cursor: mouse::Cursor,
    renderer: &mut Renderer,
    clipboard: &mut dyn Clipboard,
    messages: &mut Vec<Message>,
) -> (user_interface::State, Vec<event::Status>, Batch)
where
    Renderer: renderer::Renderer,
{
    let (mut state, statuses) = gesture::update_pass(
        &batch.events,
        &batch.wheels,
        &batch.arrivals,
        |events| {
            let published = messages.len();
            let (state, statuses) = interface.update(
                events,
                // An inertia cancel where its touch was, any other event
                // where the pointer was as it came in.
                gesture::cursor(cursor),
                renderer,
                clipboard,
                messages,
            );
            let answered = messages.len() > published
                || matches!(state, user_interface::State::Outdated);
            (state, statuses, answered)
        },
    );
    let (events, wheels, arrivals) = gesture::hold_back(
        &mut batch.events,
        &mut batch.wheels,
        &mut batch.arrivals,
        statuses.len(),
    );
    if !events.is_empty()
        && let user_interface::State::Updated { redraw_request, .. } =
            &mut state
    {
        *redraw_request = window::RedrawRequest::NextFrame;
    }
    let held = Batch {
        events,
        wheels,
        arrivals,
    };
    (state, statuses, held)
}

/// Hands `interface` the frame at `at`, one of a window nobody can see if
/// `covered` ([`occlusion::covered`]).
pub fn draw<Message, Theme, Renderer>(
    interface: &mut UserInterface<'_, Message, Theme, Renderer>,
    at: Instant,
    covered: bool,
    cursor: mouse::Cursor,
    renderer: &mut Renderer,
    clipboard: &mut dyn Clipboard,
    messages: &mut Vec<Message>,
) -> user_interface::State
where
    Renderer: renderer::Renderer,
{
    let frame = Event::Window(window::Event::RedrawRequested(at));
    let (state, _) = occlusion::with(covered, || {
        interface.update(&[frame], cursor, renderer, clipboard, messages)
    });
    state
}

#[cfg(test)]
mod tests {
    // No test can run the run loop, which makes its windows on a display:
    // that it hands everything in through here is read off its source.
    #[test]
    fn the_run_loop_hands_events_and_frames_in_through_here() {
        // Neither a line commented out nor one that only speaks of it.
        let code = |source: &str| -> String {
            source
                .lines()
                .filter_map(|line| line.split("//").next())
                .flat_map(str::split_whitespace)
                .collect()
        };
        assert_eq!(code("a(); // b\n    // c();\n  d();"), "a();d();");
        let run_loop = code(include_str!("lib.rs"));
        for (once, what) in [
            ("pass::hand_in(interface,&mutbatch,", "a window's events"),
            ("pass::draw(interface,now,unseen,", "a frame"),
            ("held.push(id,rest);", "what waits for the next pass"),
            ("(events,wheels,arrivals)=held.into_parts();", "put first"),
            ("covered.event(id,&window_event)", "a window covered or not"),
            ("letunseen=covered.is(id,", "as its frames are handed in"),
            ("window::left(window.redraw_at,now)", "a frame's time past"),
        ] {
            assert_eq!(run_loop.matches(once).count(), 1, "{what}: {once}");
        }
        assert!(!run_loop.contains("interface.update("), "all else");
        let window = code(include_str!("window.rs"));
        let kept = "self.redraw_at=asked(self.redraw_at,redraw_request);";
        assert!(window.contains(kept), "the sooner frame");
    }
}
