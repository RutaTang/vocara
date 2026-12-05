//! The fields' undo: ⌘Z takes back the last edit and ⇧⌘Z puts it back, as
//! Flutter's `TextField` did (its `UndoHistory`) and a macOS field does.
//!
//! A run of typing is one step, as is a run of deleting: an edit of the same
//! kind as the last, within [`RUN_PAUSE`] of it, joins its step. Any other
//! edit (a paste, a cut), a pause, a move of the caret from where the last
//! edit left it (by a key or a click, however soon the edit comes after
//! it), an undo or a redo starts a step of its own. Each field keeps its own history while it is on
//! screen, at most [`DEPTH`] steps, and forgets it when its text changes
//! from outside it (the app put another text in: another record's, a reset),
//! which no step leads back from.

use iced::time::{Duration, Instant};

/// How long a pause ends a run of typing (Flutter's `UndoHistory` throttle).
pub const RUN_PAUSE: Duration = Duration::from_millis(500);

/// How many steps a field keeps.
pub const DEPTH: usize = 100;

/// What kind of edit changed the text, for its runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Typed text (an input method's commit too).
    Typing,
    /// Backspace or Delete.
    Deleting,
    /// A paste, a cut: a step of its own.
    Other,
}

/// A field's text and its caret (or selection), as an undo puts them back.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot<C> {
    pub text: String,
    pub cursor: C,
}

/// A field's undo history (see the module docs).
#[derive(Debug, Clone)]
pub struct History<C> {
    undo: Vec<Step<C>>,
    redo: Vec<Step<C>>,
    /// The last edit's kind and time, while a run can go on from it.
    run: Option<(Kind, Instant)>,
    /// The text and caret the field's own edit, undo or redo last left,
    /// when known.
    left: Option<Snapshot<C>>,
}

/// A step: the text and caret before it, which an undo goes back to, and
/// after it, which a redo goes forward to: what its last edit left, known
/// once a later step, an undo or a redo has ended its run. Each keeps the
/// caret at its own change: a redo after two undos put the caret where the
/// second undo had left it, at the other change.
#[derive(Debug, Clone)]
struct Step<C> {
    before: Snapshot<C>,
    after: Option<Snapshot<C>>,
}

impl<C> Default for History<C> {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            run: None,
            left: None,
        }
    }
}

impl<C: Clone + PartialEq> History<C> {
    /// Takes in that an edit of `kind`, at `now`, changes the text from
    /// `before`: `before` is a step to go back to, unless the edit carries
    /// on the run of the last one (the caret where that edit left it). What
    /// was undone can no longer be redone.
    pub fn record(&mut self, before: Snapshot<C>, kind: Kind, now: Instant) {
        self.follow(&before.text);
        let moved = self
            .left
            .as_ref()
            .is_some_and(|left| left.cursor != before.cursor);
        let joins = !moved
            && self.run.is_some_and(|(last, at)| {
                last == kind
                    && kind != Kind::Other
                    && now.saturating_duration_since(at) <= RUN_PAUSE
            });
        if !joins {
            self.end_step(&before.text);
            self.undo.push(Step {
                before,
                after: None,
            });
            if self.undo.len() > DEPTH {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.run = Some((kind, now));
    }

    /// Takes in the text and caret the field's own edit, undo or redo left.
    pub fn left(&mut self, after: Snapshot<C>) {
        self.left = Some(after);
    }

    /// Takes in that the caret moved (a key, a click): the next edit
    /// starts a step of its own, however soon it comes. A field whose
    /// owner performs its edits sees a move only once the owner has, after
    /// the events in hand: a key typed with the move, a frame slower than
    /// the keys, found the caret where the last edit left it, and its
    /// typing joined that edit's step.
    pub fn end_run(&mut self) {
        self.run = None;
    }

    /// Takes in the text and caret the field's owner holds once it has
    /// performed the field's edits: what the last of them left stays what
    /// it left, unless the owner made another text of it. Taken from the
    /// owner as it was, a move made with the edit, before a frame, put the
    /// caret a redo puts back where the move took it, away from the change.
    pub fn performed(&mut self, now: Snapshot<C>) {
        if self.left.as_ref().is_none_or(|left| left.text != now.text) {
            self.left = Some(now);
        }
    }

    /// Forgets every step when the text is no longer the one the field
    /// left: it came from outside the field.
    pub fn follow(&mut self, text: &str) {
        if self.left.as_ref().is_some_and(|left| left.text != text) {
            *self = Self::default();
        }
    }

    /// ⌘Z from `current`: back to before the latest step whose text before
    /// is not `current`'s (an edit that changed nothing, a Backspace at the
    /// start, left a step of the same text), which ⇧⌘Z then goes forward
    /// from.
    pub fn undo(&mut self, current: Snapshot<C>) -> Option<Snapshot<C>> {
        self.follow(&current.text);
        self.end_step(&current.text);
        self.run = None;
        let step = pop_other(&mut self.undo, &current.text, |step| Some(&step.before))?;
        let after = match step.after {
            Some(after) if after.text == current.text => after,
            _ => self.at_change(current),
        };
        self.redo.push(Step {
            before: step.before.clone(),
            after: Some(after),
        });
        self.left(step.before.clone());
        Some(step.before)
    }

    /// ⇧⌘Z from `current`: forward to after the step the last undo went
    /// back from.
    pub fn redo(&mut self, current: Snapshot<C>) -> Option<Snapshot<C>> {
        self.follow(&current.text);
        self.run = None;
        let step = pop_other(&mut self.redo, &current.text, |step| step.after.as_ref())?;
        let forward = step.after?;
        let before = if step.before.text == current.text {
            step.before
        } else {
            self.at_change(current)
        };
        self.undo.push(Step {
            before,
            after: Some(forward.clone()),
        });
        self.left(forward.clone());
        Some(forward)
    }

    /// Ends the run of the latest step at what its last edit left, in
    /// `text`, the field's text now, unless its run has ended already (an
    /// undo went back over a later one since, and left its own caret).
    fn end_step(&mut self, text: &str) {
        let left = self.left.as_ref().filter(|left| left.text == text);
        if let (Some(step), Some(left)) = (self.undo.last_mut(), left) {
            step.after.get_or_insert_with(|| left.clone());
        }
    }

    /// `current` with the caret the field's last edit, undo or redo left
    /// in its text, as a step an undo or a redo keeps to come back to when
    /// it knows no better: a redo then puts the caret at the end of the
    /// change it puts back, and an undo after it at the change's start, as
    /// each first left it. With the caret where the key was pressed, a
    /// redo put it wherever the caret had been moved since (the end of the
    /// text, after ⌘↓), and the field showed that, not the text put back.
    fn at_change(&self, current: Snapshot<C>) -> Snapshot<C> {
        match &self.left {
            Some(left) if left.text == current.text => left.clone(),
            _ => current,
        }
    }
}

/// The last of `steps` whose end (`end`, the snapshot it leads to) is
/// there and not of `text`, those after it dropped.
fn pop_other<C>(
    steps: &mut Vec<Step<C>>,
    text: &str,
    end: impl Fn(&Step<C>) -> Option<&Snapshot<C>>,
) -> Option<Step<C>> {
    while let Some(step) = steps.pop() {
        if end(&step).is_some_and(|end| end.text != text) {
            return Some(step);
        }
    }
    None
}

/// Whether a key press is ⌘Z (`Some(false)`) or ⇧⌘Z (`Some(true)`): its
/// latin letter (`Key::to_latin`; ⇧ makes it "Z") with ⌘ held.
pub fn undo_key(latin: Option<char>, modifiers: iced::keyboard::Modifiers) -> Option<bool> {
    match latin? {
        'z' | 'Z' if modifiers.command() => Some(modifiers.shift() || latin == Some('Z')),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::Modifiers;

    fn at(text: &str) -> Snapshot<usize> {
        Snapshot {
            text: text.to_string(),
            cursor: text.len(),
        }
    }

    /// An edit from `from` to `to`, the caret at the end of each, as a
    /// field types it.
    fn typed(history: &mut History<usize>, from: &str, to: &str, kind: Kind, now: Instant) {
        history.record(at(from), kind, now);
        history.left(at(to));
    }

    #[test]
    fn a_typing_run_is_one_step_and_a_pause_or_a_paste_starts_another() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut h = History::default();
        typed(&mut h, "", "a", Kind::Typing, t0);
        typed(&mut h, "a", "ab", Kind::Typing, t0 + ms(100));
        typed(&mut h, "ab", "abc", Kind::Typing, t0 + ms(200));
        // A pause, then more.
        typed(&mut h, "abc", "abcd", Kind::Typing, t0 + ms(900));
        // A paste right after: a step of its own.
        typed(&mut h, "abcd", "abcd!", Kind::Other, t0 + ms(950));
        assert_eq!(h.undo(at("abcd!")).unwrap().text, "abcd");
        assert_eq!(h.undo(at("abcd")).unwrap().text, "abc");
        assert_eq!(h.undo(at("abc")).unwrap().text, "");
        assert_eq!(h.undo(at("")), None);
        // And forward again, step by step.
        assert_eq!(h.redo(at("")).unwrap().text, "abc");
        assert_eq!(h.redo(at("abc")).unwrap().text, "abcd");
        // A new edit drops what was undone.
        typed(&mut h, "abcd", "abcdX", Kind::Typing, t0 + ms(2000));
        assert_eq!(h.redo(at("abcdX")), None);
    }

    #[test]
    fn a_caret_move_ends_a_run_and_deleting_is_a_run_of_its_own() {
        let t0 = Instant::now();
        let mut h = History::default();
        typed(&mut h, "", "ab", Kind::Typing, t0);
        // The caret moved to the start, and "x" typed there.
        let start = |text: &str| Snapshot {
            text: text.to_string(),
            cursor: 0,
        };
        h.record(start("ab"), Kind::Typing, t0);
        h.left(Snapshot {
            text: "xab".into(),
            cursor: 1,
        });
        h.record(
            Snapshot {
                text: "xab".into(),
                cursor: 1,
            },
            Kind::Deleting,
            t0,
        );
        h.left(start("ab"));
        assert_eq!(h.undo(start("ab")).unwrap().text, "xab");
        assert_eq!(h.undo(at("xab")).unwrap().text, "ab");
        assert_eq!(h.undo(at("ab")).unwrap().text, "");
    }

    #[test]
    fn a_text_put_in_from_outside_forgets_the_history() {
        let t0 = Instant::now();
        let mut h = History::default();
        typed(&mut h, "", "first record", Kind::Typing, t0);
        // The app put another record's text in: nothing leads back from it.
        assert_eq!(h.undo(at("second record")), None);
        // An edit that changed nothing leaves no step to stop at.
        typed(&mut h, "", "a", Kind::Typing, t0);
        h.record(at("a"), Kind::Deleting, t0);
        h.left(at("a"));
        assert_eq!(h.undo(at("a")).unwrap().text, "");
    }

    /// A redo puts the caret at the end of the change it puts back, and an
    /// undo after it at the change's start, wherever the caret was moved
    /// before the key.
    #[test]
    fn a_redo_and_an_undo_after_it_put_the_caret_at_the_change() {
        let t0 = Instant::now();
        let caret = |text: &str, cursor: usize| Snapshot {
            text: text.to_string(),
            cursor,
        };
        let mut h = History::default();
        // "MID" typed at 2 into "abcd", the caret after it.
        h.record(caret("abcd", 2), Kind::Typing, t0);
        h.left(caret("abMIDcd", 5));
        // The caret moved to the end, then ⌘Z: back at the change.
        assert_eq!(h.undo(caret("abMIDcd", 7)), Some(caret("abcd", 2)));
        // The caret moved to the start, then ⇧⌘Z: after "MID".
        assert_eq!(h.redo(caret("abcd", 0)), Some(caret("abMIDcd", 5)));
        // Moved again, then ⌘Z: at the change again.
        assert_eq!(h.undo(caret("abMIDcd", 0)), Some(caret("abcd", 2)));
    }

    /// Two undos, then two redos: each puts the caret at its own change,
    /// not where the undo after it left the caret. And a move ends a run
    /// however soon the next key comes.
    #[test]
    fn each_step_keeps_the_caret_at_its_own_change() {
        let t0 = Instant::now();
        let caret = |text: &str, cursor: usize| Snapshot {
            text: text.to_string(),
            cursor,
        };
        let mut h = History::default();
        // "x" typed at the start of "abcd", then ⌃End and "y" at once.
        h.record(caret("abcd", 0), Kind::Typing, t0);
        h.left(caret("xabcd", 1));
        h.end_run();
        h.record(caret("xabcd", 5), Kind::Typing, t0);
        h.left(caret("xabcdy", 6));
        assert_eq!(h.undo(caret("xabcdy", 6)), Some(caret("xabcd", 5)));
        assert_eq!(h.undo(caret("xabcd", 5)), Some(caret("abcd", 0)));
        assert_eq!(h.redo(caret("abcd", 0)), Some(caret("xabcd", 1)));
        assert_eq!(h.redo(caret("xabcd", 1)), Some(caret("xabcdy", 6)));
        // And back again, each at its change's start.
        assert_eq!(h.undo(caret("xabcdy", 0)), Some(caret("xabcd", 5)));
        assert_eq!(h.undo(caret("xabcd", 3)), Some(caret("abcd", 0)));
    }

    #[test]
    fn command_z_undoes_and_shift_command_z_redoes() {
        assert_eq!(undo_key(Some('z'), Modifiers::COMMAND), Some(false));
        assert_eq!(
            undo_key(Some('z'), Modifiers::COMMAND | Modifiers::SHIFT),
            Some(true)
        );
        assert_eq!(undo_key(Some('Z'), Modifiers::COMMAND), Some(true));
        assert_eq!(undo_key(Some('z'), Modifiers::empty()), None);
        assert_eq!(undo_key(Some('x'), Modifiers::COMMAND), None);
    }
}
