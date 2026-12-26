//! The page's update: each message routed to the view-model call the Dart
//! widget made, the flows the Dart screen awaited (the drops, the note and
//! technique editors, the confirmations and name prompts, the menus), and
//! what every rebuild did after the frame.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::Task;
use vocara_model::config::app_config::AppConfig;
use vocara_model::models::lyric_line::LyricLine;
use vocara_model::util::name::same_name;

use super::{
    backing_set_toast, beside_original_toast, is_audio_path, ms, panel_data, Asked, Awaited,
    DropRun, DropZone, InterpretationAction, Message, NoteTarget, OpenMenu, OpenPicker, Owed,
    Render, RunKind, SongPracticeDetailScreen, Source, Step, CHOOSE_A_LYRICS_FILE,
    NO_AUDIO_IN_DROP, ONLY_AUDIO, RECORD_AFTER_THE_UPDATE,
};
use crate::router::{Navigation, Route};
use crate::ui::core::widgets::confirm_dialog::{
    ConfirmDialog, Dialog, DialogMotion, DialogResult, StudioPrompt,
};
use crate::ui::core::widgets::in_view;
use crate::ui::core::widgets::waveform_painter::{mark_time_phrase, time_label_among};
use crate::ui::home::widgets::new_practice_dialog::rename_practice_dialog;
use crate::ui::snack::{self, SnackBar, SnackStyle};
use crate::ui::song_practice_detail::lane_names::{self, noun, slot_noun};
use crate::ui::song_practice_detail::view_model::interpretations_controller::{
    name_taken_message as interpretation_name_taken, InterpretationsController,
};
use crate::ui::song_practice_detail::view_model::mixer_controller::bus_name_taken;
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::{
    lyrics_file_extension, normalize_marker_range, techniques_marked_at, DockTab, Effect,
    LyricsMode, Reply, RightTab, Started, TechniqueNames, DROP_A_LYRICS_FILE,
};
use crate::ui::song_practice_detail::widgets::analysis_lanes;
use crate::ui::song_practice_detail::widgets::bottom_dock;
use crate::ui::song_practice_detail::widgets::detail_transport_bar as transport;
use crate::ui::song_practice_detail::widgets::fx_panel;
use crate::ui::song_practice_detail::widgets::left_panel::{self, Inspector};
use crate::ui::song_practice_detail::widgets::lyrics_panel;
use crate::ui::song_practice_detail::widgets::mixer_strip;
use crate::ui::song_practice_detail::widgets::note_editor::{self, NoteEditor};
use crate::ui::song_practice_detail::widgets::ruler_bar;
use crate::ui::song_practice_detail::widgets::technique_picker::{self, TechniquePicker};
use crate::ui::song_practice_detail::widgets::track_context_menu::{
    confirm_delete_bus, rename_dialog, BusAction, ClipAction, MarkerAction, TrackAction,
};
use crate::ui::song_practice_detail::widgets::track_row;
use crate::ui::song_practice_detail::widgets::vocal_tract_engine;
use crate::ui::song_practice_detail::widgets::vocal_tract_view;
use crate::ui::song_practice_detail::widgets::voiceprint_view as voiceprint;
use crate::ui::technique_library::widgets::technique_detail_screen::DISCARD_TITLE;
use crate::ui::Update;
use crate::util::english::{and_list, count_of};

impl SongPracticeDetailScreen {
    /// Handles one message; what it asked of the runtime. The arrange's
    /// view as it then is is kept for the next opening
    /// (`SongPracticeDetailViewModel::keep_view_state`).
    pub(super) fn handle(&mut self, message: Message) -> Step {
        let step = self.handle_message(message);
        self.vm.keep_view_state();
        step
    }

    fn handle_message(&mut self, message: Message) -> Step {
        let mut step = Step::new();
        if let Message::SnackFrame(at) = message {
            // Only the snack bar's drawing moves.
            self.snacks.frame(at);
            return step;
        }
        if let Message::DialogFrame(at) = message {
            // Only the note editor's or the picker's drawing moves.
            self.dialog_frame(at);
            return step;
        }
        if let Message::Lyrics(lyrics_panel::Message::ScrollFrame(at)) = message {
            // Only a lyrics list's scroll moves.
            step.task(self.lyrics.scroll_frame(at));
            return step;
        }
        if self.disposed {
            // Gone from the stack: only the answers to work the view model
            // still has in flight, so it lands.
            self.answer(message, &mut step);
            return step;
        }
        match message {
            // `popOrGo(context, Routes.home)`: no workspace, no take.
            Message::Back => step.update.navigation = Some(Navigation::PopOrGo(Route::Home)),
            Message::Transport(m) => self.transport(m, &mut step),
            Message::Ruler(m) => match m {
                ruler_bar::Message::Seek(to) => self.vm.seek(to),
                ruler_bar::Message::SetLoopStart(at) => {
                    let fx = self.vm.playback_do(|p, h| p.set_loop_start(h, at));
                    self.absorb(fx, &mut step);
                }
                ruler_bar::Message::SetLoopEnd(at) => {
                    let fx = self.vm.playback_do(|p, h| p.set_loop_end(h, at));
                    self.absorb(fx, &mut step);
                }
            },
            Message::Row { track_id, message } => self.row_message(track_id, message, &mut step),
            Message::Lanes { track_id, message } => self.lanes(track_id, message, &mut step),
            Message::SetPlayReference(value) => {
                for run in &mut self.runs {
                    if let RunKind::Backing { picked, .. } = &mut run.kind {
                        *picked = true;
                    }
                }
                let fx = self.vm.set_play_reference(value);
                self.absorb(fx, &mut step);
            }
            Message::NewTake => {
                let fx = self.vm.new_take();
                self.absorb(fx, &mut step);
            }
            Message::OpenInterpretations => self.menu = Some(OpenMenu::Interpretations),
            Message::NewBus => {
                let fx = self.vm.mixer_do(|m, h| m.create_bus(h, ""));
                self.absorb(fx, &mut step);
                self.show_selected(&mut step);
            }
            Message::SelectBus(id) => self.vm.select_bus(Some(&id)),
            Message::RenameBus(id) => self.bus_action_on(id, BusAction::Rename, &mut step),
            // Selected first, as a take's lane is (`row_message`).
            Message::OpenBusMenu(id) => {
                self.vm.select_bus(Some(&id));
                self.menu = Some(OpenMenu::Bus(id));
            }
            Message::ToggleBusMute(id) => {
                let fx = self.vm.mixer_do(|m, h| m.toggle_bus_mute(h, &id));
                self.absorb(fx, &mut step);
            }
            Message::ToggleBusSolo(id) => {
                let fx = self.vm.mixer_do(|m, h| m.toggle_bus_solo(h, &id));
                self.absorb(fx, &mut step);
            }
            Message::SetBusVolumeLive { bus_id, volume } => {
                self.owe(Owed::Fx(Source::Lane(Some(bus_id.clone()))));
                let fx = self
                    .vm
                    .mixer_do(|m, h| m.set_bus_volume_live(h, &bus_id, volume));
                self.absorb(fx, &mut step);
            }
            Message::CommitFx => {
                self.owed
                    .retain(|o| !matches!(o, Owed::Fx(Source::Lane(_))));
                let fx = self.vm.commit_fx();
                self.absorb(fx, &mut step);
            }
            Message::SetMasterVolumeLive(gain) => {
                self.owe(Owed::MasterVolume(Source::Lane(None)));
                let fx = self.vm.mixer_do(|m, h| m.set_master_volume_live(h, gain));
                self.absorb(fx, &mut step);
            }
            Message::CommitMasterVolume => {
                self.owed
                    .retain(|o| *o != Owed::MasterVolume(Source::Lane(None)));
                let fx = self.vm.mixer_do(|m, _| m.commit_master_volume());
                self.absorb(fx, &mut step);
            }
            Message::PanView(delta) => {
                let fx = self.vm.playback_do(|p, h| p.pan_view(h, delta));
                self.absorb(fx, &mut step);
            }
            Message::HoldView(held) => {
                let fx = self.vm.playback_do(|p, h| p.hold_view(h, held));
                self.absorb(fx, &mut step);
            }
            Message::ZoomView { factor, anchor } => {
                let fx = self
                    .vm
                    .playback_do(|p, h| p.zoom_timeline_at(h, factor, anchor));
                self.absorb(fx, &mut step);
            }
            Message::Drop { zone, paths } => {
                self.drop_hover = None;
                self.drop_files(zone, paths, None, &mut step);
            }
            Message::DropHover { zone, hover } => {
                if hover {
                    self.drop_hover = Some(zone);
                } else if self.drop_hover.as_ref() == Some(&zone) {
                    self.drop_hover = None;
                }
            }
            Message::Browse(zone) => {
                // Refused before the open panel, not after a file was picked
                // in it (as the lane menu's Add clip does).
                if !self.refused(&mut step) {
                    step.picks.push((zone, None));
                }
            }
            Message::Picked { zone, paths, at_ms } => {
                if !paths.is_empty() {
                    self.drop_files(zone, paths, at_ms, &mut step);
                }
            }
            Message::RefusedDrop(text) => self.toast(text.to_string()),
            Message::TrackMenu(action) => self.track_action(action, &mut step),
            Message::ClipMenu(action) => self.clip_action(action, &mut step),
            Message::MarkerMenu(action) => self.marker_action(action, &mut step),
            Message::BusMenu(action) => self.bus_action(action, &mut step),
            Message::InterpretationMenu(action) => self.interpretation_action(action, &mut step),
            Message::DismissMenu => self.menu = None,
            Message::DeleteSelectedClip => {
                let selected = (self.vm.selected_track_id(), self.vm.selected_clip_id());
                if let (Some(track), Some(clip)) = selected {
                    let (track, clip) = (track.to_string(), clip.to_string());
                    self.ask_delete_clip(track, clip, &mut step);
                }
            }
            Message::DeselectClip => self.deselect_clip(&mut step),
            Message::LeaveSync => {
                self.deselect_clip(&mut step);
                self.set_lyrics_mode(lyrics_panel::LyricsMode::Read, &mut step);
            }
            Message::Inspector(m) => self.inspector(m, Source::Inspector, &mut step),
            Message::Fx(m) => self.fx(m, &mut step),
            Message::Lyrics(m) => self.lyrics_message(m, &mut step),
            Message::Dock(m) => self.dock(m, &mut step),
            Message::NoteEditor(m) => self.note_editor_message(m, &mut step),
            Message::TechniquePicker(m) => self.picker_message(m, &mut step),
            Message::Answered(asked, result) => self.answered(asked, result, &mut step),
            Message::CancelSeparation => self.vm.cancel_separation(),
            Message::StopImports => self.vm.stop_imports_ahead(),
            Message::Frame | Message::EngineEvent => {}
            Message::PumpCapture => self.vm.pump_capture(),
            Message::MicTick => {
                let fx = self.vm.mic_tick();
                self.absorb(fx, &mut step);
            }
            Message::MonitorMeterTick => self.vm.monitor_meter_tick(),
            Message::DeviceWatchTick => {
                let fx = self.vm.device_watch_tick();
                self.absorb(fx, &mut step);
            }
            Message::SeparationProgressTick => self.vm.separation_progress_tick(),
            Message::QuitRequests => {
                let fx = self.vm.serve_quit_requests();
                self.absorb(fx, &mut step);
            }
            Message::RemoteApplied(event) => {
                let fx = self.vm.on_remote_applied(&event);
                self.absorb(fx, &mut step);
                // A technique renamed or deleted on another device. Names
                // change only on technique rows: read for every page, an
                // initial sync's hundreds of pages queued as many reads
                // beside the page's own load and saves. A marker that came
                // before its technique reads its own name until the
                // technique's page lands.
                if !event.technique_ids.is_empty() {
                    self.read_technique_names(&mut step);
                }
            }
            Message::WindowFocused => {
                let fx = self.vm.look_at_files();
                self.absorb(fx, &mut step);
            }
            Message::SnackExpired(seq) => self.snacks.expired(seq, snack::now()),
            Message::SnackSwiped(seq) => self.snacks.swiped(seq, snack::now()),
            Message::Done => {}
            answer => self.answer(answer, &mut step),
        }
        self.refresh(&mut step);
        step
    }

    /// The answers to the view model's work.
    fn answer(&mut self, message: Message, step: &mut Step) {
        let fx = match message {
            Message::Job(landed) => match landed.take() {
                Some(done) => self.vm.job_done(done),
                None => return,
            },
            Message::AnalysisJob(done) => self.vm.analysis_job_done(done),
            Message::AnalysisMicPermission(granted) => {
                self.vm.analysis_mic_permission_answered(granted)
            }
            Message::LaneHealRetry => {
                self.vm.lane_heal_retry_due();
                return;
            }
            Message::TakeSetup(request) => self.vm.take_setup(request),
            Message::StartDone(done) => self.vm.start_done(done),
            Message::RecordingJob(done) => self.vm.recording_job_done(done),
            Message::Finalized(op, outcome) => self.vm.finalize_ran(op, outcome),
            Message::FinalizeRetry(op) => self.vm.finalize_retry_due(op),
            Message::SaveRetry => self.vm.save_retry_due(),
            Message::LookAtFiles => self.vm.look_at_files(),
            Message::MonitorPermission(granted) => self.vm.monitor_permission_answered(granted),
            Message::CleanedUp(op, outcome) => self.vm.interpretations_cleaned_up(op, outcome),
            _ => return,
        };
        self.absorb(fx, step);
    }

    /// Takes in what a view model call asked: its work to run, its toasts,
    /// its leave, and its replies (the Dart screen's awaits resuming).
    pub(super) fn absorb(&mut self, effects: Vec<Effect>, step: &mut Step) {
        for effect in effects {
            match effect {
                Effect::TakeAdded { id, imported } => self.take_added(&id, imported, step),
                Effect::Toast(text) => self.toast(text),
                Effect::ToastAfter(text) => self.show_snack(text, false),
                Effect::Failed(text) => match self.runs.last_mut() {
                    // One of several files: said with how many there are in
                    // the end.
                    Some(run) if run.files > 1 => {
                        run.why = Some(text.clone());
                        self.toast(text);
                    }
                    _ => self.failed(text, step),
                },
                Effect::Leave => {
                    if !self.disposed {
                        step.update.navigation = Some(Navigation::PopOrGo(Route::Home));
                    }
                }
                Effect::Reply(reply) => self.reply(reply, step),
                work => step.work.push(work),
            }
        }
    }

    /// Waits for `started`'s reply, which resumes `awaited`.
    fn await_call(&mut self, started: Started, awaited: Awaited, step: &mut Step) {
        self.awaiting.insert(started.call, awaited);
        self.absorb(started.effects, step);
    }

    /// Reads the names the markers read.
    pub(super) fn read_technique_names(&mut self, step: &mut Step) {
        self.names_read += 1;
        let read = self.names_read;
        let started = self.vm.technique_names();
        self.await_call(started, Awaited::TechniqueNames(read), step);
    }

    fn reply(&mut self, reply: Reply, step: &mut Step) {
        let call = match &reply {
            Reply::LyricsRead { call, .. }
            | Reply::Imported { call, .. }
            | Reply::ClipAdded { call, .. }
            | Reply::LyricsSaved { call, .. }
            | Reply::NoteSaved { call, .. }
            | Reply::Techniques { call, .. }
            | Reply::TechniqueNames { call, .. } => *call,
        };
        let Some(awaited) = self.awaiting.remove(&call) else {
            return;
        };
        if self.disposed && !matches!(awaited, Awaited::Drop(_) | Awaited::LyricsFile(_)) {
            return;
        }
        match (awaited, reply) {
            (Awaited::Drop(id), reply) => {
                if let Some(run) = self.runs.iter_mut().find(|r| r.id == id) {
                    let landed = match (reply, &mut run.kind) {
                        (Reply::Imported { landed, .. }, _) => landed,
                        (
                            Reply::ClipAdded {
                                end_ms: Some(end), ..
                            },
                            RunKind::Clip { at_ms, .. },
                        ) => {
                            *at_ms = end;
                            true
                        }
                        _ => false,
                    };
                    run.landed += usize::from(landed);
                    // The drop's first file, the Accompaniment now: the lane
                    // shows what was dropped on it. Not in place of what the
                    // user has picked since, nor of what is playing: it
                    // changed what was heard in the middle of the song.
                    if let RunKind::Backing {
                        beside_original,
                        picked,
                        ..
                    } = &mut run.kind
                    {
                        if std::mem::take(beside_original) && landed && !self.disposed {
                            if *picked || self.vm.playback().is_playing() {
                                run.beside_shown = self.vm.mixer().play_reference();
                            } else {
                                let fx = self.vm.set_play_reference(false);
                                self.absorb(fx, step);
                            }
                        }
                    }
                }
                self.continue_run(id, step);
            }
            (Awaited::Techniques(seq), Reply::Techniques { techniques, .. }) => {
                // Not taken for the names: the list leaves out the deleted
                // techniques, whose markers then read the names they were
                // made with. A list for a picker that is gone has nowhere
                // to land.
                if let Some(open) = self.picker.as_mut().filter(|p| p.seq == seq) {
                    open.picker.loaded(techniques);
                }
            }
            (Awaited::TechniqueNames(read), Reply::TechniqueNames { names, .. }) => {
                // A read that failed leaves the names as they were, and one
                // older than those shown has nothing newer to say.
                if names.is_some() && read > self.names_taken {
                    self.names_taken = read;
                    self.shown.technique_names = TechniqueNames::new(names);
                }
            }
            (Awaited::LyricsFile(only), Reply::LyricsRead { lines, .. }) => match lines {
                Some(lines) => self.lyrics_file_read(lines, only, step),
                // The page has said what is wrong with it, or is closed.
                None if self.disposed => self.lyrics_file_lost("", step),
                None => {}
            },
            (Awaited::LyricsImport(ticket), _) => {
                let replaced = {
                    let vm = &*self.vm;
                    let as_text = || vm.lyrics_as_text();
                    let data = panel_data(vm, &self.shown, &as_text, false);
                    self.lyrics.end_import(ticket, &data)
                };
                // The editor is made again from the imported lyrics (or it
                // would reopen on the draft).
                if replaced {
                    self.vm.set_lyrics_draft(None);
                }
            }
            (Awaited::LyricsSave(ticket), Reply::LyricsSaved { landed, .. }) => {
                let leave = {
                    let vm = &*self.vm;
                    let as_text = || vm.lyrics_as_text();
                    let data = panel_data(vm, &self.shown, &as_text, false);
                    self.lyrics.save_landed(&ticket, landed, &data)
                };
                if leave {
                    self.vm.set_lyrics_mode(LyricsMode::Read);
                }
            }
            (Awaited::NoteSave(field), Reply::NoteSaved { landed, kept, .. }) => {
                let editor = self.note_editor.as_mut();
                let Some((editor, target)) = editor.filter(|(e, _)| e.input_id() == field) else {
                    return;
                };
                if landed {
                    self.close_note_editor();
                    return;
                }
                editor.save_failed();
                // On the page all the same: saved again, a new note was
                // added twice.
                if let Some((track_id, note_id)) = kept {
                    *target = NoteTarget::Edit { track_id, note_id };
                }
            }
            _ => {}
        }
    }

    /// `_showToast`: the snack bar, replacing the one showing
    /// (`clearSnackBars`), for [`SNACK_DURATION`](super::SNACK_DURATION)
    /// (timed by the page's subscription). Not once the page is gone.
    pub(super) fn toast(&mut self, text: String) {
        self.show_snack(text, true);
    }

    /// Shows the snack bar [text]: in the place of the one showing if it
    /// [clears], or else once that and those that come meanwhile have had
    /// their time.
    fn show_snack(&mut self, text: String, clears: bool) {
        if self.disposed {
            return;
        }
        let bar = SnackBar::new(
            text,
            super::SNACK_DURATION,
            clears,
            SnackStyle::Floating,
            super::view::snack_bar,
        );
        let bar = if clears { bar } else { bar.kept() };
        self.snacks.show(bar, snack::now());
    }

    /// Says that work the user asked for was lost, or part of it: here, and,
    /// the page closed or the app quitting, by the app.
    fn failed(&mut self, text: String, step: &mut Step) {
        self.toast(text.clone());
        step.update.failed.push(text);
    }

    /// `vm.refuseStructuralEdit()`: whether an import or a structural edit
    /// is refused now (said, in the words every refused edit uses).
    fn refused(&mut self, step: &mut Step) -> bool {
        let (refused, fx) = self.vm.refuse_structural_edit();
        self.absorb(fx, step);
        refused
    }

    /// A studio dialog over the window; its answer comes back as
    /// [`Message::Answered`].
    fn ask(&mut self, dialog: impl Into<Dialog>, asked: Asked, step: &mut Step) {
        self.dialogs_open += 1;
        step.update.dialog =
            Update::dialog(dialog, move |result| Message::Answered(asked, result)).dialog;
    }

    fn owe(&mut self, owed: Owed) {
        if !self.owed.contains(&owed) {
            self.owed.push(owed);
        }
    }

    // ------------------------------------------------------------ routes

    fn transport(&mut self, m: transport::Message, step: &mut Step) {
        let fx = match m {
            transport::Message::Back => return self.back(step),
            transport::Message::RenamePractice => return self.rename_practice(step),
            // Guarded while a take is in flight, as a ruler click is.
            transport::Message::GoToStart => {
                self.vm.seek(std::time::Duration::ZERO);
                return;
            }
            transport::Message::TogglePlay => self.vm.toggle_play(),
            transport::Message::Stop => self.vm.playback_do(|p, h| p.stop(h)),
            transport::Message::StopRecording => self.vm.stop_recording(),
            transport::Message::ToggleLoop => self.vm.playback_do(|p, h| p.toggle_loop(h)),
            transport::Message::ToggleFollowCursor => {
                self.vm.playback_do(|p, h| p.toggle_follow_cursor(h))
            }
            transport::Message::ToggleInputMonitor => {
                self.vm.recording_do(|r, h| r.toggle_input_monitor(h))
            }
            transport::Message::StartRecording => {
                // Not once an update installs: it relaunches Vocara in
                // seconds, and the quit would stop the take where it is (a
                // take started earlier is waited for, and holds the update).
                // Asked under the update's lock, so the install's last look
                // before its swap sees this take, or this sees the install.
                let vm = &mut self.vm;
                let started = self
                    .self_update
                    .unless_installing(|| vm.recording_do(|r, h| r.start_recording(h)));
                match started {
                    Some(fx) => fx,
                    None => return self.toast(RECORD_AFTER_THE_UPDATE.to_string()),
                }
            }
            transport::Message::ZoomTimeline(factor) => {
                self.vm.playback_do(|p, h| p.zoom_timeline(h, factor))
            }
            transport::Message::SetTimelineZoomLive(value) => self
                .vm
                .playback_do(|p, h| p.set_timeline_zoom_live(h, value)),
            transport::Message::CommitTimelineZoom => {
                self.vm.playback_do(|p, _| p.commit_timeline_zoom())
            }
        };
        self.absorb(fx, step);
    }

    /// The transport's back chevron (`onBack`). A programmatic pop is not
    /// vetoed by the leave guard, so an in-flight take is finalized here
    /// first — and in REC's arm window the start is cancelled first, or it
    /// could still arm on the leaving page: the page leaves on the view
    /// model's [`Effect::Leave`]. Pop, never go, when Home pushed this page:
    /// Home waits for that push to reload its list and release its open
    /// guard. Go is only the fallback for a deep link, where nothing lies
    /// beneath to pop to.
    fn back(&mut self, step: &mut Step) {
        if self.vm.take_holds_screen() {
            let fx = self.vm.stop_before_leaving();
            self.absorb(fx, step);
            return;
        }
        step.update.navigation = Some(Navigation::PopOrGo(Route::Home));
    }

    fn row_message(&mut self, track_id: String, m: track_row::Message, step: &mut Step) {
        let id = track_id.as_str();
        let fx = match m {
            track_row::Message::Select => self.vm.select_track(id),
            track_row::Message::SelectClip(clip) => self.vm.select_clip(id, &clip),
            track_row::Message::ClipMoveLive { clip_id, start_ms } => {
                self.moving = Some(track_id.clone());
                self.vm.move_clip_start_live(id, &clip_id, start_ms);
                return;
            }
            track_row::Message::MoveCommit => {
                self.moving = None;
                self.vm.commit_track_move()
            }
            // A right press selects what it lands on before its menu opens,
            // as in a DAW: the menu stood over a clip or take while another
            // stayed selected.
            track_row::Message::ClipContextMenu(clip_id) => {
                let fx = self.vm.select_clip(id, &clip_id);
                self.absorb(fx, step);
                // A backing lane is its one clip, which covers most of it:
                // the lane's menu, whole. Two of its rows alone came up.
                let backing = self.vm.track_by_id(id).is_some_and(|t| t.is_backing());
                self.menu = Some(if backing {
                    OpenMenu::Track(track_id)
                } else {
                    OpenMenu::Clip { track_id, clip_id }
                });
                return;
            }
            track_row::Message::Rename => return self.rename_track(id, step),
            track_row::Message::ContextMenu => {
                self.pick_take(id, step);
                self.menu = Some(OpenMenu::Track(track_id));
                return;
            }
            track_row::Message::DeleteClip(clip_id) => {
                let fx = self.vm.select_clip(id, &clip_id);
                self.absorb(fx, step);
                return self.ask_delete_clip(track_id, clip_id, step);
            }
            track_row::Message::DeleteNote(note_id) => {
                return self.ask_delete_note(track_id, note_id, step)
            }
            track_row::Message::EditNote(note_id) => {
                return self.edit_note(track_id, &note_id, step)
            }
            track_row::Message::NoteContextMenu(note_id) => {
                self.menu = Some(OpenMenu::Note {
                    track_id,
                    note_id,
                    listed: false,
                });
                return;
            }
            // The buttons of the header do as the same items of its menu:
            // the take is the one worked on, so the right panel lists the
            // new note or technique with the take's others.
            track_row::Message::AddNote => {
                self.pick_take(id, step);
                let at = ms(self.vm.position());
                return self.add_note_at(track_id, at, None, step);
            }
            track_row::Message::AddTechnique => {
                self.pick_take(id, step);
                let at = ms(self.vm.position());
                return self.add_technique_at(track_id, at, None, step);
            }
            track_row::Message::ToggleMute => self.vm.mixer_do(|m, h| m.toggle_mute(h, id)),
            track_row::Message::ToggleSolo => self.vm.mixer_do(|m, h| m.toggle_solo(h, id)),
            track_row::Message::Volume(v) => {
                self.owe(Owed::TrackVolume(Source::Lane(Some(track_id.clone()))));
                self.vm.mixer_do(|m, h| m.set_track_volume_live(h, id, v))
            }
            track_row::Message::VolumeCommit => {
                self.owed
                    .retain(|o| !matches!(o, Owed::TrackVolume(Source::Lane(_))));
                self.vm.mixer_do(|m, _| m.commit_track_volume())
            }
            track_row::Message::ToggleExpand => {
                self.vm.analysis_do(|a, h| a.toggle_track_expanded(id, h))
            }
            track_row::Message::LaneDragStart => {
                self.lane_drag = Some(track_id);
                return;
            }
            track_row::Message::LaneDragEnd => {
                self.lane_drag = None;
                self.drop_target = None;
                return;
            }
            track_row::Message::LaneDragOver(over) => {
                if over {
                    self.drop_target = Some(track_id);
                } else if self.drop_target.as_deref() == Some(id) {
                    self.drop_target = None;
                }
                return;
            }
            track_row::Message::CrossLaneMove(dragged) => {
                self.drop_target = None;
                self.vm.move_vocal_track_to_lane_of(&dragged, id)
            }
        };
        self.absorb(fx, step);
    }

    /// Selects take `id`, unless it is selected: a clip selected on it stays
    /// so.
    fn pick_take(&mut self, id: &str, step: &mut Step) {
        if self.vm.picked_track_id() != Some(id) {
            let fx = self.vm.select_track(id);
            self.absorb(fx, step);
        }
    }

    fn lanes(&mut self, track_id: String, m: analysis_lanes::Message, step: &mut Step) {
        let fx = match m {
            analysis_lanes::Message::ToggleLane { track_id, lane } => self
                .vm
                .analysis_do(|a, h| a.toggle_lane(&track_id, lane, h)),
            analysis_lanes::Message::HealLane(id) => {
                self.vm.analysis_do(|a, h| a.heal_lane(&id, h))
            }
            analysis_lanes::Message::AddNote { start_ms, end_ms } => {
                return self.add_note_at(track_id, start_ms, end_ms, step);
            }
            analysis_lanes::Message::EditNote(note_id) => {
                return self.edit_note(track_id, &note_id, step)
            }
            analysis_lanes::Message::NoteMenu(note_id) => {
                self.menu = Some(OpenMenu::Note {
                    track_id,
                    note_id,
                    listed: false,
                });
                return;
            }
            analysis_lanes::Message::AddTechnique { start_ms, end_ms } => {
                return self.add_technique_at(track_id, start_ms, end_ms, step);
            }
            // Its menu, at the marker: it went straight to "Remove …?".
            analysis_lanes::Message::EditTechnique(marker_id) => {
                self.menu = Some(OpenMenu::Marker {
                    track_id,
                    marker_id,
                    listed: false,
                });
                return;
            }
            analysis_lanes::Message::NoteCluster(ids) => {
                self.menu = Some(OpenMenu::NoteCluster { track_id, ids });
                return;
            }
            analysis_lanes::Message::TechniqueCluster(ids) => {
                self.menu = Some(OpenMenu::MarkerCluster { track_id, ids });
                return;
            }
            analysis_lanes::Message::ImageRendered(done) => {
                if let Some(image) = self.lane_images.get_mut(&track_id) {
                    image.rendered(done);
                }
                return;
            }
        };
        self.absorb(fx, step);
    }

    /// Whether the open menu is an inspector pop-up for a channel the
    /// inspector no longer shows: a landing changed the selection (a take
    /// finalized, an import), or the inspector closed. Not drawn then, it
    /// would still hold the page as a menu does, and pop open by itself
    /// when that channel is shown again.
    fn inspector_menu_stale(&self) -> bool {
        use left_panel::{Channel, InspectorMenu};
        let Some(OpenMenu::Inspector(menu)) = &self.menu else {
            return false;
        };
        let (InspectorMenu::Output(channel)
        | InspectorMenu::AddSend(channel)
        | InspectorMenu::RetargetSend(channel, _)) = menu;
        if !self.vm.inspector_open() {
            return true;
        }
        match channel {
            Channel::Bus(id) => self.vm.selected_bus_id() != Some(id.as_str()),
            Channel::Track(id) => {
                self.vm.selected_bus_id().is_some()
                    || self.vm.selected_track_id() != Some(id.as_str())
            }
        }
    }

    /// Whether the open menu is a marker lane's whose marks are gone: its
    /// take no longer shown, its marker or note deleted, or every note or marker of
    /// its cluster (a remote delete sync applied); or a card's in the right
    /// panel, which lists it no more (a landing changed the selection). The
    /// view draws nothing for it then (`marker_menu`), as for a stale
    /// inspector menu, and it would still hold the page and pop open by
    /// itself at its old press if the marker came back.
    fn marker_menu_stale(&self) -> bool {
        let track_id = match &self.menu {
            Some(
                OpenMenu::Marker { track_id, .. }
                | OpenMenu::Note { track_id, .. }
                | OpenMenu::NoteCluster { track_id, .. }
                | OpenMenu::MarkerCluster { track_id, .. },
            ) => track_id,
            _ => return false,
        };
        let Some(take) = self.shown.vocal_takes.iter().find(|t| t.id == *track_id) else {
            return true;
        };
        match &self.menu {
            Some(OpenMenu::Marker {
                marker_id, listed, ..
            }) => {
                *listed && !self.panel_lists(RightTab::Techniques, track_id)
                    || !take.technique_markers.iter().any(|m| m.id == *marker_id)
            }
            Some(OpenMenu::Note {
                note_id, listed, ..
            }) => {
                *listed && !self.panel_lists(RightTab::Notes, track_id)
                    || !take.notes.iter().any(|n| n.id == *note_id)
            }
            Some(OpenMenu::NoteCluster { ids, .. }) => {
                !take.notes.iter().any(|n| ids.contains(&n.id))
            }
            Some(OpenMenu::MarkerCluster { ids, .. }) => {
                !take.technique_markers.iter().any(|m| ids.contains(&m.id))
            }
            _ => false,
        }
    }

    /// Whether the right panel lists, on its `tab`, the marks of the take
    /// `track_id`: the selected one's, or with none selected every take's
    /// notes.
    fn panel_lists(&self, tab: RightTab, track_id: &str) -> bool {
        let selected = self
            .vm
            .practice()
            .and_then(|p| super::selected_track_ref(&self.vm, p));
        self.vm.lyrics_open()
            && self.vm.right_tab() == tab
            && selected.map_or(tab == RightTab::Notes, |t| t.id == track_id)
    }

    /// The inspector's messages, and the dock summary's (`source` says
    /// which: they share the left panel's messages).
    fn inspector(&mut self, m: left_panel::Message, source: fn(String) -> Source, step: &mut Step) {
        if m.closes_menu() && matches!(self.menu, Some(OpenMenu::Inspector(_))) {
            self.menu = None;
        }
        use left_panel::Message as L;
        let fx = match m {
            L::ToggleInspectorPanel => self.vm.toggle_inspector_panel(),
            L::OpenMenu(menu) => {
                self.menu = Some(OpenMenu::Inspector(menu));
                return;
            }
            L::DismissMenu => return,
            L::HealSelectedAnalysis {
                spectrogram,
                metrics,
            } => self
                .vm
                .analysis_do(|a, h| a.heal_selected_analysis(spectrogram, metrics, h)),
            L::ShowDockTab(tab) => self.vm.analysis_do(|a, h| a.show_dock_tab(tab, h)),
            L::ToggleMute(id) => self.vm.mixer_do(|m, h| m.toggle_mute(h, &id)),
            L::ToggleSolo(id) => self.vm.mixer_do(|m, h| m.toggle_solo(h, &id)),
            L::SetTrackPanLive { track_id, pan } => {
                self.owe(Owed::TrackVolume(source(track_id.clone())));
                self.vm
                    .mixer_do(|m, h| m.set_track_pan_live(h, &track_id, pan))
            }
            L::SetTrackVolumeLive { track_id, volume } => {
                self.owe(Owed::TrackVolume(source(track_id.clone())));
                self.vm
                    .mixer_do(|m, h| m.set_track_volume_live(h, &track_id, volume))
            }
            L::CommitTrackVolume => {
                self.owed
                    .retain(|o| !matches!(o, Owed::TrackVolume(Source::Inspector(_))));
                self.vm.mixer_do(|m, _| m.commit_track_volume())
            }
            L::SetTrackBus { track_id, bus_id } => self
                .vm
                .mixer_do(|m, h| m.set_track_bus(h, &track_id, bus_id.as_deref())),
            L::AddTrackSend { track_id, bus_id } => self
                .vm
                .mixer_do(|m, h| m.add_track_send(h, &track_id, &bus_id)),
            L::RemoveTrackSend { track_id, slot } => self
                .vm
                .mixer_do(|m, h| m.remove_track_send(h, &track_id, slot)),
            L::SetTrackSendTarget {
                track_id,
                slot,
                bus_id,
            } => self
                .vm
                .mixer_do(|m, h| m.set_track_send_target(h, &track_id, slot, &bus_id)),
            L::SetTrackSendLevelLive {
                track_id,
                slot,
                level_db,
            } => {
                self.owe(Owed::Fx(source(track_id.clone())));
                self.vm.mixer_do(|m, h| {
                    m.set_track_send_level_live(h, &track_id, slot, level_db);
                })
            }
            L::ToggleBusMute(id) => self.vm.mixer_do(|m, h| m.toggle_bus_mute(h, &id)),
            L::ToggleBusSolo(id) => self.vm.mixer_do(|m, h| m.toggle_bus_solo(h, &id)),
            L::SetBusPanLive { bus_id, pan } => {
                self.owe(Owed::Fx(source(bus_id.clone())));
                self.vm.mixer_do(|m, h| m.set_bus_pan_live(h, &bus_id, pan))
            }
            L::SetBusVolumeLive { bus_id, volume } => {
                self.owe(Owed::Fx(source(bus_id.clone())));
                self.vm
                    .mixer_do(|m, h| m.set_bus_volume_live(h, &bus_id, volume))
            }
            L::SetBusOutput {
                bus_id,
                output_bus_id,
            } => self
                .vm
                .mixer_do(|m, h| m.set_bus_output(h, &bus_id, output_bus_id.as_deref())),
            L::AddBusSend {
                bus_id,
                target_bus_id,
            } => self
                .vm
                .mixer_do(|m, h| m.add_bus_send(h, &bus_id, &target_bus_id)),
            L::RemoveBusSend { bus_id, slot } => {
                self.vm.mixer_do(|m, h| m.remove_bus_send(h, &bus_id, slot))
            }
            L::SetBusSendTarget {
                bus_id,
                slot,
                target_bus_id,
            } => self
                .vm
                .mixer_do(|m, h| m.set_bus_send_target(h, &bus_id, slot, &target_bus_id)),
            L::SetBusSendLevelLive {
                bus_id,
                slot,
                level_db,
            } => {
                self.owe(Owed::Fx(source(bus_id.clone())));
                self.vm.mixer_do(|m, h| {
                    m.set_bus_send_level_live(h, &bus_id, slot, level_db);
                })
            }
            L::CommitFx => {
                self.owed
                    .retain(|o| !matches!(o, Owed::Fx(Source::Inspector(_))));
                self.vm.commit_fx()
            }
        };
        self.absorb(fx, step);
    }

    /// The FX panel's messages.
    fn fx(&mut self, m: fx_panel::Message, step: &mut Step) {
        let fx = match m {
            fx_panel::Message::SetTrackFxLive { id, fx } => {
                self.owe(Owed::Fx(Source::Inspector(id.clone())));
                self.vm.mixer_do(|m, h| m.set_track_fx_live(h, &id, fx))
            }
            fx_panel::Message::SetBusFxLive { id, fx } => {
                self.owe(Owed::Fx(Source::Inspector(id.clone())));
                self.vm.mixer_do(|m, h| m.set_bus_fx_live(h, &id, fx))
            }
            fx_panel::Message::CommitFx => {
                self.owed
                    .retain(|o| !matches!(o, Owed::Fx(Source::Inspector(_))));
                self.vm.commit_fx()
            }
            fx_panel::Message::ReorderTrackInserts { id, order } => self
                .vm
                .mixer_do(|m, h| m.reorder_track_inserts(h, &id, order)),
            fx_panel::Message::ReorderBusInserts { id, order } => self
                .vm
                .mixer_do(|m, h| m.reorder_bus_inserts(h, &id, order)),
            fx_panel::Message::KeepChain { id, fx } => {
                self.vm.mixer_do(|m, _| m.keep_chain(&id, fx))
            }
            fx_panel::Message::KeepSpace { id, reverb } => {
                self.vm.mixer_do(|m, _| m.keep_space(&id, reverb))
            }
        };
        self.absorb(fx, step);
    }

    /// The dock's mixer desk.
    fn mixer_desk(&mut self, m: mixer_strip::Message, step: &mut Step) {
        use mixer_strip::Message as X;
        let fx = match m {
            X::SelectTrack { id } => self.vm.select_track(&id),
            X::SelectTrackForMenu { id } => {
                // A clip selected on the take stays so, as on its lane.
                if self.vm.picked_track_id() == Some(id.as_str()) {
                    return;
                }
                self.vm.select_track(&id)
            }
            X::SelectBus { id } => {
                self.vm.select_bus(Some(&id));
                return;
            }
            X::ToggleMute { id } => self.vm.mixer_do(|m, h| m.toggle_mute(h, &id)),
            X::ToggleSolo { id } => self.vm.mixer_do(|m, h| m.toggle_solo(h, &id)),
            X::SetTrackVolumeLive { id, volume } => {
                self.owe(Owed::TrackVolume(Source::Mixer(Some(id.clone()))));
                self.vm
                    .mixer_do(|m, h| m.set_track_volume_live(h, &id, volume))
            }
            X::SetTrackPanLive { id, pan } => {
                self.owe(Owed::TrackVolume(Source::Mixer(Some(id.clone()))));
                self.vm.mixer_do(|m, h| m.set_track_pan_live(h, &id, pan))
            }
            X::CommitTrackVolume => {
                self.owed
                    .retain(|o| !matches!(o, Owed::TrackVolume(Source::Mixer(_))));
                self.vm.mixer_do(|m, _| m.commit_track_volume())
            }
            X::SetTrackBus { id, bus_id } => self
                .vm
                .mixer_do(|m, h| m.set_track_bus(h, &id, bus_id.as_deref())),
            X::TrackMenu { id, action } => return self.track_action_on(id, action, step),
            X::ToggleBusMute { id } => self.vm.mixer_do(|m, h| m.toggle_bus_mute(h, &id)),
            X::ToggleBusSolo { id } => self.vm.mixer_do(|m, h| m.toggle_bus_solo(h, &id)),
            X::SetBusVolumeLive { id, volume } => {
                self.owe(Owed::Fx(Source::Mixer(Some(id.clone()))));
                self.vm
                    .mixer_do(|m, h| m.set_bus_volume_live(h, &id, volume))
            }
            X::SetBusPanLive { id, pan } => {
                self.owe(Owed::Fx(Source::Mixer(Some(id.clone()))));
                self.vm.mixer_do(|m, h| m.set_bus_pan_live(h, &id, pan))
            }
            X::CommitFx => {
                self.owed
                    .retain(|o| !matches!(o, Owed::Fx(Source::Mixer(_))));
                self.vm.commit_fx()
            }
            X::SetBusOutput { id, output_bus_id } => self
                .vm
                .mixer_do(|m, h| m.set_bus_output(h, &id, output_bus_id.as_deref())),
            X::BusMenu { id, action } => return self.bus_action_on(id, action, step),
            X::CreateBus => {
                let fx = self.vm.mixer_do(|m, h| m.create_bus(h, ""));
                self.show_selected(step);
                fx
            }
            X::SetMasterVolumeLive { gain } => {
                self.owe(Owed::MasterVolume(Source::Mixer(None)));
                self.vm.mixer_do(|m, h| m.set_master_volume_live(h, gain))
            }
            X::CommitMasterVolume => {
                self.owed
                    .retain(|o| *o != Owed::MasterVolume(Source::Mixer(None)));
                self.vm.mixer_do(|m, _| m.commit_master_volume())
            }
            // The input strip's R and I: the toolbar's Record and input
            // monitoring.
            X::StartRecording => return self.transport(transport::Message::StartRecording, step),
            X::StopRecording => return self.transport(transport::Message::StopRecording, step),
            X::ToggleInputMonitor => {
                return self.transport(transport::Message::ToggleInputMonitor, step)
            }
            X::SetRecordGainDbLive { db } => {
                self.vm.app_settings().set_record_gain_db_live(db);
                return;
            }
            X::SetMonitorGainLive { gain } => {
                self.vm.app_settings().set_monitor_gain_live(gain);
                return;
            }
            X::CommitAudioGains => {
                // Persisting the settings blocks: off the UI thread.
                let settings = std::sync::Arc::clone(self.vm.app_settings());
                step.task(Task::perform(
                    crate::util::blocking(move || settings.commit_audio_gains()),
                    |_| Message::Done,
                ));
                return;
            }
        };
        self.absorb(fx, step);
    }

    fn dock(&mut self, m: bottom_dock::Message, step: &mut Step) {
        let fx = match m {
            bottom_dock::Message::ShowDockTab(tab) => {
                self.vm.analysis_do(|a, h| a.show_dock_tab(tab, h))
            }
            bottom_dock::Message::ToggleDock => self.vm.analysis_do(|a, h| a.toggle_dock(h)),
            bottom_dock::Message::Resize(height) => {
                self.vm.analysis_do(|a, _| a.set_dock_height(height))
            }
            bottom_dock::Message::Voiceprint(m) => match m {
                voiceprint::Message::Seek(to) => {
                    self.vm.seek(to);
                    return;
                }
                voiceprint::Message::SelectLive(on) => {
                    self.vm.analysis_do(|a, h| a.set_live_monitor(on, h))
                }
                voiceprint::Message::ImageRendered(done) => {
                    self.voiceprint.rendered(done);
                    return;
                }
            },
            bottom_dock::Message::Summary(m) => {
                return self.inspector(m, |id| Source::Mixer(Some(id)), step)
            }
            bottom_dock::Message::Mixer(m) => return self.mixer_desk(m, step),
            bottom_dock::Message::VocalTract(m) => match m {
                vocal_tract_view::Message::SelectLive(on) => {
                    self.vm.analysis_do(|a, h| a.set_live_monitor(on, h))
                }
                vocal_tract_view::Message::Frame(at) => {
                    self.vocal_tract
                        .update(vocal_tract_view::Message::Frame(at), at);
                    return;
                }
                m => {
                    self.vocal_tract.update(m, Instant::now());
                    return;
                }
            },
        };
        self.absorb(fx, step);
    }

    /// Whether the dock shows the Vocal tract tab.
    pub(super) fn vocal_tract_shown(&self) -> bool {
        let a = self.vm.analysis();
        a.dock_open() && a.dock_tab() == DockTab::VocalTract
    }

    /// Feeds the Vocal tract tab the engine's estimate for now, while it
    /// shows: on Live the mic's (the monitor estimates it only while the tab
    /// shows Live), else the selected take's at the playhead (its track asked
    /// for as the tab shows it, computed once on a worker), both for the body
    /// the selected take's voice suggests. The one place the
    /// tab meets the engine: its estimates go through the adapter
    /// (`vocal_tract_engine::pose_of`).
    fn feed_vocal_tract(&mut self, step: &mut Step) {
        let shown = self.vocal_tract_shown();
        let live = self.vm.analysis().live_monitor();
        if self.vm.analysis().live_vocal_tract_on() != (shown && live) {
            let fx = self
                .vm
                .analysis_do(|a, _| a.set_live_vocal_tract(shown && live));
            self.absorb(fx, step);
        }
        if !shown {
            return;
        }
        // Fit the singer: the body the selected take's voice suggests (once
        // per take, when its metrics are in), on Live as on Take.
        if self.vm.selected_track().is_some() {
            let fx = self
                .vm
                .analysis_do(|a, h| a.follow_suggested_vocal_tract_body(h));
            self.absorb(fx, step);
        }
        let now = Instant::now();
        let clock = self.vocal_tract.clock(live, self.vm.position(), now);
        // Whose voice it reads: a formant one voice's frame misses is not
        // filled in from another's.
        if live {
            self.vocal_tract.set_voice(vocal_tract_view::Voice::Live);
        } else if let Some(take) = self.vm.selected_track() {
            self.vocal_tract
                .set_voice(vocal_tract_view::Voice::Take(take.id.clone()));
        }
        if live {
            let analysis = self.vm.analysis();
            match analysis.live_vocal_tract() {
                Some(state) => {
                    // The tuner's note, once it has one.
                    let sung = Some(analysis.monitor().read().tuner_f0());
                    let sung = sung.filter(|hz| hz.is_finite());
                    let pose = vocal_tract_engine::pose_of(&state, sung);
                    self.vocal_tract.feed(Some(pose), clock, now);
                }
                None if analysis.live_vocal_tract_preparing() => {
                    self.vocal_tract.feed_preparing(true, clock, now)
                }
                // Ready, but no frame from the mic yet: with no input (no
                // device, no grant) none ever comes, and "Getting ready"
                // stayed for good.
                None => self.vocal_tract.feed_not_heard(clock, now),
            }
            return;
        }
        let selected = self.vm.selected_track();
        let readable = selected
            .as_ref()
            .is_some_and(|t| vocal_tract_engine::readable_take(t));
        if !readable {
            match selected {
                Some(take) if !take.is_backing() => self.vocal_tract.feed_no_audio(clock, now),
                Some(_) => self.vocal_tract.feed_backing(clock, now),
                None => self.vocal_tract.feed(None, clock, now),
            }
            return;
        }
        let fx = self.vm.analysis_do(|a, h| a.ensure_vocal_tract(h));
        self.absorb(fx, step);
        let voiceless = self
            .vm
            .with_analysis(|a, h| a.selected_metrics(h))
            .and_then(|m| voiceprint::no_voice_in(&m));
        if let Some(said) = voiceless {
            self.vocal_tract.feed_no_voice(said, clock, now);
            return;
        }
        let position = self.vm.position();
        let (track, state, note, unavailable, why) = self.vm.with_analysis(|a, h| {
            let (start, duration) = (a.analysis_start_ms(h), a.analysis_duration_ms(h));
            (
                a.selected_vocal_tract(h).is_some(),
                a.vocal_tract_at_playhead(h),
                a.selected_metrics(h)
                    .and_then(|m| voiceprint::playhead_note(position, duration, start, &m)),
                a.selected_metrics_unavailable(h) || a.vocal_tract_failed(h),
                a.no_analysis(h),
            )
        });
        match state {
            Some(state) => {
                let pose = vocal_tract_engine::pose_of(&state, note.map(|n| n.hz()));
                self.vocal_tract.feed(Some(pose), clock, now);
            }
            // The playhead outside the take: no voice there.
            None if track => {
                let rest = vocal_tract_engine::resting_pose();
                self.vocal_tract.feed(Some(rest), clock, now);
            }
            None if unavailable => self.vocal_tract.feed_unavailable(why, clock, now),
            None => self.vocal_tract.feed_preparing(false, clock, now),
        }
    }

    fn lyrics_message(&mut self, m: lyrics_panel::Message, step: &mut Step) {
        use lyrics_panel::Message as P;
        let fx = match m {
            P::SetRightTab(tab) => {
                self.vm.set_right_tab(match tab {
                    lyrics_panel::RightTab::Lyrics => RightTab::Lyrics,
                    lyrics_panel::RightTab::Notes => RightTab::Notes,
                    lyrics_panel::RightTab::Techniques => RightTab::Techniques,
                });
                return;
            }
            P::ToggleLyricsPanel => {
                self.vm.toggle_lyrics_panel();
                return;
            }
            P::SetLyricsMode(mode) => return self.set_lyrics_mode(mode, step),
            P::SetLyricsFocus(on) => {
                self.vm.set_lyrics_focus(on);
                // Left with the editor open (Escape, Exit focus): it takes
                // the keyboard back, which the press on Focus took out of
                // it. What was typed after went nowhere.
                if !on {
                    self.lyrics.give_focus_back();
                }
                return;
            }
            P::TogglePlay => return self.transport(transport::Message::TogglePlay, step),
            P::PasteLyrics => {
                let read = iced::clipboard::read();
                step.task(read.map(|text| Message::Lyrics(P::PastedLyrics(text))));
                return;
            }
            P::PastedLyrics(text) => {
                // "Paste lyrics" opened an empty editor, and the words still
                // had to be pasted by hand. Not over an editor opened since
                // (by its Edit button): that is a draft of its own.
                if self.vm.lyrics_mode() == LyricsMode::Edit {
                    return;
                }
                if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
                    self.vm.set_lyrics_draft(Some(text));
                }
                self.vm.set_lyrics_mode(LyricsMode::Edit);
                return;
            }
            P::BrowseImport => {
                step.task(lyrics_panel::browse_lyrics_file().map(Message::Lyrics));
                return;
            }
            P::ImportLyricsFromFile(path, via) => return self.import_lyrics_file(path, via, step),
            P::DropHover(hover) => {
                self.lyrics.drop_hover(hover);
                return;
            }
            P::EditorAction(action) => {
                if let Some(text) = self.lyrics.perform(action) {
                    self.vm.set_lyrics_draft(Some(text));
                }
                return;
            }
            P::ApplyEditedLyrics => {
                let ticket = {
                    let vm = &*self.vm;
                    let as_text = || vm.lyrics_as_text();
                    let data = panel_data(vm, &self.shown, &as_text, false);
                    self.lyrics.save_ticket(&data)
                };
                let Some(ticket) = ticket else {
                    return;
                };
                // Saved empty, the editor deleted every line and its time at
                // once, with nothing to go back to: asked first, as Clear is.
                if ticket.text().trim().is_empty() && self.vm.lyrics().iter().any(|l| !l.is_blank())
                {
                    let dialog = ConfirmDialog::new("Delete the lyrics?")
                        .body("The editor is empty: saving it deletes every line and its time. This cannot \
                             be undone.")
                        .confirm_label("Delete lyrics");
                    return self.ask(dialog, Asked::SaveEmptyLyrics(ticket), step);
                }
                return self.save_lyrics(ticket, step);
            }
            P::StampNextLyric => self.vm.stamp_next_lyric(),
            P::StampLyricAt(_) if !self.vm.times_lyrics() => {
                let original = self.vm.mixer().play_reference();
                let song = self.vm.practice();
                let why = if song.is_some_and(|p| p.plays_anything(original)) {
                    lyrics_panel::SYNC_PLAY_FIRST
                } else {
                    lyrics_panel::SYNC_NOTHING_TO_PLAY_HINT
                };
                // Once: a click on the next line does not say it anew.
                if self.snack() != Some(why) {
                    self.toast(why.to_string());
                }
                return;
            }
            P::StampLyricAt(index) => self.vm.stamp_lyric_at(index),
            P::ClearLyricTimes => return self.clear_lyric_times(step),
            P::SeekToLyric(line) => {
                self.vm.seek_to_lyric(&line);
                return;
            }
            P::Seek(to) => {
                self.vm.seek(to);
                return;
            }
            P::SelectTrack(id) => self.vm.select_track(&id),
            P::AddNote(track_id) => {
                let at = ms(self.vm.position());
                return self.add_note_at(track_id, at, None, step);
            }
            P::EditNote { track_id, note_id } => return self.edit_note(track_id, &note_id, step),
            P::AddTechnique(track_id) => {
                let at = ms(self.vm.position());
                return self.add_technique_at(track_id, at, None, step);
            }
            P::EditTechnique {
                track_id,
                marker_id,
            } => return self.edit_technique(track_id, &marker_id, step),
            P::MarkerMenu {
                track_id,
                marker_id,
            } => {
                self.menu = Some(OpenMenu::Marker {
                    track_id,
                    marker_id,
                    listed: true,
                });
                return;
            }
            P::NoteMenu { track_id, note_id } => {
                self.menu = Some(OpenMenu::Note {
                    track_id,
                    note_id,
                    listed: true,
                });
                return;
            }
            P::Toast(text) => {
                self.toast(text);
                return;
            }
            P::Scroll(start) => {
                let scroll = self.lyrics.start_scroll(start, Instant::now());
                step.task(scroll);
                return;
            }
            P::ScrollFrame(at) => {
                step.task(self.lyrics.scroll_frame(at));
                return;
            }
        };
        self.absorb(fx, step);
    }

    // ------------------------------------------------------------ drops

    /// `_guardedAudioDrop` and the zone's handler: never let a drop
    /// interleave with a recording finalize / separation / other busy
    /// mutation — both write the practice, so the import would clobber the
    /// just-recorded take (a lost update). Filters to supported audio, then
    /// imports it file by file.
    fn drop_files(
        &mut self,
        zone: DropZone,
        paths: Vec<PathBuf>,
        at_ms: Option<i64>,
        step: &mut Step,
    ) {
        // A take's drop lands at the playhead at the drop, or where the
        // caller took it earlier (the open panel can stay up for seconds
        // while playback runs on).
        let at = at_ms.unwrap_or_else(|| ms(self.vm.position()));
        // In the words every other refused edit uses ("Stop recording first",
        // "Wait for the take to finish saving", …).
        if self.refused(step) {
            return;
        }
        let paths: Vec<String> = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let audio: VecDeque<String> = paths.iter().filter(|p| is_audio_path(p)).cloned().collect();
        if audio.is_empty() {
            if !paths.is_empty() {
                self.toast(NO_AUDIO_IN_DROP.to_string());
            }
            return;
        }
        let id = self.next_run;
        self.next_run += 1;
        let not_all = audio.len() < paths.len();
        let kind = match zone {
            // The first file fills the empty backing slot (per the
            // Accompaniment / Original toggle); any remaining files become
            // new vocal takes. With only the Original there, the page opened
            // on it: the slot the drop is meant for is the Accompaniment's.
            DropZone::Backing => {
                let reference = self.vm.mixer().play_reference();
                let practice = self.vm.practice();
                let no_original = practice.is_some_and(|p| p.reference.is_none());
                let no_accompaniment = practice.is_some_and(|p| p.accompaniment.is_none());
                let (empty, slot) = if reference {
                    (no_original, slot_noun(true))
                } else {
                    (no_accompaniment, slot_noun(false))
                };
                let beside_original = reference && !no_original && no_accompaniment;
                RunKind::Backing {
                    taken: (!empty && !beside_original).then_some(slot),
                    beside_original,
                    picked: false,
                }
            }
            DropZone::NewTake => RunKind::NewTake,
            // Each file is added as a new clip on that take (never merged
            // into the existing clips), the first at the playhead and each
            // next one where the one before it ends, as a DAW lays out a
            // multi-file drop on one track. Positions come from the drop,
            // not from the playhead per file: each import waits for the one
            // before, and read per file, playback running on meanwhile spread
            // the files across the song. (Stacked at one spot instead, they
            // hid each other, and the lane's analysis kept only the last.)
            DropZone::Take(track_id) => RunKind::Clip {
                track_id,
                at_ms: at,
            },
        };
        let imports = self.vm.begin_imports(audio.len());
        let mut run = DropRun {
            id,
            kind,
            queue: audio,
            files: paths.len(),
            landed: 0,
            shown: false,
            why: not_all.then(|| ONLY_AUDIO.to_string()),
            beside_shown: false,
            imports,
        };
        if let RunKind::Backing {
            taken: None,
            beside_original,
            ..
        } = run.kind
        {
            let Some(first) = run.queue.pop_front() else {
                return;
            };
            run.imports.next_file();
            self.runs.push(run);
            let started = if self.vm.mixer().play_reference() && !beside_original {
                self.vm.add_reference(&first)
            } else {
                self.vm.add_accompaniment(&first)
            };
            self.await_call(started, Awaited::Drop(id), step);
            return;
        }
        self.runs.push(run);
        self.continue_run(id, step);
    }

    /// The next file of drop `id`, or its end.
    fn continue_run(&mut self, id: u64, step: &mut Step) {
        let Some(i) = self.runs.iter().position(|r| r.id == id) else {
            return;
        };
        if self.vm.deleted() {
            // Nobody misses the files of a song deleted after Back.
            self.runs.remove(i);
            return;
        }
        let run = &mut self.runs[i];
        if !run.queue.is_empty() && !run.imports.next_file() {
            run.queue.clear(); // Stopped from the page now open on the song.
        }
        let Some(path) = run.queue.pop_front() else {
            let run = self.runs.remove(i);
            if run.landed < run.files {
                // One file's own failure has said all there is.
                if run.files > 1 {
                    let song = self.vm.practice().filter(|_| self.disposed);
                    let said = imported_some(&run, song.map(|p| p.title.as_str()));
                    self.failed(said, step);
                }
            } else if let Some(why) = run.why {
                // Not about a file, then: another edit of the user's.
                self.failed(why, step);
            } else if let RunKind::Backing {
                taken: Some(slot), ..
            } = run.kind
            {
                // The lane lit up as the target, and the files then landed as
                // takes with nothing said. Said once they have all landed:
                // said first, an import's own toast replaced it.
                self.toast(backing_set_toast(slot, run.files));
            } else if run.beside_shown {
                self.toast(beside_original_toast(run.files).to_string());
            }
            return;
        };
        let started = match &run.kind {
            RunKind::Backing { .. } | RunKind::NewTake => self.vm.add_vocal_take(&path),
            RunKind::Clip { track_id, at_ms } => {
                let (track_id, at_ms) = (track_id.clone(), *at_ms);
                self.vm.add_clip_to_take(&track_id, &path, Some(at_ms))
            }
        };
        self.await_call(started, Awaited::Drop(id), step);
    }

    // ------------------------------------------------------- the editors

    /// `_addNoteAt`: adds a note at `start_ms` (a point) or across
    /// `start_ms..end_ms` (a range) — the lane passes a range when the user
    /// drags; the header, the menu and the right panel add one at the
    /// playhead.
    fn add_note_at(
        &mut self,
        track_id: String,
        start_ms: i64,
        end_ms: Option<i64>,
        step: &mut Step,
    ) {
        let editor = NoteEditor::new(
            None,
            millis(start_ms),
            end_ms.map(millis),
            normalize_marker_range,
        );
        step.task(editor.focus());
        self.open_editor();
        self.note_editor = Some((
            editor,
            NoteTarget::Add {
                track_id,
                start_ms,
                end_ms,
            },
        ));
    }

    /// `_editNote`.
    fn edit_note(&mut self, track_id: String, note_id: &str, step: &mut Step) {
        let Some(note) = self
            .vm
            .track_by_id(&track_id)
            .and_then(|t| t.notes.iter().find(|n| n.id == note_id).cloned())
        else {
            return;
        };
        let editor = NoteEditor::new(
            Some(&note),
            self.vm.position(),
            None,
            normalize_marker_range,
        );
        step.task(editor.focus());
        self.open_editor();
        self.note_editor = Some((
            editor,
            NoteTarget::Edit {
                track_id,
                note_id: note.id,
            },
        ));
    }

    fn note_editor_message(&mut self, m: note_editor::Message, step: &mut Step) {
        let Some((editor, target)) = self.note_editor.as_mut() else {
            return;
        };
        match editor.update(m) {
            note_editor::Step::Stay => {}
            // Cancel, Escape or a tap outside over unsaved text: asked
            // over the editor, as the lyrics editor's Cancel asks. Kept, the
            // editor takes the keyboard back, which the dialog (and the
            // press outside, as any press outside a field) took.
            note_editor::Step::AskDiscard => {
                let dialog = editor.discard_dialog();
                self.ask(dialog, Asked::DiscardNote, step);
            }
            // Delete is asked first, as removing a technique marker is (the
            // note went at once, with nothing to go back to), over the
            // editor: cancelled, the editor is as it was, its unsaved text
            // with it. Closed first, a cancel lost the text typed into it.
            note_editor::Step::Delete => {
                if let NoteTarget::Edit { track_id, note_id } = target.clone() {
                    self.ask_delete_note(track_id, note_id, step);
                }
            }
            note_editor::Step::Save(content) => {
                let saving = Awaited::NoteSave(editor.input_id());
                let started = match target.clone() {
                    NoteTarget::Add {
                        track_id,
                        start_ms,
                        end_ms,
                    } => self.vm.add_note(&track_id, start_ms, end_ms, &content),
                    NoteTarget::Edit { track_id, note_id } => {
                        self.vm.update_note_content(&track_id, &note_id, &content)
                    }
                };
                self.await_call(started, saving, step);
            }
            note_editor::Step::Closed => self.close_note_editor(),
        }
    }

    /// The note editor's Delete, and its menu's.
    fn ask_delete_note(&mut self, track_id: String, note_id: String, step: &mut Step) {
        let dialog = ConfirmDialog::new("Delete this note?")
            .body("This removes the note from this take. This cannot be undone.");
        self.ask(dialog, Asked::DeleteNote { track_id, note_id }, step);
    }

    /// The note editor closes, fading out where it was.
    fn close_note_editor(&mut self) {
        if let Some((editor, _)) = self.note_editor.take() {
            let mut motion = self.editor_motion.clone();
            motion.close(Instant::now());
            self.closing_editor = Some(Box::new((editor, motion)));
        }
    }

    /// `_addTechniqueAt`: the picker, titled as the technique will be kept
    /// (see the note editor), then the technique at `start_ms` (a point) or
    /// across `start_ms..end_ms`.
    fn add_technique_at(
        &mut self,
        track_id: String,
        start_ms: i64,
        end_ms: Option<i64>,
        step: &mut Step,
    ) {
        let (s, e) = normalize_marker_range(start_ms, end_ms);
        // Its time as its marker will read it everywhere: "at 0:15" here
        // read "0:15.1" in the marker's menu.
        let title = format!("Add technique {}", mark_time_phrase(s, e));
        self.picker_seq += 1;
        let seq = self.picker_seq;
        // An empty library offers the way to it, unless a take holds the
        // page. The techniques already marked just here show as added: a
        // second, identical marker is not added (the view model's
        // `add_technique`).
        let marked = self
            .vm
            .track_by_id(&track_id)
            .map(|t| techniques_marked_at(&t.technique_markers, s, e))
            .unwrap_or_default();
        let picker = TechniquePicker::new(title)
            .library_button(!self.vm.take_holds_screen())
            .marked(marked);
        step.task(picker.focus());
        self.picker_motion = DialogMotion::opening(Instant::now());
        self.closing_picker = None;
        self.picker = Some(OpenPicker {
            picker,
            seq,
            track_id,
            start_ms,
            end_ms,
        });
        let started = self.vm.available_techniques();
        self.await_call(started, Awaited::Techniques(seq), step);
    }

    fn picker_message(&mut self, m: technique_picker::Message, step: &mut Step) {
        let Some(open) = self.picker.as_mut() else {
            return;
        };
        let Some(picked) = open.picker.update(m) else {
            // Still open: the list follows the highlight Up and Down moved.
            step.task(open.picker.take_reveal().map(Message::TechniquePicker));
            return;
        };
        let Some(open) = self.picker.take() else {
            return;
        };
        let OpenPicker {
            picker,
            track_id,
            start_ms,
            end_ms,
            ..
        } = open;
        // Its empty state's button: the library over the page, as Home's
        // Techniques opens it; Back comes back here.
        if picker.opens_library() {
            step.update.navigation = Some(Navigation::Push(Route::Techniques));
        }
        let mut motion = self.picker_motion.clone();
        motion.close(Instant::now());
        self.closing_picker = Some(Box::new((picker, motion)));
        if let Some(t) = picked {
            let fx = self
                .vm
                .add_technique(&track_id, &t.id, &t.name, start_ms, end_ms);
            self.absorb(fx, step);
        }
    }

    /// The note editor opens: it comes in, over any going.
    fn open_editor(&mut self) {
        self.editor_motion = DialogMotion::opening(Instant::now());
        self.closing_editor = None;
    }

    /// Whether the note editor or the picker comes in or goes at `now`.
    pub(super) fn dialogs_animating(&self, now: Instant) -> bool {
        (self.note_editor.is_some() && self.editor_motion.is_animating(now))
            || (self.picker.is_some() && self.picker_motion.is_animating(now))
            || self
                .closing_editor
                .as_ref()
                .is_some_and(|c| c.1.is_animating(now))
            || self
                .closing_picker
                .as_ref()
                .is_some_and(|c| c.1.is_animating(now))
    }

    /// Whether the note editor's or the picker's motion wants frames at
    /// `now`: until a frame at or past its end has been handled, as only
    /// such a frame lets a closed one go ([`Self::dialog_frame`]). Judged by
    /// the clock alone, a last frame handled late stopped them short, and
    /// the dialog stayed drawn as a faded ghost.
    pub(super) fn wants_dialog_frames(&self, now: Instant) -> bool {
        self.dialogs_animating(now) || self.dialogs_animating(self.dialog_now)
    }

    /// A frame of the note editor's or the picker's motion: a closed one
    /// that has gone is dropped.
    fn dialog_frame(&mut self, at: Instant) {
        self.dialog_now = self.dialog_now.max(at);
        let now = self.dialog_now;
        if self
            .closing_editor
            .as_ref()
            .is_some_and(|c| c.1.is_gone(now))
        {
            self.closing_editor = None;
        }
        if self
            .closing_picker
            .as_ref()
            .is_some_and(|c| c.1.is_gone(now))
        {
            self.closing_picker = None;
        }
    }

    /// `_editTechnique`: asks to remove the marker.
    fn edit_technique(&mut self, track_id: String, marker_id: &str, step: &mut Step) {
        let Some(marker) = self.vm.track_by_id(&track_id).and_then(|t| {
            t.technique_markers
                .iter()
                .find(|m| m.id == marker_id)
                .cloned()
        }) else {
            return;
        };
        // By its technique's name now, as the marker reads, and its time
        // (or its range) as its menu reads it: a take's two Twang markers
        // read alike.
        let name = self.shown.technique_names.of(&marker).name;
        let at = mark_time_phrase(marker.position_ms, marker.end_ms);
        let dialog = ConfirmDialog::new(format!("Remove \u{201c}{name}\u{201d} {at}?"))
            .body("This removes the technique marker from this take. This cannot be undone.")
            .confirm_label("Remove");
        self.ask(
            dialog,
            Asked::RemoveTechnique {
                track_id,
                marker_id: marker.id,
            },
            step,
        );
    }

    // ---------------------------------------------- confirmations, prompts

    /// `_deleteTrack`: not asked to confirm an edit that would then be
    /// refused.
    fn delete_track(&mut self, track_id: &str, step: &mut Step) {
        if self.refused(step) {
            return;
        }
        let Some(track) = self.vm.track_by_id(track_id) else {
            return;
        };
        // A take is a take everywhere else on the page. What goes with it is
        // counted, as a clip's delete counts it: a take's read "its audio
        // and its notes", uncounted, and left out its technique markers,
        // which go too. A backing has no notes to lose (none can be added
        // to it): it said "and its notes" all the same.
        let audio = if track.is_backing() {
            "its audio file"
        } else {
            "its audio"
        };
        let body = removes(
            &format!("the {}", noun(&track)),
            (!track.clips.is_empty()).then_some(audio),
            track.notes.len(),
            track.technique_markers.len(),
        );
        let dialog = ConfirmDialog::new(format!("Delete \u{201c}{}\u{201d}?", track.display_name))
            .body(body);
        self.ask(dialog, Asked::DeleteTrack(track.id.clone()), step);
    }

    /// `_deleteClip`: asked first, as Delete take is: the clip's audio file
    /// goes with it, and on a one-clip take that is all the take's audio and
    /// its notes.
    fn delete_clip(&mut self, track_id: String, clip_id: String, step: &mut Step) {
        if self.refused(step) {
            return;
        }
        // Named by its take and start: over overlapping clips "Delete this
        // clip?" did not say which.
        let clip = self.vm.track_by_id(&track_id).and_then(|t| {
            let start = t.clip_by_id(&clip_id)?.start_ms;
            let others = t.clips.iter().filter(|c| c.id != clip_id);
            Some(format!(
                "the clip at {} on \u{201c}{}\u{201d}",
                clip_start_label(start, others.map(|c| c.start_ms)),
                t.display_name
            ))
        });
        // What goes with it, counted: "the notes inside it" read as every
        // note under the clip, though another clip's notes there stay.
        let (notes, markers) = self.vm.clip_marks(&track_id, &clip_id);
        let dialog = ConfirmDialog::new("Delete this clip?").body(removes(
            clip.as_deref().unwrap_or("the clip"),
            Some("its audio file"),
            notes,
            markers,
        ));
        self.ask(dialog, Asked::DeleteClip { track_id, clip_id }, step);
    }

    /// `_renameTrack`: offers the take's name as it is now.
    fn rename_track(&mut self, track_id: &str, step: &mut Step) {
        let Some(track) = self.vm.track_by_id(track_id) else {
            return;
        };
        let mut prompt = rename_dialog(&track.display_name);
        prompt.title = format!("Rename {}", noun(&track));
        prompt.hint = match lane_names::backing_label(&track) {
            None => "Take name".to_string(),
            Some(_) => "Name".to_string(),
        };
        self.ask(prompt, Asked::RenameTrack(track.id.clone()), step);
    }

    /// "Merge with take below": asked first only where the lower take's mixer
    /// settings are not the upper one's, which the merged lane keeps.
    fn merge_down(&mut self, track_id: &str, step: &mut Step) {
        // Not asked, then refused.
        if self.refused(step) {
            return;
        }
        let Some(takes) = self.vm.merge_question(track_id) else {
            let fx = self.vm.merge_track_down(track_id);
            return self.absorb(fx, step);
        };
        let dialog = ConfirmDialog::new(format!(
            "Merge \u{201c}{}\u{201d} into \u{201c}{}\u{201d}?",
            takes.bottom_name, takes.top_name
        ))
        .body(format!(
            "Its clips keep their place and take on the mixer settings and effects of \
             \u{201c}{}\u{201d}. This cannot be undone.",
            takes.top_name
        ))
        .confirm_label("Merge")
        // Not a red button that Return leaves alone, as the deletes' are: no
        // clip, note or marker goes, only the lower take's mix, as the
        // question says. That goes for good, so no run of clicks answers it.
        .destructive(false);
        self.ask(dialog, Asked::Merge(takes), step);
    }

    /// `_separateBacking`.
    fn separate(&mut self, track_id: &str, step: &mut Step) {
        if self.refused(step) {
            return; // as _deleteTrack
        }
        let reseparate = self.vm.can_reseparate();
        // A backing the user imported is replaced too, and the
        // first-extraction copy did not say so. Either way the new one comes
        // as an import does: what the old one's lane was set to goes with
        // it. (No notes: a backing has none.)
        let replaces_import = !reseparate
            && self
                .vm
                .practice()
                .is_some_and(|p| p.accompaniment.is_some());
        let dialog = ConfirmDialog::new(if reseparate {
            "Re-extract the backing track?"
        } else {
            "Extract the backing track?"
        })
        .icon(crate::ui::core::icons::Icon::WandSparkles)
        .body(if reseparate {
            "Extracts it from the original again. This takes a minute or two. The backing track \
             there now is replaced by the new one, and its name, color, level and pan go with it. \
             This cannot be undone."
        } else if replaces_import {
            "Pulls the instrumental out of the original to sing over. The original stays as it \
             is. This takes a minute or two. The backing track there now is replaced, and its \
             audio file, name, color, level and pan go with it. This cannot be undone."
        } else {
            "Pulls the instrumental out of the original to sing over. The original stays as it \
             is. This takes a minute or two."
        })
        .confirm_label(if reseparate {
            "Re-extract"
        } else if replaces_import {
            "Replace backing track"
        } else {
            "Extract backing track"
        });
        let dialog = if reseparate || replaces_import {
            dialog
        } else {
            dialog.harmless()
        };
        self.ask(dialog, Asked::Separate(track_id.to_string()), step);
    }

    /// Sync's Clear: asked first, as Delete take is. One click took every
    /// line's tap time at once, saved, with nothing to go back to (Clear sits
    /// beside Done). With no line timed there is nothing to lose.
    fn clear_lyric_times(&mut self, step: &mut Step) {
        if !self.vm.lyrics().iter().any(|l| l.time_ms.is_some()) {
            let fx = self.vm.clear_lyric_times();
            return self.absorb(fx, step);
        }
        let dialog = ConfirmDialog::new("Clear all line times?")
            .body("Every line loses its time, and you tap the lines again from the first. This cannot \
                 be undone.")
            .confirm_label("Clear times");
        self.ask(dialog, Asked::ClearLyricTimes, step);
    }

    /// A lyrics file dropped or picked: asked first over the lyrics there
    /// are, as Clear is. The import took every line and its tap time at
    /// once, saved, with nothing to go back to. With no lyrics there is
    /// nothing to lose. What cannot be imported is turned away before the
    /// question: a file of another type at once, in the words of how it came
    /// (a song picked in the open panel was asked "Replace the current
    /// lyrics?", then, replaced, refused with "Drop a .lrc or .txt lyrics
    /// file."), and one that holds no lyrics once it is read, off this
    /// thread.
    fn import_lyrics_file(
        &mut self,
        path: PathBuf,
        via: lyrics_panel::LyricsFileVia,
        step: &mut Step,
    ) {
        use lyrics_panel::LyricsFileVia as Via;
        if lyrics_file_extension(&path).is_none() {
            let refusal = match via {
                Via::Chosen => CHOOSE_A_LYRICS_FILE,
                Via::Dropped | Via::DroppedWithOthers => DROP_A_LYRICS_FILE,
            };
            return self.toast(refusal.to_string());
        }
        let only = (via == Via::DroppedWithOthers)
            .then(|| path.file_name().unwrap_or_default().to_string_lossy());
        let only = only.map(|name| format!("Only \u{201C}{name}\u{201D} was read."));
        // One file at a time, the last one given.
        self.awaiting
            .retain(|_, awaited| !matches!(awaited, Awaited::LyricsFile(_)));
        let started = self.vm.read_lyrics_file(&path.to_string_lossy());
        self.await_call(started, Awaited::LyricsFile(only), step);
    }

    /// The `lines` of a lyrics file, read: they replace the lyrics, asked
    /// first where there are any. `only` says that this one was read of
    /// several dropped together. The question says so itself: a snack bar
    /// behind it is too dim to read, and gone before the answer.
    fn lyrics_file_read(&mut self, lines: Vec<LyricLine>, only: Option<String>, step: &mut Step) {
        let lyrics = self.vm.lyrics().iter().any(|l| !l.is_blank());
        // Closed since: nobody is left to answer, and the lyrics stay.
        if self.disposed && lyrics {
            return self.lyrics_file_lost(", which has lyrics already", step);
        }
        // Lyrics typed into the editor and not saved yet are lost too (closed,
        // the page has asked about them).
        if lyrics || !self.disposed && self.unsaved_lyrics() {
            let whose = only.map_or("The file\u{2019}s".into(), |only| format!("{only} Its"));
            let dialog = ConfirmDialog::new("Replace the current lyrics?")
                .body(format!(
                    "{whose} lyrics replace every line here, and their times. This cannot be \
                     undone."
                ))
                .confirm_label("Replace");
            return self.ask(dialog, Asked::ImportLyrics(lines), step);
        }
        if let Some(only) = only {
            self.toast(format!("{only} Lyrics come from one file at a time."));
        }
        self.import_lyrics_now(lines, step);
    }

    /// The page was closed while a lyrics file was read, and it was not
    /// imported, for `why`: said, where it went without a word.
    fn lyrics_file_lost(&mut self, why: &str, step: &mut Step) {
        let song = self.vm.practice().map(|p| p.title.clone());
        // Nobody misses the lyrics of a song deleted since.
        if let Some(song) = song.filter(|_| !self.vm.deleted()) {
            let said =
                format!("The lyrics file wasn\u{2019}t imported into \u{201C}{song}\u{201D}{why}.");
            self.failed(said, step);
        }
    }

    /// Lets go of the selected clip, its take staying selected.
    fn deselect_clip(&mut self, step: &mut Step) {
        // Selecting the clip's take lets go of the clip.
        if let (Some(track), Some(_)) = (self.vm.selected_track_id(), self.vm.selected_clip_id()) {
            let track = track.to_string();
            let fx = self.vm.select_track(&track);
            self.absorb(fx, step);
        }
    }

    /// The Lyrics tab's mode. Leaving the editor (Cancel, the toolbar's
    /// toggles) drops its draft: over text that differs from the lyrics, it
    /// asks first, as the technique editor's Cancel does. It threw the edits
    /// away without a word.
    fn set_lyrics_mode(&mut self, mode: lyrics_panel::LyricsMode, step: &mut Step) {
        if mode != lyrics_panel::LyricsMode::Edit && self.unsaved_lyrics() {
            let dialog = discard_lyrics_dialog();
            return self.ask(dialog, Asked::DiscardLyricsDraft(mode), step);
        }
        self.vm.set_lyrics_mode(match mode {
            lyrics_panel::LyricsMode::Read => LyricsMode::Read,
            lyrics_panel::LyricsMode::Edit => LyricsMode::Edit,
            lyrics_panel::LyricsMode::Sync => LyricsMode::Sync,
        });
    }

    /// Whether the lyrics editor holds text the lyrics do not, typed or
    /// pasted: on another tab too, where it waits as a draft. Not while its
    /// Save is landing (the page, or the quit, waits for that).
    pub(super) fn unsaved_lyrics(&self) -> bool {
        let saving = |draft: &str| {
            self.awaiting
                .values()
                .any(|a| matches!(a, Awaited::LyricsSave(ticket) if ticket.text() == draft))
        };
        self.vm.lyrics_mode() == LyricsMode::Edit
            && self
                .vm
                .lyrics_draft()
                .is_some_and(|draft| draft != self.vm.lyrics_as_text() && !saving(draft))
    }

    /// "Keep editing" over the text a Back or a quit would have lost: the
    /// note editor, over the page already, takes the keyboard back; the
    /// lyrics editor is brought out from behind another tab, the closed
    /// panel or the Focus view, and takes it.
    pub(super) fn show_unsaved(&mut self) -> Step {
        let mut step = Step::new();
        if let Some((editor, _)) = self.note_editor.as_ref().filter(|(e, _)| e.unsaved()) {
            step.task(editor.focus());
        } else if self.unsaved_lyrics() {
            self.vm.set_lyrics_focus(false);
            if !self.vm.lyrics_open() {
                self.vm.toggle_lyrics_panel();
            }
            self.vm.set_right_tab(RightTab::Lyrics);
            self.lyrics.give_focus_back();
        }
        self.refresh(&mut step);
        self.vm.keep_view_state();
        step
    }

    /// The editor's Save: its text applied, the editor told when it lands.
    fn save_lyrics(&mut self, ticket: lyrics_panel::SaveTicket, step: &mut Step) {
        let started = self.vm.apply_edited_lyrics(ticket.text());
        self.await_call(started, Awaited::LyricsSave(ticket), step);
    }

    fn import_lyrics_now(&mut self, lines: Vec<LyricLine>, step: &mut Step) {
        let ticket = {
            let vm = &*self.vm;
            let as_text = || vm.lyrics_as_text();
            let data = panel_data(vm, &self.shown, &as_text, false);
            self.lyrics.begin_import(&data)
        };
        let started = self.vm.import_lyric_lines(lines);
        self.await_call(started, Awaited::LyricsImport(ticket), step);
    }

    /// Asks for the practice's new title, as Home's card menu does.
    fn rename_practice(&mut self, step: &mut Step) {
        let Some(practice) = self.vm.practice() else {
            return;
        };
        let prompt = rename_practice_dialog(&practice.title);
        self.ask(prompt, Asked::RenamePractice, step);
    }

    /// Asks for a bus's new name, over `current`: not another bus's, which
    /// the output and send menus list buses by alone. The name it has may
    /// stay, though another has it too (another device can bring one): the
    /// dialog opened refusing it before anything was typed.
    fn rename_bus_prompt(&self, bus_id: &str, current: &str) -> StudioPrompt {
        let practice = self.vm.practice();
        let own = practice.and_then(|p| p.bus_by_id(Some(bus_id)));
        let taken = practice
            .into_iter()
            .flat_map(|p| p.fx_buses.iter())
            .filter(|b| own.is_none_or(|own| !same_name(&b.name, &own.name)))
            .map(|b| (b.name.clone(), bus_name_taken(&b.name)));
        let mut prompt = rename_dialog(current).taken(taken.collect::<Vec<_>>());
        prompt.title = "Rename bus".to_string();
        prompt.hint = "Bus name".to_string();
        prompt
    }

    /// Asks for a new interpretation's name, over `name`.
    fn new_interpretation_prompt(&self, name: &str) -> StudioPrompt {
        let mut prompt = rename_dialog(name).taken(self.interpretation_names(None));
        prompt.title = "New interpretation".to_string();
        prompt.hint = "e.g. Tender, Powerful".to_string();
        prompt.confirm_label = "Create".to_string();
        prompt
    }

    /// Asks for the interpretation `id`'s new name, over `current`.
    fn rename_interpretation_prompt(&self, id: &str, current: &str) -> StudioPrompt {
        let mut prompt = rename_dialog(current).taken(self.interpretation_names(Some(id)));
        prompt.title = "Rename interpretation".to_string();
        prompt.hint = "Interpretation name".to_string();
        prompt
    }

    /// The prompt a typed `name` goes back to when it may not be taken after
    /// all: it held the names that were taken as it opened, and another
    /// device may have brought `name` since. It opens again over the name,
    /// saying why. The model refuses the name too, but only in a toast,
    /// the dialog closed and the name typed into it gone.
    fn asked_again(&self, asked: &Asked, name: &str) -> Option<StudioPrompt> {
        let practice = self.vm.practice()?;
        let prompt = match asked {
            Asked::RenameBus(id) => {
                practice.bus_by_id(Some(id))?;
                self.rename_bus_prompt(id, name)
            }
            Asked::NewInterpretation => self.new_interpretation_prompt(name),
            Asked::RenameInterpretation(id) => {
                practice.versions.iter().find(|v| v.id == *id)?;
                self.rename_interpretation_prompt(id, name)
            }
            _ => return None,
        };
        prompt.refusal(name).is_some().then_some(prompt)
    }

    fn answered(&mut self, asked: Asked, result: DialogResult, step: &mut Step) {
        self.dialogs_open = self.dialogs_open.saturating_sub(1);
        let confirmed = result.confirmed();
        // Asked from the lyrics editor's own controls (Save, an import into
        // it) and cancelled: the editor, still open, takes the keyboard back.
        if !confirmed
            && matches!(
                asked,
                Asked::SaveEmptyLyrics(_) | Asked::ImportLyrics(_) | Asked::DiscardLyricsDraft(_)
            )
        {
            self.lyrics.give_focus_back();
        }
        if let DialogResult::Text(Some(name)) = &result {
            if let Some(prompt) = self.asked_again(&asked, name) {
                return self.ask(prompt, asked, step);
            }
        }
        let fx = match asked {
            Asked::DeleteTrack(id) if confirmed => self.vm.delete_track(&id),
            Asked::DeleteClip { track_id, clip_id } if confirmed => {
                self.vm.delete_clip(&track_id, &clip_id)
            }
            Asked::RenameTrack(id) => match result.text() {
                Some(name) => self.vm.rename_track(&id, &name),
                None => return,
            },
            Asked::Merge(takes) if confirmed => self.vm.merge_asked(&takes),
            Asked::RenamePractice => match result.text() {
                Some(title) => self.vm.rename_practice(&title),
                None => return,
            },
            Asked::Separate(id) if confirmed => self.vm.separate_backing(&id),
            Asked::RemoveTechnique {
                track_id,
                marker_id,
            } if confirmed => self.vm.delete_technique_marker(&track_id, &marker_id),
            Asked::RenameBus(id) => match result.text() {
                Some(name) => self.vm.mixer_do(|m, h| m.rename_bus(h, &id, &name)),
                None => return,
            },
            Asked::DeleteBus(id) if confirmed => self.vm.mixer_do(|m, h| m.delete_bus(h, &id)),
            Asked::NewInterpretation => match result.text() {
                Some(name) => self.vm.versions_do(|v, h| v.create(&name, h)),
                None => return,
            },
            Asked::RenameInterpretation(id) => match result.text() {
                Some(name) => self.vm.versions_do(|v, h| v.rename(&id, &name, h)),
                None => return,
            },
            Asked::DeleteInterpretation(id) if confirmed => {
                self.vm.versions_do(|v, h| v.delete(&id, h))
            }
            Asked::ClearLyricTimes if confirmed => self.vm.clear_lyric_times(),
            Asked::ImportLyrics(lines) if confirmed => return self.import_lyrics_now(lines, step),
            Asked::SaveEmptyLyrics(ticket) if confirmed => return self.save_lyrics(ticket, step),
            Asked::DiscardLyricsDraft(mode) if confirmed => {
                // Asked over the editor: left as it was asked, if it is
                // still open (a save landing meanwhile closed it).
                if self.vm.lyrics_mode() == LyricsMode::Edit {
                    self.vm.set_lyrics_draft(None);
                    self.set_lyrics_mode(mode, step);
                }
                return;
            }
            // Asked over the note editor: it goes with the note (or its
            // unsaved text); kept, it takes the keyboard back, which the
            // dialog's press took.
            Asked::DeleteNote { track_id, note_id } if confirmed => {
                self.close_note_editor();
                self.vm.delete_note(&track_id, &note_id)
            }
            Asked::DiscardNote if confirmed => {
                self.close_note_editor();
                return;
            }
            Asked::DeleteNote { .. } | Asked::DiscardNote => {
                if let Some((editor, _)) = &self.note_editor {
                    step.task(editor.focus());
                }
                return;
            }
            _ => return,
        };
        self.absorb(fx, step);
    }

    // ------------------------------------------------------------- menus

    /// A row of the lane menu: the menu closes, then the action runs on the
    /// take as the practice holds it now (a lane body kept from before a
    /// rename handed in the take as it was: the Rename dialog then offered
    /// the old name).
    fn track_action(&mut self, action: TrackAction, step: &mut Step) {
        let Some(OpenMenu::Track(id)) = self.menu.take() else {
            return;
        };
        self.track_action_on(id, action, step);
    }

    /// A lane menu's `action` on take `id`: from its lane's menu, or its
    /// mixer strip's (`mixer_strip::Message::TrackMenu`).
    fn track_action_on(&mut self, id: String, action: TrackAction, step: &mut Step) {
        let Some(track) = self.vm.track_by_id(&id) else {
            return;
        };
        let fx = match action {
            TrackAction::PickColor(value) => self.vm.set_track_color(&id, value),
            TrackAction::Rename => return self.rename_track(&id, step),
            TrackAction::Separate => return self.separate(&id, step),
            TrackAction::Export => self.vm.export_track_audio(&id),
            TrackAction::AddNote => {
                let at = ms(self.vm.position());
                return self.add_note_at(id, at, None, step);
            }
            TrackAction::AddTechnique => {
                let at = ms(self.vm.position());
                return self.add_technique_at(id, at, None, step);
            }
            TrackAction::AddClip => {
                // Refused before the open panel, not after a file was picked
                // in it.
                if self.refused(step) {
                    return;
                }
                // "At playhead" means where it was at the tap: the open
                // panel can stay up for seconds while playback runs on.
                let at = ms(self.vm.position());
                step.picks
                    .push((DropZone::Take(track.id.clone()), Some(at)));
                return;
            }
            TrackAction::Duplicate => self.vm.duplicate_track(&id),
            TrackAction::Split => self.vm.split_track_at_playhead(&id),
            TrackAction::MergeDown => return self.merge_down(&id, step),
            TrackAction::Reanalyze => self.vm.reanalyze_track(&id),
            TrackAction::Delete => return self.delete_track(&id, step),
        };
        self.absorb(fx, step);
    }

    /// A row of the clip menu.
    fn clip_action(&mut self, action: ClipAction, step: &mut Step) {
        let Some(OpenMenu::Clip { track_id, clip_id }) = self.menu.take() else {
            return;
        };
        match action {
            ClipAction::Delete => self.ask_delete_clip(track_id, clip_id, step),
            ClipAction::Export => {
                let fx = self.vm.export_clip_audio(&track_id, &clip_id);
                self.absorb(fx, step);
            }
        }
    }

    /// A row of a marker lane's menu: a cluster's entry opens its note, or
    /// its marker's menu; a note's menu opens its note or asks to delete
    /// it; a marker's menu opens its technique in the
    /// library (as the rest of the app reaches it, so Back returns here) or
    /// asks to remove it.
    fn marker_action(&mut self, action: MarkerAction, step: &mut Step) {
        let track_id = match self.menu.take() {
            Some(
                OpenMenu::NoteCluster { track_id, .. }
                | OpenMenu::MarkerCluster { track_id, .. }
                | OpenMenu::Marker { track_id, .. }
                | OpenMenu::Note { track_id, .. },
            ) => track_id,
            other => {
                self.menu = other;
                return;
            }
        };
        match action {
            MarkerAction::EditNote(id) => self.edit_note(track_id, &id, step),
            MarkerAction::DeleteNote(id) => self.ask_delete_note(track_id, id, step),
            MarkerAction::ShowMarker(marker_id) => {
                self.menu = Some(OpenMenu::Marker {
                    track_id,
                    marker_id,
                    listed: false,
                });
            }
            MarkerAction::OpenTechnique(id) => {
                step.update.navigation = Some(Navigation::Push(Route::Technique { id }));
            }
            MarkerAction::RemoveMarker(id) => self.edit_technique(track_id, &id, step),
        }
    }

    /// The clip menu's Delete, and the Delete key's on the selected clip. A
    /// backing lane is its one clip: deleting it deletes the lane, so it
    /// asks as Delete does (the clip's dialog spoke of the clip alone).
    fn ask_delete_clip(&mut self, track_id: String, clip_id: String, step: &mut Step) {
        let Some(track) = self.vm.track_by_id(&track_id) else {
            return;
        };
        if track.is_backing() {
            self.delete_track(&track_id, step);
        } else {
            self.delete_clip(track_id, clip_id, step);
        }
    }

    /// Scrolls to the bus just added, which is selected.
    fn show_selected(&self, step: &mut Step) {
        if let Some(id) = self.vm.selected_bus_id() {
            Self::show_added(id, step);
        }
    }

    /// Scrolls to the take `id` just added: by the button, as another's copy
    /// or its second half, by REC, which recorded where nothing showed it, or
    /// the first that files imported at once make. Once, as it comes, so a scroll of the user's after it stays;
    /// and never under a lane they are dragging.
    fn take_added(&mut self, id: &str, imported: bool, step: &mut Step) {
        // The user's own can come between those of a drop.
        let run = self.runs.last_mut().filter(|_| imported);
        let one_is_shown = run.is_some_and(|run| std::mem::replace(&mut run.shown, true));
        if !self.disposed && !one_is_shown && self.lane_drag.is_none() {
            Self::show_added(id, step);
        }
    }

    /// Scrolls to the take or the bus `id` just added: the lanes to its
    /// lane, and the mixer to its strip. Added out of view, it left no trace
    /// of the click.
    fn show_added(id: &str, step: &mut Step) {
        step.task(in_view::show(super::view::lane_id(id)));
        step.task(in_view::show(mixer_strip::strip_id(id)));
    }

    /// A row of a bus lane's menu.
    fn bus_action(&mut self, action: BusAction, step: &mut Step) {
        let Some(OpenMenu::Bus(id)) = self.menu.take() else {
            return;
        };
        self.bus_action_on(id, action, step);
    }

    /// A bus menu's `action` on bus `id`: from its lane's menu, or its mixer
    /// strip's (`mixer_strip::Message::BusMenu`).
    fn bus_action_on(&mut self, id: String, action: BusAction, step: &mut Step) {
        let Some(bus) = self
            .vm
            .practice()
            .and_then(|p| p.fx_buses.iter().find(|b| b.id == id).cloned())
        else {
            return;
        };
        let fx = match action {
            BusAction::PickColor(value) => self.vm.mixer_do(|m, h| m.set_bus_color(h, &id, value)),
            BusAction::Rename => {
                let prompt = self.rename_bus_prompt(&id, &bus.name);
                return self.ask(prompt, Asked::RenameBus(id), step);
            }
            BusAction::Duplicate => {
                let fx = self.vm.mixer_do(|m, h| m.duplicate_bus(h, &id));
                self.show_selected(step);
                fx
            }
            BusAction::Delete => {
                let Some(practice) = self.vm.practice() else {
                    return;
                };
                let dialog = confirm_delete_bus(practice, &bus);
                self.ask(dialog, Asked::DeleteBus(id), step);
                return;
            }
        };
        self.absorb(fx, step);
    }

    /// The names a create or a rename of an interpretation may not take:
    /// every other interpretation's, each with why. The menu lists them by
    /// name alone. The name of the one `renamed` may stay, though another
    /// has it too ([`Self::rename_bus_prompt`]).
    fn interpretation_names(&self, renamed: Option<&str>) -> Vec<(String, String)> {
        let versions = || self.vm.practice().into_iter().flat_map(|p| &p.versions);
        let own = versions().find(|v| Some(v.id.as_str()) == renamed);
        versions()
            .filter(|v| own.is_none_or(|own| !same_name(&v.name, &own.name)))
            .map(|v| (v.name.clone(), interpretation_name_taken(&v.name)))
            .collect()
    }

    /// A row of the interpretation dropdown.
    fn interpretation_action(&mut self, action: InterpretationAction, step: &mut Step) {
        if self.menu.take() != Some(OpenMenu::Interpretations) {
            return;
        }
        let active = self.vm.practice().and_then(|p| p.active_version().cloned());
        match action {
            InterpretationAction::SetActive(id) => {
                let fx = self.vm.versions_do(|v, h| v.set_active(&id, h));
                self.absorb(fx, step);
            }
            InterpretationAction::Create => {
                // Not asked, then refused.
                let mut refuses = false;
                let fx = self.vm.versions_do(|v, h| {
                    refuses = v.refuses_create(h);
                    Vec::new()
                });
                self.absorb(fx, step);
                if refuses {
                    return;
                }
                let next = InterpretationsController::next_default_name(self.vm.practice());
                let prompt = self.new_interpretation_prompt(&next);
                self.ask(prompt, Asked::NewInterpretation, step);
            }
            InterpretationAction::Rename => {
                let Some(a) = active else {
                    return;
                };
                let prompt = self.rename_interpretation_prompt(&a.id, &a.name);
                self.ask(prompt, Asked::RenameInterpretation(a.id.clone()), step);
            }
            InterpretationAction::Delete => {
                let Some(a) = active else {
                    return;
                };
                // Not asked, then refused.
                if self.refused(step) {
                    return;
                }
                // What goes with it, counted, as a take's delete counts it:
                // "all of its takes" did not say how many, nor that their
                // notes and technique markers go too.
                let takes: Vec<_> = self
                    .vm
                    .practice()
                    .map(|p| p.vocal_tracks.iter())
                    .into_iter()
                    .flatten()
                    .filter(|t| t.version_id.as_deref() == Some(a.id.as_str()))
                    .collect();
                let body = removes_counted(
                    &[Some("the interpretation")],
                    &[
                        (takes.len(), "take", "takes"),
                        (takes.iter().map(|t| t.notes.len()).sum(), "note", "notes"),
                        (
                            takes.iter().map(|t| t.technique_markers.len()).sum(),
                            "technique marker",
                            "technique markers",
                        ),
                    ],
                );
                let dialog =
                    ConfirmDialog::new(format!("Delete \u{201c}{}\u{201d}?", a.name)).body(body);
                self.ask(dialog, Asked::DeleteInterpretation(a.id.clone()), step);
            }
        }
    }

    // ------------------------------------------------- after every update

    /// What Dart's rebuild did, after the frame: the engine's events, the
    /// heals the dock and the inspector asked, the FX panel's readings, the
    /// spectrogram images and the lyrics panel.
    pub(super) fn refresh(&mut self, step: &mut Step) {
        self.vm.drain_engine_events();
        if self.vm.practice().is_none() {
            // The library's names are not the practice's: read before it
            // loaded, they stay.
            self.shown = super::Shown {
                technique_names: std::mem::take(&mut self.shown.technique_names),
                ..super::Shown::default()
            };
            self.lane_images.clear();
            self.voiceprint.clear();
            return;
        }
        self.settle_owed(false, step);
        self.keep_dock_layout(step);
        if self.inspector_menu_stale() {
            self.menu = None;
        }
        // The dock asks again for what its tab shows that the cache let go.
        let dock_heals = self.vm.with_analysis(|a, h| {
            bottom_dock::heals(
                a.dock_open(),
                a.dock_shows_take(),
                a.live_monitor(),
                a.selected_analysis_incomplete(h),
            )
        });
        if dock_heals {
            let fx = self
                .vm
                .analysis_do(|a, h| a.heal_selected_analysis(None, None, h));
            self.absorb(fx, step);
        }
        // The inspector is always visible, so it asks for the metrics it
        // shows itself.
        let lacks_metrics = self
            .vm
            .with_analysis(|a, h| a.lacks_analysis(false, true, h));
        let selected = self.vm.selected_track();
        let heal = Inspector {
            open: self.vm.inspector_open(),
            selected_track: selected.as_deref(),
            missing: false,
            recorded_into: false,
            selected_bus: None,
            fx_buses: &[],
            takes: &[],
            supports_effects: false,
            active_interpretation: None,
            open_menu: None,
        }
        .analysis_heal(lacks_metrics);
        if let Some(left_panel::Message::HealSelectedAnalysis {
            spectrogram,
            metrics,
        }) = heal
        {
            let fx = self
                .vm
                .analysis_do(|a, h| a.heal_selected_analysis(spectrogram, metrics, h));
            self.absorb(fx, step);
        }
        self.vm.follow_analysis();
        self.shown.read(&self.vm);
        if self.marker_menu_stale() {
            self.menu = None;
        }
        self.feed_vocal_tract(step);
        self.read_fx_panel(step);
        self.sync_images(step);
        self.sync_lyrics(step);
    }

    /// The dock as the user left it (`dock_layout`): put back once the
    /// practice has loaded (it came back closed, its height and tab lost,
    /// on every practice opened and after every relaunch), then kept as it
    /// changes, for the next practice and the next run.
    fn keep_dock_layout(&mut self, step: &mut Step) {
        let now = self.vm.analysis().dock_layout();
        match self.dock_seen {
            None => {
                // The compile-time demo hooks open a dock of their own.
                let demo = AppConfig::VOICEPRINT_DEMO || !AppConfig::DOCK_TAB.is_empty();
                if let Some(layout) = self.dock_layout.layout().filter(|_| !demo) {
                    let fx = self.vm.analysis_do(|a, h| a.restore_dock(layout, h));
                    self.absorb(fx, step);
                }
                self.dock_seen = Some(self.vm.analysis().dock_layout());
            }
            Some(seen) if seen != now => {
                self.dock_seen = Some(now);
                self.dock_layout.set(now);
            }
            Some(_) => {}
        }
    }

    /// The FX panel's EQ analyzer input and compressor reading, for the
    /// channel the inspector shows (the panel polled them in Dart). Nothing
    /// is compressed while the transport is stopped, and the page is not
    /// drawn again once it is: read as it stopped, the engine's meter still
    /// had the last phrase's reduction, and kept showing it.
    fn read_fx_panel(&mut self, step: &mut Step) {
        self.shown.eq_input = None;
        self.shown.gain_reduction_db = 0.0;
        if !self.vm.inspector_open() || !self.vm.mixer().supports_effects() {
            return;
        }
        let playing = self.vm.playback().is_playing();
        if let Some(bus) = self.vm.selected_bus().cloned() {
            if playing {
                self.shown.gain_reduction_db = self.vm.mixer().bus_gain_reduction_db(&bus.id);
            }
            return;
        }
        let Some(track) = self.vm.selected_track() else {
            return;
        };
        if track.is_backing() {
            return;
        }
        let id = track.id.clone();
        if playing {
            self.shown.gain_reduction_db = self.vm.with_mixer(|m, h| m.gain_reduction_db(h, &id));
        }
        // Only the EQ's analyzer reads the input, and only while the EQ is
        // on (its editor is shown).
        if !track.fx.as_ref().is_some_and(|fx| fx.eq_on) {
            return;
        }
        let mut column = None;
        let fx = self.vm.analysis_do(|a, h| {
            let (c, effects) = a.eq_input_column(&id, h);
            column = c;
            effects
        });
        self.shown.eq_input = column;
        self.absorb(fx, step);
    }

    /// The dock's Spectrogram image and each folded-out take's spectrogram
    /// lane image.
    fn sync_images(&mut self, step: &mut Step) {
        let (dock_open, dock_tab) = (
            self.vm.analysis().dock_open(),
            self.vm.analysis().dock_tab(),
        );
        if dock_open && dock_tab == DockTab::Spectrogram {
            if let Some(render) = self.voiceprint.sync_request(&*self.vm) {
                step.renders.push((Render::Dock, render));
            }
        } else {
            self.voiceprint.clear();
        }
        let (view_start, span) = self
            .vm
            .with_playback(|p, h| (p.view_start_ms(h), p.view_span_ms(h)));
        let mut kept = HashSet::new();
        for take in &self.shown.vocal_takes {
            let id = take.id.as_str();
            if !self.vm.analysis().is_track_expanded(id)
                || !self
                    .vm
                    .analysis()
                    .lanes_for(id)
                    .contains(&analysis_lanes::AnalysisLane::Spectrogram)
            {
                continue;
            }
            // The lane shows the spectrogram only once it is not loading.
            let spec = self.vm.with_analysis(|a, h| {
                (!a.spectrogram_loading_for(id, h))
                    .then(|| a.spectrogram_for(id, h))
                    .flatten()
            });
            let image = self.lane_images.entry(id.to_string()).or_default();
            let shown_from = view_start - take.start_ms();
            let render = image
                .sync_request(spec.as_ref())
                .or_else(|| image.part_request(shown_from, shown_from + span));
            if let Some(render) = render {
                step.renders.push((Render::Lane(id.to_string()), render));
            }
            kept.insert(id.to_string());
        }
        self.lane_images.retain(|id, _| kept.contains(id));
    }

    fn sync_lyrics(&mut self, step: &mut Step) {
        let under_dialog = self.dialogs_open > 0
            || self.note_editor.is_some()
            || self.picker.is_some()
            || self.menu.is_some();
        let vm = &*self.vm;
        let as_text = || vm.lyrics_as_text();
        let data = panel_data(vm, &self.shown, &as_text, under_dialog);
        let task = self.lyrics.sync(&data);
        step.task(task.map(Message::Lyrics));
    }

    /// Commits a live edit whose control left the screen mid-gesture (`all`:
    /// the page itself is leaving, or the app quits), as Dart's controls committed from their
    /// `dispose`; and a clip move-drag whose take is no longer shown.
    pub(super) fn settle_owed(&mut self, all: bool, step: &mut Step) {
        let owed = std::mem::take(&mut self.owed);
        let mut kept = Vec::new();
        for o in owed {
            let source = match &o {
                Owed::TrackVolume(s) | Owed::Fx(s) | Owed::MasterVolume(s) => s,
            };
            if !all && self.source_shown(source) {
                kept.push(o);
                continue;
            }
            let fx = match o {
                Owed::TrackVolume(_) => self.vm.mixer_do(|m, _| m.commit_track_volume()),
                Owed::Fx(_) => self.vm.commit_fx(),
                Owed::MasterVolume(_) => self.vm.mixer_do(|m, _| m.commit_master_volume()),
            };
            self.absorb(fx, step);
        }
        self.owed = kept;
        if let Some(take) = self.moving.clone() {
            let shown = !all && self.lane_shown(&take);
            if !shown {
                self.moving = None;
                // A cancelled drag has already moved the model: skipping the
                // commit would leave persistence and the engine silently
                // diverged from what is on screen.
                if self.vm.is_moving_live(&take) {
                    let fx = self.vm.commit_track_move();
                    self.absorb(fx, step);
                }
            }
        }
    }

    /// Whether a timeline lane for `id` (a take, the backing or a bus) is on
    /// screen.
    fn lane_shown(&self, id: &str) -> bool {
        let Some(practice) = self.vm.practice() else {
            return false;
        };
        self.vm.active_backing().is_some_and(|b| b.id == id)
            || practice.active_vocal_tracks().iter().any(|t| t.id == id)
            || (self.vm.mixer().supports_effects() && practice.fx_buses.iter().any(|b| b.id == id))
    }

    fn source_shown(&self, source: &Source) -> bool {
        match source {
            Source::Lane(None) => self.vm.practice().is_some(),
            Source::Lane(Some(id)) => self.lane_shown(id),
            Source::Inspector(id) => {
                self.vm.inspector_open()
                    && match self.vm.selected_bus() {
                        Some(bus) => bus.id == *id,
                        None => self.vm.selected_track_id() == Some(id.as_str()),
                    }
            }
            Source::Mixer(id) => {
                let a = self.vm.analysis();
                a.dock_open()
                    && a.dock_tab() == DockTab::Mixer
                    && id.as_ref().is_none_or(|id| {
                        let practice = self.vm.practice();
                        self.vm.active_backing().is_some_and(|b| b.id == *id)
                            || practice.is_some_and(|p| {
                                p.active_vocal_tracks().iter().any(|t| t.id == *id)
                                    || (self.vm.mixer().supports_effects()
                                        && p.fx_buses.iter().any(|b| b.id == *id))
                            })
                    })
            }
        }
    }
}

/// What is said of a drop's `run` that could not import every file; on
/// another page, of which `song`.
fn imported_some(run: &DropRun, song: Option<&str>) -> String {
    let files = run.files;
    let count = match run.landed {
        0 => format!("None of the {files} files were imported"),
        landed => format!("Imported {landed} of {files} files"),
    };
    let song = song.map_or_else(String::new, |s| format!(" into \u{201C}{s}\u{201D}"));
    let why = run
        .why
        .as_ref()
        .map_or_else(String::new, |w| format!(" {w}"));
    format!("{count}{song}.{why}")
}

/// Asked before the lyrics editor's unsaved text goes: by its Cancel and
/// the toolbar's toggles, and by whatever drops the page.
pub(super) fn discard_lyrics_dialog() -> ConfirmDialog {
    ConfirmDialog::new(DISCARD_TITLE)
        .body("Your edits to the lyrics have not been saved yet. This cannot be undone.")
        .confirm_label("Discard")
        .cancel_label("Keep editing")
        .destructive(true)
}

/// Asked before leaving stops a backing's extraction.
pub(super) fn stop_extracting_dialog() -> ConfirmDialog {
    ConfirmDialog::new("Stop extracting the backing track?")
        .body(
            "The backing track is still being extracted from the original. If you go on, that \
             stops and has to start over.",
        )
        .confirm_label("Stop extracting")
        .cancel_label("Keep extracting")
}

/// `Duration(milliseconds: ms)`, never before 0.
fn millis(ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

/// A delete's question body, what goes counted and listed as English lists
/// it: "This removes `what`, `audio`, its 2 notes and 1 technique marker.
/// This cannot be undone.", "This removes `what` and `audio`." when no note
/// or marker goes with it, and no `audio` where there is none (a take with
/// no clip). It read "`audio` and its 31 notes and 3 technique markers",
/// two "and"s.
pub(super) fn removes(what: &str, audio: Option<&str>, notes: usize, markers: usize) -> String {
    removes_counted(
        &[Some(what), audio],
        &[
            (notes, "note", "notes"),
            (markers, "technique marker", "technique markers"),
        ],
    )
}

/// A delete's question body: the `named` things it removes, then the
/// `counts` of what goes with them (how many, the noun for one and for
/// more), those it has none of left out: "This removes the
/// interpretation, its 2 takes, 3 notes and 1 technique marker.", "This
/// removes the interpretation.", then that it cannot be undone, as every
/// delete's question says: nothing in the app brings one back. A take's and
/// a clip's did not say so.
pub(super) fn removes_counted(named: &[Option<&str>], counts: &[(usize, &str, &str)]) -> String {
    let mut marks: Vec<String> = counts
        .iter()
        .filter(|(n, ..)| *n > 0)
        .map(|&(n, one, many)| count_of(n, one, many))
        .collect();
    // One "its" for the marks: "its 2 notes and 1 technique marker".
    if let Some(first) = marks.first_mut() {
        first.insert_str(0, "its ");
    }
    let items: Vec<String> = named
        .iter()
        .flatten()
        .map(|s| s.to_string())
        .chain(marks)
        .collect();
    format!("This removes {}. This cannot be undone.", and_list(&items))
}

/// Where a clip starting at `start_ms` starts, beside the other clips of
/// its take (starting at `others`): to the tenth where the second is not
/// enough (`time_label_among`).
pub(super) fn clip_start_label(start_ms: i64, others: impl Iterator<Item = i64>) -> String {
    time_label_among(start_ms, others)
}
