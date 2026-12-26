//! The page's view: the bar shown while there is no workspace, the
//! workspace (transport, inspector, the arrange, the right panel, the dock)
//! and its overlays (the catch-up guard, the lyrics Focus view, the
//! separation progress, the note editor, the technique picker, the snack
//! bar).

use std::cell::Cell;
use std::convert::Infallible;
use std::rc::Rc;
use std::sync::Arc;

use crate::ui::core::text;
use iced::alignment::{Horizontal, Vertical};
use iced::widget::canvas::{self, Geometry, Path};
use iced::widget::{
    canvas as canvas_widget, column, container, mouse_area, opaque, responsive, row, stack, Space,
};
use iced::{
    keyboard, mouse, Color, Element, Event, Length, Padding, Point, Rectangle, Renderer, Size,
    Theme,
};
use unicode_segmentation::UnicodeSegmentation;
use vocara_model::models::audio_track::AudioTrack;
use vocara_model::models::fx_bus::FxBus;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::dart_num::{clamp_i64, round_to_i64};
use vocara_services::recording_finalizer::Importing;

use super::shortcuts::{page_shortcuts, Shortcut};
use super::{
    is_audio_path, ms, selected_track_ref, DropZone, InterpretationAction, Message, OpenMenu,
    Shown, SongPracticeDetailScreen, DELETE_INTERPRETATION, DROP_ON_A_LANE, FINISHING_SAVE,
    MIN_TIMELINE_HEIGHT, NEW_INTERPRETATION, NOT_LOADED, RENAME_INTERPRETATION, STOP_IMPORTING,
    WAIT_FOR_IMPORT, WAIT_FOR_SAVE, WAIT_FOR_SEPARATION,
};
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::motion::Curve;
use crate::ui::core::theme::{self, alpha, bare_button, boxed, fill, font, Studio};
use crate::ui::core::widgets::animated::{animated, animated_container, Decoration};
use crate::ui::core::widgets::button::button;
use crate::ui::core::widgets::click_through::click_through;
use crate::ui::core::widgets::controls::{
    ghost_button, msr_button, popup_button, secondary_button, segmented, MsrKind,
};
use crate::ui::core::widgets::fading_scrollbar::{scrollable, Fading};
use crate::ui::core::widgets::focus_ring::{self, stop, Step, Steps};
use crate::ui::core::widgets::focus_traversal::panel;
use crate::ui::core::widgets::gesture::{pointer, DRAG_SLOP};
use crate::ui::core::widgets::holds_keyboard::holds_keyboard;
use crate::ui::core::widgets::just_placed::{just_placed, just_placed_to_destroy};
use crate::ui::core::widgets::line_icon::glyphs;
use crate::ui::core::widgets::painter::{color_key, Drawn, KeyedCache};
use crate::ui::core::widgets::pan_zoom::{self, Held, Scroll};
use crate::ui::core::widgets::slide::inert;
use crate::ui::core::widgets::studio_controls::{studio_fader, typed_level};
use crate::ui::core::widgets::studio_hint::spinner;
use crate::ui::core::widgets::studio_text::studio_text;
use crate::ui::core::widgets::toolbar::window_backdrop;
use crate::ui::core::widgets::typed_value::{typed_value, Ask};
use crate::ui::core::widgets::visible_drop_target::{
    drop_highlight, unclaimed_drop, visible_drop_target,
};
use crate::ui::core::widgets::waveform_painter::{
    crisp, line_runs, mark_time_label, playhead_x, MarkTimes, PlayheadPainter, TimelineGridPainter,
};
use crate::ui::core::widgets::wrap::Wrap;
use crate::ui::home::widgets::practice_project_card::relative_time;
use crate::ui::song_practice_detail::lane_names::slot_label;
use crate::ui::song_practice_detail::view_model::analysis_source::AnalysisSource;
use crate::ui::song_practice_detail::view_model::interpretations_controller::InterpretationsController;
use crate::ui::song_practice_detail::view_model::mixer_controller::SoloResolution;
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::{
    LyricsMode, RightTab, SongPracticeDetailViewModel, SETTINGS_UNREAD,
};
use crate::ui::song_practice_detail::widgets::analysis_lanes::{analysis_lanes, LaneImage};
use crate::ui::song_practice_detail::widgets::bottom_dock::{self, bottom_dock, BottomDock};
use crate::ui::song_practice_detail::widgets::detail_transport_bar::{
    controls, detail_transport_bar, TransportBar, ZOOM_IN_FACTOR,
};
use crate::ui::song_practice_detail::widgets::fx_panel::{EqInput, FxPanel, FxTarget};
use crate::ui::song_practice_detail::widgets::left_panel::{left_panel, Inspector};
use crate::ui::song_practice_detail::widgets::lyrics_panel::{
    self, lyrics_focus_overlay, right_panel, RightPanelData,
};
use crate::ui::song_practice_detail::widgets::mixer_shared::keyed_column;
use crate::ui::song_practice_detail::widgets::mixer_strip::{MicInput, MixerStrip};
use crate::ui::song_practice_detail::widgets::ruler_bar::{ruler_bar, RulerBar};
use crate::ui::song_practice_detail::widgets::timeline::{
    timeline_envelope_painter, timeline_scroll_thumb,
};
use crate::ui::song_practice_detail::widgets::track_context_menu::{
    bus_context_menu, clip_context_menu, cluster_menu, menu_host, note_menu,
    studio_menu_with_actions, technique_marker_menu, told_apart, track_context_menu, BusMenu,
    BusSubtitles, ClusterEntry, MarkerAction, MenuAnchor, StudioMenuItem, TrackMenu,
    MENU_ANCHOR_BELOW_DY,
};
use crate::ui::song_practice_detail::widgets::track_row::bus_color;
use crate::ui::song_practice_detail::widgets::track_row::{
    bus_auto_color, colour_menu, header_frame, header_name, header_taps, master_header, take_color,
    track_menu_button, track_row, HEADER_FADER_KEYS, TIMELINE_H_MARGIN, TRACK_HEADER_W,
    TRACK_ROW_HEIGHT,
};
use crate::ui::song_practice_detail::widgets::vocal_tract_view::{self, VocalTract};
use crate::util::english::count_of;

/// What `vm.lyricsAsText()` gives a view (only the update side reads it).
static NO_TEXT: fn() -> String = String::new;

/// The scroll a wheel's line moves (the embedder's 40 px, as the lane
/// list's `pointerScroll` takes it too).
const LINE_PX: f32 = pan_zoom::PIXELS_PER_LINE;

/// A lane of the timeline list, by what it shows (Dart's keys: the take and
/// bus rows by id, the master by name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaneKey {
    BackingHeader,
    Backing,
    TakesHeader,
    NewTakeZone,
    Take(u64),
    BusesHeader,
    Bus(u64),
    MasterHeader,
    Master,
}

fn id_key(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// What the right panel reads of the view model, as it is now.
pub(super) fn panel_data<'a>(
    vm: &'a SongPracticeDetailViewModel,
    shown: &'a Shown,
    lyrics_as_text: &'a dyn Fn() -> String,
    under_dialog: bool,
) -> RightPanelData<'a> {
    let position_ms = ms(vm.position());
    RightPanelData {
        lyrics_open: vm.lyrics_open(),
        right_tab: match vm.right_tab() {
            RightTab::Lyrics => lyrics_panel::RightTab::Lyrics,
            RightTab::Notes => lyrics_panel::RightTab::Notes,
            RightTab::Techniques => lyrics_panel::RightTab::Techniques,
        },
        lyrics_mode: match vm.lyrics_mode() {
            LyricsMode::Read => lyrics_panel::LyricsMode::Read,
            LyricsMode::Edit => lyrics_panel::LyricsMode::Edit,
            LyricsMode::Sync => lyrics_panel::LyricsMode::Sync,
        },
        lyrics_focus: vm.lyrics_focus(),
        has_lyrics: vm.has_lyrics(),
        lyrics: vm.lyrics(),
        lyrics_as_text,
        lyrics_draft: vm.lyrics_draft(),
        lyrics_edit_session: vm.lyrics_edit_session(),
        sync_index: vm.sync_index() as i64,
        current_lyric_index: vm.current_lyric_index(position_ms).map_or(-1, |i| i as i64),
        position_ms,
        running: vm.playback().is_playing() || vm.is_recording(),
        ended_until: vm.playback().ended_until(),
        playable: vm
            .practice()
            .is_some_and(|p| p.plays_anything(vm.mixer().play_reference())),
        times_lyrics: vm.times_lyrics(),
        selected_track: vm
            .practice()
            .and_then(|p| selected_track_ref(vm, p))
            .map(|t| &**t),
        selected_track_notes: &shown.notes,
        selected_track_techniques: &shown.techniques,
        technique_names: &shown.technique_names,
        all_notes: &shown.all_notes,
        all_techniques: &shown.all_techniques,
        under_dialog,
        revision: vm.revision(),
    }
}

impl Shown {
    /// What the views borrow, read off the view model now.
    pub(super) fn read(&mut self, vm: &SongPracticeDetailViewModel) {
        let practice = vm.practice();
        self.vocal_takes = InterpretationsController::vocal_takes(practice);
        // Only the active backing (per the Accompaniment / Original toggle)
        // is shown — it's the only one that's audible, so the mixer mirrors
        // the timeline.
        self.mixer_tracks = vm
            .active_backing()
            .into_iter()
            .chain(
                practice
                    .map(SongPractice::active_vocal_tracks)
                    .unwrap_or_default(),
            )
            .collect();
        self.notes = vm.selected_track_notes();
        self.techniques = vm.selected_track_techniques();
        self.all_notes = vm
            .all_notes()
            .into_iter()
            .map(|e| lyrics_panel::NoteRef {
                track_id: e.track_id,
                track_name: e.track_name,
                note: e.note,
            })
            .collect();
        self.all_techniques = vm
            .all_techniques()
            .into_iter()
            .map(|e| lyrics_panel::TechniqueRef {
                track_id: e.track_id,
                track_name: e.track_name,
                marker: e.marker,
            })
            .collect();
        self.summary = vm.with_analysis(|a, h| bottom_dock::SummaryData {
            spectrogram_loading: a.spectrogram_loading(h),
            metrics_loading: a.metrics_loading(h),
            no_analysis: a.no_analysis(h),
            metrics: a.selected_metrics(h),
            profile: a.selected_profile(h),
            register: a.selected_register(h),
            ltas: a.selected_ltas(h),
        });
    }
}

impl SongPracticeDetailScreen {
    /// Whether something is over the page (a dialog, the editors, a menu):
    /// Dart's `!ModalRoute.isCurrentOf(context)`.
    fn under_dialog(&self) -> bool {
        self.dialogs_open > 0
            || self.note_editor.is_some()
            || self.picker.is_some()
            || self.menu.is_some()
    }

    /// The page: no workspace while loading or when the practice could not
    /// be loaded; else the workspace and its overlays.
    pub(super) fn page(&self) -> Element<'_, Message> {
        let vm = &*self.vm;
        if vm.load_running() && vm.practice().is_none() {
            return no_workspace(spinner(24.0, 2.0, Studio::TEXT_SECONDARY));
        }
        let Some(practice) = vm.practice() else {
            let why = match vm.load_error() {
                Some(why @ SETTINGS_UNREAD) => why,
                _ => NOT_LOADED,
            };
            return no_workspace(
                container(
                    text(why)
                        .size(theme::type_scale::TITLE)
                        .line_height(iced::Pixels(20.0))
                        .color(Studio::TEXT_SECONDARY)
                        .align_x(Horizontal::Center),
                )
                .max_width(460)
                .into(),
            );
        };
        let workspace = responsive(move |size| {
            // However tall the dock is dragged, the timeline keeps its
            // place.
            let max_dock = size.height - MIN_TIMELINE_HEIGHT;
            column![
                row![
                    panel("inspector", self.left_panel_view(practice)),
                    container(panel("timeline", self.center(practice)))
                        .width(Length::Fill)
                        .height(Length::Fill),
                    panel("side panel", self.right_panel_view()),
                ]
                .height(Length::Fill),
                panel("dock", self.dock_view(practice, max_dock)),
            ]
            .into()
        });
        let content = column![
            panel(
                "toolbar",
                detail_transport_bar(self.transport_bar(practice)).map(Message::Transport)
            ),
            catch_up_guard(
                workspace.into(),
                vm.catching_up().then(|| vm.imports_ahead())
            ),
        ];
        // A click that shows or hides a panel (the inspector, the right
        // panel, the dock) or the Focus view moves what lies under the
        // pointer: the rail's click put the right panel's Hide there, the
        // dock's chevron the lanes. What comes in takes no second click of
        // that click's double click (`just_placed`): a double click on a
        // rail opened the panel and closed it again.
        let content = just_placed(
            (
                vm.inspector_open(),
                vm.lyrics_open(),
                vm.analysis().dock_open(),
                vm.lyrics_focus(),
            ),
            content,
        );
        // Every overlay keeps its slot, empty while it is not shown: iced
        // matches a stack's layers by position, so a layer coming or going
        // moved the ones above it and made them anew — a snack bar's did the
        // note editor's and the picker's, whose field dropped the keyboard
        // mid-word. (Dart's editors were dialogs of their own.)
        let focus = vm.lyrics_focus().then(|| {
            let data = panel_data(vm, &self.shown, &NO_TEXT, self.under_dialog());
            // Over the page's toolbar, whose part of the title-bar band
            // stays the window's (the view's own backdrop).
            lyrics_focus_overlay(&self.lyrics, data).map(Message::Lyrics)
        });
        let separation = vm
            .is_separating()
            .then(|| separation_overlay(vm.separation_progress(), vm.can_cancel_separation()));
        // A closed one takes the open one's slot as it goes, taking no
        // input. As it goes, and once it has gone, what it uncovers takes
        // no second click of the double click that closed it (`closed`):
        // a double click on Add pinned the note, then pressed the lane
        // under the card, which opened another.
        let now = self.dialog_now;
        let editor = match (&self.note_editor, &self.closing_editor) {
            (Some((editor, _)), _) => editor
                .view_at(self.editor_motion.fade(now))
                .map(Message::NoteEditor),
            (None, Some(going)) => closed(inert(
                going.0.view_at(going.1.fade(now)).map(Message::NoteEditor),
            )),
            (None, None) => closed(Space::new()),
        };
        let picker = match (&self.picker, &self.closing_picker) {
            (Some(open), _) => open
                .picker
                .view_at(self.picker_motion.fade(now))
                .map(Message::TechniquePicker),
            (None, Some(going)) => closed(inert(
                going
                    .0
                    .view_at(going.1.fade(now))
                    .map(Message::TechniquePicker),
            )),
            (None, None) => closed(Space::new()),
        };
        let layers = stack![
            container(content)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(fill(Studio::BACKGROUND)),
            // What a click on Focus brings in over the page takes no
            // second click of its double click either.
            just_placed(vm.lyrics_focus(), slot(focus)),
            slot(separation),
            // A toast lies over the lanes, or the open dock, at the page's
            // bottom for seconds: presses on it go to what it covers rather
            // than to it (it is not swiped away here).
            slot(
                self.snacks
                    .view()
                    .map(|snacks| click_through(snacks.map(super::snack_message)))
            ),
            editor,
            picker,
        ];
        // The keys nothing on the page took (`shortcuts`): Space is the
        // play button's (nothing while it is dead), Delete and Escape act on
        // the selected clip. In Sync, Escape is its Done, and lets go of the
        // clip as well: a click on a take to go back in it selects the clip,
        // and Escape then took two presses to leave. With no clip selected
        // it is the open lyrics editor's Cancel, as it is in its field
        // (`lyrics_panel`), its discard prompt included.
        let play = controls(&self.transport_bar(practice))
            .play
            .map(Message::Transport);
        let clip_selected = vm.selected_clip_id().is_some();
        // The lyrics as the open panel shows them.
        let lyrics_mode =
            (vm.lyrics_open() && vm.right_tab() == RightTab::Lyrics && !vm.lyrics_focus())
                .then(|| vm.lyrics_mode());
        let layers = page_shortcuts(layers, move |key| match key {
            Shortcut::PlayPause => play.clone(),
            // What has the keyboard's ring takes it for itself (a clip, a
            // note): on a take's header it asked about the selected clip,
            // which may be another take's.
            Shortcut::DeleteClip if focus_ring::shows() => None,
            Shortcut::DeleteClip => clip_selected.then_some(Message::DeleteSelectedClip),
            Shortcut::Deselect => match lyrics_mode {
                Some(LyricsMode::Sync) => Some(Message::LeaveSync),
                _ if clip_selected => Some(Message::DeselectClip),
                Some(LyricsMode::Edit) => Some(Message::Lyrics(
                    lyrics_panel::Message::SetLyricsMode(lyrics_panel::LyricsMode::Read),
                )),
                Some(LyricsMode::Read) | None => None,
            },
        });
        // A drop beside every zone (the transport, the inspector, the
        // dock): said where audio goes, not let go without a word.
        unclaimed_drop(layers, |_| Message::RefusedDrop(DROP_ON_A_LANE))
    }

    fn transport_bar<'a>(&'a self, practice: &'a SongPractice) -> TransportBar<'a> {
        let vm = &*self.vm;
        let playback = vm.playback();
        TransportBar {
            practice,
            visible_note_count: vm.with_mixer(|m, h| m.visible_note_count(h)),
            original: vm.mixer().play_reference(),
            is_playing: playback.is_playing(),
            is_recording: vm.is_recording(),
            is_starting_take: vm.recording().is_starting_take(),
            loop_enabled: playback.loop_enabled(),
            has_loop: playback.has_loop(),
            follow_cursor: playback.follow_cursor(),
            timeline_zoom: vm.with_playback(|p, h| p.timeline_zoom(h)),
            position: vm.position(),
            input_monitor_enabled: vm.recording().input_monitor_enabled(),
            busy: vm.busy(),
        }
    }

    /// `LeftPanel`: the inspector, its FX slot filled with the shown
    /// channel's `FxPanel`.
    pub(super) fn left_panel_view<'a>(
        &'a self,
        practice: &'a SongPractice,
    ) -> Element<'a, Message> {
        let vm = &*self.vm;
        let selected_track = selected_track_ref(vm, practice).map(|t| &**t);
        let selected_bus = vm.selected_bus().map(|b| &**b);
        let inspector = Inspector {
            open: vm.inspector_open(),
            selected_track,
            missing: selected_track.is_some_and(|t| t.clips.iter().all(|c| vm.is_missing(c))),
            recorded_into: selected_track.is_some_and(|t| vm.recording().records_into(&t.id)),
            selected_bus,
            fx_buses: &practice.fx_buses,
            takes: &practice.vocal_tracks,
            supports_effects: vm.mixer().supports_effects(),
            active_interpretation: practice.active_version().map(|v| v.name.as_str()),
            open_menu: match &self.menu {
                Some(OpenMenu::Inspector(menu)) => Some(menu),
                _ => None,
            },
        };
        let shown = &self.shown;
        let fx_panel = move |chain_scrolls: bool| -> Element<'a, Message> {
            let target = match (selected_bus, selected_track) {
                (Some(bus), _) => FxTarget::Bus {
                    id: &bus.id,
                    fx: &bus.fx,
                },
                (None, Some(track)) => FxTarget::Track {
                    id: &track.id,
                    fx: track.fx.as_ref(),
                },
                (None, None) => return Space::new().into(),
            };
            FxPanel {
                target,
                eq_input: shown.eq_input.as_ref().map(|c| EqInput {
                    col: c.col(),
                    bin_hz: c.bin_hz(),
                }),
                gain_reduction_db: shown.gain_reduction_db,
                chain_scrolls,
                kept_chains: vm.mixer().kept_chains(target.id()),
                kept_spaces: vm.mixer().kept_spaces(target.id()),
            }
            .view()
            .map(Message::Fx)
        };
        left_panel(inspector, fx_panel, Message::Inspector)
    }

    fn right_panel_view(&self) -> Element<'_, Message> {
        let data = panel_data(&self.vm, &self.shown, &NO_TEXT, self.under_dialog());
        let panel = right_panel(&self.lyrics, data).map(Message::Lyrics);
        let menu = match &self.menu {
            Some(
                OpenMenu::Marker {
                    track_id,
                    listed: true,
                    ..
                }
                | OpenMenu::Note {
                    track_id,
                    listed: true,
                    ..
                },
            ) => self
                .vm
                .track_by_id(track_id)
                .and_then(|track| self.marker_menu(&track))
                .map(|menu| menu.map(Message::MarkerMenu)),
            _ => None,
        };
        menu_host(panel, menu, Message::DismissMenu)
            .showing(&self.menu)
            .into()
    }

    /// `BottomDock`, at most `max_height` tall.
    fn dock_view<'a>(
        &'a self,
        practice: &'a SongPractice,
        max_height: f32,
    ) -> Element<'a, Message> {
        let vm = &*self.vm;
        let a = vm.analysis();
        let open = a.dock_open();
        let content = open.then(|| {
            let settings = vm.app_settings();
            let mixer = MixerStrip {
                tracks: &self.shown.mixer_tracks,
                buses: &practice.fx_buses,
                takes: &practice.vocal_tracks,
                supports_effects: vm.mixer().supports_effects(),
                selected_track_id: vm.selected_track_id(),
                selected_bus_id: vm.selected_bus_id(),
                master_volume: practice.master_volume,
                mic: MicInput {
                    record_gain_db: settings.record_gain_db(),
                    monitor_gain: settings.monitor_gain(),
                    monitor_allowed: settings.monitor_allowed(),
                    suggest_headphones_mark: settings.suggest_headphones_mark(),
                    input_level: vm.recording().input_level(),
                    monitoring: vm.recording().input_monitor_enabled(),
                    taking: vm.is_recording() || vm.recording().is_starting_take(),
                },
            };
            let selected = selected_track_ref(vm, practice).map(|t| &**t);
            let vocal_tract = VocalTract {
                state: &self.vocal_tract,
                live: a.live_monitor(),
                source: match selected {
                    _ if a.live_monitor() => vocal_tract_view::Source::Live,
                    // An empty take is the take still (its status says it
                    // has no audio), and the backing the backing (its status
                    // says it has no voice analysis): the header read "No
                    // take selected" over that, as if nothing were.
                    Some(t) => vocal_tract_view::Source::Take(&t.display_name, take_color(t)),
                    None => vocal_tract_view::Source::NoTake,
                },
            };
            bottom_dock::dock_content(
                a.dock_tab(),
                vm as &dyn AnalysisSource,
                &self.voiceprint,
                self.shown.summary.summary(selected),
                mixer,
                vocal_tract,
            )
        });
        bottom_dock(BottomDock {
            open,
            tab: a.dock_tab(),
            supports_live: a.active_tab_supports_live(),
            live: a.live_monitor(),
            dock_height: a.dock_height(),
            max_height,
            content,
        })
        .map(Message::Dock)
    }

    // ------------------------------------------------------- the arrange

    /// What the ruler shows of the timeline's `dur` from `view_start` on.
    pub(super) fn ruler(&self, practice: &SongPractice, dur: i64, view_start: i64) -> RulerBar {
        let playback = self.vm.playback();
        RulerBar {
            timeline_duration_ms: dur,
            view_start_ms: view_start,
            position: self.vm.position(),
            loop_start_ms: playback.loop_start_ms(),
            loop_end_ms: playback.loop_end_ms(),
            loop_enabled: playback.loop_enabled(),
            song_end_ms: practice.played_end_ms(self.vm.mixer().play_reference()),
        }
    }

    /// `_Center`: the ruler over the lane list and the timeline scrollbar;
    /// the rows draw the loop band across the timeline while looping.
    fn center<'a>(&'a self, practice: &'a SongPractice) -> Element<'a, Message> {
        let vm = &*self.vm;
        // The visible timeline span (zoomable down to a 1-second window) and
        // the absolute time at the left edge; the ruler, grid, lanes, loop
        // band and master all scale to this viewport.
        let dur = vm.with_playback(|p, h| p.view_span_ms(h));
        let view_start = vm.with_playback(|p, h| p.view_start_ms(h));
        let ruler = ruler_bar(self.ruler(practice, dur, view_start)).map(Message::Ruler);
        let taken = Rc::new(Cell::new(false));
        let list = scrollable(
            container(wheel_taken(
                self.lane_list(practice, dur, view_start),
                Rc::clone(&taken),
            ))
            .padding(Padding {
                bottom: 16.0,
                ..Padding::ZERO
            }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .fading();
        let lanes = container(pan_area(list.into(), dur, taken))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(fill(Studio::BACKGROUND));
        // The loop band is each row's (see `banded`), as its playhead is.
        holds_view(
            column![ruler, lanes, self.scrollbar(practice, dur, view_start)].into(),
            self.vm.playback().view_held(),
        )
    }

    /// The `ListView` of lanes: the backing, the vocal takes, the FX buses
    /// and the master, each keyed by what it shows.
    fn lane_list<'a>(
        &'a self,
        practice: &'a SongPractice,
        dur: i64,
        view_start: i64,
    ) -> Element<'a, Message> {
        let vm = &*self.vm;
        let reference = vm.mixer().play_reference();
        let playback = vm.playback();
        let playhead = SectionPlayhead {
            position_ms: ms(vm.position()),
            span_ms: dur,
            view_start_ms: view_start,
            loop_range: playback
                .loop_enabled()
                .then(|| (playback.loop_start_ms(), playback.loop_end_ms())),
        };
        let banded = |row: Element<'a, Message>| banded(row, playhead);
        let mut list = keyed_column::<LaneKey, Message>()
            .width(Length::Fill)
            .push(LaneKey::BackingHeader, backing_header(reference, playhead));
        // Backing region: its own drop zone, so only it highlights when a
        // file is dragged over it. Drop fills the empty backing slot; any
        // extra files become new takes.
        let backing = if reference {
            practice.reference.as_deref()
        } else {
            practice.accompaniment.as_deref()
        };
        // A drop hint draws its own lines (`hint_lines`), clear of its line.
        let backing_lane = match backing {
            Some(track) => banded(self.lane(
                track,
                take_color(track),
                DropZone::Backing,
                dur,
                view_start,
                practice,
            )),
            None => self.drop_hint_zone(
                playhead,
                DropZone::Backing,
                if reference { Icon::Disc3 } else { Icon::Music },
                if reference {
                    "Drag the original song here, or click to browse"
                } else {
                    "Drag a backing track here, or click to browse"
                },
            ),
        };
        list = list
            .push(LaneKey::Backing, backing_lane)
            .push(LaneKey::TakesHeader, self.takes_header(practice, playhead));
        if self.shown.vocal_takes.is_empty() && !vm.is_recording() {
            list = list.push(
                LaneKey::NewTakeZone,
                self.drop_hint_zone(
                    playhead,
                    DropZone::NewTake,
                    Icon::Mic,
                    "Record a take, drag in vocal audio, or click to browse",
                ),
            );
        } else {
            // Each take is its own drop zone: dropping audio onto a take's
            // lane adds it as a new clip on THAT take (only that lane
            // highlights). The live recording draws on the armed lane itself
            // (Logic / Cubase), so there's no separate REC lane.
            for t in &self.shown.vocal_takes {
                let lane = banded(self.lane(
                    t,
                    take_color(t),
                    DropZone::Take(t.id.clone()),
                    dur,
                    view_start,
                    practice,
                ));
                list = list.push(
                    LaneKey::Take(id_key(&t.id)),
                    container(lane).id(lane_id(&t.id)),
                );
            }
        }
        // FX BUSES — DAW group lanes (Cubase-style), between the takes and
        // the master. Only on the native FX engine.
        if vm.mixer().supports_effects() {
            list = list.push(LaneKey::BusesHeader, buses_header(playhead));
            // Keyed by bus, as the take rows are: unkeyed, a bus deleted
            // above one whose fader was being dragged handed the rest of the
            // drag to the next.
            let told_apart = BusSubtitles::of(&practice.fx_buses, &practice.vocal_tracks);
            for b in &practice.fx_buses {
                let lane = banded(self.bus_row(b, told_apart.get(b), practice, dur, view_start));
                list = list.push(
                    LaneKey::Bus(id_key(&b.id)),
                    container(lane).id(lane_id(&b.id)),
                );
            }
        }
        // Keyed too: matched by position, a lane added or removed above
        // rebuilt the row mid-drag and the rest of the master fader's drag
        // did nothing.
        list.push(
            LaneKey::MasterHeader,
            section_row(section_label("Master"), Space::new().into(), playhead),
        )
        .push(
            LaneKey::Master,
            banded(self.master_row(practice, dur, view_start)),
        )
        .into()
    }

    /// `_Lane`: `track`'s row in its own file drop zone, highlighted while a
    /// file is dragged over it, with its lane and clip menus.
    fn lane<'a>(
        &'a self,
        track: &'a AudioTrack,
        color: Color,
        zone: DropZone,
        dur: i64,
        view_start: i64,
        practice: &'a SongPractice,
    ) -> Element<'a, Message> {
        let hover = self.drop_hover.as_ref() == Some(&zone);
        let row = container(self.row(track, color, dur, view_start, practice)).padding(Padding {
            left: TIMELINE_H_MARGIN,
            right: TIMELINE_H_MARGIN,
            ..Padding::ZERO
        });
        // Always a stack, so the row keeps its widget state as the
        // highlight comes and goes.
        let mut highlighted = stack![row];
        if hover {
            highlighted = highlighted.push(drop_highlight());
        }
        self.drop_zone(highlighted.into(), zone)
    }

    /// `_row(track)`: the take's `TrackRow`, its fold-out lanes, wrapped in
    /// the host its lane and clip menus pop from.
    fn row<'a>(
        &'a self,
        track: &'a AudioTrack,
        color: Color,
        dur: i64,
        view_start: i64,
        practice: &'a SongPractice,
    ) -> Element<'a, Message> {
        let vm = &*self.vm;
        let id = track.id.clone();
        let selected = vm.selected_track_id() == Some(track.id.as_str());
        let target = vm.record_target_id();
        let is_target = target.as_deref() == Some(track.id.as_str());
        let expanded = vm.analysis().is_track_expanded(&track.id);
        // Another lane soloed silences this one: it dims as a muted take.
        let silenced = !vm.with_mixer(|m, h| m.resolve_solo(h).track_in_solo(&track.id));
        let missing = track.clips.iter().filter(|c| vm.is_missing(c));
        let mut row = track_row(
            track,
            track.display_name.clone(),
            dur,
            ms(vm.position()),
            move |m| Message::Row {
                track_id: id.clone(),
                message: m,
            },
        )
        .view_start_ms(view_start)
        .color(color)
        .selected(selected)
        .armed(!track.is_backing() && is_target)
        .silenced(silenced)
        .selected_clip_id(if selected {
            vm.selected_clip_id()
        } else {
            None
        })
        .missing_clips(missing.map(|c| c.id.clone()).collect())
        .recorded_into(vm.recording().records_into(&track.id))
        .reorderable(!track.is_backing())
        .expand(!track.is_backing(), expanded, true)
        .lane_drag(self.lane_drag.as_deref())
        .dropping(self.drop_target.as_deref() == Some(track.id.as_str()));
        if vm.is_recording() && is_target {
            let recording = vm.recording();
            row = row.recording(recording.recording_peaks(), recording.live_take_start_ms());
        }
        if expanded {
            row = row.sub_lanes(self.lanes_view(track, color, dur, view_start));
        }
        let menu = match &self.menu {
            Some(OpenMenu::Track(t)) if *t == track.id => {
                Some(track_context_menu(&self.track_menu(track, practice)).map(Message::TrackMenu))
            }
            Some(OpenMenu::Clip { track_id, .. }) if *track_id == track.id => {
                Some(clip_context_menu().map(Message::ClipMenu))
            }
            Some(
                OpenMenu::NoteCluster { track_id, .. }
                | OpenMenu::MarkerCluster { track_id, .. }
                | OpenMenu::Marker {
                    track_id,
                    listed: false,
                    ..
                }
                | OpenMenu::Note {
                    track_id,
                    listed: false,
                    ..
                },
            ) if *track_id == track.id => {
                self.marker_menu(track).map(|m| m.map(Message::MarkerMenu))
            }
            _ => None,
        };
        menu_host(row, menu, Message::DismissMenu)
            .showing(&self.menu)
            .into()
    }

    /// The open menu of `track`'s marks, if they are still there:
    /// a cluster's list (each entry its time and the start of its text), a
    /// note's menu or a technique marker's.
    fn marker_menu<'a>(&self, track: &AudioTrack) -> Option<Element<'a, MarkerAction>> {
        // A note by its first words; a marker by its technique's name,
        // whole, which its row cuts in the middle as names are cut: two
        // long names that start alike read the same cut to first words.
        // Each by its time as its card reads it, beside the others
        // (`MarkTimes`).
        let entry = |time: String, text: &str, action: MarkerAction| {
            let name = matches!(action, MarkerAction::ShowMarker(_));
            ClusterEntry {
                time,
                text: if name {
                    text.to_string()
                } else {
                    first_words(text)
                },
                action,
                name,
            }
        };
        let names = &self.shown.technique_names;
        match self.menu.as_ref()? {
            OpenMenu::NoteCluster { ids, .. } => {
                let notes: Vec<_> = ids
                    .iter()
                    .filter_map(|id| track.notes.iter().find(|n| n.id == *id))
                    .collect();
                let times = MarkTimes::of(notes.iter().map(|n| (n.position_ms, n.end_ms)));
                let entries = notes
                    .iter()
                    .map(|n| {
                        entry(
                            times.label(n.position_ms, n.end_ms),
                            &n.content,
                            MarkerAction::EditNote(n.id.clone()),
                        )
                    })
                    .collect::<Vec<_>>();
                (!entries.is_empty()).then(|| cluster_menu(entries))
            }
            OpenMenu::MarkerCluster { ids, .. } => {
                let markers: Vec<_> = ids
                    .iter()
                    .filter_map(|id| track.technique_markers.iter().find(|m| m.id == *id))
                    .collect();
                let times = MarkTimes::of(markers.iter().map(|m| (m.position_ms, m.end_ms)));
                let entries = markers
                    .iter()
                    .map(|m| {
                        entry(
                            times.label(m.position_ms, m.end_ms),
                            names.of(m).name,
                            MarkerAction::ShowMarker(m.id.clone()),
                        )
                    })
                    .collect::<Vec<_>>();
                (!entries.is_empty()).then(|| cluster_menu(entries))
            }
            OpenMenu::Note { note_id, .. } => {
                let n = track.notes.iter().find(|n| n.id == *note_id)?;
                Some(note_menu(
                    &first_words(&n.content),
                    &mark_time_label(n.position_ms, n.end_ms),
                    &n.id,
                ))
            }
            OpenMenu::Marker { marker_id, .. } => {
                let m = track
                    .technique_markers
                    .iter()
                    .find(|m| m.id == *marker_id)?;
                let time = mark_time_label(m.position_ms, m.end_ms);
                // By its technique's name now; a technique deleted from
                // the library has nothing to open.
                let name = names.of(m);
                Some(technique_marker_menu(
                    name.name,
                    &time,
                    &m.id,
                    (!name.deleted).then_some(m.technique_id.as_str()),
                ))
            }
            _ => None,
        }
    }

    /// `_showTrackMenu`'s flags, for the take as the practice holds it now.
    pub(super) fn track_menu(&self, track: &AudioTrack, practice: &SongPractice) -> TrackMenu {
        let vm = &*self.vm;
        let vocals = practice.active_vocal_tracks();
        let idx = vocals.iter().position(|t| t.id == track.id);
        let (current_color_value, auto_color) = colour_menu(track);
        TrackMenu {
            is_vocal: !track.is_backing(),
            is_original: track.is_reference(),
            can_merge_down: idx.is_some_and(|i| i + 1 < vocals.len()),
            can_split: vm.offers_split(track),
            // Only the Original (reference) can be separated — the
            // backing track is one already. The item is HIDDEN when
            // the engine is unusable (the view model probes availability once
            // at construction, so it is resolved long before a menu opens) —
            // a dead action must not be offered.
            can_separate: track.is_reference() && vm.separation_available(),
            can_export: track.has_clip(),
            reseparate: vm.can_reseparate(),
            current_color_value,
            auto_color,
        }
    }

    /// `AnalysisLanes` for a take folded out.
    fn lanes_view<'a>(
        &'a self,
        track: &'a AudioTrack,
        color: Color,
        dur: i64,
        view_start: i64,
    ) -> Element<'a, Message> {
        let vm = &*self.vm;
        let id = track.id.as_str();
        let (metrics_loading, metrics, spectrogram_loading, spectrogram, lacks) =
            vm.with_analysis(|a, h| {
                (
                    a.metrics_loading_for(id, h),
                    a.metrics_for(id, h),
                    a.spectrogram_loading_for(id, h),
                    a.spectrogram_for(id, h),
                    a.lane_lacks_data(id, h),
                )
            });
        let image: &LaneImage = self.lane_images.get(id).unwrap_or(&self.no_image);
        let lanes = analysis_lanes(track, vm.analysis().lanes_for(id), dur, ms(vm.position()))
            .view_start_ms(view_start)
            .color(color)
            .technique_names(&self.shown.technique_names)
            .metrics(metrics_loading, metrics)
            .spectrogram(spectrogram_loading, spectrogram, image)
            .no_analysis(vm.with_analysis(|a, h| a.no_analysis_for(id, h)))
            .lacks_data(!vm.analysis().live_monitor() && lacks, vm.revision());
        let track_id = track.id.clone();
        Element::from(lanes).map(move |m| Message::Lanes {
            track_id: track_id.clone(),
            message: m,
        })
    }

    /// An empty-state drop hint: its own drop zone, and a click target that
    /// browses for its files.
    fn drop_hint_zone<'a>(
        &'a self,
        playhead: SectionPlayhead,
        zone: DropZone,
        icon: Icon,
        hint: &'static str,
    ) -> Element<'a, Message> {
        let hover = self.drop_hover.as_ref() == Some(&zone);
        let row = hint_row(icon, hint, hover, Message::Browse(zone.clone()));
        self.drop_zone(hint_lines(row, playhead), zone)
    }

    /// `_AudioDropZone`: a file drop target with its own hover state, taking
    /// a drop only where it can be seen (a drop over a dialog, the lyrics
    /// Focus view, or the dock over a lane scrolled out of view imported
    /// into that hidden take). It lights up only for audio, and only while
    /// the song takes an import.
    fn drop_zone<'a>(
        &'a self,
        content: Element<'a, Message>,
        zone: DropZone,
    ) -> Element<'a, Message> {
        let hover_zone = zone.clone();
        visible_drop_target(content, move |paths| Message::Drop {
            zone: zone.clone(),
            paths,
        })
        .takes(|path| {
            is_audio_path(&path.to_string_lossy()) && self.vm.structural_edit_wait().is_none()
        })
        .on_hover(move |hover| Message::DropHover {
            zone: hover_zone.clone(),
            hover,
        })
        .into()
    }

    /// `TakesHeader`: the "Vocal takes" section row, with the "New take"
    /// ghost button and the pop-up of the song's interpretations (its menu
    /// switches between them). Where another has the name on it, its
    /// tooltip says which this is, as the menu does.
    fn takes_header<'a>(
        &'a self,
        practice: &'a SongPractice,
        playhead: SectionPlayhead,
    ) -> Element<'a, Message> {
        let active = practice.active_version();
        let name = active.map_or("Interpretation", |v| v.name.as_str());
        // Told apart only where another has the name: this is drawn at
        // every frame of a playback, and asks the system how it writes a
        // time.
        let about = active
            .filter(|v| {
                InterpretationsController::named_like(practice, name, Some(&v.id)).is_some()
            })
            .and_then(|v| {
                let at = practice.versions.iter().position(|of| of.id == v.id)?;
                self.told_apart(practice).swap_remove(at)
            });
        // On a narrow centre pane a long name gives way (ellipsized) rather
        // than pushing the chevron off the row.
        let dropdown = popup_button(name, Some(Message::OpenInterpretations))
            .max_width(INTERPRETATION_MAX_WIDTH)
            .about(about);
        let menu = (self.menu == Some(OpenMenu::Interpretations))
            .then(|| self.interpretations_menu(practice));
        // Under its button, as the inspector's pop-ups open: at the press it
        // covered the button and ran off toward the right panel.
        let dropdown = menu_host(dropdown, menu, Message::DismissMenu)
            .anchor(MenuAnchor::Below(MENU_ANCHOR_BELOW_DY));
        let new_take = ghost_button("New take", Some(glyphs::PLUS), Some(Message::NewTake));
        section_row(
            section_label("Vocal takes"),
            row![new_take, dropdown].spacing(6).into(),
            playhead,
        )
    }

    /// What tells the interpretations of `practice` apart, now
    /// ([`interpretation_subtitles`]).
    fn told_apart(&self, practice: &SongPractice) -> Vec<Option<String>> {
        interpretation_subtitles(
            practice,
            &DateTime::now(),
            (self.uses_24_hours)().unwrap_or(false),
        )
    }

    /// The interpretation dropdown's menu: one row per interpretation, then
    /// new / rename / delete (delete only while there is more than one).
    /// Two of one name (another device can bring one: a create and a rename
    /// refuse another's name here) are told apart under their names
    /// ([`Self::told_apart`]).
    fn interpretations_menu<'a>(&'a self, practice: &'a SongPractice) -> Element<'a, Message> {
        let active = practice.active_version().map(|v| v.id.as_str());
        let items: Vec<StudioMenuItem<InterpretationAction>> = practice
            .versions
            .iter()
            .zip(self.told_apart(practice))
            .map(|(v, subtitle)| {
                StudioMenuItem::new(
                    v.name.clone(),
                    InterpretationAction::SetActive(v.id.clone()),
                )
                .selected(Some(v.id.as_str()) == active)
                .subtitle_maybe(subtitle)
            })
            .collect();
        // Each of them asks first (a name, a confirmation): "…", as the
        // lane menus' rows that do.
        let mut actions = vec![
            StudioMenuItem::new(NEW_INTERPRETATION, InterpretationAction::Create).icon(Icon::Plus),
            StudioMenuItem::new(RENAME_INTERPRETATION, InterpretationAction::Rename)
                .icon(Icon::Pencil),
        ];
        if practice.versions.len() > 1 {
            actions.push(
                StudioMenuItem::new(DELETE_INTERPRETATION, InterpretationAction::Delete)
                    .icon(Icon::Trash2)
                    .danger(true),
            );
        }
        // Many interpretations scroll on their own, under the actions.
        studio_menu_with_actions(items, actions, 224.0).map(Message::InterpretationMenu)
    }

    /// `_BusRow`: an FX bus lane — its header (the stripe, name and ⋯; mute,
    /// solo, the level and its dB; a tap selects the bus for the inspector,
    /// a right-click or ⋯ opens its menu), and its timeline area: the
    /// composite of every take routed into it, which a click selects the
    /// bus from and a right-click opens its menu on. `about` tells it from
    /// another of its name ([`BusSubtitles`]).
    fn bus_row<'a>(
        &'a self,
        bus: &'a FxBus,
        about: Option<String>,
        practice: &'a SongPractice,
        dur: i64,
        view_start: i64,
    ) -> Element<'a, Message> {
        let vm = &*self.vm;
        let selected = vm.selected_bus_id() == Some(bus.id.as_str());
        let accent = bus_color(bus);
        let id = bus.id.clone();
        let set = {
            let bus_id = bus.id.clone();
            move |volume| Message::SetBusVolumeLive {
                bus_id: bus_id.clone(),
                volume,
            }
        };
        let typed = Ask::default();
        let content = column![
            row![
                header_name(bus.name.as_str(), about.as_deref()),
                track_menu_button(Message::OpenBusMenu(id.clone())),
            ]
            .align_y(Vertical::Center),
            Space::new().height(Length::Fill),
            row![
                msr_button(
                    MsrKind::Mute,
                    bus.muted,
                    Some(Message::ToggleBusMute(id.clone()))
                )
                .size(20.0, 18.0),
                Space::new().width(4),
                msr_button(
                    MsrKind::Solo,
                    bus.soloed,
                    Some(Message::ToggleBusSolo(id.clone()))
                )
                .size(20.0, 18.0),
                Space::new().width(8),
                container(
                    studio_fader(bus.volume, set.clone(), Message::CommitFx)
                        .types(typed.clone())
                        .keys(HEADER_FADER_KEYS)
                )
                .width(Length::Fill),
                Space::new().width(6),
                level_readout(bus.volume, set, Message::CommitFx, typed),
            ]
            .align_y(Vertical::Center),
        ]
        .width(Length::Fill)
        .height(Length::Fill);
        // Taps as a take's header takes them: a double click on its name
        // renames the bus (it only selected it).
        let header = header_frame(
            header_taps(
                content,
                Message::SelectBus(id.clone()),
                Message::RenameBus(id.clone()),
                Message::OpenBusMenu(id.clone()),
            ),
            accent,
            selected,
        );
        let menu = (self.menu.as_ref() == Some(&OpenMenu::Bus(bus.id.clone()))).then(|| {
            bus_context_menu(&BusMenu {
                current_color_value: bus.color_value,
                default_color: bus_auto_color(bus),
            })
            .map(Message::BusMenu)
        });
        let peaks = vm.with_mixer(|m, h| m.bus_waveform_peaks(h, &bus.id));
        // Muted, or silenced by a solo elsewhere, it dims as a take's clips
        // do: its lane kept the full-strength waveform of what fed it while
        // the master went silent.
        let unheard = bus_unheard(bus, &vm.with_mixer(|m, h| m.resolve_solo(h)));
        // Its lane takes clicks as a take's empty lane does: a click selects
        // the bus, a right click opens its menu there (the host wraps the
        // whole row, so the menu opens at either press). Only the header
        // answered; the lane ignored both.
        let lane = mouse_area(envelope_lane(
            peaks,
            practice.timeline_duration_ms,
            view_start,
            dur,
            accent,
            ms(vm.position()),
            4.0,
            envelope_opacity(unheard),
        ))
        .on_press(Message::SelectBus(id.clone()))
        .on_right_press(Message::OpenBusMenu(id.clone()));
        menu_host(
            timeline_row(header, lane.into()),
            menu,
            Message::DismissMenu,
        )
        .into()
    }

    /// `_MasterRow`: the master bus lane — its header carries the overall
    /// output level, and its timeline area shows a live composite of the
    /// audible mix (recomputed as tracks/levels change and while recording).
    fn master_row<'a>(
        &'a self,
        practice: &'a SongPractice,
        dur: i64,
        view_start: i64,
    ) -> Element<'a, Message> {
        let vm = &*self.vm;
        let volume = practice.master_volume;
        let (set, commit) = (Message::SetMasterVolumeLive, Message::CommitMasterVolume);
        let typed = Ask::default();
        let content = column![
            header_name("Master", None),
            Space::new().height(Length::Fill),
            row![
                container(
                    studio_fader(volume, set, commit.clone())
                        .types(typed.clone())
                        .keys(HEADER_FADER_KEYS)
                )
                .width(Length::Fill),
                Space::new().width(6),
                level_readout(volume, set, commit, typed),
            ]
            .align_y(Vertical::Center),
        ]
        .width(Length::Fill)
        .height(Length::Fill);
        let header = header_frame(master_header(content), Studio::TRACK_MASTER, false);
        let peaks = vm.with_mixer(|m, h| m.master_waveform_peaks(h));
        let lane = envelope_lane(
            peaks,
            practice.timeline_duration_ms,
            view_start,
            dur,
            Studio::TRACK_MASTER,
            ms(vm.position()),
            8.0,
            ENVELOPE_OPACITY,
        );
        timeline_row(header, lane)
    }

    /// `_TimelineScrollbar`: a draggable horizontal scrollbar under the
    /// lanes — the reliable way to pan the timeline. Always shown: the thumb
    /// fills the groove at fit-all and narrows (and drags) once zoomed in.
    /// It sits in the timeline area, right of the header column.
    fn scrollbar<'a>(
        &'a self,
        practice: &'a SongPractice,
        span: i64,
        view_start: i64,
    ) -> Element<'a, Message> {
        if practice.timeline_duration_ms <= 0 {
            return Space::new().height(SCROLLBAR_HEIGHT).into();
        }
        // The view's own extent, which reaches past the timeline while a
        // take runs beyond its end: the practice's alone pinned the thumb at
        // the right end and panned at the wrong rate.
        let extent = self.vm.with_playback(|p, h| p.extent_ms(h));
        let mut bar = stop(
            canvas_widget(Scrollbar {
                start_ms: view_start,
                span_ms: span,
                extent_ms: extent,
            })
            .width(Length::Fill)
            .height(Length::Fill),
        );
        // From the keyboard, a tenth of the view at a time, or all of it.
        if extent > span {
            let most = (extent - span) as f64;
            let step = move |at: f64, step: Step| {
                let to = match step {
                    Step::Up => at + span as f64 / 10.0,
                    Step::Down => at - span as f64 / 10.0,
                    Step::FarUp => at + span as f64,
                    Step::FarDown => at - span as f64,
                    Step::Least => 0.0,
                    Step::Most => most,
                };
                to.clamp(0.0, most)
            };
            let from = Cell::new(view_start);
            bar = bar.steps(Steps::new(view_start as f64, step, move |to| {
                let to = round_to_i64(to);
                Message::PanView(to - from.replace(to))
            }));
        }
        container(row![Space::new().width(TRACK_HEADER_W), bar])
            .height(SCROLLBAR_HEIGHT)
            .padding(Padding {
                left: TIMELINE_H_MARGIN,
                right: TIMELINE_H_MARGIN,
                ..Padding::ZERO
            })
            .into()
    }
}

/// The widest the interpretation pop-up grows, however long its name.
pub const INTERPRETATION_MAX_WIDTH: f32 = 200.0;

/// The timeline scrollbar's strip under the lanes.
pub const SCROLLBAR_HEIGHT: f32 = 10.0;

// ------------------------------------------------------------ the pieces

/// An overlay's slot in the page's stack: the layer, or nothing in its place.
fn slot(layer: Option<Element<'_, Message>>) -> Element<'_, Message> {
    layer.unwrap_or_else(|| Space::new().into())
}

/// The slot of a modal (the note editor, the technique picker) once it has
/// closed: `going` (the closed one fading out, or nothing) over the whole
/// page, newly in place, taking no click that would be the second of the
/// double click that closed it, from what it uncovers (`just_placed`).
fn closed<'a>(going: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    just_placed(
        "closed",
        container(going).width(Length::Fill).height(Length::Fill),
    )
}

/// `_NoWorkspace`: `child` centred under a bar with the transport's back
/// control. Without it there was no way back at all while loading or when
/// the practice could not be loaded, and Home's open guard, released only
/// when this page pops, stayed set.
fn no_workspace(child: Element<'_, Message>) -> Element<'_, Message> {
    use crate::ui::core::widgets::toolbar;
    // The page's toolbar with its back button alone, where the practice's
    // toolbar puts it.
    let bar = toolbar::page_toolbar(
        row![Space::new().width(8), toolbar::back_button(Message::Back)].align_y(Vertical::Center),
    );
    column![
        bar,
        container(child)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(fill(Studio::BACKGROUND)),
    ]
    .into()
}

/// Which file of a drop the page waits for.
fn importing_text(imports: Importing) -> String {
    let Importing {
        file,
        files,
        stopping,
    } = imports;
    match (files, stopping) {
        (1, _) => "Importing a file\u{2026}".to_string(),
        (_, false) => format!("Importing file {file} of {files}\u{2026}"),
        (_, true) => format!("Finishing file {file} of {files}\u{2026}"),
    }
}

/// `_CatchUpGuard`: the workspace under the transport while the screen
/// catches up on what an earlier screen on this practice left landing: a
/// save, or the files of a drop (`Some(Some(_))`), which can be many, so the
/// ones still to come can be stopped. Shown, dimmed, and taking no input: an
/// edit made on the read from before that save lands loses either itself or
/// the save. The transport above stays live, so Back and playback still
/// work. One subtree either way, so the workspace keeps its state when the
/// guard lifts.
fn catch_up_guard(
    workspace: Element<'_, Message>,
    behind: Option<Option<Importing>>,
) -> Element<'_, Message> {
    let mut layers = stack![container(workspace)
        .width(Length::Fill)
        .height(Length::Fill)];
    if let Some(imports) = behind {
        let (says, wait) = match imports {
            None => (FINISHING_SAVE.to_string(), WAIT_FOR_SAVE),
            Some(i) => (importing_text(i), WAIT_FOR_IMPORT),
        };
        // Newly under the pointer, maybe, of the clicks that opened the page
        // (on its card): the files it leaves out are not imported later.
        let stop = imports
            .filter(|i| !i.stopping && i.file < i.files)
            .map(|_| {
                just_placed_to_destroy(
                    (),
                    secondary_button(STOP_IMPORTING, Some(Message::StopImports)),
                )
            });
        // A file dropped on the guard: nothing beneath takes it through the
        // guard, so it is said instead. The workspace dims under the
        // dialogs' barrier; the message sits on a toast card.
        let note = container(
            row![
                spinner(12.0, 1.5, Studio::TEXT_SECONDARY),
                text(says)
                    .size(theme::type_scale::BODY)
                    .color(Studio::TEXT_PRIMARY),
            ]
            .push(stop)
            .spacing(10)
            .align_y(Vertical::Center),
        )
        .padding([9, 14])
        .style(theme::toast);
        let dim = container(note)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(fill(theme::DIALOG_BARRIER));
        layers = layers.push(opaque(visible_drop_target(dim, |_| {
            Message::RefusedDrop(wait)
        })));
    }
    container(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// How long the separation bar's fill takes to reach a new value.
pub const SEPARATION_FILL_ANIMATION: std::time::Duration = std::time::Duration::from_millis(280);

/// The separation bar, 4 tall: its fill moves to each new `progress` over
/// 280 ms, easing out (its `AnimatedContainer`).
fn separation_fill<'a>(progress: f64) -> Element<'a, Message> {
    animated(
        progress as f32,
        SEPARATION_FILL_ANIMATION,
        Curve::EaseOut,
        |value| {
            canvas_widget(ProgressBar { value })
                .width(Length::Fill)
                .height(4)
                .into()
        },
    )
    .into()
}

/// `_SeparationOverlay`: a blocking overlay while stems are separated (a
/// multi-minute background job). Nothing beneath takes a drop through it
/// (said instead), nor a key, nor a tap. It comes up under the pointer of
/// the click that confirmed the job (its dialog's button, where its own
/// Cancel sits), so it takes no click while it settles
/// (`confirm_dialog::settling`).
fn separation_overlay<'a>(progress: Option<f64>, can_cancel: bool) -> Element<'a, Message> {
    use crate::ui::core::widgets::confirm_dialog;
    let p = progress.unwrap_or(0.0).clamp(0.0, 1.0);
    let pct = round_to_i64(p * 100.0);
    // The confirm dialogs' icon badge.
    let badge = container(icons::icon(Icon::WandSparkles, 14.0, Studio::ACCENT_BRIGHT))
        .center_x(28)
        .center_y(28)
        .style(|_| boxed(Some(alpha(Studio::ACCENT, 0.14)), theme::radius::WELL, None));
    let card = container(column![
        row![
            badge,
            Space::new().width(12),
            container(confirm_dialog::title("Extracting the backing track")).width(Length::Fill),
            studio_text(format!("{pct}%"))
                .size(theme::type_scale::TITLE)
                .font(font::MEDIUM)
                .tabular()
                .color(Studio::TEXT_SECONDARY),
        ]
        .align_y(Vertical::Center),
        Space::new().height(16),
        // The fill animates; the percentage changes at once.
        separation_fill(p),
        Space::new().height(14),
        text("Pulling the instrumental out of the song to sing over.\nThis can take a minute or two.")
            .size(theme::type_scale::BODY)
            .line_height(1.5)
            .color(Studio::TEXT_SECONDARY),
        Space::new().height(20),
        container(secondary_button(
            "Cancel",
            can_cancel.then_some(Message::CancelSeparation)
        ))
        .width(Length::Fill)
        .align_x(Horizontal::Right),
    ])
    .width(confirm_dialog::CARD_WIDTH)
    .padding(confirm_dialog::CARD_PADDING)
    .style(theme::dialog_card);
    let barrier = container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(fill(theme::DIALOG_BARRIER));
    // Its part of the title-bar band stays the window's.
    // It does not fade: it shows from its first frame.
    confirm_dialog::settling(
        holds_keyboard(window_backdrop(visible_drop_target(barrier, |_| {
            Message::RefusedDrop(WAIT_FOR_SEPARATION)
        }))),
        confirm_dialog::Fade::SHOWN,
    )
}

/// The toast: the shared floating snack bar (`snack::floating_bar`, centred
/// at the page's bottom by the queue, clear of the inspector and the dock's
/// tabs). (The app draws it too, once the page has handed it over.)
pub(super) fn snack_bar(message: &str) -> Element<'_, Infallible> {
    crate::ui::snack::floating_bar(message)
}

/// A section row's height (`DESIGN.md`, Section rows).
pub const SECTION_ROW_HEIGHT: f32 = 30.0;

/// What a section row needs to carry the playhead and the loop across its
/// timeline part.
#[derive(Debug, Clone, Copy)]
pub(super) struct SectionPlayhead {
    pub(super) position_ms: i64,
    pub(super) span_ms: i64,
    pub(super) view_start_ms: i64,
    /// The loop's start and end while looping.
    pub(super) loop_range: Option<(i64, i64)>,
}

/// A section label of the lane list ("Backing track", "Vocal takes", "FX
/// buses", "Master"): 11 px semibold `TEXT_SECONDARY`, sentence case.
fn section_label<'a>(label: &'static str) -> Element<'a, Message> {
    studio_text(label)
        .size(theme::type_scale::LABEL)
        .line_height(iced::Pixels(theme::type_scale::LINE))
        .font(font::SEMIBOLD)
        .color(Studio::TEXT_SECONDARY)
        .into()
}

/// How far a section row's label, its controls and a drop hint's box are
/// from the arrange's edges. 10 px from the right one, the controls ended
/// under the timeline's scrollbar ([`SCROLLBAR_ROOM`]), which lay over "New
/// bus" while the lanes scrolled and took a press there.
///
/// [`SCROLLBAR_ROOM`]: super::super::analysis_lanes::SCROLLBAR_ROOM
const SECTION_INSET: f32 = 14.0;

/// A section row (`DESIGN.md`): 30 px, its `label` on the left and `controls`
/// on the right, each [`SECTION_INSET`] in, a 1 px `BORDER_SUBTLE` line under
/// it; the playhead and the loop cross its timeline part under it, clear of
/// the controls ([`SectionLines`]), taking no input.
fn section_row<'a>(
    label: Element<'a, Message>,
    controls: Element<'a, Message>,
    playhead: SectionPlayhead,
) -> Element<'a, Message> {
    let content = container(
        row![label, Space::new().width(Length::Fill), controls].align_y(Vertical::Center),
    )
    .padding([0.0, SECTION_INSET])
    .width(Length::Fill)
    .height(Length::Fill)
    .align_y(Vertical::Center);
    column![
        container(Element::new(SectionLines {
            content: content.into(),
            lines: playhead,
            clear: last_control,
            tint: Tint::Clear,
        }))
        .height(Length::Fill),
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(fill(Studio::BORDER_SUBTLE)),
    ]
    .width(Length::Fill)
    .height(SECTION_ROW_HEIGHT)
    .into()
}

/// `_BackingHeader`: the section row with the Backing track ⇄ Original
/// segmented control that one-click switches which backing plays (and is
/// shown). Switching is seamless — the playhead doesn't move.
pub(super) fn backing_header<'a>(
    reference: bool,
    playhead: SectionPlayhead,
) -> Element<'a, Message> {
    let toggle = segmented(
        &[false, true].map(|original| (original, slot_label(original))),
        reference,
        Message::SetPlayReference,
    );
    section_row(
        section_label(slot_label(reference)),
        toggle.into(),
        playhead,
    )
}

/// What a new lane is found by, to scroll the list to it ([`in_view`]): the
/// take's or the bus's with this `id`.
///
/// [`in_view`]: crate::ui::core::widgets::in_view
pub(super) fn lane_id(id: &str) -> iced::widget::Id {
    format!("lane {id}").into()
}

/// `_BusesHeader`: the "FX buses" section row and "New bus".
pub(super) fn buses_header<'a>(playhead: SectionPlayhead) -> Element<'a, Message> {
    section_row(
        section_label("FX buses"),
        ghost_button("New bus", Some(glyphs::PLUS), Some(Message::NewBus)),
        playhead,
    )
}

/// A level's readout beside a header's slider: "−0.9 dB", 11 px tabular
/// `TEXT_FAINT`, right-aligned in 46 px. It can be typed over
/// (`typed_value`), as the same level's in the mixer: `set` and then `commit`.
fn level_readout<'a>(
    volume: f64,
    set: impl Fn(f64) -> Message + 'a,
    commit: Message,
    ask: Ask,
) -> Element<'a, Message> {
    use crate::ui::core::widgets::studio_controls::{fader_db, minus_sign, FADER_DB_READOUT_WIDTH};
    let reading = minus_sign(format!("{} dB", fader_db(volume)));
    let face = studio_text(reading.clone())
        .size(theme::type_scale::LABEL)
        .line_height(iced::Pixels(theme::type_scale::LINE))
        .tabular()
        .color(Studio::TEXT_FAINT)
        .width(Length::Fill)
        .align_x(Horizontal::Right)
        .wrapping(iced::widget::text::Wrapping::None);
    let set = move |level| vec![set(level), commit.clone()];
    container(typed_value(face, reading, typed_level, set, ask))
        .width(FADER_DB_READOUT_WIDTH)
        .into()
}

/// How long a drop hint's box takes to light up or go back.
pub const DROP_HINT_ANIMATION: std::time::Duration = std::time::Duration::from_millis(120);

/// The drop hint's box height.
pub const DROP_HINT_HEIGHT: f32 = 52.0;

/// The drop hint's fill at rest (none: the accent at 0 %, so the light-up
/// eases only its opacity) and while a file is over it.
pub const DROP_HINT_REST: Color = alpha(Studio::ACCENT, 0.0);
pub const DROP_HINT_LIT: Color = alpha(Studio::ACCENT, 0.06);

/// A drop hint's row: its box ([`drop_hint`]), a click on which sends
/// `browse`, inset in a row as tall as the lane it stands in for (4 px
/// taller, the switch between an empty Original and a set Accompaniment, or
/// a first take landing, moved every row below it).
fn hint_row<'a>(
    icon: Icon,
    hint: &'static str,
    highlighted: bool,
    browse: Message,
) -> Element<'a, Message> {
    let tap = button(drop_hint(icon, hint, highlighted))
        .padding(0)
        .style(bare_button)
        .ring_radius(theme::radius::WELL)
        .width(Length::Fill)
        .on_press(browse);
    let inset = (TRACK_ROW_HEIGHT - DROP_HINT_HEIGHT) / 2.0;
    container(tap)
        .padding([inset, SECTION_INSET])
        .height(TRACK_ROW_HEIGHT)
        .into()
}

/// A drop hint's `row` ([`hint_row`]) with the playhead and the loop going
/// on across it, as across the lanes, but under its box and clear of its
/// icon and line, as a section row's are of its controls: drawn over it
/// (the playhead) and over the whole row (the loop's band and edges), they
/// ran through "Drag a backing track here, or click to browse".
fn hint_lines(row: Element<'_, Message>, playhead: SectionPlayhead) -> Element<'_, Message> {
    Element::new(SectionLines {
        content: row,
        lines: playhead,
        clear: hint_line,
        tint: Tint::Under,
    })
}

/// Where a drop hint's icon and line lie in its row's layout: the row's
/// button, the button's stack, the stack's box, the box's row.
fn hint_line(row: iced::advanced::Layout<'_>) -> Option<Rectangle> {
    let button = row.children().next()?;
    let stack = button.children().next()?;
    let boxed = stack.children().next()?;
    boxed.children().next().map(|line| line.bounds())
}

/// `_DropHint`: a dashed box with an icon and a line, lit up (an accent
/// tint and outline) while a file is dragged over the area, so the drop
/// target is the box itself — not the whole background. The box's tint
/// changes over 120 ms, linear (its `AnimatedContainer`); the outline, the
/// icon and the line at once.
fn drop_hint<'a>(icon: Icon, hint: &'static str, highlighted: bool) -> Element<'a, Message> {
    let color = if highlighted {
        Studio::ACCENT_BRIGHT
    } else {
        Studio::TEXT_FAINT
    };
    let content = animated_container(
        row![
            icons::icon(icon, 14.0, color),
            Space::new().width(8),
            // Cut short rather than overflowing: at the smallest window with
            // both side panels open the centre pane is under 400 px wide.
            studio_text(hint)
                .size(theme::type_scale::BODY)
                .color(color)
                .ellipsis(1),
        ]
        .align_y(Vertical::Center),
        DROP_HINT_ANIMATION,
    )
    .width(Length::Fill)
    .height(DROP_HINT_HEIGHT)
    .align((0.0, 0.0))
    .decoration(Decoration::boxed(
        if highlighted {
            DROP_HINT_LIT
        } else {
            DROP_HINT_REST
        },
        theme::radius::WELL,
        Color::TRANSPARENT,
        0.0,
    ));
    stack![
        content,
        canvas_widget(DashedOutline {
            color: if highlighted {
                alpha(Studio::ACCENT, 0.7)
            } else {
                Studio::BORDER_STRONG
            },
        })
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(DROP_HINT_HEIGHT)
    .into()
}

/// A 1 px dashed outline (4 on, 3 off) round its box, radius 6.
struct DashedOutline {
    color: Color,
}

impl<M> canvas::Program<M> for DashedOutline {
    type State = KeyedCache<[u32; 4]>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![
            cache.draw(renderer, bounds.size(), color_key(self.color), |frame| {
                let outline = Path::rounded_rectangle(
                    Point::new(0.5, 0.5),
                    Size::new(
                        (bounds.width - 1.0).max(0.0),
                        (bounds.height - 1.0).max(0.0),
                    ),
                    theme::radius::WELL.into(),
                );
                frame.stroke(
                    &outline,
                    canvas::Stroke {
                        line_dash: canvas::LineDash {
                            segments: &[4.0, 3.0],
                            offset: 0,
                        },
                        ..canvas::Stroke::default()
                            .with_color(self.color)
                            .with_width(1.0)
                    },
                );
            }),
        ]
    }
}

/// The bus and master rows' height, their 1 px bottom line included.
pub const BUS_ROW_HEIGHT: f32 = 52.0;

/// A 52 px timeline row inset to the lanes: `header` over the header
/// column, `lane` across the timeline, a 1 px `BORDER_SUBTLE` line under
/// both.
fn timeline_row<'a>(
    header: Element<'a, Message>,
    lane: Element<'a, Message>,
) -> Element<'a, Message> {
    container(column![
        row![header, lane].height(Length::Fill),
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(fill(Studio::BORDER_SUBTLE)),
    ])
    .width(Length::Fill)
    .height(BUS_ROW_HEIGHT)
    .padding(Padding {
        left: TIMELINE_H_MARGIN,
        right: TIMELINE_H_MARGIN,
        ..Padding::ZERO
    })
    .into()
}

/// The envelope's opacity on a bus or master lane.
pub const ENVELOPE_OPACITY: f32 = 0.55;

/// A bus lane's envelope opacity, `unheard` ([`bus_unheard`]) or not: dimmed
/// by as much as a muted take's waveform is (its own opacity and its
/// clip's, `theme::clip`).
pub fn envelope_opacity(unheard: bool) -> f32 {
    if unheard {
        ENVELOPE_OPACITY * theme::clip::WAVEFORM_MUTED * theme::clip::MUTED_OPACITY
            / theme::clip::WAVEFORM
    } else {
        ENVELOPE_OPACITY
    }
}

/// Whether `bus` is unheard: muted, or silenced by a solo elsewhere (as a
/// take another lane's solo silences).
pub fn bus_unheard(bus: &FxBus, solo: &SoloResolution) -> bool {
    bus.muted || !solo.bus_in_solo(&bus.id)
}

/// The timeline area of the master or a bus lane: the bar lines, the
/// envelope in `color` (inset `inset` px top and bottom) and the playhead.
#[allow(clippy::too_many_arguments)]
fn envelope_lane<'a>(
    peaks: Arc<[f64]>,
    extent_ms: i64,
    view_start: i64,
    span: i64,
    color: Color,
    position_ms: i64,
    inset: f32,
    opacity: f32,
) -> Element<'a, Message> {
    container(stack![
        canvas_widget(TimelineGridPainter {
            timeline_duration_ms: span,
            color: Studio::GRID,
            start_ms: view_start,
        })
        .width(Length::Fill)
        .height(Length::Fill),
        container(
            timeline_envelope_painter(peaks, extent_ms, view_start, span, color)
                .opacity(opacity)
                .into_canvas()
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding::from([inset, 0.0])),
        canvas_widget(PlayheadPainter {
            position_ms,
            timeline_duration_ms: span,
            color: Studio::PLAYHEAD,
            show_head: false,
            start_ms: view_start,
        })
        .width(Length::Fill)
        .height(Length::Fill),
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .clip(true)
    .into()
}

// ------------------------------------------------------------- panning

/// The pan wrapper's memory: whether Shift is held, and the trackpad
/// gesture that started over it.
#[derive(Debug, Default)]
struct PanState {
    shift: bool,
    held: Held,
}

/// The pan for a scroll of `(x, y)` px (iced's sign: positive scrolls the
/// content right/down) with Shift `shift`, over a timeline `width` px wide
/// showing `span` ms: Flutter's scroll delta (the negation), `dx` — or `dy`
/// with Shift held — mapped to the view. `None` when there is nothing to
/// pan.
pub(super) fn wheel_pan_ms(x: f32, y: f32, shift: bool, width: f32, span: i64) -> Option<i64> {
    if width <= 0.0 {
        return None;
    }
    let delta = if shift { -y } else { -x };
    if delta == 0.0 {
        return None;
    }
    Some(round_to_i64(
        f64::from(delta) / f64::from(width) * span as f64,
    ))
}

/// Reports a press on the timeline, right of the track headers, and its
/// release wherever it is ([`Message::HoldView`]): after what was pressed has
/// had them, so a clip let go of is where it was held as the view moves on.
/// The page `holding` its view with nothing pressed here was covered while
/// the button was down (Settings opened by its keys), and this widget, new
/// since, never had the release: it lets go at once. It stayed held for good.
fn holds_view(content: Element<'_, Message>, holding: bool) -> Element<'_, Message> {
    Wrap::<Message, bool>::new(
        content,
        Box::new(move |held, event, bounds, cursor, shell| {
            let now = match event {
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => cursor
                    .position_over(bounds)
                    .is_some_and(|p| p.x >= bounds.x + TRACK_HEADER_W + TIMELINE_H_MARGIN),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => false,
                _ => *held,
            };
            if std::mem::replace(held, now) != now || holding && !now {
                shell.publish(Message::HoldView(now));
            }
        }),
    )
    .into()
}

/// The `Listener` over the lane list: pans the viewport by a two-finger
/// swipe's horizontal pan (`onPointerPanZoomUpdate`, a trackpad's
/// pan-zoom gesture that started over it; not its momentum, which
/// reached no widget) or a scroll signal's horizontal delta, the vertical
/// one with Shift (`onPointerSignal`); the vertical scroll goes on to the
/// list as well. Not a scroll a lane's own content took (`taken`, set by
/// [`wheel_taken`] around the lanes): a sideways swipe over a lane's tab
/// strip scrolled the strip and panned the timeline too. The list's own
/// vertical scroll is no such take: it scrolls on a diagonal swipe while
/// the timeline pans.
fn pan_area(
    content: Element<'_, Message>,
    span: i64,
    taken: Rc<Cell<bool>>,
) -> Element<'_, Message> {
    Wrap::<Message, PanState>::new(
        zoom_wheel(content, Rc::clone(&taken)),
        Box::new(move |state, event, bounds, cursor, shell| match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.shift = modifiers.shift();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                // The timeline area starts after the fixed track-header
                // column and the insets.
                let width = bounds.width - TRACK_HEADER_W - 2.0 * TIMELINE_H_MARGIN;
                let over = cursor.position_over(bounds).is_some();
                let used = taken.replace(false);
                let ms = match pan_zoom::current() {
                    _ if used => None,
                    Scroll::Signal if over => {
                        let (x, y) = match *delta {
                            mouse::ScrollDelta::Lines { x, y } => (x * LINE_PX, y * LINE_PX),
                            mouse::ScrollDelta::Pixels { x, y } => (x, y),
                        };
                        // macOS turns a wheel sideways under Shift; Flutter's
                        // embedder turned it back.
                        let (x, y) = if cfg!(target_os = "macos") && state.shift {
                            (y, x)
                        } else {
                            (x, y)
                        };
                        wheel_pan_ms(x, y, state.shift, width, span)
                    }
                    Scroll::Start { gesture, .. } if over => {
                        state.held.take(gesture);
                        None
                    }
                    Scroll::Update { gesture, delta, .. } if state.held.holds(gesture) => {
                        wheel_pan_ms(delta.x, delta.y, false, width, span)
                    }
                    _ => None,
                };
                if let Some(ms) = ms {
                    shell.publish(Message::PanView(ms));
                }
            }
            _ => {}
        }),
    )
    .into()
}

/// The zoom wheel's memory: whether Cmd (Ctrl off macOS) is held, and the
/// pan-zoom gesture that started over the lanes with the scale its pinch
/// last zoomed them to.
#[derive(Debug, Default)]
struct ZoomState {
    command: bool,
    held: Held,
    scale: f64,
}

/// The zoom for a pinch's update from `from` to `to` (each its gesture's
/// scale since its start, `PointerPanZoomUpdateEvent.scale`): a factor on
/// the visible span, the ratio of the two (what Flutter's `InteractiveViewer`
/// zoomed each update by within its range, `desiredScale / scale`), so
/// fingers moving apart (a scale growing) narrow the span and zoom in. Each
/// update zooms from where the last left the view, clamped to the zoom's
/// range as it goes ([`Message::ZoomView`]): a pinch turned back at the
/// zoom's end zooms back at once. `None` for no change (a scroll's update in
/// the gesture carries the scale as it was) or no number.
pub(super) fn pinch_zoom_factor(from: f64, to: f64) -> Option<f64> {
    let factor = from / to;
    (factor.is_finite() && factor > 0.0 && factor != 1.0).then_some(factor)
}

/// The zoom for a scroll of `y` px under Cmd (iced's sign: positive scrolls
/// up): a factor on the visible span, the zoom-in button's a line up and
/// the zoom-out button's a line down. `None` for no vertical scroll.
pub(super) fn wheel_zoom_factor(y: f32) -> Option<f64> {
    (y != 0.0).then(|| ZOOM_IN_FACTOR.powf(f64::from(y / LINE_PX)))
}

/// Where across the timeline part of the lane list `bounds` the window x
/// `x` is: 0 at its left edge, 1 at its right.
pub(super) fn timeline_anchor(x: f32, bounds: Rectangle) -> f64 {
    let left = bounds.x + TRACK_HEADER_W + TIMELINE_H_MARGIN;
    let width = bounds.width - TRACK_HEADER_W - 2.0 * TIMELINE_H_MARGIN;
    if width <= 0.0 {
        return 0.0;
    }
    f64::from(((x - left) / width).clamp(0.0, 1.0))
}

/// `content` (the lane list) zoomed by Cmd+wheel (Ctrl+wheel off macOS),
/// a mouse's or a trackpad's, or by a trackpad's pinch, anchored at the
/// time under the pointer ([`Message::ZoomView`]): neither the wheel over
/// the zoom slider nor Ctrl+wheel over the arrange zoomed, nor a pinch. Taken
/// before the list sees it, so the list does not scroll too, and noted in
/// `taken` so the [`pan_area`] does not pan on it. A pinch zooms by its
/// scale ([`pinch_zoom_factor`]) in a gesture that started over the lanes,
/// as Flutter routed a gesture to what its start hit; a two-finger scroll
/// in the same gesture still pans and scrolls by its own moves. A wheel
/// without the modifier passes on (Shift+wheel and a sideways one still
/// pan).
fn zoom_wheel(content: Element<'_, Message>, taken: Rc<Cell<bool>>) -> Element<'_, Message> {
    Wrap::<Message, ZoomState>::new(
        content,
        Box::new(move |state, event, bounds, cursor, shell| match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.command = modifiers.command();
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                match pan_zoom::current() {
                    Scroll::Start { gesture, .. } if cursor.position_over(bounds).is_some() => {
                        state.held.take(gesture);
                        state.scale = 1.0;
                    }
                    Scroll::Update { gesture, .. } if state.held.holds(gesture) => {
                        let scale = pan_zoom::scale();
                        if let Some(factor) = pinch_zoom_factor(state.scale, scale) {
                            state.scale = scale;
                            let anchor = cursor
                                .position()
                                .map_or(0.5, |at| timeline_anchor(at.x, bounds));
                            shell.capture_event();
                            taken.set(true);
                            shell.publish(Message::ZoomView { factor, anchor });
                            return;
                        }
                    }
                    _ => {}
                }
                if !state.command {
                    return;
                }
                let Some(at) = cursor.position_over(bounds) else {
                    return;
                };
                let y = match *delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * LINE_PX,
                    mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                shell.capture_event();
                taken.set(true);
                if let Some(factor) = wheel_zoom_factor(y) {
                    shell.publish(Message::ZoomView {
                        factor,
                        anchor: timeline_anchor(at.x, bounds),
                    });
                }
            }
            _ => {}
        }),
    )
    .first()
    .into()
}

/// `lanes`, noting in `taken` whether they took the scroll they were just
/// handed (a lane's tab strip scrolling sideways), for the [`pan_area`]
/// around the list to leave it be. Inside the list's scroll view, so the
/// list's own scroll, which comes after, is not counted.
fn wheel_taken(lanes: Element<'_, Message>, taken: Rc<Cell<bool>>) -> Element<'_, Message> {
    Wrap::<Message, ()>::new(
        lanes,
        Box::new(move |_, event, _, _, shell| {
            if let Event::Mouse(mouse::Event::WheelScrolled { .. }) = event {
                taken.set(shell.is_event_captured());
            }
        }),
    )
    .into()
}

// ------------------------------------------------------------ painters

/// The loop's marks across a timeline part `w` wide, showing `span_ms`
/// from `view_start_ms`: its band's `(left, right)` (clamped to the part)
/// and the x of each of its edges in the view, from the part's left.
fn loop_marks(
    (start_ms, end_ms): (i64, i64),
    view_start_ms: i64,
    span_ms: i64,
    w: f64,
) -> Option<((f64, f64), Vec<f32>)> {
    if w <= 0.0 || span_ms <= 0 {
        return None;
    }
    let x = |at: i64| ((at - view_start_ms) as f64 / span_ms as f64 * w).clamp(0.0, w);
    let (left, right) = (x(start_ms), x(end_ms));
    if right <= left {
        return None;
    }
    let edges = [(left, start_ms), (right, end_ms)]
        .into_iter()
        .filter(|&(_, at)| at >= view_start_ms && at <= view_start_ms + span_ms)
        .map(|(edge, _)| (edge as f32).min(w as f32 - 0.5))
        .collect();
    Some(((left, right), edges))
}

/// The loop band's tint and its edges' colour.
const LOOP_TINT: f32 = 0.05;
const LOOP_EDGE_ALPHA: f32 = 0.35;

/// `row` with the loop band over its timeline part (nothing while not
/// looping, and always the same widget, so the row keeps its state as Loop
/// is turned on and off), clamped to the timeline viewport: a loop that
/// starts before the visible window must not paint over the track-header
/// column, nor overshoot past the right edge. Each row draws its own, as it
/// draws its playhead: drawn across the whole arrange over the rows, its
/// edges ran through the section rows' controls. Its edges break around
/// the row's text ([`RowBand`]), as a section row's lines do around its
/// controls: they ran through a folded-out take's lane tabs ("Tec|hniques")
/// and through "No audio in this take yet.".
pub(super) fn banded<'a>(
    row: Element<'a, Message>,
    lines: SectionPlayhead,
) -> Element<'a, Message> {
    Element::new(RowBand {
        content: row,
        range: lines.loop_range,
        view_start_ms: lines.view_start_ms,
        span_ms: lines.span_ms,
    })
}

/// See [`banded`].
struct RowBand<'a> {
    content: Element<'a, Message>,
    /// The loop's start and end while looping; nothing is drawn otherwise.
    range: Option<(i64, i64)>,
    view_start_ms: i64,
    span_ms: i64,
}

/// The boxes of the texts a row shows (from its top-left), which its loop
/// edges break around: where they are drawn, a text in a scroll view (a
/// take's lane tabs, scrolled sideways) moved by its scroll and cut to the
/// view. Each operation reports a text where it lies unscrolled.
#[derive(Default)]
struct RowTexts {
    boxes: Vec<Rectangle>,
    /// The faces of the row's lane tabs (the texts in its scroll view,
    /// grown to a lane tab's face), which the loop's tint keeps off: drawn
    /// over them, its edge split a tab in two.
    controls: Vec<Rectangle>,
    /// Whether the row holds a scroll view: its texts move without a new
    /// layout, so the row reads them again as it handles each event.
    scrolls: bool,
    /// The scroll view just reported, as `(bounds, translation)`, for the
    /// traversal of its content that follows.
    entering: Option<(Rectangle, iced::Vector)>,
    /// Inside a scroll view: where it shows its content (empty when it is
    /// out of its own view's sight) and how far its content is moved, all
    /// the scroll views it is in counted.
    within: Option<(Rectangle, iced::Vector)>,
}

impl RowTexts {
    /// Where a box laid out at `bounds` is drawn, inside the scroll views
    /// being traversed; nothing when they show none of it.
    fn shown(&self, bounds: Rectangle) -> Option<Rectangle> {
        match self.within {
            Some((view, moved)) => (bounds - moved).intersection(&view),
            None => Some(bounds).filter(|b| b.width > 0.0 && b.height > 0.0),
        }
    }
}

impl iced::advanced::widget::Operation for RowTexts {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation)) {
        let Some((bounds, translation)) = self.entering.take() else {
            operate(self);
            return;
        };
        let outer = self.within;
        let view = self.shown(bounds).unwrap_or_default();
        let moved = outer.map_or(iced::Vector::ZERO, |(_, moved)| moved) + translation;
        self.within = Some((view, moved));
        operate(self);
        self.within = outer;
    }

    fn container(&mut self, _: Option<&iced::advanced::widget::Id>, _: Rectangle) {
        // A scroll view that did not go on into its content.
        self.entering = None;
    }

    fn scrollable(
        &mut self,
        _: Option<&iced::advanced::widget::Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: iced::Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        self.scrolls = true;
        self.entering = Some((bounds, translation));
    }

    fn text(&mut self, _: Option<&iced::advanced::widget::Id>, bounds: Rectangle, _: &str) {
        self.entering = None;
        if let Some(shown) = self.shown(bounds) {
            self.boxes.push(shown);
        }
        // A text in the row's scroll view is a lane tab's label: its face
        // is the tab's padding either side and its height, centred on it.
        if self.within.is_some() {
            let face = Rectangle::new(
                Point::new(
                    bounds.x - LANE_TAB_PADDING,
                    bounds.center_y() - crate::ui::core::theme::height::MINI / 2.0,
                ),
                Size::new(
                    bounds.width + 2.0 * LANE_TAB_PADDING,
                    crate::ui::core::theme::height::MINI,
                ),
            );
            if let Some(shown) = self.shown(face) {
                self.controls.push(shown);
            }
        }
    }
}

/// A lane tab's padding either side of its label (`TabSize::Lane`).
const LANE_TAB_PADDING: f32 = 8.0;

/// `band` less the `holes`, as the rectangles that cover the rest of it.
pub(super) fn band_pieces(band: Rectangle, holes: &[Rectangle]) -> Vec<Rectangle> {
    let holes: Vec<Rectangle> = holes.iter().filter_map(|h| h.intersection(&band)).collect();
    let mut ys = vec![band.y, band.y + band.height];
    for h in &holes {
        ys.extend([h.y, h.y + h.height]);
    }
    ys.sort_by(f32::total_cmp);
    ys.dedup();
    let mut pieces = Vec::new();
    for pair in ys.windows(2) {
        let (top, bottom) = (pair[0], pair[1]);
        let middle = (top + bottom) / 2.0;
        let mut cuts: Vec<(f32, f32)> = holes
            .iter()
            .filter(|h| h.y <= middle && middle < h.y + h.height)
            .map(|h| (h.x, h.x + h.width))
            .collect();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut x = band.x;
        for (from, to) in cuts {
            if from > x {
                pieces.push(Rectangle::new(
                    Point::new(x, top),
                    Size::new(from - x, bottom - top),
                ));
            }
            x = x.max(to);
        }
        let end = band.x + band.width;
        if x < end {
            pieces.push(Rectangle::new(
                Point::new(x, top),
                Size::new(end - x, bottom - top),
            ));
        }
    }
    pieces
}

/// A section row's content with the playhead and the loop (its tint and
/// edges) across its timeline part, under the content and clear of its
/// controls (the last of its row): drawn over them, the lines ran through
/// "Backing track | Original", "New take" and the interpretation pop-up.
struct SectionLines<'a> {
    content: Element<'a, Message>,
    lines: SectionPlayhead,
    /// Where in the content's layout the box the lines stay clear of is
    /// ([`last_control`], [`hint_line`]).
    clear: fn(iced::advanced::Layout<'_>) -> Option<Rectangle>,
    /// Whether the loop's tint keeps clear of that box too.
    tint: Tint,
}

/// Where the loop's tint goes on a row whose lines keep clear of a box
/// ([`section_marks`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tint {
    /// Clear of it, as the lines are: a section row's controls, through a
    /// ghost button of which ("New bus") it showed.
    Clear,
    /// Under it, evenly: a drop hint's line, on the hint's own box. Kept
    /// off it there, it left an untinted dark box round "Drag a backing
    /// track here, or click to browse" in the loop's band.
    Under,
}

/// A section row's controls: the last of its content's row, if any.
fn last_control(content: iced::advanced::Layout<'_>) -> Option<Rectangle> {
    content
        .children()
        .next()
        .and_then(|row| row.children().last())
        .map(|c| c.bounds())
        .filter(|c| c.width > 0.0)
}

/// How far either side of a section row's controls its lines stop.
const LINES_CLEARANCE: f32 = 4.0;

/// What a section row draws under its content, in its timeline `part`: the
/// loop's tint, then its edges and the playhead, each a 1 px line down the
/// row, but none through the `controls`' box (nor [`LINES_CLEARANCE`] round
/// it), the tint too as `tint` says. Under a control with no fill of its own
/// (a ghost button: "New bus"), the tint showed through it, its edge
/// splitting the button in two. Only round the box: over and under a drop
/// hint's line they go on, as round a lane's texts. Stopped for the whole
/// row there, the playhead went through one empty zone and was hidden by the
/// next, whose longer line it was in.
pub(super) fn section_marks(
    lines: SectionPlayhead,
    part: Rectangle,
    controls: Option<Rectangle>,
    tint: Tint,
) -> Vec<(Rectangle, Color)> {
    let (x0, w) = (part.x, f64::from(part.width));
    let strip = |x: f32, width: f32, color: Color| {
        let bounds = Rectangle::new(Point::new(x, part.y), Size::new(width, part.height));
        (bounds, color)
    };
    let in_row = controls.map(|c| c - iced::Vector::new(0.0, part.y));
    let line = |x: f32, color: Color| {
        line_runs(x, part.height, in_row.as_slice(), LINES_CLEARANCE)
            .into_iter()
            .map(move |(top, bottom)| {
                let at = Point::new(x - 0.5, part.y + top);
                (Rectangle::new(at, Size::new(1.0, bottom - top)), color)
            })
    };
    let mut marks = Vec::new();
    if let Some(((left, right), edges)) = lines
        .loop_range
        .and_then(|range| loop_marks(range, lines.view_start_ms, lines.span_ms, w))
    {
        let clear_of = controls.filter(|_| tint == Tint::Clear);
        let tint = alpha(Studio::ACCENT, LOOP_TINT);
        let (left, right) = (x0 + left as f32, x0 + right as f32);
        match clear_of.map(|c| (c.x - LINES_CLEARANCE, c.x + c.width + LINES_CLEARANCE)) {
            Some((from, to)) if from < right && to > left => {
                if from > left {
                    marks.push(strip(left, from - left, tint));
                }
                if to < right {
                    marks.push(strip(to, right - to, tint));
                }
            }
            _ => marks.push(strip(left, right - left, tint)),
        }
        for edge in edges {
            let color = alpha(Studio::ACCENT_BRIGHT, LOOP_EDGE_ALPHA);
            marks.extend(line(crisp(x0 + edge), color));
        }
    }
    if let Some(px) = playhead_x(lines.position_ms, lines.view_start_ms, lines.span_ms, w) {
        marks.extend(line(crisp(x0 + px as f32), Studio::PLAYHEAD));
    }
    marks
}

impl iced::advanced::Widget<Message, Theme, Renderer> for SectionLines<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let b = layout.bounds();
        let part = Rectangle {
            x: b.x + TIMELINE_H_MARGIN + TRACK_HEADER_W,
            width: b.width - TRACK_HEADER_W - 2.0 * TIMELINE_H_MARGIN,
            ..b
        };
        let controls = (self.clear)(layout);
        for (bounds, color) in section_marks(self.lines, part, controls, self.tint) {
            renderer.fill_quad(
                iced::advanced::renderer::Quad {
                    bounds,
                    ..iced::advanced::renderer::Quad::default()
                },
                color,
            );
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &Event,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl iced::advanced::Widget<Message, Theme, Renderer> for RowBand<'_> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<RowTexts>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(RowTexts::default())
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        let node = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        self.read_texts(tree, iced::advanced::Layout::new(&node), renderer);
        node
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let b = layout.bounds();
        let w = f64::from(b.width - TRACK_HEADER_W - 2.0 * TIMELINE_H_MARGIN);
        let Some(((left, right), edges)) = self
            .range
            .and_then(|range| loop_marks(range, self.view_start_ms, self.span_ms, w))
        else {
            return;
        };
        let Some(shown) = b.intersection(viewport) else {
            return;
        };
        let row_texts = tree.state.downcast_ref::<RowTexts>();
        let texts = &row_texts.boxes;
        let origin = b.position() - Point::ORIGIN;
        let controls: Vec<Rectangle> = row_texts.controls.iter().map(|c| *c + origin).collect();
        let x0 = TIMELINE_H_MARGIN + TRACK_HEADER_W;
        // In a layer of its own over the row, as the row's `stack![row,
        // canvas]` drew it: drawn into the row's layer after the row, it went
        // under all the row draws in layers of its own (each clip, the
        // spectrogram, the marker chips, the playhead) and, within the
        // layer, under its meshes and text (the grid, the pitch curves), so
        // the tint and the edges showed only between a take's clips.
        renderer.with_layer(shown, |renderer| {
            let mut fill = |bounds: Rectangle, color: Color| {
                renderer.fill_quad(
                    iced::advanced::renderer::Quad {
                        bounds,
                        ..iced::advanced::renderer::Quad::default()
                    },
                    color,
                );
            };
            // Never over a lane tab (a button): see `RowTexts::controls`.
            let band = Rectangle::new(
                Point::new(b.x + x0 + left as f32, b.y),
                Size::new((right - left) as f32, b.height),
            );
            for piece in band_pieces(band, &controls) {
                fill(piece, alpha(Studio::ACCENT, LOOP_TINT));
            }
            // Its edges, faint, where they are in the view.
            for edge in edges {
                let x = crisp(x0 + edge);
                for (top, bottom) in line_runs(x, b.height, texts, LINES_CLEARANCE) {
                    fill(
                        Rectangle::new(
                            Point::new(b.x + x - 0.5, b.y + top),
                            Size::new(1.0, bottom - top),
                        ),
                        alpha(Studio::ACCENT_BRIGHT, LOOP_EDGE_ALPHA),
                    );
                }
            }
        });
    }

    fn operate(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &Event,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        // A scroll view in the row may have scrolled (a wheel, a swipe, a
        // fling's frame), which lays nothing out again: its texts are read
        // where it moved them, or the edges broke where a lane tab was
        // before the tabs scrolled, and ran through it where it is.
        if tree.state.downcast_ref::<RowTexts>().scrolls {
            self.read_texts(tree, layout, renderer);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl RowBand<'_> {
    /// Reads where the row's texts are drawn ([`RowTexts`]), from the
    /// row's top-left, while looping; none otherwise.
    fn read_texts(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        renderer: &Renderer,
    ) {
        let mut texts = RowTexts::default();
        if self.range.is_some() {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                &mut texts,
            );
            let origin = layout.position() - Point::ORIGIN;
            for text in texts.boxes.iter_mut().chain(texts.controls.iter_mut()) {
                *text = *text - origin;
            }
        }
        *tree.state.downcast_mut::<RowTexts>() = texts;
    }
}

/// The scrollbar's groove inset (horizontal, vertical): a 4 px thumb in the
/// 10 px strip.
const GROOVE_INSET: (f32, f32) = (4.0, 3.0);

/// The scrollbar thumb (`DESIGN.md`: thin, neutral), and under the pointer
/// or dragged.
pub const SCROLL_THUMB: Color = Color::from_rgb8(0x3A, 0x3A, 0x43);
pub const SCROLL_THUMB_HOT: Color = Color::from_rgb8(0x4A, 0x4A, 0x54);

/// The timeline scrollbar's groove and thumb, and the thumb's drag.
#[derive(Debug, Clone, Copy)]
struct Scrollbar {
    start_ms: i64,
    span_ms: i64,
    extent_ms: i64,
}

/// The thumb's pointer state.
#[derive(Debug, Default)]
struct ThumbDrag {
    press: Option<ThumbPress>,
}

/// A press on the thumb in flight.
#[derive(Debug)]
struct ThumbPress {
    /// Where it went down, and the view's start then.
    down: f32,
    from_ms: i64,
    /// The start the drag has taken the view to.
    at_ms: i64,
    dragging: bool,
}

impl Scrollbar {
    /// The thumb's box in `bounds`' own coordinates.
    fn thumb(&self, bounds: Rectangle) -> (Rectangle, f64) {
        let groove = Rectangle::new(
            Point::new(GROOVE_INSET.0, GROOVE_INSET.1),
            Size::new(
                (bounds.width - 2.0 * GROOVE_INSET.0).max(0.0),
                (bounds.height - 2.0 * GROOVE_INSET.1).max(0.0),
            ),
        );
        let t = timeline_scroll_thumb(
            self.start_ms,
            self.span_ms,
            self.extent_ms,
            f64::from(groove.width),
        );
        (
            Rectangle::new(
                Point::new(groove.x + t.left as f32, groove.y),
                Size::new(t.width as f32, groove.height),
            ),
            t.ms_per_px,
        )
    }
}

impl canvas::Program<Message> for Scrollbar {
    type State = Drawn<ThumbDrag, (Rectangle, bool)>;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_in(bounds)?;
                let (thumb, _) = self.thumb(bounds);
                if !thumb.contains(p) {
                    return None;
                }
                state.press = Some(ThumbPress {
                    down: p.x,
                    from_ms: self.start_ms,
                    at_ms: self.start_ms,
                    dragging: false,
                });
                Some(canvas::Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let press = state.press.as_mut()?;
                let dx = pointer(cursor)?.x - bounds.x - press.down;
                press.dragging |= dx.abs() > DRAG_SLOP;
                if !press.dragging {
                    return None;
                }
                // The thumb keeps the pointer where it was pressed on it:
                // by the whole travel since, the first movement and what
                // went past the groove's end included. Move by move, the
                // first swallowed, a quick drag left the thumb short, and
                // one past the end and back out of the pointer's reach.
                let (_, ms_per_px) = self.thumb(bounds);
                let to_ms = clamp_i64(
                    press.from_ms + round_to_i64(f64::from(dx) * ms_per_px),
                    0,
                    (self.extent_ms - self.span_ms).max(0),
                );
                let by = to_ms - press.at_ms;
                press.at_ms = to_ms;
                (by != 0).then(|| canvas::Action::publish(Message::PanView(by)))
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.press.take()?;
                None
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let (thumb, _) = self.thumb(bounds);
        let hot = state.press.is_some()
            || cursor
                .position_in(bounds)
                .is_some_and(|p| thumb.contains(p));
        vec![state
            .cache
            .draw(renderer, bounds.size(), (thumb, hot), |frame| {
                frame.fill(
                    &Path::rounded_rectangle(
                        thumb.position(),
                        thumb.size(),
                        (thumb.height / 2.0).into(),
                    ),
                    if hot { SCROLL_THUMB_HOT } else { SCROLL_THUMB },
                );
            })]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let (thumb, _) = self.thumb(bounds);
        if state.press.is_some()
            || cursor
                .position_in(bounds)
                .is_some_and(|p| thumb.contains(p))
        {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::None
        }
    }
}

/// The separation's progress bar: a `CONTROL_ACTIVE` track, the done part
/// `ACCENT` (the page's one primary emphasis while it runs), its ends
/// round.
struct ProgressBar {
    value: f32,
}

impl<M> canvas::Program<M> for ProgressBar {
    type State = KeyedCache<f32>;

    fn draw(
        &self,
        cache: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        vec![cache.draw(renderer, bounds.size(), self.value, |frame| {
            let r = bounds.height / 2.0;
            frame.fill(
                &Path::rounded_rectangle(Point::ORIGIN, bounds.size(), r.into()),
                Studio::CONTROL_ACTIVE,
            );
            let w = self.value * bounds.width;
            if w > 0.0 {
                frame.fill(
                    &Path::rounded_rectangle(
                        Point::ORIGIN,
                        Size::new(w, bounds.height),
                        r.min(w / 2.0).into(),
                    ),
                    Studio::ACCENT,
                );
            }
        })]
    }
}

/// What tells each interpretation of `practice` apart in the menu from
/// another of its name ([`told_apart`]), in their order: its takes, counted,
/// and when it was made ("2 takes · Today, 2:03 PM", or "14:03" where the
/// system has `hours24`), then its place among them where those are the
/// same (two empty ones made within a minute). The one on screen counts
/// the takes shown under it, those whose own interpretation is gone too
/// ([`SongPractice::lists_take`]): they were counted under none.
pub(super) fn interpretation_subtitles(
    practice: &SongPractice,
    now: &DateTime,
    hours24: bool,
) -> Vec<Option<String>> {
    let versions = &practice.versions;
    let active = practice.active_version().map(|v| v.id.as_str());
    let names: Vec<&str> = versions.iter().map(|v| v.name.as_str()).collect();
    told_apart(&names, |i| {
        let version = &versions[i];
        let on_screen = active == Some(version.id.as_str());
        let takes = practice
            .vocal_tracks
            .iter()
            .filter(|t| {
                if on_screen {
                    practice.lists_take(t)
                } else {
                    t.version_id.as_deref() == Some(version.id.as_str())
                }
            })
            .count();
        let takes = match takes {
            0 => "No takes".to_string(),
            n => count_of(n, "take", "takes"),
        };
        let made = relative_time(&version.created_at, now, hours24);
        format!("{takes} \u{b7} {made}")
    })
}

/// The start of a note's text for a menu row: its first words, up to six
/// and 32 characters as a reader counts them (graphemes), then an ellipsis
/// where it goes on. A Japanese or Chinese note is one word, and was cut
/// inside an emoji or between a letter and its mark.
pub(super) fn first_words(text: &str) -> String {
    const WORDS: usize = 6;
    const CHARS: usize = 32;
    let whole = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for word in whole.split(' ').take(WORDS) {
        let next = if out.is_empty() {
            word.to_string()
        } else {
            format!("{out} {word}")
        };
        if next.graphemes(true).count() > CHARS {
            break;
        }
        out = next;
    }
    if out.is_empty() {
        // One word longer than the room: its start.
        out = whole.graphemes(true).take(CHARS).collect();
    }
    if out.len() < whole.len() {
        out.push('\u{2026}');
    }
    out
}

#[cfg(test)]
mod animations {
    use iced::time::Instant;

    use super::*;
    use crate::ui::core::motion::Lerp;
    use crate::ui::core::widgets::animated::testing::{near, over, Frames, BACKGROUND, MS};

    #[test]
    fn a_drop_hint_lights_up_over_120_ms() {
        let view = |lit| drop_hint(Icon::Music, "Drop a song", lit);
        let mut window = Frames::new(Size::new(300.0, 64.0));
        // Inside the border, clear of the icon and the line.
        let fill = Point::new(5.0, 32.0);
        let (rest, glow) = (DROP_HINT_REST, DROP_HINT_LIT);
        let shows = |w: &Frames, c: Color| near(w.pixel(fill), over(c, BACKGROUND));
        let t0 = Instant::now();
        window.frame(view(false), &[], t0);
        assert!(shows(&window, rest));
        assert!(window.frame(view(true), &[], t0));
        assert!(shows(&window, rest), "start");
        window.frame(view(true), &[], t0 + 60 * MS);
        assert!(shows(&window, rest.lerp(glow, 0.5)), "middle");
        assert!(!window.frame(view(true), &[], t0 + 120 * MS));
        assert!(shows(&window, glow), "end");
    }

    #[test]
    fn the_separation_bar_eases_its_fill_out_over_280_ms() {
        let mut window = Frames::new(Size::new(200.0, 4.0));
        let filled =
            |w: &Frames, x: f32| !near(w.pixel(Point::new(x, 2.0)), Studio::CONTROL_ACTIVE);
        let t0 = Instant::now();
        window.frame(separation_fill(0.0), &[], t0);
        assert!(!filled(&window, 4.0), "empty");
        assert!(window.frame(separation_fill(1.0), &[], t0));
        assert!(!filled(&window, 100.0), "start");
        window.frame(separation_fill(1.0), &[], t0 + 140 * MS);
        // Eased out, the fill is past halfway (68 %; linear would be 50 %).
        assert!(filled(&window, 130.0) && !filled(&window, 145.0), "middle");
        assert!(!window.frame(separation_fill(1.0), &[], t0 + 280 * MS));
        assert!(filled(&window, 195.0), "end");
    }

    /// The separation overlay comes up under the click that confirmed the
    /// job (its dialog's button, where the overlay's Cancel sits): it
    /// settles there as a dialog does, so that click's second press does
    /// not cancel the job it has just started, and asks for the frames that
    /// put it on screen and for those at which it has settled.
    #[test]
    fn the_separation_overlay_takes_no_click_where_the_job_was_confirmed_while_it_settles() {
        use crate::ui::core::widgets::animated::testing::redraw;
        use crate::ui::core::widgets::confirm_dialog::{self, testing};
        use iced::window::RedrawRequest;
        let settle = confirm_dialog::settle();
        let t0 = Instant::now();
        let view = || separation_overlay(Some(0.4), true);
        let cancel = iced_test::simulator(view())
            .find("Cancel")
            .expect("Cancel")
            .bounds()
            .center();
        let next = std::time::Duration::from_millis(16);
        testing::opened_by_a_click(cancel, t0);
        let mut frames = testing::first_frames(t0).to_vec();
        frames.extend([t0 + settle, t0 + settle + next]);
        assert_eq!(
            testing::frames_ask(view(), &frames),
            [
                RedrawRequest::NextFrame,
                RedrawRequest::NextFrame,
                RedrawRequest::NextFrame,
                RedrawRequest::At(t0 + settle),
                RedrawRequest::NextFrame,
                RedrawRequest::Wait,
            ]
        );
        let cancels = |then: &[Instant]| {
            let mut ui = iced_test::simulator(view());
            ui.point_at(cancel);
            let _ = ui.simulate(testing::shown(t0));
            let _ = ui.simulate(then.iter().map(|&at| redraw(at)));
            let _ = ui.simulate(iced_test::simulator::click());
            ui.into_messages()
                .filter(|m| matches!(m, Message::CancelSeparation))
                .count()
        };
        assert_eq!(cancels(&[]), 0, "settling");
        assert_eq!(cancels(&[t0 + settle]), 0, "at its end");
        assert_eq!(cancels(&[t0 + settle, t0 + settle + next]), 1, "settled");
    }

    // The lane list's `Listener`: `onPointerPanZoomUpdate`'s `panDelta.dx`
    // and `onPointerSignal`'s scroll delta pan the view; the momentum
    // after a swipe reaches no `Listener`.
    #[test]
    fn a_two_finger_swipe_pans_the_timeline_by_its_pan_and_its_momentum_not() {
        use crate::ui::core::widgets::pan_zoom::testing::Trackpad;
        use iced_winit::gesture::Phase;

        // 600 px of timeline (the header column and insets aside) over a
        // minute: a pixel is 100 ms.
        let width = 600.0 + TRACK_HEADER_W + 2.0 * TIMELINE_H_MARGIN;
        let view = || {
            pan_area(
                Space::new().width(Length::Fill).height(Length::Fill).into(),
                60_000,
                Rc::new(Cell::new(false)),
            )
        };
        let mut window = Frames::new(Size::new(width, 100.0));
        window.point_at(Point::new(400.0, 50.0));
        let t0 = Instant::now();
        let mut pad = Trackpad::new();
        let swipe = [
            pad.began(t0),
            pad.changed(-6.0, 2.0, t0),
            pad.changed(-4.0, 0.0, t0),
            pad.ended(t0),
            pad.momentum(Phase::Began, -30.0, 0.0, t0),
            pad.momentum(Phase::Changed, -20.0, 0.0, t0),
        ];
        let pans = |messages: Vec<Message>| -> Vec<i64> {
            messages
                .into_iter()
                .map(|m| match m {
                    Message::PanView(ms) => ms,
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        let (_, panned) = window.frame_sent(view(), &swipe, t0);
        assert_eq!(pans(panned), [600, 400], "the pans' -dx, not the momentum");
        // A wheel's sideways scroll signal: its delta.
        let (_, panned) = window.frame_sent(view(), &[pad.pixels(-3.0, 0.0, t0)], t0 + MS);
        assert_eq!(pans(panned), [300]);
        // A swipe that started off it pans nothing.
        window.point_at(Point::new(-10.0, 50.0));
        window.frame_sent(view(), &[pad.began(t0)], t0 + 2 * MS);
        window.point_at(Point::new(400.0, 50.0));
        let (_, panned) = window.frame_sent(view(), &[pad.changed(-6.0, 0.0, t0)], t0 + 3 * MS);
        assert!(panned.is_empty(), "{panned:?}");
    }

    // The first movement of a drag of the timeline's scroll bar was thrown
    // away, all of a quick one's; past the groove's end and back, the thumb
    // was no longer under the pointer either. It ends where the pointer does.
    #[test]
    fn the_timelines_scroll_bar_keeps_its_thumb_under_the_pointer() {
        use crate::ui::core::widgets::gesture::testing::assert_same_when_scrolled;
        use crate::ui::song_practice_detail::widgets::live_ui::{self, LiveUi};

        // A quarter of a minute in view, from 15 s on.
        let bar = Scrollbar {
            start_ms: 15_000,
            span_ms: 15_000,
            extent_ms: 60_000,
        };
        let size = Size::new(400.0 + 2.0 * GROOVE_INSET.0, SCROLLBAR_HEIGHT);
        let (thumb, ms_per_px) = bar.thumb(Rectangle::with_size(size));
        let at = thumb.center();
        let view = || -> Element<'_, Message> {
            canvas_widget(bar)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };
        // In a view scrolled both ways, as at rest.
        assert_same_when_scrolled(size, &[at], view);
        let panned = |dxs: &[f32]| -> i64 {
            let moves = dxs.iter().map(|dx| live_ui::move_to(at.x + dx, at.y));
            let events = [live_ui::move_to(at.x, at.y), live_ui::press()]
                .into_iter()
                .chain(moves)
                .chain([live_ui::release()]);
            let sent = LiveUi::new(size).run(view(), events);
            sent.iter()
                .map(|m| match m {
                    Message::PanView(ms) => *ms,
                    other => panic!("{other:?}"),
                })
                .sum()
        };
        let by = |dx: f64| round_to_i64(dx * ms_per_px);
        assert_eq!(panned(&[40.0]), by(40.0), "in one move");
        assert_eq!(panned(&[1.0, 40.0]), by(40.0));
        assert_eq!(panned(&[3.0, -3.0]), 0, "a click that wobbles");
        assert_eq!(panned(&[10.0, 25.0, 40.0]), by(40.0));
        assert_eq!(panned(&[900.0]), 30_000, "to the end");
        assert_eq!(panned(&[900.0, 40.0]), by(40.0), "and back");
        assert_eq!(panned(&[-900.0, -20.0]), by(-20.0));
    }

    // Neither the wheel over the zoom slider nor Ctrl+wheel over the arrange
    // zoomed. Cmd+wheel (Ctrl off macOS) zooms about the pointer's time, and
    // the list under it does not scroll; Shift+wheel still pans.
    #[test]
    fn a_command_wheel_over_the_lanes_zooms_about_the_pointer_and_pans_nothing() {
        use crate::ui::core::widgets::pan_zoom::testing::Trackpad;
        use iced::keyboard::Modifiers;

        let width = 600.0 + TRACK_HEADER_W + 2.0 * TIMELINE_H_MARGIN;
        let list = || {
            scrollable(Space::new().width(Length::Fill).height(400))
                .width(Length::Fill)
                .height(Length::Fill)
        };
        let view = || pan_area(list().into(), 60_000, Rc::new(Cell::new(false)));
        let modifiers = |m: Modifiers| Event::Keyboard(keyboard::Event::ModifiersChanged(m));
        let mut window = Frames::new(Size::new(width, 100.0));
        // A quarter across the timeline part.
        let x = TIMELINE_H_MARGIN + TRACK_HEADER_W + 150.0;
        window.point_at(Point::new(x, 50.0));
        let t0 = Instant::now();
        let mut pad = Trackpad::new();
        window.frame_sent(view(), &[(modifiers(Modifiers::COMMAND), None)], t0);
        let (_, sent) = window.frame_sent(view(), &[pad.lines(0.0, 1.0, t0)], t0 + MS);
        let [Message::ZoomView { factor, anchor }] = sent.as_slice() else {
            panic!("{sent:?}")
        };
        assert!((factor - ZOOM_IN_FACTOR).abs() < 1e-9, "a line up zooms in");
        assert!((anchor - 0.25).abs() < 1e-6, "{anchor}");
        let (_, sent) = window.frame_sent(view(), &[pad.lines(0.0, -1.0, t0)], t0 + 2 * MS);
        assert!(
            matches!(sent.as_slice(), [Message::ZoomView { factor, .. }] if *factor > 1.0),
            "a line down zooms out: {sent:?}"
        );
        // Shift+wheel: the pan, as before. macOS hands it over turned across.
        window.frame_sent(view(), &[(modifiers(Modifiers::SHIFT), None)], t0 + 3 * MS);
        let (x, y) = if cfg!(target_os = "macos") {
            (1.0, 0.0)
        } else {
            (0.0, 1.0)
        };
        let (_, sent) = window.frame_sent(view(), &[pad.lines(x, y, t0)], t0 + 4 * MS);
        assert!(matches!(sent.as_slice(), [Message::PanView(_)]), "{sent:?}");
    }

    // A trackpad's pinch over the arrange did nothing. It zooms the view by
    // its scale's ratio about the time under the pointer, through the zoom
    // Cmd+wheel takes; it neither pans the timeline nor scrolls the list,
    // and a swipe it joins still pans by the swipe's own moves.
    #[test]
    fn a_pinch_over_the_lanes_zooms_about_the_pointer_and_neither_pans_nor_scrolls() {
        use crate::ui::core::widgets::pan_zoom::testing::Trackpad;
        use iced_winit::gesture::Phase;

        // 600 px of timeline over a minute: a pixel is 100 ms.
        let width = 600.0 + TRACK_HEADER_W + 2.0 * TIMELINE_H_MARGIN;
        // A white band atop the list, which a scroll would move.
        let list = || {
            let band = container(Space::new().width(Length::Fill).height(40))
                .width(Length::Fill)
                .style(fill(Color::WHITE));
            scrollable(iced::widget::column![
                band,
                Space::new().width(Length::Fill).height(400)
            ])
            .width(Length::Fill)
            .height(Length::Fill)
        };
        let view = || pan_area(list().into(), 60_000, Rc::new(Cell::new(false)));
        let mut window = Frames::new(Size::new(width, 100.0));
        // A quarter across the timeline part.
        let x = TIMELINE_H_MARGIN + TRACK_HEADER_W + 150.0;
        window.point_at(Point::new(x, 50.0));
        let band = Point::new(x, 20.0);
        let t0 = Instant::now();
        let mut pad = Trackpad::new();
        let pinch = [
            pad.pinch(Phase::Began, 0.0, t0),
            // Apart to twice the zoom: half the span.
            pad.pinch(Phase::Changed, 1.0, t0 + MS),
            // Back to √2 of it: from twice, the span √2 wider.
            pad.pinch(Phase::Changed, -0.5, t0 + 2 * MS),
            pad.pinch(Phase::Ended, 0.0, t0 + 3 * MS),
        ];
        let (_, sent) = window.frame_sent(view(), &pinch, t0 + 3 * MS);
        let zooms: Vec<(f64, f64)> = sent
            .iter()
            .map(|m| match m {
                Message::ZoomView { factor, anchor } => (*factor, *anchor),
                other => panic!("a pinch zooms only: {other:?}"),
            })
            .collect();
        let [(narrowed, at), (widened, again)] = zooms.as_slice() else {
            panic!("{zooms:?}")
        };
        assert!((narrowed - 0.5).abs() < 1e-9, "{narrowed}");
        assert!((widened - 2f64.sqrt()).abs() < 1e-9, "{widened}");
        assert!((at - 0.25).abs() < 1e-6 && (again - 0.25).abs() < 1e-6);
        window.frame(view(), &[], t0 + 100 * MS);
        assert!(
            near(window.pixel(band), Color::WHITE),
            "the list did not scroll"
        );
        // A swipe the pinch joins: the swipe's moves pan (their -dx), the
        // pinch's update zooms, nothing more.
        let joined = [
            pad.began(t0),
            pad.changed(-6.0, 0.0, t0),
            pad.pinch(Phase::Began, 0.0, t0),
            pad.pinch(Phase::Changed, 1.0, t0),
            pad.changed(-4.0, 0.0, t0),
            pad.pinch(Phase::Ended, 0.0, t0),
            pad.ended(t0),
        ];
        let (_, sent) = window.frame_sent(view(), &joined, t0 + 200 * MS);
        let [Message::PanView(600), Message::ZoomView { factor, .. }, Message::PanView(400)] =
            sent.as_slice()
        else {
            panic!("{sent:?}")
        };
        assert!((factor - 0.5).abs() < 1e-9, "{factor}");
        // A swipe down the list moves the band, which the pinch did not.
        let down = [pad.began(t0), pad.changed(0.0, -30.0, t0), pad.ended(t0)];
        window.frame_sent(view(), &down, t0 + 300 * MS);
        window.frame(view(), &[], t0 + 400 * MS);
        assert!(!near(window.pixel(band), Color::WHITE), "a scroll moves it");
    }

    // A pinch that started off the lanes zooms nothing, as Flutter routed a
    // gesture to what its start hit.
    #[test]
    fn a_pinch_that_started_off_the_lanes_zooms_nothing() {
        use crate::ui::core::widgets::pan_zoom::testing::Trackpad;
        use iced_winit::gesture::Phase;

        let width = 600.0 + TRACK_HEADER_W + 2.0 * TIMELINE_H_MARGIN;
        let view = || {
            pan_area(
                Space::new().width(Length::Fill).height(Length::Fill).into(),
                60_000,
                Rc::new(Cell::new(false)),
            )
        };
        let mut window = Frames::new(Size::new(width, 100.0));
        let t0 = Instant::now();
        let mut pad = Trackpad::new();
        window.point_at(Point::new(-10.0, 50.0));
        window.frame_sent(view(), &[pad.pinch(Phase::Began, 0.0, t0)], t0);
        window.point_at(Point::new(400.0, 50.0));
        let (_, sent) = window.frame_sent(view(), &[pad.pinch(Phase::Changed, 1.0, t0)], t0 + MS);
        assert!(sent.is_empty(), "{sent:?}");
    }

    #[test]
    fn a_pinchs_zoom_is_its_scales_ratio() {
        assert_eq!(pinch_zoom_factor(1.0, 2.0), Some(0.5), "apart: zoomed in");
        assert_eq!(pinch_zoom_factor(2.0, 1.0), Some(2.0), "together: out");
        assert_eq!(pinch_zoom_factor(2.0, 2.0), None, "a swipe's update");
        assert_eq!(pinch_zoom_factor(1.0, f64::NAN), None);
        assert_eq!(pinch_zoom_factor(1.0, 0.0), None);
    }

    #[test]
    fn a_wheels_zoom_is_a_button_step_a_line() {
        assert_eq!(wheel_zoom_factor(0.0), None);
        let up = wheel_zoom_factor(LINE_PX).expect("a line up");
        assert!((up - ZOOM_IN_FACTOR).abs() < 1e-9);
        let down = wheel_zoom_factor(-2.0 * LINE_PX).expect("two lines down");
        assert!((down - 1.0 / (ZOOM_IN_FACTOR * ZOOM_IN_FACTOR)).abs() < 1e-9);
        let bounds = Rectangle::new(Point::new(10.0, 0.0), Size::new(1000.0, 50.0));
        let left = 10.0 + TRACK_HEADER_W + TIMELINE_H_MARGIN;
        assert_eq!(timeline_anchor(left - 50.0, bounds), 0.0);
        assert_eq!(timeline_anchor(1200.0, bounds), 1.0);
    }

    // The playhead was drawn over a drop hint's box, through its line ("Drag
    // a backing track here, or click to browse"). It goes on across the box,
    // under it, but stops clear of its icon and line, as a section row's
    // stops clear of its controls.
    #[test]
    fn a_drop_hints_playhead_goes_on_across_its_box_but_not_through_its_line() {
        const HINT: &str = "Drag a backing track here, or click to browse";
        let x0 = TIMELINE_H_MARGIN + TRACK_HEADER_W;
        let w = 1000.0;
        let size = Size::new(x0 + w + TIMELINE_H_MARGIN, TRACK_ROW_HEIGHT);
        let view = |position_ms: i64| {
            hint_lines(
                hint_row(Icon::Music, HINT, false, Message::Browse(DropZone::Backing)),
                SectionPlayhead {
                    position_ms,
                    span_ms: 10_000,
                    view_start_ms: 0,
                    loop_range: None,
                },
            )
        };
        let line = iced_test::Simulator::with_size(iced::Settings::default(), size, view(0))
            .find(HINT)
            .expect("the hint's line")
            .bounds();
        // Where the playhead at `ms` draws, and whether it does at `y`.
        let x_of = |ms: i64| crisp(x0 + playhead_x(ms, 0, 10_000, f64::from(w)).unwrap() as f32);
        let drawn = |ms: i64, y: f32| {
            let mut window = Frames::new(size);
            window.frame(view(ms), &[], Instant::now());
            near(window.pixel(Point::new(x_of(ms), y)), Studio::PLAYHEAD)
        };
        let ms_at = |x: f32| ((x - x0) * 10.0) as i64;
        let middle = TRACK_ROW_HEIGHT / 2.0;
        // Across the line: not drawn there, but above and below it, as
        // across the next zone's, whose line is elsewhere.
        let over_line = ms_at(line.center_x());
        assert!(!drawn(over_line, middle));
        assert!(drawn(over_line, 2.0));
        assert!(drawn(over_line, TRACK_ROW_HEIGHT - 2.0));
        // Clear of it: drawn down the whole row, across the box.
        let clear = ms_at(x0 + 10.0);
        assert!(x_of(clear) < line.x - 10.0, "{line:?}");
        assert!(drawn(clear, middle));
        assert!(drawn(clear, 2.0));
    }

    // With Loop on and the loop across the empty backing lane, the loop's
    // tint was kept off the hint's line as the lines are, which left an
    // untinted dark box round "Drag a backing track here, or click to
    // browse". The tint runs on under it, as evenly as beside it; the
    // loop's edges still stop clear of it.
    #[test]
    fn the_loops_tint_runs_evenly_under_a_drop_hints_line() {
        const HINT: &str = "Drag a backing track here, or click to browse";
        let x0 = TIMELINE_H_MARGIN + TRACK_HEADER_W;
        let w = 1000.0;
        let size = Size::new(x0 + w + TIMELINE_H_MARGIN, TRACK_ROW_HEIGHT);
        let view = |loop_range: Option<(i64, i64)>| {
            hint_lines(
                hint_row(Icon::Music, HINT, false, Message::Browse(DropZone::Backing)),
                SectionPlayhead {
                    position_ms: -1,
                    span_ms: 10_000,
                    view_start_ms: 0,
                    loop_range,
                },
            )
        };
        let line = iced_test::Simulator::with_size(iced::Settings::default(), size, view(None))
            .find(HINT)
            .expect("the hint's line")
            .bounds();
        let drawn = |loop_range: Option<(i64, i64)>| {
            let mut window = Frames::new(size);
            window.frame(view(loop_range), &[], Instant::now());
            window
        };
        let plain = drawn(None);
        let looped = drawn(Some((0, 9_900)));
        // Clear of any glyph: just above the line, in the line's box.
        let under = Point::new(line.center_x(), line.y - 1.0);
        let beside = Point::new(line.x + line.width + 40.0, line.y - 1.0);
        assert_ne!(
            looped.pixel(beside),
            plain.pixel(beside),
            "beside it, tinted"
        );
        assert_eq!(
            looped.pixel(under),
            looped.pixel(beside),
            "under it, as beside it"
        );
    }

    // A lane's tab strip scrolls sideways itself (on a narrow lane): a swipe
    // over it scrolled the strip and panned the timeline too. A swipe over
    // the lanes still pans, the list's own scroll view around them.
    #[test]
    fn a_sideways_swipe_over_a_lanes_tab_strip_scrolls_the_strip_and_pans_nothing() {
        use crate::ui::core::widgets::pan_zoom::testing::Trackpad;

        let width = 600.0 + TRACK_HEADER_W + 2.0 * TIMELINE_H_MARGIN;
        let view = || {
            let taken = Rc::new(Cell::new(false));
            // A strip of tabs wider than the lane, as `lane_toolbar`'s, over
            // the lane's body.
            let strip = scrollable(Space::new().width(3000).height(24))
                .horizontal()
                .width(Length::Fill)
                .height(24);
            let lanes = iced::widget::column![strip, Space::new().width(Length::Fill).height(300)];
            let list = scrollable(wheel_taken(lanes.into(), Rc::clone(&taken)))
                .width(Length::Fill)
                .height(Length::Fill);
            pan_area(list.into(), 60_000, taken)
        };
        let mut window = Frames::new(Size::new(width, 100.0));
        let t0 = Instant::now();
        let mut pad = Trackpad::new();
        // Over the strip.
        window.point_at(Point::new(400.0, 12.0));
        let swipe = [pad.began(t0), pad.changed(-6.0, 0.0, t0)];
        let (_, sent) = window.frame_sent(view(), &swipe, t0);
        assert!(sent.is_empty(), "{sent:?}");
        let (_, sent) = window.frame_sent(view(), &[pad.pixels(-3.0, 0.0, t0)], t0 + MS);
        assert!(sent.is_empty(), "{sent:?}");
        // Over the lanes, under it.
        window.point_at(Point::new(400.0, 60.0));
        let swipe = [pad.ended(t0), pad.began(t0), pad.changed(-6.0, 0.0, t0)];
        let (_, sent) = window.frame_sent(view(), &swipe, t0 + 2 * MS);
        assert!(
            matches!(sent.as_slice(), [Message::PanView(600)]),
            "{sent:?}"
        );
        let (_, sent) = window.frame_sent(view(), &[pad.pixels(-3.0, 0.0, t0)], t0 + 3 * MS);
        assert!(
            matches!(sent.as_slice(), [Message::PanView(300)]),
            "{sent:?}"
        );
        // A diagonal one scrolls the list too (which takes it), and pans.
        let (_, sent) = window.frame_sent(view(), &[pad.pixels(-3.0, -20.0, t0)], t0 + 4 * MS);
        assert!(
            matches!(sent.as_slice(), [Message::PanView(300)]),
            "{sent:?}"
        );
    }
}
