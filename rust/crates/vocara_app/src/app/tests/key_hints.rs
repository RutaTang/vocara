//! What a tooltip says of the keys, held against what they do there: a hint
//! named keys that did something else (the Equalizer's).

use iced::keyboard::key::Named;
use iced::Point;

use super::by_keyboard::{on_a_song, State};
use super::keyboard_back::User;
use crate::ui::core::widgets::controls::{KEYS_HINT, TYPE_HINT};
use crate::ui::core::widgets::focus_ring::Along;
use crate::ui::core::widgets::focus_traversal::testing::{give_to, stop_at, Stop};
use crate::ui::core::widgets::focus_traversal::PANELS_HINT;
use crate::ui::song_practice_detail::widgets::fx_panel::{
    EFFECTS_KEYS, EFFECT_KEYS, EFFECT_SLIDER_KEYS, EQ_BAND_KEYS, EQ_KEYS, EQ_KEYS_HINT,
};
use crate::ui::song_practice_detail::widgets::mixer_strip::{STRIP_KEYS, STRIP_SLIDER_KEYS};
use crate::ui::song_practice_detail::widgets::track_row::{
    HEADER_FADER_KEYS, HEADER_KEYS, MASTER_KEYS,
};

/// The song page with the inspector on a take whose effects are on and on a bus
/// whose are off, and the mixer.
const PAGES: [State; 2] = [
    on_a_song(&["Show analysis panel", "Mixer"]),
    on_a_song(&["Bus 1"]),
];

impl User {
    /// The hints up now, of all that names a key.
    fn hints(&mut self) -> Vec<String> {
        // A tip waits, then fades in.
        for _ in 0..2 {
            let at = self.later();
            self.screen.drawn(at);
        }
        let texts = self.screen.texts().into_iter().map(|(text, _)| text);
        texts.filter(|text| names_a_key(text)).collect()
    }

    /// What `key` takes the ring to from the `n`th stop.
    fn from(&mut self, n: usize, key: Named) -> usize {
        self.gives_to(n);
        self.goes(key)
    }

    fn gives_to(&mut self, n: usize) {
        give_to(n, |operation| self.screen.operate(operation));
    }
}

fn names_a_key(text: &str) -> bool {
    text.contains(['\u{2190}', '\u{2191}', '\u{2192}', '\u{2193}', '\u{2325}'])
        || ["Tab ", "arrow keys", "F6", "Return"]
            .iter()
            .any(|key| text.contains(key))
}

/// Whether what the pointer reads of the slider it is over is so: how the keys
/// come to it.
fn is_so_of(hint: &str, stop: &Stop) -> bool {
    let along = match hint {
        KEYS_HINT | EQ_KEYS_HINT => None,
        HEADER_FADER_KEYS => Some(Along::Row),
        EFFECT_SLIDER_KEYS => Some(Along::Column),
        STRIP_SLIDER_KEYS => Some(Along::Strip),
        _ => panic!("no check of {hint:?}"),
    };
    stop.slides && stop.group.map(|(_, along)| along) == along
}

/// Whether what is read with the ring on the `n`th stop is what the keys do.
fn does_so(user: &mut User, hint: &str, n: usize) -> bool {
    use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
    let stops = user.stops();
    // To another control in line with it, and to one of another such line.
    let on = |user: &mut User, key| {
        let to = user.from(n, key);
        (to != n && stops[to].group == stops[n].group).then_some(to)
    };
    let across = |user: &mut User, keys: [Named; 2]| {
        keys.into_iter().any(|key| {
            let to = user.from(n, key);
            let ways = [to, n].map(|at| stops[at].group.map(|(_, along)| along));
            stops[to].group != stops[n].group && ways[0] == ways[1]
        })
    };
    let sets = |user: &mut User, at: usize, keys: &[Named]| {
        stops[at].slides && keys.iter().all(|key| user.from(at, *key) == at)
    };
    // Past what is no slider in it: a strip's buttons, a reverb's menu.
    let first_slider = || {
        let in_it = |stop: &Stop| stop.slides && stop.group == stops[n].group;
        stops.iter().position(in_it).expect("a slider in it")
    };
    match hint {
        HEADER_KEYS => on(user, ArrowRight).is_some() && across(user, [ArrowDown, ArrowUp]),
        MASTER_KEYS => on(user, ArrowRight).is_some_and(|to| stops[to].slides),
        EFFECT_KEYS => {
            let slider = first_slider();
            on(user, ArrowDown).is_some() && sets(user, slider, &[ArrowLeft, ArrowRight])
        }
        EFFECTS_KEYS => across(user, [ArrowDown, ArrowUp]),
        EQ_KEYS => {
            let band = user.from(n, Named::Tab);
            stops[band].group.is_none() && stops[band].slides && across(user, [ArrowDown, ArrowUp])
        }
        EQ_BAND_KEYS => sets(user, n, &[ArrowLeft, ArrowRight, ArrowUp, ArrowDown]),
        STRIP_KEYS => {
            let slider = first_slider();
            on(user, ArrowDown).is_some()
                && across(user, [ArrowRight, ArrowLeft])
                && sets(user, slider, &[ArrowLeft, ArrowRight])
        }
        TYPE_HINT => {
            user.gives_to(n);
            user.tap(Named::Enter);
            let types = user.stops().iter().any(|stop| stop.field && stop.focused);
            user.tap(Named::Escape);
            types
        }
        _ => panic!("no check of {hint:?}"),
    }
}

/// Every hint that names a key, over whatever has one in the inspector, the
/// timeline and the mixer, for the pointer and for the ring.
#[test]
fn what_the_hints_say_of_the_keys_is_so() {
    let mut seen: Vec<&str> = Vec::new();
    let mut hint_of = |hints: Vec<String>| -> Option<&'static str> {
        let all = [
            KEYS_HINT,
            EQ_KEYS_HINT,
            HEADER_FADER_KEYS,
            EFFECT_SLIDER_KEYS,
            STRIP_SLIDER_KEYS,
            PANELS_HINT,
            HEADER_KEYS,
            MASTER_KEYS,
            EFFECT_KEYS,
            EFFECTS_KEYS,
            EQ_KEYS,
            EQ_BAND_KEYS,
            STRIP_KEYS,
            TYPE_HINT,
        ];
        assert!(hints.len() < 2, "one at a time: {hints:?}");
        let shown = hints.first()?;
        let hint = all.into_iter().find(|hint| shown.ends_with(hint));
        let hint = hint.unwrap_or_else(|| panic!("no check of {shown:?}"));
        if !seen.contains(&hint) {
            seen.push(hint);
        }
        Some(hint)
    };
    for state in &PAGES {
        let mut user = state.user();
        let clicks = state.clicks;
        for n in 0..user.stops().len() {
            // The pointer over it, where it shows and nothing in it lies.
            let stop = user.stops()[n];
            let at = stop.drawn.center();
            if stop.clip.contains(at) && stop_at(&user.stops(), at) == n {
                let now = user.later();
                user.screen.move_to(at, now);
                if let Some(hint) = hint_of(user.hints()) {
                    let on = user.on();
                    if hint == PANELS_HINT {
                        let panel = user.from(n, Named::F6);
                        assert_ne!(panel, n, "{clicks:?}: F6");
                    } else {
                        assert!(is_so_of(hint, &stop), "{clicks:?}: {hint:?} on {n}, {on}");
                    }
                }
                let now = user.later();
                user.screen.move_to(Point::new(700.0, 20.0), now);
            }
            user.gives_to(n);
            if let Some(hint) = hint_of(user.hints()) {
                let on = user.on();
                let so = hint == PANELS_HINT && user.from(n, Named::F6) != n
                    || does_so(&mut user, hint, n);
                assert!(so, "{clicks:?}: {hint:?} with the ring on {n}, {on}");
            }
            user.tap(Named::Escape);
        }
    }
    assert_eq!(seen.len(), 14, "each of them: {seen:?}");
}
