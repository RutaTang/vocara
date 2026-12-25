//! Brings what was just added into view. A row added to a list by a button
//! that is somewhere else (a bus's lane, from the mixer) may land where the
//! list does not show it, and nothing seemed to have happened.

use iced::advanced::widget::operation::{Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation};
use iced::widget::scrollable::AbsoluteOffset;
use iced::{Rectangle, Task, Vector};
use iced_winit::runtime::{task, Action};

/// Scrolls the list that the container `id` is in, as little as shows all of
/// it; nothing where no such container is up.
pub fn show<T>(id: impl Into<Id>) -> Task<T> {
    task::effect(Action::widget(Find {
        id: id.into(),
        lists: Vec::new(),
        entering: None,
        within: None,
        to: None,
    }))
}

/// Finds the container and its list, and how far that must be scrolled.
struct Find {
    id: Id,
    /// Every list so far: where it is, and how far it is scrolled.
    lists: Vec<(Rectangle, Vector)>,
    /// The list just reported, for the traversal of its content that
    /// follows.
    entering: Option<usize>,
    /// The innermost list being traversed.
    within: Option<usize>,
    to: Option<Scroll>,
}

impl Operation for Find {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let Some(list) = self.entering.take() else {
            return operate(self);
        };
        let outer = self.within.replace(list);
        operate(self);
        self.within = outer;
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.entering = None;
        if id != Some(&self.id) {
            return;
        }
        self.to = self.within.map(|list| {
            let (view, at) = self.lists[list];
            Scroll {
                list,
                x: nearest(at.x, view.width, bounds.x - view.x, bounds.width),
                y: nearest(at.y, view.height, bounds.y - view.y, bounds.height),
            }
        });
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.entering = Some(self.lists.len());
        self.lists.push((bounds, translation));
    }

    fn finish(&self) -> Outcome<()> {
        match self.to {
            Some(scroll) => Outcome::Chain(Box::new(scroll)),
            None => Outcome::None,
        }
    }
}

/// The offset nearest to `at` where a list that shows `view` of its content
/// shows what is `len` long from `start` on, its start if it is longer.
fn nearest(at: f32, view: f32, start: f32, len: f32) -> f32 {
    at.max(start + len - view).min(start)
}

/// Scrolls the `list`th list, counted from 0 as the traversal meets them.
#[derive(Clone, Copy)]
struct Scroll {
    list: usize,
    x: f32,
    y: f32,
}

impl Operation for Scroll {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        _: Vector,
        state: &mut dyn Scrollable,
    ) {
        if self.list == 0 {
            state.scroll_to(AbsoluteOffset {
                x: Some(self.x),
                y: Some(self.y),
            });
        }
        self.list = self.list.wrapping_sub(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_scrolls_no_further_than_it_takes() {
        // In view.
        assert_eq!(nearest(100.0, 200.0, 100.0, 50.0), 100.0);
        assert_eq!(nearest(100.0, 200.0, 250.0, 50.0), 100.0);
        // Below, or cut at the end.
        assert_eq!(nearest(100.0, 200.0, 500.0, 50.0), 350.0);
        assert_eq!(nearest(100.0, 200.0, 280.0, 50.0), 130.0);
        // Above, or cut at the start.
        assert_eq!(nearest(100.0, 200.0, 20.0, 50.0), 20.0);
        // Longer than the list: from its start.
        assert_eq!(nearest(100.0, 200.0, 400.0, 900.0), 400.0);
    }
}
