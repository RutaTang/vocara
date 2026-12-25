//! What lies around an open menu: a barrier over the whole window, with no
//! color, as a popup route's (`barrierDismissible`). The app's three menus
//! have the same one: the context menus and drop-downs of a screen
//! (`track_context_menu::menu_host`), a control's own pop-up
//! (`mixer_shared::PopupMenu`), and the tag filter's (`anchored`).
//!
//! A tap on it closes the menu: a press of any button (or a touch), let go
//! within the tap slop (`gesture::AnyTap`), and nothing beneath has it. So a
//! click on the menu's button closes the menu it opened.
//!
//! But not the second click of the double click that opened it: a double
//! click on a menu's button leaves the menu open, as a single click does.
//! It closed the menu again, always under a pop-up that hangs below its
//! button, and under one that hangs from the pointer (a take's "…") when the
//! hand drifted a pixel left or up between the two clicks: the user saw the
//! menu flash. That press is told from a later one as what a click puts
//! under the pointer tells it (`last_press::Settle`): near the click that
//! opened the menu, until a double click's interval after it, and near each
//! press of a run of quick ones. A menu a right click opened keeps a second
//! right click so, but a left one beside it is meant, and closes it at once.
//!
//! What a rounded corner of the menu's card leaves out is the barrier's: a
//! menu that hangs from the pointer has its corner right there, and a later
//! click on its button, the hand not having moved, did nothing.

use iced::advanced::Shell;
use iced::{mouse, window, Event, Point, Rectangle};
use iced_winit::occlusion;

use super::confirm_dialog::settle;
use super::gesture::{any_tap_event, AnyTap};
use super::last_press::{self, pressed, Read, Settle, Shown};
use crate::ui::core::theme::radius;

/// An open menu's barrier (see the module docs): the tap on it in flight,
/// and the click that opened the menu, for as long as a double click's
/// second may come.
#[derive(Debug, Default)]
pub struct MenuBarrier {
    tap: AnyTap,
    settle: Settle,
}

impl MenuBarrier {
    /// The barrier of a menu that opens now, by the window's last click if
    /// that may have opened it.
    pub fn opened() -> Self {
        Self {
            tap: AnyTap::default(),
            settle: Settle::of_a_menu(last_press::last_click()),
        }
    }

    /// Takes in an `event`, before the menu, laid out at `menu`, has it, the
    /// pointer at `cursor`: whether it closes the menu, and whether it is
    /// the barrier's, which whoever draws the menu then captures. The press
    /// the barrier keeps is neither: the menu has it too, as it has every
    /// event, so that what settles in it (`just_placed::menu_just_placed`)
    /// sees the run of clicks go on.
    pub fn event<M>(
        &mut self,
        event: &Event,
        menu: Rectangle,
        cursor: mouse::Cursor,
        shell: &mut Shell<'_, M>,
    ) -> (bool, bool) {
        let last = last_press::last_click();
        let next = match event {
            Event::Window(window::Event::RedrawRequested(at)) => {
                let read = Read::default();
                Some(self.settle.frame(*at, settle(), read, last, Shown::Clearly))
            }
            _ => self.settle.took_in(last),
        };
        // A window nobody can see is drawn again as it is uncovered.
        if let Some(next) = next.filter(|_| !occlusion::covered()) {
            shell.request_redraw_at(next);
        }
        let press = last.filter(|_| matches!(pressed(event), Some((_, true))));
        if press.is_some_and(|press| self.settle.keeps_from_barrier(&press)) {
            self.settle.kept(last, settle());
            return (false, false);
        }
        any_tap_event(&mut self.tap, event, |at| !covers(menu, at), cursor)
    }
}

/// Whether a menu's card at `card` lies over `at`: not where its corner is
/// rounded off.
fn covers(card: Rectangle, at: Point) -> bool {
    let radius = radius::CARD.min(card.width / 2.0).min(card.height / 2.0);
    let middle = card.shrink(radius);
    let nearest = Point::new(
        at.x.clamp(middle.x, middle.x + middle.width),
        at.y.clamp(middle.y, middle.y + middle.height),
    );
    card.contains(at) && at.distance(nearest) <= radius
}
