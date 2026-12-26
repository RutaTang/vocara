//! The right panel's tests:
//!
//! - `lyrics_panel_test.dart`: a drop into the open editor re-seeds it with
//!   the import (and a rejected one leaves the edit alone); Save keeps the
//!   editor on a failed write, on text typed while it waited, and for a
//!   session the user has left; an unsaved edit survives a tab switch and a
//!   collapse, and Cancel drops it; the karaoke reader follows the playhead
//!   after a seek, reveals the line when Focus opens mid-song and re-picks
//!   it for new lyrics; the Focus view takes a drop (or says why not) and
//!   holds the keyboard; and an editor made under a dialog leaves it the
//!   keyboard, which a closing dialog hands back only to an editor owed it.
//! - `lyrics_panel_short_height_test.dart`: the editor's and the sync view's
//!   actions stay on a short panel and take their taps; a tall panel keeps
//!   its toolbar and the pinned hint, a short one scrolls the hint.
//!
//! Where Dart drove a fake view model through the widget, these drive the
//! [`LyricsPanelState`] with the data such a fake would hand the panel, and
//! a headless interface for what is on screen ([`PanelUi`]: it keeps the
//! widget tree between views, as the app does, and runs the state's
//! requests on it as the runtime runs its tasks).

use std::sync::Arc;

use iced::advanced::widget::operation::{self, focusable, Outcome};
use iced::widget::text_editor::{Action, Edit};
use iced::{window, Font, Point, Size};
use iced_test::core::clipboard;
use iced_test::core::renderer::Headless;
use iced_test::renderer::Renderer as TestRenderer;
use iced_test::runtime::user_interface::{self, UserInterface};
use iced_test::selector::{Selector, Text as TextTarget};
use iced_test::simulator::{press_key, typewrite};
use vocara_model::models::audio_track::AudioTrackKind;
use vocara_model::util::dart_date_time::DateTime;

use super::*;

// ---------------------------------------------------------- the harness

/// A headless window that keeps the widget tree between views (see the
/// module docs).
struct PanelUi {
    cache: Option<user_interface::Cache>,
    renderer: TestRenderer,
    size: Size,
    cursor: mouse::Cursor,
    /// The pointer the last event left.
    pointer: mouse::Interaction,
}

impl PanelUi {
    fn new(size: Size) -> Self {
        let renderer = iced_test::futures::futures::executor::block_on(TestRenderer::new(
            Font::with_name("Fira Sans"),
            Pixels(16.0),
            None,
        ))
        .expect("a headless renderer");
        Self {
            cache: Some(user_interface::Cache::default()),
            renderer,
            size,
            cursor: mouse::Cursor::Unavailable,
            pointer: mouse::Interaction::None,
        }
    }

    fn build<'a>(
        &mut self,
        view: Element<'a, Message>,
    ) -> UserInterface<'a, Message, Theme, TestRenderer> {
        UserInterface::build(
            view,
            self.size,
            self.cache.take().unwrap_or_default(),
            &mut self.renderer,
        )
    }

    /// Feeds `events` to `view` one at a time (a move puts the cursor where
    /// it went); what it published.
    fn run<'a>(
        &mut self,
        view: Element<'a, Message>,
        events: impl IntoIterator<Item = Event>,
    ) -> Vec<Message> {
        let mut ui = self.build(view);
        let mut messages = Vec::new();
        for event in events {
            if let Event::Mouse(mouse::Event::CursorMoved { position }) = event {
                self.cursor = mouse::Cursor::Available(position);
            }
            let (state, _) = ui.update(
                std::slice::from_ref(&event),
                self.cursor,
                &mut self.renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            if let user_interface::State::Updated {
                mouse_interaction, ..
            } = state
            {
                self.pointer = mouse_interaction;
            }
        }
        self.cache = Some(ui.into_cache());
        messages
    }

    /// Runs the panel's requests on `view`, as the runtime runs their tasks;
    /// a reveal's scroll lands where its animation ends.
    fn apply<'a>(&mut self, view: Element<'a, Message>, requests: Vec<PanelRequest>) {
        let mut ui = self.build(view);
        for request in requests {
            let mut op: Box<dyn Operation> = match request {
                PanelRequest::Focus(id) => Box::new(focusable::focus(id)),
                PanelRequest::Reveal {
                    list,
                    line,
                    alignment,
                    ..
                } => {
                    let mut reveal = Reveal::new(list, line, alignment);
                    ui.operate(&self.renderer, &mut operation::black_box(&mut reveal));
                    let Outcome::Some(scroll) = reveal.finish() else {
                        continue;
                    };
                    Box::new(operation::scrollable::scroll_to(
                        scroll.list,
                        operation::scrollable::AbsoluteOffset {
                            x: None,
                            y: Some(scroll.to),
                        },
                    ))
                }
            };
            ui.operate(&self.renderer, op.as_mut());
        }
        self.cache = Some(ui.into_cache());
    }

    /// The first target of `selector` in `view`.
    fn find<'a, S>(&mut self, view: Element<'a, Message>, selector: S) -> Option<S::Output>
    where
        S: Selector + Send,
        S::Output: Clone + Send,
    {
        let mut ui = self.build(view);
        let mut op = selector.find();
        ui.operate(&self.renderer, &mut operation::black_box(&mut op));
        self.cache = Some(ui.into_cache());
        match op.finish() {
            Outcome::Some(output) => output,
            _ => None,
        }
    }

    /// Whether the widget `id` has the keyboard.
    fn is_focused<'a>(&mut self, view: Element<'a, Message>, id: widget::Id) -> bool {
        let mut ui = self.build(view);
        let mut op = focusable::is_focused(id);
        ui.operate(&self.renderer, &mut operation::black_box(&mut op));
        self.cache = Some(ui.into_cache());
        matches!(op.finish(), Outcome::Some(true))
    }

    /// Whether `label` is laid out inside its list's viewport (its middle
    /// shows) — not merely in the list.
    fn on_screen<'a>(&mut self, view: Element<'a, Message>, label: &str) -> bool {
        let Some(t) = self.find(view, label) else {
            return false;
        };
        t.visible_bounds()
            .is_some_and(|v| v.height >= t.bounds().height / 2.0)
    }
}

/// A frame: the runtime's redraw request reaching the widgets.
fn redraw() -> Event {
    Event::Window(window::Event::RedrawRequested(std::time::Instant::now()))
}

/// A drop of `paths` at `at`, the way the platform reports one.
fn drop_events(at: Point, paths: &[&str]) -> Vec<Event> {
    let mut events = vec![Event::Mouse(mouse::Event::CursorMoved { position: at })];
    for p in paths {
        events.push(Event::Window(window::Event::FileHovered(PathBuf::from(p))));
    }
    for p in paths {
        events.push(Event::Window(window::Event::FileDropped(PathBuf::from(p))));
    }
    events.push(redraw());
    events
}

/// What a drop of `paths` at `at` on `view` asks for, but for the light
/// while it is dragged there.
fn drop_on<'a>(
    ui: &mut PanelUi,
    view: Element<'a, Message>,
    at: Point,
    paths: &[&str],
) -> Vec<Message> {
    let mut asked = ui.run(view, drop_events(at, paths));
    asked.retain(|m| !matches!(m, Message::DropHover(_)));
    asked
}

fn space() -> Event {
    press_key(
        keyboard::Key::Named(keyboard::key::Named::Space),
        Some(" ".into()),
    )
}

fn tab_key() -> Event {
    press_key(keyboard::Key::Named(keyboard::key::Named::Tab), None)
}

/// The panel's message count of `kind`.
fn count(messages: &[Message], kind: &Message) -> usize {
    messages.iter().filter(|m| *m == kind).count()
}

// ------------------------------------------------------- the fake model

/// What a fake detail view model hands the panel (`_FakeVm`, `_ReaderVm`,
/// `_KeysVm`), with the view model's own rules where the tests lean on
/// them.
struct Vm {
    open: bool,
    tab: RightTab,
    mode: LyricsMode,
    focus: bool,
    text: String,
    lyrics: Vec<LyricLine>,
    draft: Option<String>,
    session: u64,
    sync_index: i64,
    position_ms: i64,
    running: bool,
    playable: bool,
    under_dialog: bool,
    revision: u64,
    track: Option<AudioTrack>,
    all_notes: Vec<NoteRef>,
    all_techniques: Vec<TechniqueRef>,
    technique_names: TechniqueNames,
}

impl Vm {
    /// The panel in EDIT mode over one line of lyrics.
    fn editing() -> Self {
        let mut vm = Self::reading(vec![LyricLine::new("old line", None)]);
        vm.text = "old line".into();
        vm.set_lyrics_mode(LyricsMode::Edit);
        vm
    }

    /// The panel reading `lyrics`.
    fn reading(lyrics: Vec<LyricLine>) -> Self {
        Self {
            open: true,
            tab: RightTab::Lyrics,
            mode: LyricsMode::Read,
            focus: false,
            text: lyrics
                .iter()
                .map(|l| l.text.clone())
                .collect::<Vec<_>>()
                .join("\n"),
            lyrics,
            draft: None,
            session: 0,
            sync_index: 0,
            position_ms: 0,
            running: false,
            playable: true,
            under_dialog: false,
            revision: 0,
            track: None,
            all_notes: Vec::new(),
            all_techniques: Vec::new(),
            technique_names: TechniqueNames::default(),
        }
    }

    /// As the real view model: leaving the editor (Save, Cancel) drops its
    /// draft, and opening it starts a new editing session.
    fn set_lyrics_mode(&mut self, mode: LyricsMode) {
        if mode == self.mode {
            return;
        }
        if mode != LyricsMode::Edit {
            self.draft = None;
        }
        if mode == LyricsMode::Edit {
            self.session += 1;
        }
        self.mode = mode;
        self.revision += 1;
    }

    /// Mimics the real view model: only a valid lyrics file replaces the
    /// lyrics; a rejected drop (wrong type, unreadable, busy) toasts and
    /// changes nothing.
    fn import(&mut self, path: &str) {
        if path.ends_with(".lrc") {
            self.text = "dropped line one\ndropped line two".into();
            self.lyrics = vec![
                LyricLine::new("dropped line one", None),
                LyricLine::new("dropped line two", None),
            ];
            self.revision += 1;
        }
    }

    /// The same pick as the real view model: the synced line with the
    /// latest time at or before the playhead.
    fn current_lyric_index(&self) -> i64 {
        let (mut idx, mut best) = (-1, -1);
        for (i, l) in self.lyrics.iter().enumerate() {
            if let Some(t) = l.time_ms {
                if t <= self.position_ms && t >= best {
                    best = t;
                    idx = i as i64;
                }
            }
        }
        idx
    }

    fn data<'a>(&'a self, as_text: &'a dyn Fn() -> String) -> RightPanelData<'a> {
        RightPanelData {
            lyrics_open: self.open,
            right_tab: self.tab,
            lyrics_mode: self.mode,
            lyrics_focus: self.focus,
            has_lyrics: !self.lyrics.is_empty(),
            lyrics: &self.lyrics,
            lyrics_as_text: as_text,
            lyrics_draft: self.draft.as_deref(),
            lyrics_edit_session: self.session,
            sync_index: self.sync_index,
            current_lyric_index: self.current_lyric_index(),
            position_ms: self.position_ms,
            running: self.running,
            ended_until: None,
            playable: self.playable,
            times_lyrics: self.playable && (self.running || self.position_ms > 0),
            selected_track: self.track.as_ref(),
            selected_track_notes: self.track.as_ref().map_or(&[], |t| &t.notes),
            selected_track_techniques: self.track.as_ref().map_or(&[], |t| &t.technique_markers),
            technique_names: &self.technique_names,
            all_notes: &self.all_notes,
            all_techniques: &self.all_techniques,
            under_dialog: self.under_dialog,
            revision: self.revision,
        }
    }
}

/// `vm`'s data in `$data`, for the statements that follow.
macro_rules! with_data {
    ($vm:expr, $data:ident, $body:block) => {{
        let text = $vm.text.clone();
        let as_text = move || text.clone();
        let $data = $vm.data(&as_text);
        $body
    }};
}

/// Syncs the panel to `vm` and runs what it asks on the panel's view.
fn sync(ui: &mut PanelUi, state: &mut LyricsPanelState, vm: &Vm) {
    let requests = with_data!(vm, data, { state.sync_requests(&data) });
    with_data!(vm, data, {
        ui.apply(right_panel(state, data), requests);
    });
}

/// The editor's text, as the panel shows it.
fn editor_text(state: &LyricsPanelState) -> String {
    state.editor_text().expect("the editor is open")
}

/// `tester.enterText(editor, text)`: replaces the editor's text; the edit is
/// the view model's draft.
fn enter_text(state: &mut LyricsPanelState, vm: &mut Vm, text: &str) {
    let _ = state.perform(Action::SelectAll);
    if let Some(draft) = state.perform(Action::Edit(Edit::Paste(Arc::new(text.to_string())))) {
        vm.draft = Some(draft);
    }
}

/// Save tapped: the ticket and the text handed to `applyEditedLyrics`.
fn tap_save(state: &LyricsPanelState, vm: &Vm) -> SaveTicket {
    with_data!(vm, data, { state.save_ticket(&data) }).expect("an open editor")
}

/// The write landed (`saved`): the view model takes the text, and the panel
/// leaves edit mode if it should.
fn save_lands(state: &LyricsPanelState, vm: &mut Vm, ticket: &SaveTicket, saved: bool) {
    if saved {
        vm.text = ticket.text().to_string();
    }
    let close = with_data!(vm, data, { state.save_landed(ticket, saved, &data) });
    if close {
        vm.set_lyrics_mode(LyricsMode::Read);
    }
}

/// A drop (or a picked file) of `path`, as the screen runs it.
fn import(state: &mut LyricsPanelState, vm: &mut Vm, path: &str) {
    let ticket = with_data!(vm, data, { state.begin_import(&data) });
    vm.import(path);
    if with_data!(vm, data, { state.end_import(ticket, &data) }) {
        vm.draft = None;
    }
}

const PANEL: Size = Size {
    width: 1440.0,
    height: 900.0,
};

// ---------------------------------------------------- lyrics_panel_test

#[test]
fn a_drop_while_editing_reseeds_the_editor_with_the_import() {
    // Dropping a .lrc while the editor was open imported into the view
    // model but left the editor on its stale snapshot — Save then silently
    // overwrote the just-imported lyrics.
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    assert_eq!(editor_text(&state), "old line");

    // The user has unsaved edits in the open editor.
    enter_text(&mut state, &mut vm, "user typed draft");
    assert_eq!(editor_text(&state), "user typed draft");
    assert_eq!(vm.draft.as_deref(), Some("user typed draft"));

    // The drop lands on the panel's body.
    let dropped = with_data!(vm, data, {
        let at = Point::new(150.0, 400.0);
        drop_on(&mut ui, right_panel(&state, data), at, &["/tmp/song.lrc"])
    });
    assert_eq!(
        dropped,
        vec![Message::ImportLyricsFromFile(
            "/tmp/song.lrc".into(),
            LyricsFileVia::Dropped
        )]
    );
    import(&mut state, &mut vm, "/tmp/song.lrc");
    sync(&mut ui, &mut state, &vm);
    assert_eq!(
        editor_text(&state),
        "dropped line one\ndropped line two",
        "the open editor must show the imported lyrics, not a stale snapshot that Save would \
         write back over the import"
    );

    // Save now applies the imported content — no silent overwrite.
    let ticket = tap_save(&state, &vm);
    assert_eq!(ticket.text(), "dropped line one\ndropped line two");
}

#[test]
fn a_failed_save_keeps_the_editor_open_on_the_draft() {
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    enter_text(&mut state, &mut vm, "user typed draft");
    let ticket = tap_save(&state, &vm);
    assert_eq!(ticket.text(), "user typed draft");
    save_lands(&state, &mut vm, &ticket, false);
    sync(&mut ui, &mut state, &vm);
    assert_eq!(
        vm.mode,
        LyricsMode::Edit,
        "a write that didn't land must not close the editor"
    );
    assert_eq!(
        editor_text(&state),
        "user typed draft",
        "the unsaved draft must survive for a retry"
    );
}

#[test]
fn text_typed_while_the_save_waits_stays_in_the_open_editor() {
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    enter_text(&mut state, &mut vm, "first verse");
    let ticket = tap_save(&state, &vm);
    enter_text(&mut state, &mut vm, "first verse\nsecond");
    save_lands(&state, &mut vm, &ticket, true);
    sync(&mut ui, &mut state, &vm);
    assert_eq!(ticket.text(), "first verse");
    assert_eq!(vm.mode, LyricsMode::Edit);
    assert_eq!(editor_text(&state), "first verse\nsecond");

    // Saved again with nothing typed after, it closes.
    let ticket = tap_save(&state, &vm);
    save_lands(&state, &mut vm, &ticket, true);
    assert_eq!(ticket.text(), "first verse\nsecond");
    assert_eq!(vm.mode, LyricsMode::Read);
}

#[test]
fn a_save_that_lands_after_the_user_moved_on_to_sync_leaves_sync() {
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    enter_text(&mut state, &mut vm, "first verse");
    let ticket = tap_save(&state, &vm);
    // The toolbar's Sync, while the write waits.
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(SYNC_TIP)),
        vec![Message::SetLyricsMode(LyricsMode::Sync)]
    );
    vm.set_lyrics_mode(LyricsMode::Sync);
    sync(&mut ui, &mut state, &vm);
    save_lands(&state, &mut vm, &ticket, true);
    assert_eq!(vm.mode, LyricsMode::Sync);
}

#[test]
fn a_late_save_leaves_an_editor_opened_again_in_the_meantime() {
    // Save, then Sync, then Edit before the write landed: the old Save
    // closed the editor the user had just reopened.
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    enter_text(&mut state, &mut vm, "first verse");
    let ticket = tap_save(&state, &vm);
    vm.set_lyrics_mode(LyricsMode::Sync);
    sync(&mut ui, &mut state, &vm);
    vm.set_lyrics_mode(LyricsMode::Edit);
    sync(&mut ui, &mut state, &vm);
    save_lands(&state, &mut vm, &ticket, true);
    assert_eq!(vm.mode, LyricsMode::Edit);
}

#[test]
fn an_unsaved_edit_survives_a_switch_to_another_tab_and_back() {
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    enter_text(&mut state, &mut vm, "user typed draft");

    vm.tab = RightTab::Notes;
    sync(&mut ui, &mut state, &vm);
    assert!(state.editor_text().is_none());
    vm.tab = RightTab::Lyrics;
    sync(&mut ui, &mut state, &vm);
    assert_eq!(editor_text(&state), "user typed draft");
    assert_eq!(vm.text, "old line", "a tab switch saves nothing");
}

#[test]
fn an_unsaved_edit_survives_collapsing_the_panel() {
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    enter_text(&mut state, &mut vm, "user typed draft");
    vm.open = false;
    sync(&mut ui, &mut state, &vm);
    vm.open = true;
    sync(&mut ui, &mut state, &vm);
    assert_eq!(editor_text(&state), "user typed draft");
}

// The editor's well was wider than its field by 5 on the left and the right
// and 7 at the top and the bottom: a press there, beside the text, did
// nothing but take the keyboard from it, and the pointer was the arrow.
#[test]
fn a_press_anywhere_in_the_editors_well_is_one_in_its_text() {
    use crate::ui::core::widgets::animated::testing::{move_to, Frames};
    use crate::ui::core::widgets::pan_zoom::testing::{set_event_time, tick};
    const LINES: [&str; 3] = ["First line", "Second", "Third"];
    let mut vm = Vm::reading(vec![LyricLine::new("la", None)]);
    vm.text = LINES.join("\n");
    vm.set_lyrics_mode(LyricsMode::Edit);
    // A tall panel's, and a short one's with less around the text.
    for (height, above) in [(400.0, 13.0), (110.0, 9.0)] {
        let size = Size::new(300.0, height);
        let mut state = LyricsPanelState::new();
        let mut ui = PanelUi::new(size);
        sync(&mut ui, &mut state, &vm);
        let mut frames = Frames::in_software(size);
        with_data!(vm, data, {
            frames.frame(right_panel(&state, data), &[], Instant::now());
        });
        let well = frames.filled_around(Point::new(250.0, height / 2.0), above - 2.0);
        // Inside its outline, a pixel wide.
        let text = Point::new(well.x + 14.0, well.y + above - 1.0);

        let send = |ui: &mut PanelUi, state: &mut LyricsPanelState, events: Vec<Event>| -> usize {
            let messages = with_data!(vm, data, { ui.run(right_panel(state, data), events) });
            let actions = messages.into_iter().filter_map(|message| match message {
                Message::EditorAction(action) => Some(action),
                _ => None,
            });
            actions.map(|action| state.perform(action)).count()
        };
        let button = |pressed: bool| {
            let left = mouse::Button::Left;
            Event::Mouse(if pressed {
                mouse::Event::ButtonPressed(left)
            } else {
                mouse::Event::ButtonReleased(left)
            })
        };
        let place = |state: &LyricsPanelState| {
            let at = state.editor.as_ref().expect("open").content.cursor();
            (at.position.line, at.position.column)
        };
        let end_of = |line: usize| (line, LINES[line].len());

        let (width, down) = (well.width as usize, well.height as usize);
        // Beside the text, where no letter is, and over it.
        let beside = (0..16).chain(width - 100..width);
        for x in beside.chain([40]).map(|x| x as f32 + 0.5) {
            for y in (0..down).step_by(3).chain([down - 1]) {
                let at = Point::new(well.x + x, well.y + y as f32 + 0.5);
                let why = format!("{at:?} of {well:?}, {height} high");
                let editor = state.editor.as_mut().expect("open");
                editor.content.move_to(text_editor::Cursor {
                    position: text_editor::Position { line: 1, column: 2 },
                    selection: None,
                });
                // Long after the last press: not a double click.
                for _ in 0..9 {
                    tick();
                }
                set_event_time(Some(tick()));
                let moved = send(&mut ui, &mut state, vec![move_to(at)]);
                assert_eq!((moved, ui.pointer), (0, mouse::Interaction::Text), "{why}");
                let clicked = send(&mut ui, &mut state, vec![button(true), button(false)]);
                assert_eq!(clicked, 1, "{why}");
                // Above the text, its first row; below it, its end. The
                // short panel shows less than a row, scrolled to the caret.
                let there = place(&state);
                let row = if height > 200.0 {
                    ((at.y - text.y) / 20.0).max(0.0) as usize
                } else {
                    there.0
                };
                if at.y < well.y + well.height - above {
                    let line = row.min(LINES.len() - 1);
                    let past = row >= LINES.len();
                    if past || at.x > text.x + 90.0 {
                        assert_eq!(there, end_of(line), "{why}");
                    } else if at.x < text.x {
                        assert_eq!(there, (line, 0), "{why}");
                    } else {
                        assert_eq!(there.0, line, "{why}");
                    }
                }
                // The keyboard is still the field's.
                assert_eq!(
                    send(&mut ui, &mut state, typewrite("x").collect()),
                    1,
                    "{why}"
                );
                let _ = state.perform(Action::Edit(Edit::Backspace));
                assert_eq!(editor_text(&state), vm.text, "{why}");
            }
        }
        // A drag from one side to the other marks from the row's start there
        // to the other's end, either way.
        if height < 200.0 {
            continue;
        }
        let (left, right) = (well.x + 0.5, well.x + well.width - 0.5);
        let ends = [
            Point::new(left, text.y + 10.0),
            Point::new(right, text.y + 30.0),
        ];
        for (from, to) in [(ends[0], ends[1]), (ends[1], ends[0])] {
            for _ in 0..9 {
                tick();
            }
            set_event_time(Some(tick()));
            for event in [move_to(from), button(true), move_to(to), button(false)] {
                send(&mut ui, &mut state, vec![event]);
            }
            let marked = state.editor.as_ref().expect("open").content.selection();
            assert_eq!(marked.as_deref(), Some("First line\nSecond"), "{from:?}");
        }
    }
    set_event_time(None);
}

// The editor came back with its caret at the start of the text, scrolled to
// the top, after a look at another tab.
#[test]
fn the_editor_comes_back_to_a_tab_where_its_caret_was() {
    let words: Vec<String> = (0..80).map(|i| format!("line {i}")).collect();
    let mut vm = Vm::reading(vec![LyricLine::new("la", None)]);
    vm.text = words.join("\n");
    vm.set_lyrics_mode(LyricsMode::Edit);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    sync(&mut ui, &mut state, &vm);
    let cursor = |state: &LyricsPanelState| state.editor.as_ref().expect("open").content.cursor();
    let put = text_editor::Cursor {
        position: text_editor::Position {
            line: 60,
            column: 7,
        },
        selection: Some(text_editor::Position {
            line: 60,
            column: 5,
        }),
    };
    let editor = state.editor.as_mut().expect("open");
    editor.content.move_to(put);
    sync(&mut ui, &mut state, &vm);
    // The panel collapsed is the tab gone as well.
    for away in [
        |vm: &mut Vm| vm.tab = RightTab::Notes,
        |vm: &mut Vm| vm.open = false,
    ] {
        away(&mut vm);
        sync(&mut ui, &mut state, &vm);
        assert!(state.editor_text().is_none());
        (vm.tab, vm.open) = (RightTab::Lyrics, true);
        sync(&mut ui, &mut state, &vm);
        assert_eq!(cursor(&state), put);
    }
    // Scrolled to it too: a click at the editor's top is on a line near it.
    let _ = state.perform(Action::Click(Point::new(2.0, 2.0)));
    let top = cursor(&state).position.line;
    assert!((20..=60).contains(&top), "the top line is {top}");

    // Another text under it (another device's lyrics) opens at its start.
    vm.tab = RightTab::Notes;
    sync(&mut ui, &mut state, &vm);
    vm.text = "other words".into();
    vm.tab = RightTab::Lyrics;
    sync(&mut ui, &mut state, &vm);
    assert_eq!(editor_text(&state), "other words");
    assert_eq!(cursor(&state).position.column, 0);

    // As does the next edit, once this one is over.
    let _ = state.perform(Action::Move(text_editor::Motion::End));
    assert_ne!(cursor(&state).position.column, 0);
    vm.tab = RightTab::Notes;
    sync(&mut ui, &mut state, &vm);
    vm.set_lyrics_mode(LyricsMode::Read);
    sync(&mut ui, &mut state, &vm);
    vm.set_lyrics_mode(LyricsMode::Edit);
    vm.tab = RightTab::Lyrics;
    sync(&mut ui, &mut state, &vm);
    assert_eq!(cursor(&state).position.column, 0);
}

#[test]
fn an_unsaved_edit_is_dropped_by_cancel() {
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    sync(&mut ui, &mut state, &vm);
    enter_text(&mut state, &mut vm, "user typed draft");
    let cancel = with_data!(vm, data, {
        let at = ui
            .find(right_panel(&state, data), "Cancel")
            .expect("Cancel")
            .bounds()
            .center();
        ui.run(
            right_panel(&state, data),
            [
                Event::Mouse(mouse::Event::CursorMoved { position: at }),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
        )
    });
    assert_eq!(cancel, vec![Message::SetLyricsMode(LyricsMode::Read)]);
    vm.set_lyrics_mode(LyricsMode::Read);
    sync(&mut ui, &mut state, &vm);
    assert!(state.editor_text().is_none());

    vm.set_lyrics_mode(LyricsMode::Edit); // open the editor again
    sync(&mut ui, &mut state, &vm);
    assert_eq!(editor_text(&state), "old line");
}

#[test]
fn a_rejected_drop_leaves_the_in_progress_edit_untouched() {
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    enter_text(&mut state, &mut vm, "user typed draft");
    import(&mut state, &mut vm, "/tmp/photo.png"); // rejected
    sync(&mut ui, &mut state, &vm);
    assert_eq!(
        editor_text(&state),
        "user typed draft",
        "a failed import must not clobber what the user is typing"
    );
    assert_eq!(vm.draft.as_deref(), Some("user typed draft"));
}

/// Eighty lines, one every `step_ms`.
fn timed(step_ms: i64) -> Vec<LyricLine> {
    (0..80)
        .map(|i| LyricLine::new(format!("line {i}"), Some(i * step_ms)))
        .collect()
}

/// The Focus view over `vm` (its reader), in a 900 × 600 window.
fn focus_view<'a>(state: &'a LyricsPanelState, data: RightPanelData<'a>) -> Element<'a, Message> {
    lyrics_focus_overlay(state, data)
}

fn sync_focus(ui: &mut PanelUi, state: &mut LyricsPanelState, vm: &Vm) {
    let requests = with_data!(vm, data, { state.sync_requests(&data) });
    with_data!(vm, data, {
        ui.apply(focus_view(state, data), requests);
    });
}

fn focus_on_screen(ui: &mut PanelUi, state: &LyricsPanelState, vm: &Vm, label: &str) -> bool {
    with_data!(vm, data, { ui.on_screen(focus_view(state, data), label) })
}

// A line that reads from the right was not drawn in Focus unless it wrapped:
// it lay past the right edge of its row (`ui/right_to_left.rs`).
#[test]
fn focus_shows_the_lines_that_read_from_the_right() {
    use crate::ui::core::widgets::animated::testing::Frames;

    let size = Size::new(900.0, 600.0);
    let words = ["שיר ראשון", "مرحبا بالعالم", "מרחק two", "line four"];
    for timed in [true, false] {
        let line = |i: usize| LyricLine::new(words[i], timed.then_some(i as i64 * 1000));
        let mut vm = Vm::reading((0..words.len()).map(line).collect());
        vm.focus = true;
        vm.position_ms = 1500;
        let mut state = LyricsPanelState::new();
        with_data!(vm, data, {
            let _ = state.sync_requests(&data);
        });
        let state = state;
        let windows = [Some(Frames::in_software(size)), Frames::on_a_gpu(size)];
        for mut frames in windows.into_iter().flatten() {
            with_data!(vm, data, {
                frames.frame(focus_view(&state, data), &[], std::time::Instant::now());
            });
            for words in words {
                let mut op = Selector::find(words);
                with_data!(vm, data, {
                    let view = focus_view(&state, data);
                    frames.operate(view, &mut operation::black_box(&mut op));
                });
                let Outcome::Some(Some(found)) = op.finish() else {
                    panic!("{words} is there");
                };
                let row = found.bounds();
                // Across its middle, as wide as the shortest of them.
                let middle = Point::new(row.center_x() - 30.0, row.y);
                let end = Point::new(row.center_x() + 30.0, row.y + row.height);
                assert!(frames.ink(middle, end) > 0x40, "{words} is shown");
                let edge = Point::new(row.x + row.width - 100.0, row.y);
                let end = Point::new(size.width, row.y + row.height);
                assert!(frames.ink(edge, end) < 0x40, "{words} is centered");
            }
        }
    }
}

// A short line that reads from the right stood at the left of its row, and
// the second row of a longer one at the right. Each stands at the right, as
// in the editor, and the times beside them stay in their column.
#[test]
fn a_line_that_reads_from_the_right_stands_at_the_right_of_its_row() {
    use crate::ui::core::widgets::animated::testing::Frames;

    let size = Size::new(290.0, 700.0);
    let long = "שיר אהבה ארוך מאוד על הלילה והים והעיר הישנה";
    // Whether each reads from the right, and how many rows it takes.
    let lines = [
        ("שיר ראשון", true, 1),
        ("Verse, soft", false, 1),
        (long, true, 2),
        ("مرحبا", true, 1),
        ("Take 2 مرحبا", false, 1),
    ];
    let timed = |i: usize| LyricLine::new(lines[i].0, Some(i as i64 * 1000));
    let mut reader = Vm::reading((0..lines.len()).map(timed).collect());
    reader.position_ms = 1500;
    let mut sync = Vm::reading(reader.lyrics.clone());
    sync.mode = LyricsMode::Sync;
    let mut notes = Vm::reading(Vec::new());
    notes.tab = RightTab::Notes;
    let mut take = annotated_take(AudioTrackKind::Vocal);
    let note = take.notes[0].clone();
    let noted = |i: usize| PracticeNote {
        id: format!("n{i}"),
        position_ms: i as i64 * 1000,
        end_ms: None,
        content: lines[i].0.into(),
        ..note.clone()
    };
    take.notes = (0..lines.len()).map(noted).collect();
    notes.track = Some(take);
    for (name, vm, hundredths) in [
        ("reader", reader, ""),
        ("sync", sync, ".00"),
        ("notes", notes, ""),
    ] {
        let state = LyricsPanelState::new();
        for mut frames in [Some(Frames::in_software(size)), Frames::on_a_gpu(size)]
            .into_iter()
            .flatten()
        {
            with_data!(vm, data, {
                frames.frame(right_panel(&state, data), &[], std::time::Instant::now());
            });
            let mut times = Vec::new();
            for (i, (words, from_the_right, rows)) in lines.into_iter().enumerate() {
                let mut find = |label: &str| {
                    let mut op = Selector::find(label);
                    with_data!(vm, data, {
                        let view = right_panel(&state, data);
                        frames.operate(view, &mut operation::black_box(&mut op));
                    });
                    match op.finish() {
                        Outcome::Some(Some(found)) => found.bounds(),
                        _ => panic!("{name}: {label} is there"),
                    }
                };
                times.push(find(&format!("0:0{i}{hundredths}")).x);
                let at = find(words);
                let line = at.height / rows as f32;
                for row in 0..rows {
                    let top = at.y + row as f32 * line;
                    let ink = |from: f32, to: f32| {
                        let (from, to) = (Point::new(from, top), Point::new(to, top + line));
                        frames.ink(from, to) > 0x50
                    };
                    let left = ink(at.x, at.x + 8.0);
                    let right = ink(at.x + at.width - 8.0, at.x + at.width);
                    let name = format!("{name}: {words}, row {row}");
                    assert_eq!(right, from_the_right, "{name}");
                    // The row before the last may fill all the width.
                    assert!(left != from_the_right || row + 1 < rows, "{name}");
                }
            }
            assert!(times.iter().all(|x| *x == times[0]), "{name}: {times:?}");
        }
    }
}

// The panel dimmed the lines sung; Focus lit the lines with a time and
// dimmed those without, so in a synced song its past and future read the
// same. Both now show where the song is (`DESIGN.md`, Lyrics): the
// current line white, the lines sung faint, those to come light grey.
#[test]
fn focus_dims_the_lines_sung_as_the_panel_does() {
    use crate::ui::core::widgets::animated::testing::Frames;
    use iced_test::core::Rectangle;

    let mut vm = Vm::reading(timed(1000));
    vm.focus = true;
    vm.position_ms = 1500;
    let mut state = LyricsPanelState::new();
    // The reader latches the line the playhead is in.
    with_data!(vm, data, {
        let _ = state.sync_requests(&data);
    });
    let state = state;
    let mut frames = Frames::new(Size::new(900.0, 600.0));
    with_data!(vm, data, {
        frames.frame(focus_view(&state, data), &[], std::time::Instant::now());
    });
    let mut bounds = |label: &str| -> Rectangle {
        let mut op = Selector::find(label);
        with_data!(vm, data, {
            frames.operate(focus_view(&state, data), &mut operation::black_box(&mut op));
        });
        match op.finish() {
            Outcome::Some(Some(target)) => target.bounds(),
            _ => panic!("{label} is shown"),
        }
    };
    let (sung, current, coming) = (bounds("line 0"), bounds("line 1"), bounds("line 2"));
    let ink = |r: Rectangle| frames.ink(r.position(), Point::new(r.x + r.width, r.y + r.height));
    assert!(ink(sung) < ink(coming), "{} {}", ink(sung), ink(coming));
    assert!(
        ink(coming) < ink(current),
        "{} {}",
        ink(coming),
        ink(current)
    );
    assert!(ink(sung) <= 0x90, "faint: {}", ink(sung));
    assert_eq!(lyric_color(0, 1), Studio::TEXT_FAINT);
    assert_eq!(lyric_color(1, 1), Color::WHITE);
    assert_eq!(lyric_color(2, 1), UPCOMING_LINE);
    assert_eq!(lyric_color(0, -1), UPCOMING_LINE, "nothing sung yet");
}

#[test]
fn the_karaoke_reader_follows_the_playhead_after_a_seek() {
    let mut vm = Vm::reading(timed(1000));
    vm.focus = true;
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(900.0, 600.0));
    sync_focus(&mut ui, &mut state, &vm);
    vm.position_ms = 3000;
    sync_focus(&mut ui, &mut state, &vm);
    assert!(focus_on_screen(&mut ui, &state, &vm, "line 3"));

    // A ruler click / transport seek to 0:50…
    vm.position_ms = 50000;
    sync_focus(&mut ui, &mut state, &vm);
    assert!(focus_on_screen(&mut ui, &state, &vm, "line 50"));
    assert!(!focus_on_screen(&mut ui, &state, &vm, "line 3"));

    // …and playback carries on from there.
    for s in 51..=55 {
        vm.position_ms = s * 1000;
        sync_focus(&mut ui, &mut state, &vm);
    }
    assert!(focus_on_screen(&mut ui, &state, &vm, "line 55"));
    assert_eq!(state.focus_line(), Some(55));
}

#[test]
fn opening_focus_mid_song_reveals_the_active_line() {
    let mut vm = Vm::reading(timed(1000));
    vm.position_ms = 40000;
    vm.focus = true;
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(900.0, 600.0));
    sync_focus(&mut ui, &mut state, &vm);
    assert!(focus_on_screen(&mut ui, &state, &vm, "line 40"));
    assert_eq!(state.focus_line(), Some(40), "highlighted");
}

#[test]
fn new_lyrics_repick_and_reveal_the_line_under_the_playhead() {
    // The highlighted index belonged to the OLD lyrics: after an import or
    // edit under a paused playhead it lit whatever line now sat at that
    // index, and stayed there until the playhead next crossed a line.
    let mut vm = Vm::reading(timed(1000));
    vm.position_ms = 5000;
    vm.focus = true;
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(900.0, 600.0));
    sync_focus(&mut ui, &mut state, &vm);
    assert_eq!(state.focus_line(), Some(5));

    // Re-timed lyrics: 5 s is now line 50's.
    vm.lyrics = timed(100);
    sync_focus(&mut ui, &mut state, &vm);
    assert!(focus_on_screen(&mut ui, &state, &vm, "line 50"));
    assert_eq!(state.focus_line(), Some(50));

    // Lyrics equal by value (an unrelated rebuild of the practice) keep the
    // latch, and request no scroll.
    vm.lyrics = timed(100);
    let requests = with_data!(vm, data, { state.sync_requests(&data) });
    assert!(requests.is_empty());
}

#[test]
fn the_panel_reader_follows_the_playhead_too() {
    let mut vm = Vm::reading(timed(1000));
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 500.0));
    sync(&mut ui, &mut state, &vm);
    assert_eq!(state.reader_line(), Some(0));
    vm.position_ms = 60000;
    sync(&mut ui, &mut state, &vm);
    assert_eq!(state.reader_line(), Some(60));
    let shown = with_data!(vm, data, {
        ui.on_screen(right_panel(&state, data), "line 60")
    });
    assert!(shown);
    // A synced line seeks to itself.
    let tapped = with_data!(vm, data, {
        let at = ui
            .find(right_panel(&state, data), "line 60")
            .expect("line 60")
            .visible_bounds()
            .expect("visible")
            .center();
        ui.run(
            right_panel(&state, data),
            [
                Event::Mouse(mouse::Event::CursorMoved { position: at }),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
        )
    });
    assert_eq!(
        tapped,
        vec![Message::SeekToLyric(LyricLine::new("line 60", Some(60000)))]
    );
}

#[test]
fn a_lyrics_file_dropped_on_the_focus_overlay_is_imported() {
    let mut vm = Vm::reading(timed(1000));
    vm.focus = true;
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(900.0, 600.0));
    sync_focus(&mut ui, &mut state, &vm);
    let dropped = with_data!(vm, data, {
        let at = Point::new(450.0, 300.0);
        drop_on(&mut ui, focus_view(&state, data), at, &["/tmp/song.lrc"])
    });
    assert_eq!(
        dropped,
        vec![Message::ImportLyricsFromFile(
            "/tmp/song.lrc".into(),
            LyricsFileVia::Dropped
        )]
    );
}

#[test]
fn while_editing_the_focus_overlay_says_why_it_takes_no_drop() {
    // The editor kept under the overlay would Save its text over the import.
    let mut vm = Vm::reading(timed(1000));
    vm.focus = true;
    vm.set_lyrics_mode(LyricsMode::Edit);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(900.0, 600.0));
    sync_focus(&mut ui, &mut state, &vm);
    let dropped = with_data!(vm, data, {
        let at = Point::new(450.0, 300.0);
        drop_on(&mut ui, focus_view(&state, data), at, &["/tmp/song.lrc"])
    });
    assert_eq!(dropped.len(), 1);
    assert!(matches!(&dropped[0], Message::Toast(t) if t == EXIT_FOCUS_TO_IMPORT));
}

// The panel showed nothing while a lyrics file was dragged over it, though
// every other place that takes a drop does.
#[test]
fn a_lyrics_file_dragged_over_the_lyrics_lights_them_up() {
    let mut ui = PanelUi::new(Size::new(900.0, 700.0));
    let state = LyricsPanelState::new();
    // The light a drag of `paths` over the lyrics puts on, the panel's or
    // the Focus view's.
    let mut lit = |vm: &Vm, paths: &[&str]| {
        let mut over = drop_events(Point::new(150.0, 400.0), paths);
        over.truncate(1 + paths.len());
        over.push(Event::Window(window::Event::FilesHoveredLeft));
        with_data!(vm, data, {
            let view = if data.lyrics_focus {
                focus_view(&state, data)
            } else {
                right_panel(&state, data)
            };
            ui.run(view, over)
        })
    };
    let on_and_off = vec![Message::DropHover(true), Message::DropHover(false)];
    let mut focused = Vm::reading(timed(1000));
    focused.focus = true;
    let lines = Vm::reading(timed(1000));
    for vm in [&Vm::reading(Vec::new()), &lines, &Vm::editing(), &focused] {
        for paths in [&["/a.lrc"][..], &["/a.TXT"], &["/a.wav", "/a.lrc"]] {
            assert_eq!(lit(vm, paths), on_and_off, "{paths:?}");
        }
        // Only for what they take.
        assert_eq!(lit(vm, &["/a.wav", "/a.pdf"]), []);
    }
    // Nor over the editor kept under the Focus view: it takes none there.
    focused.set_lyrics_mode(LyricsMode::Edit);
    assert_eq!(lit(&focused, &["/a.lrc"]), []);
}

#[test]
fn the_light_washes_the_lyrics_while_it_is_on() {
    use crate::ui::core::widgets::animated::testing::{near, over, Frames};
    let vm = Vm::reading(Vec::new());
    let mut state = LyricsPanelState::new();
    let mut window = Frames::new(PANEL);
    let now = std::time::Instant::now();
    // Beside the empty state's words.
    let at = Point::new(PANEL_WIDTH / 2.0, PANEL.height - 40.0);
    let mut shown = |state: &LyricsPanelState| {
        with_data!(vm, data, {
            window.frame(right_panel(state, data), &[], now);
        });
        window.pixel(at)
    };
    let rest = shown(&state);
    state.drop_hover(true);
    let lit = shown(&state);
    let wash = over(alpha(Studio::ACCENT, 0.06), Studio::PANEL);
    assert!(near(lit, wash) && !near(lit, rest), "{rest:?} to {lit:?}");
    state.drop_hover(false);
    assert_eq!(shown(&state), rest);
}

#[test]
fn a_drop_of_a_song_and_its_lyrics_imports_the_lyrics() {
    let vm = Vm::reading(timed(1000));
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    let paths = ["/tmp/song.wav", "/tmp/song.lrc", "/tmp/other.lrc"];
    let dropped = with_data!(vm, data, {
        let at = Point::new(150.0, 400.0);
        drop_on(&mut ui, right_panel(&state, data), at, &paths)
    });
    let import = |path: &str, via| vec![Message::ImportLyricsFromFile(path.into(), via)];
    let first = import("/tmp/song.lrc", LyricsFileVia::DroppedWithOthers);
    assert_eq!(dropped, first);
    // With none in it, its first file, to be told what to drop instead.
    let dropped = with_data!(vm, data, {
        let at = Point::new(150.0, 400.0);
        drop_on(&mut ui, right_panel(&state, data), at, &paths[..1])
    });
    assert_eq!(dropped, import("/tmp/song.wav", LyricsFileVia::Dropped));
}

// Focus opened from the editor showed the saved lyrics, not the edits: a
// Q typed at the start of the first line was not there. It shows the text
// being edited, as it would save (the lines keep their times), and follows
// it as it changes.
#[test]
fn focus_opened_from_the_editor_shows_the_text_being_edited() {
    let mut vm = Vm::reading(timed(1000));
    vm.set_lyrics_mode(LyricsMode::Edit);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(900.0, 600.0));
    sync(&mut ui, &mut state, &vm);
    let edited = format!("Q{}", editor_text(&state));
    enter_text(&mut state, &mut vm, &edited);
    vm.focus = true;
    vm.position_ms = 2500;
    sync_focus(&mut ui, &mut state, &vm);
    assert!(focus_on_screen(&mut ui, &state, &vm, "Qline 0"));
    assert!(!focus_on_screen(&mut ui, &state, &vm, "line 0"));
    // The edited line keeps its time: the playhead's line is lit.
    assert_eq!(state.focus_line(), Some(2));
    enter_text(
        &mut state,
        &mut vm,
        &edited.replacen("Qline 0", "QQline 0", 1),
    );
    sync_focus(&mut ui, &mut state, &vm);
    assert!(focus_on_screen(&mut ui, &state, &vm, "QQline 0"));
    // Reading, it shows the lyrics.
    vm.set_lyrics_mode(LyricsMode::Read);
    sync_focus(&mut ui, &mut state, &vm);
    assert!(focus_on_screen(&mut ui, &state, &vm, "line 0"));
}

// The lines Focus showed over the editor were kept for its text alone: when
// the saved lyrics changed under it (a save landing or failing back, a sync
// re-timing the lines), it lit lines by the old times until the next
// keystroke. The edit keeps the saved lines' times as they are now.
#[test]
fn focus_over_the_editor_follows_the_saved_times_changing_under_it() {
    let mut vm = Vm::reading(timed(1000));
    vm.set_lyrics_mode(LyricsMode::Edit);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(900.0, 600.0));
    sync(&mut ui, &mut state, &vm);
    let edited = format!("Q{}", editor_text(&state));
    enter_text(&mut state, &mut vm, &edited);
    vm.focus = true;
    vm.position_ms = 2500;
    sync_focus(&mut ui, &mut state, &vm);
    assert_eq!(state.focus_line(), Some(2));
    // Re-timed underneath, a line every half second: the playhead is in
    // line 5 now, the text as typed.
    vm.lyrics = timed(500);
    sync_focus(&mut ui, &mut state, &vm);
    assert_eq!(state.focus_line(), Some(5));
    assert!(focus_on_screen(&mut ui, &state, &vm, "line 5"));
    assert_eq!(editor_text(&state), edited);
}

// "Paste lyrics" opened the editor with no tools row: no "Editing", no
// Import, Sync or Focus, which Edit's has. Both open the same editor; Sync
// waits for lines saved to sync.
#[test]
fn the_editor_paste_lyrics_opens_has_the_tools_row_edit_has() {
    let mut vm = Vm::reading(Vec::new());
    vm.text = String::new();
    vm.set_lyrics_mode(LyricsMode::Edit);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    let shown = with_data!(vm, data, {
        ui.on_screen(right_panel(&state, data), "Editing")
    });
    assert!(shown, "the status");
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(FOCUS_TIP)),
        vec![Message::SetLyricsFocus(true)]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(IMPORT_TIP)),
        vec![Message::BrowseImport]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(EDIT_TIP)),
        vec![Message::SetLyricsMode(LyricsMode::Read)]
    );
    assert!(
        tap_label(&mut ui, &state, &vm, &tip(SYNC_SAVE_FIRST_TIP)).is_empty(),
        "nothing saved to sync"
    );
}

// The greyed Sync's tooltip read "Sync lyrics to the song", what it could
// not do; it says what to do first.
#[test]
fn the_greyed_sync_says_to_save_the_lyrics_first() {
    let mut vm = Vm::reading(Vec::new());
    vm.text = String::new();
    vm.set_lyrics_mode(LyricsMode::Edit);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    assert!(bounds_of(&mut ui, &state, &vm, &tip(SYNC_SAVE_FIRST_TIP)).is_some());
    assert!(bounds_of(&mut ui, &state, &vm, &tip(SYNC_TIP)).is_none());
    // Lines saved: it syncs, and says so.
    let vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    sync(&mut ui, &mut state, &vm);
    assert!(bounds_of(&mut ui, &state, &vm, &tip(SYNC_SAVE_FIRST_TIP)).is_none());
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(SYNC_TIP)),
        vec![Message::SetLyricsMode(LyricsMode::Sync)]
    );
}

/// The panel with the Focus view stacked over it while `vm.focus`, as the
/// workspace stacks them.
fn under_focus<'a>(state: &'a LyricsPanelState, data: RightPanelData<'a>) -> Element<'a, Message> {
    let panel = container(right_panel(state, data)).height(700);
    if data.lyrics_focus {
        stack![panel, lyrics_focus_overlay(state, data)].into()
    } else {
        stack![panel].into()
    }
}

fn sync_under_focus(ui: &mut PanelUi, state: &mut LyricsPanelState, vm: &Vm) {
    let requests = with_data!(vm, data, { state.sync_requests(&data) });
    with_data!(vm, data, {
        ui.apply(under_focus(state, data), requests);
    });
}

/// Five unsynced lines (`_KeysVm`).
fn five_lines() -> Vec<LyricLine> {
    (0..5)
        .map(|i| LyricLine::new(format!("line {i}"), None))
        .collect()
}

/// The Focus view's way in read "Focus view" and its way out "Exit focus":
/// they name the same view, as Enter and Exit Full Screen do, and so does
/// the drop that asks to leave it.
#[test]
fn the_focus_views_way_in_and_way_out_name_it_alike() {
    assert_eq!(FOCUS_TIP, "Enter focus view");
    assert_eq!(EXIT_FOCUS_TIP, "Exit focus view");
    assert!(EXIT_FOCUS_TO_IMPORT.starts_with(EXIT_FOCUS_TIP));
    let mut vm = Vm::reading(five_lines());
    vm.focus = true;
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(1200.0, 800.0));
    sync_focus(&mut ui, &mut state, &vm);
    assert!(focus_on_screen(&mut ui, &state, &vm, EXIT_FOCUS_TIP));
}

/// Escape leaves the Focus view, as it leaves a video's fullscreen, and
/// Space plays or pauses (the view has no transport, and Space did
/// nothing); no other key does anything, and none reaches the panel
/// beneath.
#[test]
fn escape_leaves_the_focus_view_and_space_plays_or_pauses() {
    let mut vm = Vm::reading(five_lines());
    vm.set_lyrics_mode(LyricsMode::Sync);
    vm.focus = true;
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(1200.0, 800.0));
    sync_under_focus(&mut ui, &mut state, &vm);
    let escape = press_key(keyboard::Key::Named(keyboard::key::Named::Escape), None);
    let letter = press_key(keyboard::Key::Character("a".into()), Some("a".into()));
    let sent = with_data!(vm, data, {
        ui.run(under_focus(&state, data), vec![space(), letter, escape])
    });
    assert_eq!(sent, [Message::TogglePlay, Message::SetLyricsFocus(false)]);
}

#[test]
fn space_stamps_nothing_hidden_beneath_the_focus_view_and_again_after() {
    let mut vm = Vm::reading(five_lines());
    vm.running = true;
    vm.set_lyrics_mode(LyricsMode::Sync);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(1200.0, 800.0));
    sync_under_focus(&mut ui, &mut state, &vm);
    let keys = |ui: &mut PanelUi, state: &LyricsPanelState, vm: &Vm, events: Vec<Event>| {
        with_data!(vm, data, { ui.run(under_focus(state, data), events) })
    };
    let stamped = keys(&mut ui, &state, &vm, vec![space()]);
    assert_eq!(count(&stamped, &Message::StampNextLyric), 1);

    vm.focus = true;
    sync_under_focus(&mut ui, &mut state, &vm);
    let stamped = keys(&mut ui, &state, &vm, vec![space(), space()]);
    assert_eq!(
        count(&stamped, &Message::StampNextLyric),
        0,
        "the hidden sync view took the keys"
    );
    // Nor does Tab walk back to it.
    let stamped = keys(&mut ui, &state, &vm, vec![tab_key(), space()]);
    assert_eq!(
        count(&stamped, &Message::StampNextLyric),
        0,
        "Tab handed the hidden sync view the keys"
    );

    vm.focus = false;
    sync_under_focus(&mut ui, &mut state, &vm);
    let stamped = keys(&mut ui, &state, &vm, vec![space()]);
    assert_eq!(
        count(&stamped, &Message::StampNextLyric),
        1,
        "the sync view has the keyboard back"
    );
}

#[test]
fn typing_reaches_no_hidden_editor_which_keeps_the_keyboard() {
    let mut vm = Vm::reading(five_lines());
    vm.set_lyrics_mode(LyricsMode::Edit);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(1200.0, 800.0));
    sync_under_focus(&mut ui, &mut state, &vm);
    let editor = state.editor_id();
    let focused = with_data!(vm, data, {
        ui.is_focused(under_focus(&state, data), editor.clone())
    });
    assert!(focused, "the editor took the keyboard when it opened");

    vm.focus = true;
    sync_under_focus(&mut ui, &mut state, &vm);
    let typed = with_data!(vm, data, {
        let mut events: Vec<Event> = typewrite("ab").collect();
        events.push(tab_key());
        ui.run(under_focus(&state, data), events)
    });
    assert!(
        !typed.iter().any(|m| matches!(m, Message::EditorAction(_))),
        "the typing went into the hidden editor: {typed:?}"
    );

    vm.focus = false;
    sync_under_focus(&mut ui, &mut state, &vm);
    let typed = with_data!(vm, data, {
        assert!(ui.is_focused(under_focus(&state, data), editor.clone()));
        ui.run(under_focus(&state, data), typewrite("c"))
    });
    assert!(
        typed
            .iter()
            .any(|m| matches!(m, Message::EditorAction(a) if a.is_edit())),
        "the editor has the keyboard back"
    );
}

#[test]
fn a_dialog_closing_over_an_unfocused_editor_leaves_it_so() {
    // Every dialog over the editor counted as owing it the keyboard: one the
    // user had clicked away from took it back as the dialog closed.
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let first = with_data!(vm, data, { state.sync_requests(&data) });
    assert_eq!(first, vec![PanelRequest::Focus(state.editor_id())]);
    vm.under_dialog = true;
    assert!(with_data!(vm, data, { state.sync_requests(&data) }).is_empty());
    vm.under_dialog = false;
    assert!(
        with_data!(vm, data, { state.sync_requests(&data) }).is_empty(),
        "the editor took the keyboard"
    );
}

#[test]
fn an_import_landing_under_a_dialog_leaves_it_the_keyboard() {
    // The editor is made again to show an import, and its autofocus took
    // the keys from a dialog opened meanwhile: the name typed into a rename
    // went into the hidden lyrics.
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let _ = with_data!(vm, data, { state.sync_requests(&data) });
    let ticket = with_data!(vm, data, { state.begin_import(&data) });
    vm.under_dialog = true; // a rename opens while the import runs
    let _ = with_data!(vm, data, { state.sync_requests(&data) });
    vm.import("/tmp/song.lrc");
    if with_data!(vm, data, { state.end_import(ticket, &data) }) {
        vm.draft = None;
    }
    let remade = with_data!(vm, data, { state.sync_requests(&data) });
    assert!(remade.is_empty(), "the hidden editor took the keys");
    assert_eq!(editor_text(&state), "dropped line one\ndropped line two");

    // Closed, the dialog hands the keyboard to the editor it covered.
    vm.under_dialog = false;
    let closed = with_data!(vm, data, { state.sync_requests(&data) });
    assert_eq!(closed, vec![PanelRequest::Focus(state.editor_id())]);
}

// ---------------------------------------- lyrics_panel_short_height_test

/// Twelve unsynced lines (the short-height fake).
fn twelve_lines() -> Vec<LyricLine> {
    (0..12)
        .map(|i| LyricLine::new(format!("line {i}"), None))
        .collect()
}

/// The panel as the workspace lays it out: as tall as the dock leaves it.
fn short_panel(mode: LyricsMode, height: f32) -> (Vm, LyricsPanelState, PanelUi) {
    let mut vm = Vm::reading(twelve_lines());
    vm.text = "line 0\nline 1".into();
    vm.set_lyrics_mode(mode);
    // The song plays: Tap and the lines are live.
    vm.running = true;
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(1440.0, height));
    sync(&mut ui, &mut state, &vm);
    (vm, state, ui)
}

fn bounds_of(
    ui: &mut PanelUi,
    state: &LyricsPanelState,
    vm: &Vm,
    label: &str,
) -> Option<TextTarget> {
    with_data!(vm, data, { ui.find(right_panel(state, data), label) })
}

#[test]
fn edit_and_sync_keep_their_actions_on_screen_on_a_short_panel() {
    let actions: [(LyricsMode, &[&str]); 2] = [
        (LyricsMode::Edit, &["Cancel", "Save"]),
        (LyricsMode::Sync, &["Clear", "Tap", "Done"]),
    ];
    for (mode, labels) in actions {
        // 173: the minimum window with the dock open at its default height.
        // 120: the timeline's floor, the dock dragged as tall as it goes.
        for height in [173.0, 120.0] {
            let (vm, state, mut ui) = short_panel(mode, height);
            for label in labels {
                let t = bounds_of(&mut ui, &state, &vm, label).expect(label);
                let b = t.bounds();
                assert!(
                    b.y >= 0.0 && b.y + b.height <= height && b.x + b.width <= PANEL_WIDTH,
                    "{label} at {b:?} lies outside the {height} px panel ({mode:?})"
                );
            }
        }
    }
}

/// Taps `label`'s middle.
fn tap_label(ui: &mut PanelUi, state: &LyricsPanelState, vm: &Vm, label: &str) -> Vec<Message> {
    let at = bounds_of(ui, state, vm, label)
        .expect(label)
        .bounds()
        .center();
    with_data!(vm, data, {
        ui.run(
            right_panel(state, data),
            [
                Event::Mouse(mouse::Event::CursorMoved { position: at }),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
        )
    })
}

#[test]
fn at_the_floor_the_actions_still_take_their_taps() {
    let (vm, state, mut ui) = short_panel(LyricsMode::Sync, 120.0);
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Tap"),
        vec![Message::StampNextLyric]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Done"),
        vec![Message::SetLyricsMode(LyricsMode::Read)]
    );
    // No line has a time: Clear has nothing to clear.
    assert!(tap_label(&mut ui, &state, &vm, "Clear").is_empty());
    let mut vm = vm;
    vm.lyrics[3].time_ms = Some(4_000);
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Clear"),
        vec![Message::ClearLyricTimes]
    );

    let (vm, state, mut ui) = short_panel(LyricsMode::Edit, 120.0);
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Save"),
        vec![Message::ApplyEditedLyrics]
    );
}

#[test]
fn unsynced_lyrics_are_not_indented_by_an_empty_time_column() {
    let left = |lines: Vec<LyricLine>| {
        let vm = Vm::reading(lines);
        let mut state = LyricsPanelState::new();
        let mut ui = PanelUi::new(PANEL);
        sync(&mut ui, &mut state, &vm);
        bounds_of(&mut ui, &state, &vm, "line 3")
            .expect("the line")
            .bounds()
            .x
    };
    // The panel's 1 px border, the list's 8 and the row's 8.
    let unsynced = left(twelve_lines());
    assert!((unsynced - 17.0).abs() < 0.5, "{unsynced}");
    // One timed line: every line keeps the column, so the words line up.
    let mut lines = twelve_lines();
    lines[0].time_ms = Some(1_000);
    let synced = left(lines);
    assert!(
        (synced - (17.0 + TIME_COLUMN + 6.0)).abs() < 0.5,
        "{synced}"
    );
}

#[test]
fn an_empty_editor_over_no_lyrics_has_nothing_to_save() {
    // Save stayed live on an empty editor, which saved nothing at all.
    let mut vm = Vm::reading(Vec::new());
    vm.text = String::new();
    vm.set_lyrics_mode(LyricsMode::Edit);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(PANEL);
    sync(&mut ui, &mut state, &vm);
    assert_eq!(editor_text(&state), "");
    assert!(tap_label(&mut ui, &state, &vm, "Save").is_empty());
    enter_text(&mut state, &mut vm, "first words");
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Save"),
        vec![Message::ApplyEditedLyrics]
    );
    // Over lyrics, an empty Save deletes them: live, the screen asks first.
    assert!(can_save_lyrics(" \n", &[LyricLine::new("a line", None)]));
    assert!(!can_save_lyrics(" \n", &[LyricLine::new("", None)]));
}

/// An icon button's label: its tooltip.
fn tip(label: &str) -> String {
    label.to_string()
}

/// Whether the hint is laid out inside the sync list (it scrolls with the
/// lines) rather than pinned above it.
fn hint_scrolls(ui: &mut PanelUi, state: &LyricsPanelState, vm: &Vm) -> bool {
    let hint = bounds_of(ui, state, vm, SYNC_HINT).expect("the hint");
    let line = bounds_of(ui, state, vm, "line 0").expect("the first line");
    // Pinned, the hint sits above the list, outside it; scrolling, it is the
    // list's first item, above its lines.
    let list = with_data!(vm, data, {
        ui.find(right_panel(state, data), state.list_id(List::Sync))
    })
    .expect("the sync list")
    .bounds();
    assert!(line.bounds().y >= list.y && hint.bounds().y < line.bounds().y);
    hint.bounds().y >= list.y
}

#[test]
fn a_tall_panel_keeps_its_toolbar_and_the_pinned_sync_hint() {
    let (vm, state, mut ui) = short_panel(LyricsMode::Sync, 600.0);
    assert!(bounds_of(&mut ui, &state, &vm, &tip(SYNC_TIP)).is_some());
    assert!(
        !hint_scrolls(&mut ui, &state, &vm),
        "the hint stays pinned above the lines"
    );

    let (vm, state, mut ui) = short_panel(LyricsMode::Edit, 600.0);
    assert!(bounds_of(&mut ui, &state, &vm, &tip(EDIT_TIP)).is_some());
    // The editor keeps its normal spacing: Save's button ends 12 px above
    // the panel's bottom.
    let save = bounds_of(&mut ui, &state, &vm, "Save")
        .expect("Save")
        .bounds();
    let button_bottom: f32 = save.center_y() + crate::ui::core::theme::height::TOOLBAR_BUTTON / 2.0;
    assert!(
        (600.0 - button_bottom - 12.0).abs() < 0.5,
        "Save ends at {button_bottom}"
    );
}

#[test]
fn the_sync_hint_scrolls_with_the_lines_on_a_short_panel() {
    let (vm, state, mut ui) = short_panel(LyricsMode::Sync, 173.0);
    assert!(hint_scrolls(&mut ui, &state, &vm));
    // The tab keeps its toolbar down to 128 px, then drops it.
    assert!(bounds_of(&mut ui, &state, &vm, &tip(SYNC_TIP)).is_some());
    let (vm, state, mut ui) = short_panel(LyricsMode::Sync, 120.0);
    assert!(bounds_of(&mut ui, &state, &vm, &tip(SYNC_TIP)).is_none());
    assert!(hint_scrolls(&mut ui, &state, &vm));
}

// ------------------------------------------------------------- the pieces

#[test]
fn sync_times_read_minutes_seconds_and_hundredths() {
    // The app's m:ss, as the reader and the notes read times.
    assert_eq!(sync_time(0), "0:00.00");
    assert_eq!(sync_time(61_234), "1:01.23");
    assert_eq!(sync_time(3_599_999), "59:59.99");
    // As the ruler above them counts: this read "100:00.00".
    assert_eq!(sync_time(6_000_000), "1:40:00.00");
    assert_eq!(sync_time(-5), "0:00.00");
}

#[test]
fn a_revealed_line_sits_at_its_alignment_within_the_list() {
    let viewport = Rectangle::new(Point::new(0.0, 100.0), Size::new(300.0, 500.0));
    let content = Rectangle::new(Point::new(0.0, 100.0), Size::new(300.0, 3000.0));
    let line = |y: f32| Rectangle::new(Point::new(0.0, 100.0 + y), Size::new(300.0, 20.0));
    // 0.4 of the room around the line above it.
    assert_eq!(
        reveal_offset(viewport, content, line(1000.0), 0.4),
        1000.0 - 480.0 * 0.4
    );
    // Clamped to the list's extent.
    assert_eq!(reveal_offset(viewport, content, line(10.0), 0.4), 0.0);
    assert_eq!(reveal_offset(viewport, content, line(2980.0), 0.5), 2500.0);
    // A list shorter than its viewport never scrolls.
    let short = Rectangle::new(Point::new(0.0, 100.0), Size::new(300.0, 200.0));
    assert_eq!(reveal_offset(viewport, short, line(150.0), 0.5), 0.0);
}

#[test]
fn the_sync_list_centres_its_target_as_it_opens_and_as_the_target_changes() {
    let mut vm = Vm::reading(twelve_lines());
    vm.set_lyrics_mode(LyricsMode::Sync);
    vm.sync_index = 5;
    let mut state = LyricsPanelState::new();
    let centred = |state: &mut LyricsPanelState, vm: &Vm| {
        let requests = with_data!(vm, data, { state.sync_requests(&data) });
        let line = |i| PanelRequest::Reveal {
            list: state.list_id(List::Sync),
            line: state.line_id(List::Sync, i),
            alignment: 0.5,
            motion: ScrollMotion::SYNC,
        };
        match requests.as_slice() {
            [] => None,
            [one] => Some((0..12).position(|i| line(i) == *one).expect("a line")),
            more => panic!("{more:?}"),
        }
    };
    assert_eq!(centred(&mut state, &vm), Some(5), "opened on it");
    // A position tick is no notification.
    vm.position_ms = 500;
    assert_eq!(centred(&mut state, &vm), None);
    vm.sync_index = 7;
    vm.revision += 1;
    assert_eq!(centred(&mut state, &vm), Some(7));
    // A line up the list re-timed by a click: the list stays under the
    // pointer. It ran off to the target at every notification.
    vm.lyrics[1].time_ms = Some(500);
    vm.revision += 1;
    assert_eq!(centred(&mut state, &vm), None);
    // Other words, with the target at the same place among them.
    vm.lyrics[0].text = "other".into();
    vm.revision += 1;
    assert_eq!(centred(&mut state, &vm), Some(7));
    // Past the last line: nothing to centre.
    vm.sync_index = 12;
    vm.revision += 1;
    assert_eq!(centred(&mut state, &vm), None);
}

#[test]
fn only_edits_that_change_the_text_are_drafts() {
    let mut vm = Vm::editing();
    let mut state = LyricsPanelState::new();
    let _ = with_data!(vm, data, { state.sync_requests(&data) });
    assert_eq!(state.perform(Action::SelectAll), None);
    assert_eq!(state.perform(Action::Move(text_editor::Motion::Home)), None);
    // A backspace at the very start changes nothing.
    assert_eq!(state.perform(Action::Edit(Edit::Backspace)), None);
    assert_eq!(
        state.perform(Action::Edit(Edit::Insert('X'))),
        Some("Xold line".to_string())
    );
    // With no editor, nothing happens.
    vm.set_lyrics_mode(LyricsMode::Read);
    let _ = with_data!(vm, data, { state.sync_requests(&data) });
    assert_eq!(state.perform(Action::Edit(Edit::Insert('Y'))), None);
}

fn at() -> DateTime {
    DateTime::utc_ymd(2026, 1, 1)
}

fn annotated_take(kind: AudioTrackKind) -> AudioTrack {
    let mut t = AudioTrack::new("t1", kind, "Take 1", at());
    t.notes = vec![PracticeNote {
        id: "n1".into(),
        position_ms: 12_000,
        end_ms: Some(15_000),
        content: "breathy onset".into(),
        created_at: at(),
        updated_at: at(),
    }];
    t.technique_markers = vec![TechniqueMarker {
        id: "m1".into(),
        position_ms: 3_000,
        end_ms: None,
        technique_id: "tech".into(),
        technique_name: "Twang".into(),
        created_at: at(),
        updated_at: at(),
    }];
    t
}

#[test]
fn a_note_tile_seeks_then_edits_its_note() {
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Notes;
    vm.track = Some(annotated_take(AudioTrackKind::Vocal));
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    assert!(bounds_of(&mut ui, &state, &vm, "0:12 – 0:15").is_some());
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "breathy onset"),
        vec![
            Message::Seek(Duration::from_millis(12_000)),
            Message::EditNote {
                track_id: "t1".into(),
                note_id: "n1".into()
            },
        ]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Add note at playhead"),
        vec![Message::AddNote("t1".into())]
    );
}

// A note of twenty sentences filled the Notes tab, more than 30 lines,
// and pushed every later note out of sight. A card shows three lines of
// it at most, cut at the end, and the whole note in a tooltip while it is
// cut; a tap still seeks to it and opens it whole in the editor.
#[test]
fn a_long_note_shows_three_lines_and_reads_whole_in_a_tooltip() {
    // The tip's fill is the card's, which lifts under the pointer: what
    // tells it is its outline and text.
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in_after;
    use crate::ui::core::widgets::material_tooltip::TEXT_TIP_WAIT;
    let long = "Keep the onset soft and let the air lead the tone. ".repeat(20);
    let long = long.trim_end().to_string();
    let mut take = annotated_take(AudioTrackKind::Vocal);
    let mut second = take.notes[0].clone();
    second.id = "n2".into();
    second.position_ms = 20_000;
    second.end_ms = None;
    second.content = long.clone();
    take.notes.push(second);
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Notes;
    vm.track = Some(take);
    let state = LyricsPanelState::new();
    let size = Size::new(300.0, 600.0);
    let mut ui = PanelUi::new(size);
    let cut = bounds_of(&mut ui, &state, &vm, &long)
        .expect("the long note")
        .bounds();
    assert_eq!(cut.height, NOTE_LINES as f32 * type_scale::LINE, "{cut:?}");
    let short = bounds_of(&mut ui, &state, &vm, "breathy onset")
        .expect("the short note")
        .bounds();
    assert_eq!(short.height, type_scale::LINE, "a short one as it was");
    let text = vm.text.clone();
    let as_text = move || text.clone();
    let view = || right_panel(&state, vm.data(&as_text));
    assert!(
        tip_fades_in_after(TEXT_TIP_WAIT, size, cut.center(), view),
        "cut: whole in a tip"
    );
    assert!(
        !tip_fades_in_after(TEXT_TIP_WAIT, size, short.center(), view),
        "whole: none"
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &long),
        vec![
            Message::Seek(Duration::from_millis(20_000)),
            Message::EditNote {
                track_id: "t1".into(),
                note_id: "n2".into()
            },
        ]
    );
}

// A note of hundreds of lines had a tip as tall as the window, laid over
// everything. Its tip shows a bounded number of lines, the rest cut with
// an ellipsis; the editor a tap opens shows it whole.
#[test]
fn a_very_long_notes_tip_is_bounded() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::material_tooltip::{TEXT_TIP_LINES, TEXT_TIP_WAIT};
    let long = "Keep the onset soft and let the air lead the tone. ".repeat(200);
    let long = long.trim_end().to_string();
    let mut take = annotated_take(AudioTrackKind::Vocal);
    take.notes[0].content = long.clone();
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Notes;
    vm.track = Some(take);
    let state = LyricsPanelState::new();
    let size = Size::new(300.0, 600.0);
    let mut ui = PanelUi::new(size);
    let cut = bounds_of(&mut ui, &state, &vm, &long)
        .expect("the long note")
        .bounds();
    let text = vm.text.clone();
    let as_text = move || text.clone();
    let view = || right_panel(&state, vm.data(&as_text));
    // The pointer rests on the card until its tip is up: the rows that
    // changed past the card's own (which lifts under the pointer) are the
    // tip's.
    let mut window = Frames::new(size);
    let t0 = std::time::Instant::now();
    window.frame(view(), &[], t0);
    let before = window.pixels().to_vec();
    window.point_at(cut.center());
    window.frame(view(), &[], t0 + 16 * MS);
    let due = t0 + 16 * MS + TEXT_TIP_WAIT;
    window.frame(view(), &[], due);
    window.frame(view(), &[], due + 400 * MS);
    let card = (cut.y - 40.0) as usize..(cut.y + cut.height + 20.0) as usize;
    let row = size.width as usize * 4;
    let rows = before
        .chunks(row)
        .zip(window.pixels().chunks(row))
        .enumerate()
        .filter(|(y, (a, b))| !card.contains(y) && a != b)
        .count();
    // Its lines of 11 px text (under 16 px each), its padding and outline:
    // far less than the window, which it filled.
    let most = TEXT_TIP_LINES as f32 * 16.0 + 16.0;
    assert!(rows > 40, "a tip came: {rows}");
    assert!((rows as f32) <= most, "{rows} rows, at most {most}");
}

// The Notes and Techniques cards showed nothing under the pointer, though
// a click on one seeks to it (and opens a note). A card lifts there now,
// as the app's clickable rows and cards show hover.
#[test]
fn a_notes_or_techniques_card_lifts_under_the_pointer() {
    use crate::ui::core::widgets::animated::testing::{near, over, Frames, MS};
    for (tab, label) in [
        (RightTab::Notes, "breathy onset"),
        (RightTab::Techniques, "Twang"),
    ] {
        let mut vm = Vm::reading(Vec::new());
        vm.tab = tab;
        vm.track = Some(annotated_take(AudioTrackKind::Vocal));
        let state = LyricsPanelState::new();
        let size = Size::new(300.0, 600.0);
        let mut ui = PanelUi::new(size);
        let words = bounds_of(&mut ui, &state, &vm, label)
            .expect(label)
            .bounds();
        // On the card's fill, just above its words.
        let at = Point::new(words.x + 2.0, words.y - 3.0);
        let text = vm.text.clone();
        let as_text = move || text.clone();
        let view = || right_panel(&state, vm.data(&as_text));
        let mut window = Frames::new(size);
        let t0 = std::time::Instant::now();
        window.frame(view(), &[], t0);
        let rest = window.pixel(at);
        assert!(near(rest, Studio::SURFACE), "{tab:?}: {rest:?}");
        window.point_at(at);
        window.frame(view(), &[], t0 + 16 * MS);
        let lifted = window.pixel(at);
        assert!(
            near(lifted, over(TILE_HOVER, Studio::SURFACE)) && !near(lifted, rest),
            "{tab:?}: {lifted:?}"
        );
        assert_eq!(window.interaction(), mouse::Interaction::Pointer);
    }
}

/// It was the one field with the same outline whether it had the keyboard or
/// not.
#[test]
fn the_editors_outline_says_whether_it_has_the_keyboard() {
    use crate::ui::core::widgets::focus_ring::testing::key;
    use crate::ui::core::widgets::focus_traversal::{page_scope, testing::Window};
    use iced::keyboard::key::Named;

    let (vm, mut state) = (Vm::editing(), LyricsPanelState::new());
    let _ = with_data!(vm, data, { state.sync_requests(&data) });
    let as_text = || vm.text.clone();
    let view = || page_scope(right_panel(&state, vm.data(&as_text)));
    let mut window = Window::new(PANEL, view);
    let at = |window: &mut Window<_>| {
        let stops = window.stops::<Message>();
        stops.into_iter().find(|stop| stop.field).expect("the text")
    };
    let field = at(&mut window).drawn;
    // (`drawn` is where its text is.)
    let edge = Point::new(field.center_x(), field.y - 13.0);
    let without = window.frames.pixel(edge);
    while !at(&mut window).focused {
        window.does::<Message>(key(Named::Tab));
    }
    window.wait::<Message>(std::time::Duration::ZERO);
    assert_ne!(window.frames.pixel(edge), without);
}

// A line, a note and a technique answered a click alone.
#[test]
fn the_keyboard_presses_the_panels_lines_and_tiles() {
    use crate::ui::core::widgets::focus_ring::testing::key;
    use crate::ui::core::widgets::focus_traversal::{page_scope, testing::Window};
    use iced::keyboard::key::Named;

    let line = LyricLine::new("First line", Some(1000));
    let mut vm = Vm::reading(vec![line.clone()]);
    let state = LyricsPanelState::new();
    let pressed = |vm: &Vm, label: &str| {
        let mut ui = PanelUi::new(Size::new(300.0, 600.0));
        let at = bounds_of(&mut ui, &state, vm, label).expect(label);
        let as_text = String::new;
        let view = || page_scope(right_panel(&state, vm.data(&as_text)));
        let mut window = Window::new(Size::new(300.0, 600.0), view);
        window.reach(at.bounds().center());
        window.does(key(Named::Space))
    };
    assert_eq!(pressed(&vm, "First line"), [Message::SeekToLyric(line)]);
    vm.tab = RightTab::Techniques;
    vm.track = Some(annotated_take(AudioTrackKind::Vocal));
    assert_eq!(
        pressed(&vm, "Twang"),
        [Message::Seek(Duration::from_millis(3_000))]
    );
}

#[test]
fn a_technique_tile_seeks_and_only_its_button_removes() {
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Techniques;
    vm.track = Some(annotated_take(AudioTrackKind::Vocal));
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Twang"),
        vec![Message::Seek(Duration::from_millis(3_000))]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(REMOVE_MARKER_TIP)),
        vec![Message::EditTechnique {
            track_id: "t1".into(),
            marker_id: "m1".into()
        }]
    );
}

// A Techniques row's trash read "Remove technique", as if the technique
// left the library. It removes the marker, as the marker's menu says.
#[test]
fn a_technique_tiles_trash_says_it_removes_the_marker() {
    use crate::ui::song_practice_detail::widgets::track_context_menu::REMOVE_MARKER;
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Techniques;
    vm.track = Some(annotated_take(AudioTrackKind::Vocal));
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    assert_eq!(
        REMOVE_MARKER_TIP,
        REMOVE_MARKER.trim_end_matches('\u{2026}')
    );
    assert!(bounds_of(&mut ui, &state, &vm, &tip(REMOVE_MARKER_TIP)).is_some());
    assert!(bounds_of(&mut ui, &state, &vm, "Remove technique").is_none());
}

// A long technique name in a Techniques row was cut at its end, with no
// tooltip. It is cut in the middle, as every name is (its end tells it
// from another), and reads whole in a tooltip while cut; a deleted
// technique's tip says so, the name with it while cut.
#[test]
fn a_cut_technique_name_in_a_row_reads_whole_in_a_tooltip() {
    // The tip's fill is the card's, which lifts under the pointer: what
    // tells it is its outline and text.
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    use iced_test::selector::{Candidate, Target};
    let long = "Extremely long technique name that the panel cannot show, number twelve";
    let mut take = annotated_take(AudioTrackKind::Vocal);
    let mut second = take.technique_markers[0].clone();
    second.id = "m2".into();
    second.position_ms = 5_000;
    second.technique_id = "long".into();
    second.technique_name = long.into();
    take.technique_markers.push(second);
    let size = Size::new(300.0, 600.0);
    for deleted in [false, true] {
        let mut vm = Vm::reading(Vec::new());
        vm.tab = RightTab::Techniques;
        vm.track = Some(take.clone());
        if deleted {
            // The library read, neither technique in it.
            vm.technique_names = TechniqueNames::new(Some(Default::default()));
        }
        let state = LyricsPanelState::new();
        let mut ui = PanelUi::new(size);
        let cut = bounds_of(&mut ui, &state, &vm, long)
            .expect("the long name")
            .bounds();
        let whole = bounds_of(&mut ui, &state, &vm, "Twang")
            .expect("the short name")
            .bounds();
        let middle = with_data!(vm, data, {
            ui.find(right_panel(&state, data), |candidate: Candidate<'_>| {
                let Candidate::Text { content, .. } = &candidate else {
                    return None;
                };
                (content.starts_with("Extremely")
                    && content.contains('\u{2026}')
                    && content.ends_with("twelve"))
                .then(|| Target::from(candidate))
            })
        });
        assert!(middle.is_some(), "cut in the middle");
        let text = vm.text.clone();
        let as_text = move || text.clone();
        let view = || right_panel(&state, vm.data(&as_text));
        assert!(tip_fades_in(size, cut.center(), view), "deleted: {deleted}");
        // A short name has none; a deleted one says it was deleted.
        assert_eq!(
            tip_fades_in(size, whole.center(), view),
            deleted,
            "deleted: {deleted}"
        );
    }
}

// The empty Notes and Techniques tabs said to "tap and drag" the timeline
// lane: a touch screen's words. They say "click or drag", as a Mac's are.
#[test]
fn an_empty_notes_or_techniques_tab_says_how_to_add_one_in_a_macs_words() {
    for (tab, hint) in [
        (RightTab::Notes, NO_NOTES_HINT),
        (RightTab::Techniques, NO_TECHNIQUES_HINT),
    ] {
        let mut vm = Vm::reading(Vec::new());
        vm.tab = tab;
        vm.track = Some(AudioTrack::new("t1", AudioTrackKind::Vocal, "Take 1", at()));
        let state = LyricsPanelState::new();
        let mut ui = PanelUi::new(Size::new(300.0, 600.0));
        assert!(bounds_of(&mut ui, &state, &vm, hint).is_some(), "{tab:?}");
        assert!(hint.contains("click or drag in the timeline lane"));
        assert!(!hint.to_lowercase().contains("tap"), "{hint}");
    }
}

#[test]
fn a_backing_track_takes_no_notes_or_techniques() {
    for tab in [RightTab::Notes, RightTab::Techniques] {
        let mut vm = Vm::reading(Vec::new());
        vm.tab = tab;
        vm.track = Some(annotated_take(AudioTrackKind::Accompaniment));
        let state = LyricsPanelState::new();
        let mut ui = PanelUi::new(Size::new(300.0, 600.0));
        let hint = if tab == RightTab::Notes {
            "Notes apply to vocal takes only."
        } else {
            "Techniques apply to vocal takes only."
        };
        assert!(bounds_of(&mut ui, &state, &vm, hint).is_some(), "{tab:?}");
        for add in ["Add note at playhead", "Add technique at playhead"] {
            assert!(bounds_of(&mut ui, &state, &vm, add).is_none(), "{add}");
        }
    }
}

#[test]
fn with_the_backing_selected_the_notes_tab_counts_nothing() {
    // The badge read "1" over "Notes apply to vocal takes only.": a take's
    // note, which looked like one on the backing.
    let take = annotated_take(AudioTrackKind::Vocal);
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Notes;
    vm.all_notes = vec![NoteRef {
        track_id: take.id.clone(),
        track_name: take.display_name.clone(),
        note: take.notes[0].clone(),
    }];
    vm.track = Some(take);
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    assert!(
        bounds_of(&mut ui, &state, &vm, "1").is_some(),
        "a take's count"
    );
    vm.track = Some(annotated_take(AudioTrackKind::Accompaniment));
    assert!(bounds_of(&mut ui, &state, &vm, "1").is_none(), "no count");
}

// The badge counted every take's notes: with Take 2 selected (none) and a
// note on Take 1, it read "Notes 1" over "No notes on this take yet.". It
// counts what the list shows: the take's, or every take's with nothing
// selected.
#[test]
fn the_notes_tab_counts_the_notes_it_lists() {
    // No markers, so a "1" is the Notes tab's.
    let mut take = annotated_take(AudioTrackKind::Vocal);
    take.technique_markers.clear();
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Notes;
    vm.all_notes = vec![NoteRef {
        track_id: take.id.clone(),
        track_name: take.display_name.clone(),
        note: take.notes[0].clone(),
    }];
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    vm.track = Some(AudioTrack::new("t2", AudioTrackKind::Vocal, "Take 2", at()));
    assert!(bounds_of(&mut ui, &state, &vm, NO_NOTES_HINT).is_some());
    assert!(
        bounds_of(&mut ui, &state, &vm, "1").is_none(),
        "Take 2's: none"
    );
    vm.track = Some(take);
    assert!(bounds_of(&mut ui, &state, &vm, "1").is_some(), "Take 1's");
    vm.track = None;
    assert!(bounds_of(&mut ui, &state, &vm, "All notes").is_some());
    assert!(
        bounds_of(&mut ui, &state, &vm, "1").is_some(),
        "every take's"
    );
}

/// The notes and the techniques had one scroll position between them: one
/// scrolled to its end, the other opened at its end. Each is where it was
/// left, over a look at the lyrics too, and another take's start at the top.
#[test]
fn the_notes_and_the_techniques_are_each_found_where_they_were_left() {
    let many = |id: &str| {
        let mut take = annotated_take(AudioTrackKind::Vocal);
        take.id = id.into();
        take.notes = (0..30)
            .map(|i| PracticeNote {
                id: format!("n{i}"),
                content: format!("note {i}"),
                ..take.notes[0].clone()
            })
            .collect();
        take.technique_markers = (0..30)
            .map(|i| TechniqueMarker {
                id: format!("m{i}"),
                technique_name: format!("technique {i}"),
                ..take.technique_markers[0].clone()
            })
            .collect();
        take
    };
    let mut vm = Vm::reading(twelve_lines());
    vm.tab = RightTab::Notes;
    vm.track = Some(many("t1"));
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    let shows = |ui: &mut PanelUi, vm: &Vm, label: &str| {
        with_data!(vm, data, { ui.on_screen(right_panel(&state, data), label) })
    };
    assert!(shows(&mut ui, &vm, "note 0"));
    let to_the_end = [
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(150.0, 300.0),
        }),
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels {
                x: 0.0,
                y: -100_000.0,
            },
        }),
    ];
    with_data!(vm, data, {
        let _ = ui.run(right_panel(&state, data), to_the_end);
    });
    assert!(shows(&mut ui, &vm, "note 29") && !shows(&mut ui, &vm, "note 0"));

    vm.tab = RightTab::Techniques;
    assert!(shows(&mut ui, &vm, "technique 0"), "opened scrolled");
    vm.tab = RightTab::Lyrics;
    assert!(shows(&mut ui, &vm, "line 0"));
    vm.tab = RightTab::Notes;
    assert!(shows(&mut ui, &vm, "note 29"), "lost its place");
    vm.tab = RightTab::Techniques;
    assert!(shows(&mut ui, &vm, "technique 0"), "took the notes\u{2019}");

    vm.tab = RightTab::Notes;
    vm.track = Some(many("t2"));
    assert!(shows(&mut ui, &vm, "note 0"), "another take\u{2019}s");
}

// Three notes of one second read "0:04.6", "0:05" and "0:05.4".
#[test]
fn the_times_of_a_takes_notes_and_of_its_techniques_have_their_tenths_alike() {
    let mut take = annotated_take(AudioTrackKind::Vocal);
    let (note, marker) = (take.notes[0].clone(), take.technique_markers[0].clone());
    let shown = |take: &AudioTrack, label: &str| {
        [RightTab::Notes, RightTab::Techniques].map(|tab| {
            let mut vm = Vm::reading(twelve_lines());
            vm.tab = tab;
            vm.track = Some(take.clone());
            let state = LyricsPanelState::new();
            let mut ui = PanelUi::new(Size::new(300.0, 600.0));
            with_data!(vm, data, { ui.on_screen(right_panel(&state, data), label) })
        })
    };
    for (starts, reads) in [
        (vec![4600, 5000, 5400], vec!["0:04.6", "0:05.0", "0:05.4"]),
        (vec![4000, 5000], vec!["0:04", "0:05"]),
    ] {
        let of = |i: usize| (format!("m{i}"), starts[i], None);
        take.notes = (0..starts.len())
            .map(|i| {
                let (id, position_ms, end_ms) = of(i);
                PracticeNote {
                    id,
                    position_ms,
                    end_ms,
                    ..note.clone()
                }
            })
            .collect();
        take.technique_markers = (0..starts.len())
            .map(|i| {
                let (id, position_ms, end_ms) = of(i);
                TechniqueMarker {
                    id,
                    position_ms,
                    end_ms,
                    ..marker.clone()
                }
            })
            .collect();
        for label in reads {
            assert_eq!(shown(&take, label), [true, true], "{label}");
        }
    }
}

#[test]
fn the_techniques_tab_counts_the_takes_markers_as_notes_counts_notes() {
    // Notes had a count after its tab; Techniques had none. (No notes, so a
    // "1" is the Techniques tab's.)
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Techniques;
    let mut take = annotated_take(AudioTrackKind::Vocal);
    take.notes.clear();
    vm.track = Some(take);
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    let tab = bounds_of(&mut ui, &state, &vm, "Techniques")
        .expect("the tab")
        .bounds();
    let count = bounds_of(&mut ui, &state, &vm, "1")
        .expect("its count")
        .bounds();
    assert!(count.x > tab.x + tab.width, "{tab:?} {count:?}");
    // None for the backing, which takes no techniques.
    vm.track = Some(annotated_take(AudioTrackKind::Accompaniment));
    assert!(bounds_of(&mut ui, &state, &vm, "1").is_none(), "no count");
}

#[test]
fn with_nothing_selected_the_tabs_say_what_to_do() {
    let mut vm = Vm::reading(Vec::new());
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    vm.tab = RightTab::Notes;
    assert!(bounds_of(&mut ui, &state, &vm, "All notes").is_some());
    assert!(bounds_of(
        &mut ui,
        &state,
        &vm,
        "Record or select a take to pin notes to it."
    )
    .is_some());
    vm.tab = RightTab::Techniques;
    assert!(bounds_of(&mut ui, &state, &vm, "All techniques").is_some());
    assert!(bounds_of(
        &mut ui,
        &state,
        &vm,
        "Record or select a take to pin techniques to it."
    )
    .is_some());
}

// The take under a card was cut at its end, where one take's name differs
// from its copy's, with no way to read the rest.
#[test]
fn a_long_take_name_under_a_card_reads_whole_in_a_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    let long = "A take with a very long name from Friday evening";
    let of = |track_name: &str, position_ms: i64| {
        let mut take = annotated_take(AudioTrackKind::Vocal);
        let mut marker = take.technique_markers.remove(0);
        marker.position_ms = position_ms;
        TechniqueRef {
            track_id: track_name.into(),
            track_name: track_name.into(),
            marker,
        }
    };
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Techniques;
    vm.all_techniques = vec![of(long, 0), of("Take 1", 9_000)];
    let state = LyricsPanelState::new();
    let size = Size::new(300.0, 600.0);
    let mut ui = PanelUi::new(size);
    let mut at = |name: &str| {
        let found = bounds_of(&mut ui, &state, &vm, name).expect("the take");
        found.bounds().center()
    };
    let (cut, whole) = (at(long), at("Take 1"));
    let text = vm.text.clone();
    let as_text = move || text.clone();
    let view = || right_panel(&state, vm.data(&as_text));
    assert!(tip_fades_in(size, cut, view), "cut: whole in a tip");
    assert!(!tip_fades_in(size, whole, view), "whole: none");
}

// With a bus selected (no take) Notes listed every take's notes and
// Techniques said to select a take, as if there were none.
#[test]
fn every_technique_of_the_song_is_listed_as_its_notes_are() {
    let mut take = annotated_take(AudioTrackKind::Vocal);
    take.notes.clear();
    let marker = take.technique_markers[0].clone();
    let at = Duration::from_millis(marker.position_ms as u64);
    let name = marker.technique_name.clone();
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Techniques;
    vm.all_techniques = vec![TechniqueRef {
        track_id: "t1".into(),
        track_name: "Take 1".into(),
        marker,
    }];
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    for label in ["All techniques", "Take 1", "1"] {
        assert!(bounds_of(&mut ui, &state, &vm, label).is_some(), "{label}");
    }
    let to_it = bounds_of(&mut ui, &state, &vm, &name)
        .expect("the tile")
        .bounds()
        .center();
    let tapped = with_data!(vm, data, {
        ui.run(
            right_panel(&state, data),
            [
                Event::Mouse(mouse::Event::CursorMoved { position: to_it }),
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ],
        )
    });
    assert_eq!(
        tapped,
        [Message::SelectTrack("t1".into()), Message::Seek(at)]
    );
    // The backing, which takes none, counts none, as Notes does.
    vm.track = Some(annotated_take(AudioTrackKind::Accompaniment));
    assert!(bounds_of(&mut ui, &state, &vm, "1").is_none());
}

#[test]
fn every_note_of_the_song_selects_its_take_then_seeks() {
    let take = annotated_take(AudioTrackKind::Vocal);
    let refs = [NoteRef {
        track_id: "t1".into(),
        track_name: "Take 1".into(),
        note: take.notes[0].clone(),
    }];
    let mut vm = Vm::reading(Vec::new());
    vm.tab = RightTab::Notes;
    let vm = vm;
    let state = LyricsPanelState::new();
    let as_text = String::new;
    let data = RightPanelData {
        all_notes: &refs,
        ..vm.data(&as_text)
    };
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    let at = ui
        .find(right_panel(&state, data), "breathy onset")
        .expect("the tile")
        .bounds()
        .center();
    assert!(ui.find(right_panel(&state, data), "Take 1").is_some());
    let tapped = ui.run(
        right_panel(&state, data),
        [
            Event::Mouse(mouse::Event::CursorMoved { position: at }),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
    );
    assert_eq!(
        tapped,
        vec![
            Message::SelectTrack("t1".into()),
            Message::Seek(Duration::from_millis(12_000))
        ]
    );
}

#[test]
fn the_tabs_the_rail_and_the_toolbar_say_what_they_do() {
    let mut vm = Vm::reading(timed(1000));
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    sync(&mut ui, &mut state, &vm);
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Notes"),
        vec![Message::SetRightTab(RightTab::Notes)]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(HIDE_TIP)),
        vec![Message::ToggleLyricsPanel]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(EDIT_TIP)),
        vec![Message::SetLyricsMode(LyricsMode::Edit)]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(FOCUS_TIP)),
        vec![Message::SetLyricsFocus(true)]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(IMPORT_TIP)),
        vec![Message::BrowseImport]
    );
    // In a mode, its toggle leads back to reading.
    vm.set_lyrics_mode(LyricsMode::Sync);
    sync(&mut ui, &mut state, &vm);
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(SYNC_TIP)),
        vec![Message::SetLyricsMode(LyricsMode::Read)]
    );
    // Collapsed: the rail, which opens it again.
    vm.open = false;
    sync(&mut ui, &mut state, &vm);
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &tip(SHOW_TIP)),
        vec![Message::ToggleLyricsPanel]
    );
}

#[test]
fn with_no_lyrics_the_tab_offers_paste_and_import() {
    let vm = Vm::reading(Vec::new());
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    assert!(bounds_of(&mut ui, &state, &vm, "No lyrics yet").is_some());
    assert!(bounds_of(&mut ui, &state, &vm, "or drop a .lrc or .txt file here").is_some());
    assert!(
        bounds_of(&mut ui, &state, &vm, &tip(EDIT_TIP)).is_none(),
        "no toolbar without lyrics"
    );
    // Paste reads the clipboard (the screen opens the editor on it).
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Paste lyrics"),
        vec![Message::PasteLyrics]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, IMPORT_TIP),
        vec![Message::BrowseImport]
    );
}

// The dock at its tallest left the panel about 90 px under its tabs, and
// the empty state was cut through its two buttons.
#[test]
fn with_no_lyrics_a_short_panel_still_shows_both_buttons_whole() {
    let vm = Vm::reading(Vec::new());
    let state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 130.0));
    for label in [IMPORT_TIP, "Paste lyrics"] {
        let label_box = bounds_of(&mut ui, &state, &vm, label).expect(label);
        let shown = label_box.visible_bounds().expect("in view");
        let whole = label_box.bounds();
        // Its whole height (the clip leaves the width's last bits to float).
        assert!(
            (shown.y - whole.y).abs() < 0.01 && (shown.height - whole.height).abs() < 0.01,
            "{label} whole: {shown:?} of {whole:?}"
        );
        // The 28 px button around its 16 px label ends inside the panel.
        let bottom = label_box.bounds().y + label_box.bounds().height + 6.0;
        assert!(bottom < 130.0, "{label} ends at {bottom}");
    }
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Paste lyrics"),
        vec![Message::PasteLyrics]
    );
    // With room, the whole of it.
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    assert!(bounds_of(&mut ui, &state, &vm, "or drop a .lrc or .txt file here").is_some());
}

#[test]
fn the_sync_list_stamps_the_line_tapped_and_shows_its_times() {
    let mut lines = twelve_lines();
    lines[1].time_ms = Some(61_234);
    let mut vm = Vm::reading(lines);
    vm.set_lyrics_mode(LyricsMode::Sync);
    let mut state = LyricsPanelState::new();
    let mut ui = PanelUi::new(Size::new(300.0, 600.0));
    sync(&mut ui, &mut state, &vm);
    assert!(bounds_of(&mut ui, &state, &vm, "1:01.23").is_some());
    assert!(bounds_of(&mut ui, &state, &vm, "—").is_some());
    // Stopped at the start: no line is sung there (the page tells a click on
    // a line).
    assert!(tap_label(&mut ui, &state, &vm, "Tap").is_empty());
    vm.running = true;
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "line 3"),
        vec![Message::StampLyricAt(3)]
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, "Tap"),
        vec![Message::StampNextLyric]
    );
}

// Sync mode shows a line in two lines at most, and a line with a word of
// 70 letters was cut inside the word with no way to read its end while
// syncing it. It is cut at its end, as every wrapped text is (the word
// broken where the line ends), and reads whole in a tooltip while cut; a
// tap still stamps it.
#[test]
fn a_cut_sync_line_reads_whole_in_a_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::{tip_fades_in, tip_fades_in_after};
    use crate::ui::core::widgets::material_tooltip::TEXT_TIP_WAIT;
    let word = "Pneumonoultramicroscopicsilicovolcanoconiosis".repeat(2);
    let long = format!("Sing {}", &word[..65]);
    assert_eq!(long.chars().count(), 70);
    let mut lines = twelve_lines();
    lines[2] = LyricLine::new(long.clone(), None);
    let mut vm = Vm::reading(lines);
    vm.set_lyrics_mode(LyricsMode::Sync);
    vm.running = true;
    let mut state = LyricsPanelState::new();
    let size = Size::new(300.0, 600.0);
    let mut ui = PanelUi::new(size);
    sync(&mut ui, &mut state, &vm);
    let cut = bounds_of(&mut ui, &state, &vm, &long)
        .expect("the long line")
        .bounds();
    assert_eq!(cut.height, 2.0 * 20.0, "two lines: {cut:?}");
    let whole = bounds_of(&mut ui, &state, &vm, "line 3")
        .expect("a short line")
        .bounds();
    let text = vm.text.clone();
    let as_text = move || text.clone();
    let view = || right_panel(&state, vm.data(&as_text));
    // Once the pointer rests on it: at once, the tip covered the lines
    // below being synced as the pointer passed.
    assert!(
        !tip_fades_in(size, cut.center(), view),
        "not as the pointer passes"
    );
    assert!(
        tip_fades_in_after(TEXT_TIP_WAIT, size, cut.center(), view),
        "cut: whole in a tip"
    );
    assert!(
        !tip_fades_in_after(TEXT_TIP_WAIT, size, whole.center(), view),
        "whole: none"
    );
    assert_eq!(
        tap_label(&mut ui, &state, &vm, &long),
        vec![Message::StampLyricAt(2)]
    );
}

// While syncing, a user rests on the next line well past the tip's wait
// for the singer to reach it, and a cut line's tip came below it, over the
// lines read next. It sits above the line, over those already synced; the
// lines below stay as they were.
#[test]
fn a_cut_sync_lines_tip_sits_above_it() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::material_tooltip::TEXT_TIP_WAIT;
    let word = "Pneumonoultramicroscopicsilicovolcanoconiosis".repeat(2);
    let long = format!("Sing {}", &word[..65]);
    let mut lines = twelve_lines();
    lines[6] = LyricLine::new(long.clone(), None);
    let mut vm = Vm::reading(lines);
    vm.set_lyrics_mode(LyricsMode::Sync);
    let mut state = LyricsPanelState::new();
    let size = Size::new(300.0, 600.0);
    let mut ui = PanelUi::new(size);
    sync(&mut ui, &mut state, &vm);
    let cut = bounds_of(&mut ui, &state, &vm, &long)
        .expect("the long line")
        .bounds();
    let text = vm.text.clone();
    let as_text = move || text.clone();
    let view = || right_panel(&state, vm.data(&as_text));
    // The pointer rests on the line, a second past the wait.
    let mut window = Frames::new(size);
    let t0 = std::time::Instant::now();
    window.frame(view(), &[], t0);
    window.point_at(cut.center());
    window.frame(view(), &[], t0 + 16 * MS);
    let rested = window.pixels().to_vec();
    window.frame(view(), &[], t0 + 16 * MS + TEXT_TIP_WAIT);
    window.frame(view(), &[], t0 + 16 * MS + TEXT_TIP_WAIT + 1000 * MS);
    let row = size.width as usize * 4;
    let changed: Vec<usize> = rested
        .chunks(row)
        .zip(window.pixels().chunks(row))
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(y, _)| y)
        .collect();
    assert!(changed.len() > 20, "a tip came: {changed:?}");
    let top = cut.y as usize;
    assert!(
        changed.iter().all(|&y| y < top),
        "the tip lies over the line or below it (the line from {top}): {changed:?}"
    );
}

// ------------------------------------------------- the reveal's animation

fn scroll_of(state: &LyricsPanelState, at: std::time::Instant) -> Option<f32> {
    state.scrolls.first().map(|(_, along)| along.value(at))
}

#[test]
fn a_reveal_scrolls_its_list_there_over_its_time_from_where_it_was() {
    use std::time::Instant;
    let mut state = LyricsPanelState::new();
    let list = state.list_id(List::Reader);
    let t0 = Instant::now();
    assert!(!state.is_scrolling(t0), "nothing scrolls: no frames");
    let start = |from, to| ScrollStart {
        scroll: RevealScroll {
            list: list.clone(),
            from,
            to,
        },
        motion: ScrollMotion::READER,
    };
    let _: Task<Message> = state.start_scroll(start(100.0, 420.0), t0);
    assert!(state.is_scrolling(t0 + Duration::from_millis(1)));
    assert_eq!(scroll_of(&state, t0), Some(100.0), "start");
    let half = t0 + Duration::from_millis(160);
    let expected = 100.0 + 320.0 * Curve::EaseOut.transform(0.5);
    let middle = scroll_of(&state, half).expect("scrolling");
    assert!((middle - expected).abs() < 0.5, "middle: {middle}");
    assert_eq!(
        scroll_of(&state, t0 + Duration::from_millis(320)),
        Some(420.0),
        "end"
    );
    // The next line's reveal takes over from where this one got.
    let _: Task<Message> = state.start_scroll(start(0.0, 600.0), half);
    assert!((scroll_of(&state, half).expect("scrolling") - middle).abs() < 0.5);
    // Its last frame lets it go, and the frames stop.
    let _: Task<Message> = state.scroll_frame(half + Duration::from_millis(320));
    assert!(state.scrolls.is_empty());
    assert!(!state.is_scrolling(half + Duration::from_millis(320)));
    // Already there: nothing animates.
    let _: Task<Message> = state.start_scroll(start(50.0, 50.0), t0);
    assert!(state.scrolls.is_empty());
}

#[test]
fn a_scroll_wants_frames_until_one_at_its_end_has_moved_the_list_there() {
    // The last frame handled 5 ms before the end, the clock past it: the
    // frames go on, or the list stayed short of the line for good.
    use std::time::Instant;
    let mut state = LyricsPanelState::new();
    let list = state.list_id(List::Reader);
    let t0 = Instant::now();
    let start = ScrollStart {
        scroll: RevealScroll {
            list,
            from: 100.0,
            to: 420.0,
        },
        motion: ScrollMotion::READER,
    };
    let _: Task<Message> = state.start_scroll(start, t0);
    let _: Task<Message> = state.scroll_frame(t0 + Duration::from_millis(315));
    assert!(
        !state.is_scrolling(t0 + Duration::from_millis(340)),
        "the clock is past it"
    );
    assert!(state.wants_scroll_frames(), "but the list is not there yet");
    let _: Task<Message> = state.scroll_frame(t0 + Duration::from_millis(340));
    assert!(!state.wants_scroll_frames(), "there: the frames stop");
}

#[test]
fn the_readers_ease_out_over_320_ms_and_the_sync_list_eases_over_200() {
    assert_eq!(
        (ScrollMotion::READER.duration, ScrollMotion::READER.curve),
        (Duration::from_millis(320), Curve::EaseOut)
    );
    assert_eq!(
        (ScrollMotion::SYNC.duration, ScrollMotion::SYNC.curve),
        (Duration::from_millis(200), Curve::Ease)
    );
    let state = LyricsPanelState::new();
    let reader = state.reveal(List::Reader, 2, 5, 0.4);
    assert!(matches!(
        reader,
        Some(PanelRequest::Reveal { motion, .. }) if motion == ScrollMotion::READER
    ));
}

// Pressed with the other button down too, a card opened its menu under the
// click it was taking.
#[test]
fn a_held_card_has_the_pointer_alone() {
    use crate::ui::core::widgets::gesture::testing::assert_held_alone;
    assert_held_alone(Size::new(300.0, 40.0), &[Point::new(150.0, 12.0)], || {
        let menu = Message::SetLyricsFocus(true);
        tap_tile(
            "note",
            text("A note").into(),
            ltrb(10.0, 5.0, 5.0, 5.0),
            vec![Message::TogglePlay],
            menu,
        )
    });
}
