//! Port of `ui/song_practice_detail/widgets/track_context_menu.dart`: the
//! dark studio menus — the track (lane) right-click menu with its inline
//! color picker, the FX bus menu, the clip menu, and the generic
//! [`studio_menu`] the in-app dropdowns use — the lane tints (the preset
//! palette, a take's stable default tint, the selected clip's border lift),
//! and the rename / delete-bus prompts.
//!
//! # How a menu opens
//!
//! Dart pushed an instant (no-animation) popup route at the pointer's global
//! position, dismissible by tapping outside, and handed each row a `close`
//! callback. Here a screen holds which menu is open: it builds the menu
//! ([`track_context_menu`], [`bus_context_menu`], [`clip_context_menu`],
//! [`studio_menu`]) and hands it to the [`menu_host`] wrapped around what was
//! clicked. The host remembers where the last press inside it landed (the
//! right-click, or the ⋯ button's tap-down — `details.globalPosition`) and
//! pops the menu there as an overlay over the whole window, clamped inside
//! it as `_MenuLayoutDelegate` did; [`MenuAnchor::Below`] anchors a dropdown
//! under its trigger instead (`menuAnchorBelow`). A position cannot travel in
//! the message: a press inside a scrolled lane list is seen in the list's
//! own coordinates, and only the host, which knows where it is drawn, can
//! turn it into a window position.
//!
//! Like the popup route, the open menu is modal with no barrier color: a tap
//! outside it (`menu_barrier`: any button, released within the tap slop, but
//! not the second of the double click that opened it), Escape or the window
//! losing the focus reports the host's `on_dismiss`, and while it is open
//! nothing beneath sees the pointer or the keyboard. Picking a row
//! reports its action; the screen closes the menu (`close()`), then runs the
//! action. (Dart ran a color pick before closing and every other row after;
//! both happen in one update here.)

use std::collections::HashMap;
use std::sync::Arc;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::alignment::Vertical;
use iced::widget::{column, container, row, Column, Row, Space};
use iced::{
    keyboard, mouse, touch, Border, Color, Element, Event, Length, Padding, Pixels, Point,
    Rectangle, Renderer, Size, Theme, Vector,
};
use vocara_model::models::audio_track::AudioTrack;
use vocara_model::models::fx_bus::FxBus;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::name::{name_key, same_name};

use super::left_panel::MASTER;
use super::mixer_shared::{current_row, reveal_current};
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::{self, font, type_scale, Studio};
use crate::ui::core::widgets::button::{self, button};
use crate::ui::core::widgets::cap_label::cap_label;
use crate::ui::core::widgets::confirm_dialog::{ConfirmDialog, StudioPrompt};
use crate::ui::core::widgets::fading_scrollbar::{fading_scrollbar, no_scrollbar, scrollable};
use crate::ui::core::widgets::focus_traversal::{menu_scope, ring_in};
use crate::ui::core::widgets::gesture::barrier_holds;
use crate::ui::core::widgets::handed_on;
use crate::ui::core::widgets::just_placed::{key_of, menu_just_placed};
use crate::ui::core::widgets::material_tooltip::name_tooltip;
use crate::ui::core::widgets::menu_barrier::MenuBarrier;
use crate::ui::core::widgets::studio_text::{studio_text, StudioText};
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::DELETED_TECHNIQUE;
use crate::util::english::{and_list, count_of};

// ------------------------------------------------------------------- tints

/// The preset lane tints (ARGB): `DESIGN.md`'s track colours, one muted
/// colour per track of equal lightness ([`Studio::TRACK_COLORS`]). The menu
/// offered Dart's sixteen saturated tints, which matched no default colour
/// and none of the design's.
pub const TRACK_COLOR_PALETTE: [i64; 5] = vocara_model::models::audio_track::TAKE_COLORS;

/// Dart's `Color(value)`: an ARGB int (its low 32 bits) as a color.
pub fn argb(value: i64) -> Color {
    let v = value as u32;
    Color::from_rgba8(
        (v >> 16) as u8,
        (v >> 8) as u8,
        v as u8,
        f32::from((v >> 24) as u8) / 255.0,
    )
}

/// A brighter version of a lane's base color — used for the *border* of a
/// selected clip (a gentle brightness lift in the same hue, not pure white):
/// lightness +0.14, saturation +0.05, through Flutter's `HSLColor`.
pub fn selected_lane_color(base: Color) -> Color {
    let hsl = Hsl::from_color(base);
    Hsl {
        lightness: (hsl.lightness + 0.14).clamp(0.0, 1.0),
        saturation: (hsl.saturation + 0.05).clamp(0.0, 1.0),
        ..hsl
    }
    .to_color()
}

/// Flutter's `HSLColor`, on its 8-bit channels as Flutter reads a `Color`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Hsl {
    alpha: f64,
    hue: f64,
    saturation: f64,
    lightness: f64,
}

impl Hsl {
    /// `HSLColor.fromColor`.
    fn from_color(color: Color) -> Hsl {
        let [r, g, b, a] = color.into_rgba8();
        let (red, green, blue) = (
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
        );
        let max = red.max(green.max(blue));
        let min = red.min(green.min(blue));
        let delta = max - min;
        // `_getHue`; Dart's `%` on doubles is never negative.
        let mut hue = if max == 0.0 {
            0.0
        } else if max == red {
            60.0 * ((green - blue) / delta).rem_euclid(6.0)
        } else if max == green {
            60.0 * (((blue - red) / delta) + 2.0)
        } else {
            60.0 * (((red - green) / delta) + 4.0)
        };
        // Hue is 0 when red == green == blue.
        if hue.is_nan() {
            hue = 0.0;
        }
        let lightness = (max + min) / 2.0;
        // Saturation can exceed 1.0 with rounding errors, so clamp it.
        let saturation = if min == max {
            0.0
        } else {
            (delta / (1.0 - (2.0 * lightness - 1.0).abs())).clamp(0.0, 1.0)
        };
        Hsl {
            alpha: f64::from(a) / 255.0,
            hue,
            saturation,
            lightness,
        }
    }

    /// `HSLColor.toColor` (`_colorFromHue`, then `Color.fromARGB`, which
    /// keeps each channel's low 8 bits).
    fn to_color(self) -> Color {
        let chroma = (1.0 - (2.0 * self.lightness - 1.0).abs()) * self.saturation;
        let secondary = chroma * (1.0 - ((self.hue / 60.0).rem_euclid(2.0) - 1.0).abs());
        let m = self.lightness - chroma / 2.0;
        let (red, green, blue) = match self.hue {
            h if h < 60.0 => (chroma, secondary, 0.0),
            h if h < 120.0 => (secondary, chroma, 0.0),
            h if h < 180.0 => (0.0, chroma, secondary),
            h if h < 240.0 => (0.0, secondary, chroma),
            h if h < 300.0 => (secondary, 0.0, chroma),
            _ => (chroma, 0.0, secondary),
        };
        let byte = |v: f64| ((v * 255.0).round() as i64 & 0xFF) as u8;
        Color::from_rgba8(
            byte(red + m),
            byte(green + m),
            byte(blue + m),
            f32::from(byte(self.alpha)) / 255.0,
        )
    }
}

// ------------------------------------------------------------------- menus

/// The track, bus and clip menus' width (`_kMenuWidth`).
pub const MENU_WIDTH: f32 = 268.0;

/// [`studio_menu`]'s default width (`showStudioMenu(width: 200)`).
pub const STUDIO_MENU_WIDTH: f32 = 200.0;

/// The menu's height cap: a long item list scrolls inside it instead of
/// running the full height of the viewport.
pub const MENU_MAX_HEIGHT: f32 = 440.0;

/// How close a menu may come to the window's edges.
pub const MENU_MARGIN: f32 = 8.0;

/// The track menu's flags (the non-callback half of `TrackMenuActions`).
/// Vocal-only actions are hidden for the accompaniment; `can_merge_down`
/// hides "Merge" when there is no lane below.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrackMenu {
    pub is_vocal: bool,
    /// Whether the lane is the original's, not the backing track's.
    pub is_original: bool,
    pub can_merge_down: bool,
    /// Whether the playhead stands where the take can be split; "Split at
    /// playhead" is greyed where it does not (at a take's edge the row was
    /// offered, then refused).
    pub can_split: bool,
    /// Whether to offer "Separate into backing + vocal" (only for a
    /// full-song backing/reference track).
    pub can_separate: bool,
    /// Whether to offer the lane's export (it has audio).
    pub can_export: bool,
    /// When true the backing was already separated, so the action
    /// re-separates the kept original (different label).
    pub reseparate: bool,
    /// The colour the lane shows (ARGB), which the grid rings: a take's
    /// stored colour, or the one it derives from its id; a backing's tint,
    /// or `None` when it shows its automatic colour.
    pub current_color_value: Option<i64>,
    /// The colour a backing shows with no tint of its own
    /// (`track_row::lane_color`), for the grid's automatic swatch; `None`
    /// for a take, which offers none. A new take stores the next colour of
    /// the sequence, and its "Auto" was a colour hashed from its id, which
    /// could be the one the take before it wears.
    pub auto_color: Option<Color>,
}

/// What the track menu's rows report (the callbacks of `TrackMenuActions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackAction {
    /// Picks a lane tint (ARGB); `None` clears it, back to the default.
    PickColor(Option<i64>),
    Rename,
    Separate,
    /// Copies the lane's audio out to a user-chosen location.
    Export,
    AddNote,
    AddTechnique,
    /// Picks audio files and adds them as new clips on this take at the
    /// playhead — the click-to-upload twin of dropping audio onto the lane.
    AddClip,
    Duplicate,
    Split,
    MergeDown,
    Reanalyze,
    Delete,
}

/// The lane menus' rows that open a dialog end in "…", as a macOS menu
/// item does that asks for more before it acts (a name, a confirmation, a
/// file, a note's text, a technique); the others act at once. Each delete
/// names what goes, and each export what it writes out: the clip menu's
/// "Delete clip" on a backing lane deleted the whole backing, the lanes'
/// "Delete" did not say which, and a backing's "Export audio…" stood over
/// its "Delete track…", which did not say which of the two it was.
pub const RENAME: &str = "Rename\u{2026}";
pub const ADD_NOTE_AT_PLAYHEAD: &str = "Add note at playhead\u{2026}";
pub const ADD_TECHNIQUE_AT_PLAYHEAD: &str = "Add technique at playhead\u{2026}";
pub const EXTRACT_BACKING: &str = "Extract backing track\u{2026}";
pub const REEXTRACT_BACKING: &str = "Re-extract backing track\u{2026}";
/// A lane's export and delete name it as the app does everywhere
/// (`lane_names`), and as the dialogs that follow do.
pub const EXPORT_TAKE: &str = "Export take\u{2026}";
pub const EXPORT_BACKING: &str = "Export backing track\u{2026}";
pub const EXPORT_ORIGINAL: &str = "Export original\u{2026}";
pub const DELETE_TAKE: &str = "Delete take\u{2026}";
pub const DELETE_BACKING: &str = "Delete backing track\u{2026}";
pub const DELETE_ORIGINAL: &str = "Delete original\u{2026}";
pub const EXPORT_CLIP: &str = "Export clip\u{2026}";
/// The row that merges a take with the next lane's.
pub const MERGE_DOWN: &str = "Merge with take below";
pub const DELETE_BUS: &str = "Delete bus\u{2026}";
pub const DELETE_CLIP: &str = "Delete clip\u{2026}";

/// `showTrackContextMenu`'s menu: the color grid, Rename, the backing's
/// extract, the vocal-take actions, export, re-analyze, and delete.
pub fn track_context_menu<'a>(menu: &TrackMenu) -> Element<'a, TrackAction> {
    let mut rows = column![
        color_grid(
            menu.current_color_value,
            menu.auto_color,
            TrackAction::PickColor
        ),
        menu_divider(),
        menu_row(Some(Icon::Pencil), RENAME, TrackAction::Rename),
    ];
    if menu.can_separate {
        rows = rows.push(menu_row(
            Some(Icon::WandSparkles),
            if menu.reseparate {
                REEXTRACT_BACKING
            } else {
                EXTRACT_BACKING
            },
            TrackAction::Separate,
        ));
    }
    // Notes and techniques annotate vocal takes only — the backing
    // (accompaniment/original) track has no use for them.
    if menu.is_vocal {
        rows = rows
            .push(menu_row(
                Some(Icon::StickyNote),
                ADD_NOTE_AT_PLAYHEAD,
                TrackAction::AddNote,
            ))
            .push(menu_row(
                Some(Icon::Waypoints),
                ADD_TECHNIQUE_AT_PLAYHEAD,
                TrackAction::AddTechnique,
            ))
            .push(menu_row(
                Some(Icon::FilePlus),
                "Add audio clip at playhead…",
                TrackAction::AddClip,
            ))
            .push(menu_row(
                Some(Icon::Copy),
                "Duplicate",
                TrackAction::Duplicate,
            ))
            .push(
                MenuRow::new("Split at playhead", TrackAction::Split)
                    .icon(Icon::Scissors)
                    .enabled(menu.can_split),
            );
    }
    if menu.is_vocal && menu.can_merge_down {
        rows = rows.push(menu_row(
            Some(Icon::Combine),
            MERGE_DOWN,
            TrackAction::MergeDown,
        ));
    }
    // Exporting is the guarantee that audio is never trapped in the app's
    // private container — offered for any lane that has audio.
    if menu.can_export {
        rows = rows.push(menu_row(
            Some(Icon::Download),
            match (menu.is_vocal, menu.is_original) {
                (true, _) => EXPORT_TAKE,
                (false, true) => EXPORT_ORIGINAL,
                (false, false) => EXPORT_BACKING,
            },
            TrackAction::Export,
        ));
    }
    rows = rows
        .push(menu_row(
            Some(Icon::RotateCw),
            "Re-analyze waveform",
            TrackAction::Reanalyze,
        ))
        .push(menu_divider())
        .push(delete_track_row(menu));
    menu_card(rows, MENU_WIDTH)
}

/// A lane's delete row, by what it deletes.
fn delete_track_row(menu: &TrackMenu) -> MenuRow<TrackAction> {
    let label = match (menu.is_vocal, menu.is_original) {
        (true, _) => DELETE_TAKE,
        (false, true) => DELETE_ORIGINAL,
        (false, false) => DELETE_BACKING,
    };
    MenuRow::new(label, TrackAction::Delete)
        .icon(Icon::Trash2)
        .danger(true)
}

/// A mixer strip's take menu: the lane menu's colour grid, Rename,
/// Duplicate (a vocal take's) and Delete, its rows and actions the lane
/// menu's. The strip offered Delete alone: no rename, colour or duplicate,
/// though a bus strip could be renamed.
pub fn strip_track_menu<'a>(menu: &TrackMenu) -> Element<'a, TrackAction> {
    let mut rows = column![
        color_grid(
            menu.current_color_value,
            menu.auto_color,
            TrackAction::PickColor
        ),
        menu_divider(),
        menu_row(Some(Icon::Pencil), RENAME, TrackAction::Rename),
    ];
    if menu.is_vocal {
        rows = rows.push(menu_row(
            Some(Icon::Copy),
            "Duplicate",
            TrackAction::Duplicate,
        ));
    }
    rows = rows.push(menu_divider()).push(delete_track_row(menu));
    menu_card(rows, MENU_WIDTH)
}

/// The FX-bus menu's flags — a slimmer cousin of [`TrackMenu`]: a bus has no
/// notes, clips, split/merge or re-analyze, so it offers just color, rename,
/// duplicate and delete.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BusMenu {
    pub current_color_value: Option<i64>,
    /// The colour the bus shows with no tint of its own
    /// (`track_row::bus_color`), for the automatic swatch: what a bus from
    /// before new ones were given a colour shows, and one set back to it.
    pub default_color: Color,
}

/// What the bus menu's rows report (`BusMenuActions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BusAction {
    /// Picks the bus's tint (ARGB); `None` clears it, back to the default.
    PickColor(Option<i64>),
    Rename,
    Duplicate,
    Delete,
}

/// `showBusContextMenu`'s menu, styled like the track menu.
pub fn bus_context_menu<'a>(menu: &BusMenu) -> Element<'a, BusAction> {
    let rows = column![
        color_grid(
            menu.current_color_value,
            Some(menu.default_color),
            BusAction::PickColor
        ),
        menu_divider(),
        menu_row(Some(Icon::Pencil), RENAME, BusAction::Rename),
        menu_row(Some(Icon::Copy), "Duplicate", BusAction::Duplicate),
        menu_divider(),
        MenuRow::new(DELETE_BUS, BusAction::Delete)
            .icon(Icon::Trash2)
            .danger(true),
    ];
    menu_card(rows, MENU_WIDTH)
}

/// `confirmDeleteBus`: asks before deleting `bus` from `practice`. Every
/// surface that offers the delete (the timeline lane's menu, the mixer
/// strip's menu and trash icon) goes through this one prompt: a delete takes
/// the bus's FX chain and every send into it with it, and there is no undo.
///
/// It says what happens to what feeds the bus, counted: the takes and buses
/// whose output it is go to Master, and the sends into it are removed (see
/// `MixerController::delete_bus`, which does so in every interpretation).
/// It read "re-routes anything feeding it to Master", while a send to it
/// was removed, not re-routed.
pub fn confirm_delete_bus(practice: &SongPractice, bus: &FxBus) -> ConfirmDialog {
    let fed = Feeds::of(&bus.id, &practice.fx_buses, &practice.vocal_tracks);
    let sends = fed.sends;
    let mut body = "This removes the FX bus and its effects.".to_string();
    let routed = fed.routed();
    if !routed.is_empty() {
        body.push_str(&format!(
            " {} routed to it will go to Master.",
            and_list(&routed)
        ));
    }
    if sends > 0 {
        body.push_str(&format!(
            " {} to it will be removed.",
            count_of(sends, "send", "sends")
        ));
    }
    body.push_str(" This cannot be undone.");
    ConfirmDialog::new(format!("Delete \u{201c}{}\u{201d}?", bus.name)).body(body)
}

/// What feeds a bus: the takes and the buses whose output it is, and the
/// sends into it.
struct Feeds {
    takes: usize,
    buses: usize,
    sends: usize,
}

impl Feeds {
    fn of(id: &str, buses: &[Arc<FxBus>], takes: &[Arc<AudioTrack>]) -> Feeds {
        let buses = buses.iter().filter(|b| b.id != id);
        let sends = takes
            .iter()
            .flat_map(|t| t.sends.iter())
            .chain(buses.clone().flat_map(|b| b.sends.iter()));
        Feeds {
            takes: takes
                .iter()
                .filter(|t| t.bus_id.as_deref() == Some(id))
                .count(),
            sends: sends.filter(|s| s.bus_id == id).count(),
            buses: buses
                .filter(|b| b.output_bus_id.as_deref() == Some(id))
                .count(),
        }
    }

    /// What is routed to it, counted: "2 takes", "1 bus".
    fn routed(&self) -> Vec<String> {
        [(self.takes, "take", "takes"), (self.buses, "bus", "buses")]
            .into_iter()
            .filter(|(n, ..)| *n > 0)
            .map(|(n, one, many)| count_of(n, one, many))
            .collect()
    }
}

/// What tells each of `names` apart in a menu from another of its name
/// ([`same_name`]), for the rows' subtitles, in their order: what `about`
/// says of it (its place in `names`) and, where another of its name reads
/// the same, its place among them too ("1 of 2"); `None` while no other has
/// its name. A create and a rename refuse a name another has, but two
/// devices can each make one, and the menu then listed two rows alike.
/// Nothing renames them: each device would undo the other's through the
/// sync.
pub fn told_apart(names: &[&str], about: impl Fn(usize) -> String) -> Vec<Option<String>> {
    let keys: Vec<String> = names.iter().map(|n| name_key(n)).collect();
    let alike =
        |i: usize| -> Vec<usize> { (0..keys.len()).filter(|&j| keys[j] == keys[i]).collect() };
    (0..names.len())
        .map(|i| {
            let alike = alike(i);
            if alike.len() < 2 {
                return None;
            }
            let says = about(i);
            if !alike.iter().any(|&j| j != i && about(j) == says) {
                return Some(says);
            }
            let place = alike.iter().position(|&j| j == i).map_or(0, |at| at + 1);
            // Not broken over two lines, as a menu's row breaks what is long:
            // "2" at the end of one and "of 2" on the next read as neither.
            Some(format!(
                "{says} \u{b7} {place}\u{a0}of\u{a0}{}",
                alike.len()
            ))
        })
        .collect()
}

/// What the output and send menus say under a bus another shares its name
/// with ([`told_apart`]), and the tooltip of its name in its lane, its
/// strips and those menus' faces, by its id: what feeds it ("2 takes and 1 send"),
/// and its place among them, as the mixer stands them, where that is the
/// same. Those menus list buses by name alone, and a take went to the wrong
/// one of two "Bus 1". The master is in the output menus by its name as
/// they are, so a bus named "Master" is told apart from it too, and it from
/// the bus.
#[derive(Debug, Clone, Default)]
pub struct BusSubtitles {
    /// By the bus's id.
    buses: HashMap<String, String>,
    /// Whether a bus has the master's name.
    as_master: bool,
}

impl BusSubtitles {
    /// Of `buses`, all of the practice's, fed by its `takes`.
    pub fn of(buses: &[Arc<FxBus>], takes: &[Arc<AudioTrack>]) -> BusSubtitles {
        let names: Vec<&str> = buses.iter().map(|b| b.name.as_str()).collect();
        let about = |i: usize| {
            let fed = Feeds::of(&buses[i].id, buses, takes);
            let mut by = fed.routed();
            if fed.sends > 0 {
                by.push(count_of(fed.sends, "send", "sends"));
            }
            if by.is_empty() {
                UNFED_BUS.to_string()
            } else {
                and_list(&by)
            }
        };
        let as_master = |i: usize| same_name(names[i], MASTER);
        BusSubtitles {
            buses: told_apart(&names, about)
                .into_iter()
                .enumerate()
                .filter_map(|(i, subtitle)| {
                    let subtitle = subtitle.or_else(|| as_master(i).then(|| about(i)))?;
                    Some((buses[i].id.clone(), subtitle))
                })
                .collect(),
            as_master: (0..names.len()).any(as_master),
        }
    }

    /// What `bus`'s row says under its name, if another shares it.
    pub fn get(&self, bus: &FxBus) -> Option<String> {
        self.buses.get(&bus.id).cloned()
    }

    /// What the master's row says under its name, if a bus shares it.
    pub fn master(&self) -> Option<String> {
        self.as_master.then(|| MAIN_OUTPUT.to_string())
    }

    /// What tells the output `dest` goes to, one of `buses` or else the
    /// master, from another of its name.
    pub fn output(&self, dest: Option<&str>, buses: &[Arc<FxBus>]) -> Option<String> {
        match buses.iter().find(|b| Some(b.id.as_str()) == dest) {
            Some(bus) => self.get(bus),
            None => self.master(),
        }
    }
}

/// What [`BusSubtitles`] says of the master.
pub const MAIN_OUTPUT: &str = "The main output";

/// What [`BusSubtitles`] says of a bus nothing is routed or sent to.
pub const UNFED_BUS: &str = "Nothing routed to it";

/// What the clip menu's rows report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipAction {
    Export,
    Delete,
}

/// `showClipContextMenu`'s menu for a take's clip: export (the per-clip
/// escape hatch for multi-clip lanes) and delete. A backing lane is its one
/// clip, and that opens the lane's own menu.
pub fn clip_context_menu<'a>() -> Element<'a, ClipAction> {
    let rows = column![
        menu_row(Some(Icon::Download), EXPORT_CLIP, ClipAction::Export),
        MenuRow::new(DELETE_CLIP, ClipAction::Delete)
            .icon(Icon::Trash2)
            .danger(true),
    ];
    menu_card(rows, MENU_WIDTH)
}

/// What the marker lanes' menus report: a cluster's list, a note's menu
/// and a technique marker's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkerAction {
    /// Open the note with this id.
    EditNote(String),
    /// Ask to delete the note with this id.
    DeleteNote(String),
    /// Open the menu of the technique marker with this id.
    ShowMarker(String),
    /// Open the technique with this id in the library.
    OpenTechnique(String),
    /// Ask to remove the technique marker with this id.
    RemoveMarker(String),
}

/// The note menu's actions.
pub const EDIT_NOTE: &str = "Edit note\u{2026}";
pub const DELETE_NOTE: &str = "Delete note\u{2026}";

/// The marker menu's actions.
pub const OPEN_IN_LIBRARY: &str = "Open in library";
pub const REMOVE_MARKER: &str = "Remove marker\u{2026}";

/// A row of a cluster's list: a note's or a marker's time and the start of
/// its text (a note's first words, a technique's name).
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterEntry {
    pub time: String,
    pub text: String,
    pub action: MarkerAction,
    /// `text` is a name (a technique's): cut in the middle where the row
    /// runs out, and whole in a tooltip while cut, as names are; a note's
    /// first words are cut at their end.
    pub name: bool,
}

/// A cluster's list: a row per note or marker drawn together on its lane,
/// each opening it. Its time shows whole, then its text, cut at its end
/// where the row runs out: notes that start alike differ further on, and a
/// fixed 200 px list cut every row in the middle ("0:15.8 Many n…some
/// longer…" fourteen times over). A technique's name is cut in the middle
/// instead, whole in a tooltip ([`ClusterEntry::name`]). The list grows to its longest row, up to
/// [`STUDIO_MENU_MAX_WIDTH`]; a long one scrolls as a long interpretation
/// list does, under the app's scrollbar, cut half a row into its last
/// row in sight.
pub fn cluster_menu<'a>(entries: Vec<ClusterEntry>) -> Element<'a, MarkerAction> {
    let width = cluster_menu_width(&entries);
    let mut rows = Column::new().width(Length::Fill);
    for entry in entries {
        rows = rows.push(cluster_row(entry));
    }
    let list = container(fading_scrollbar(scrollable(rows)))
        .max_height(scrolling_list_cap(MENU_MAX_HEIGHT - 2.0 * MENU_PADDING));
    container(list)
        .width(width)
        .padding(MENU_PADDING)
        .style(theme::menu)
        .clip(true)
        .into()
}

/// The width [`cluster_menu`] takes for `entries`: its longest row's, at
/// least [`STUDIO_MENU_WIDTH`] and at most [`STUDIO_MENU_MAX_WIDTH`].
pub fn cluster_menu_width(entries: &[ClusterEntry]) -> f32 {
    use crate::ui::core::widgets::studio_text::{line_width, tabular_font};
    let longest = entries
        .iter()
        .map(|e| {
            line_width(&e.time, type_scale::BODY, tabular_font(font::REGULAR))
                + ICON_GAP
                + line_width(&e.text, type_scale::BODY, font::REGULAR)
        })
        .fold(0.0f32, f32::max);
    let chrome = 2.0 * (ROW_PADDING_X + MENU_PADDING) + 2.0;
    (longest.ceil() + chrome).clamp(STUDIO_MENU_WIDTH, STUDIO_MENU_MAX_WIDTH)
}

/// A [`cluster_menu`] row: a [`MenuRow`]'s look, its time in tabular
/// `TEXT_SECONDARY` figures, kept whole, then its text in `TEXT_PRIMARY`,
/// cut at its end (a name in the middle, with a tooltip).
fn cluster_row<'a>(entry: ClusterEntry) -> Element<'a, MarkerAction> {
    let text = studio_text(entry.text.clone())
        .size(type_scale::BODY)
        .line_height(Pixels(type_scale::LINE))
        .color(Studio::TEXT_PRIMARY)
        .width(Length::Fill);
    let text: Element<'a, MarkerAction> = if entry.name {
        // "An Absurdly Long Technique Name … Alpha" and "… Beta" read
        // alike cut at their ends (and, cut to their first words before
        // that, the same).
        name_tooltip(text.ellipsis_middle(), entry.text)
    } else {
        text.ellipsis(1).into()
    };
    let content = row![
        studio_text(entry.time)
            .size(type_scale::BODY)
            .line_height(Pixels(type_scale::LINE))
            .tabular()
            .color(Studio::TEXT_SECONDARY),
        text,
    ]
    .spacing(ICON_GAP)
    .align_y(Vertical::Center);
    button(container(content).center_y(Length::Fill))
        .width(Length::Fill)
        .height(MENU_ROW_HEIGHT)
        .padding(Padding::from([0.0, ROW_PADDING_X]))
        .style(menu_row_style)
        .on_press(entry.action)
        .into()
}

/// How tall a scrolling list of menu rows is allowed to be in `room`: a
/// whole number of rows and a half, so a list that scrolls reads as one
/// where it is cut.
fn scrolling_list_cap(room: f32) -> f32 {
    ((room / MENU_ROW_HEIGHT - 0.5).floor().max(0.0) + 0.5) * MENU_ROW_HEIGHT
}

/// A technique marker's menu, at the marker: its technique's name and its
/// time as a header, then Open in library (when the technique is still in
/// the library: `technique_id`; else a line under the header saying it was
/// deleted from it) and Remove marker…. A click on a marker went straight
/// to "Remove …?", with no way to see or open it.
pub fn technique_marker_menu<'a>(
    name: &str,
    time: &str,
    marker_id: &str,
    technique_id: Option<&str>,
) -> Element<'a, MarkerAction> {
    let label = name_tooltip(header_label(name).ellipsis_middle(), name);
    let mut rows = column![marker_header(label, time)];
    // Its technique deleted from the library, it has nothing to open
    // there: the header says why, as the lane's tooltip and the Techniques
    // tab do (the menu left Open in library out and said nothing).
    if technique_id.is_none() {
        rows = rows.push(
            container(
                studio_text(DELETED_TECHNIQUE)
                    .size(type_scale::LABEL)
                    .line_height(Pixels(14.0))
                    .color(Studio::TEXT_FAINT)
                    .width(Length::Fill),
            )
            .padding(Padding {
                top: 0.0,
                right: ROW_PADDING_X,
                bottom: 4.0,
                left: ROW_PADDING_X,
            }),
        );
    }
    rows = rows.push(menu_divider());
    if let Some(id) = technique_id {
        rows = rows.push(menu_row(
            Some(Icon::Library),
            OPEN_IN_LIBRARY,
            MarkerAction::OpenTechnique(id.to_string()),
        ));
    }
    rows = rows.push(
        MenuRow::new(
            REMOVE_MARKER,
            MarkerAction::RemoveMarker(marker_id.to_string()),
        )
        .icon(Icon::Trash2)
        .danger(true),
    );
    menu_card(rows, STUDIO_MENU_WIDTH)
}

/// A note's menu, at the note, as a technique marker's is at its marker
/// ([`technique_marker_menu`]): the start of its text (`words`, cut at its
/// end as a note's is) and its time as a header, then Edit note… and Delete
/// note…. A right-click on a note went straight into its editor, a dialog,
/// where one on a marker opened a menu.
pub fn note_menu<'a>(words: &str, time: &str, note_id: &str) -> Element<'a, MarkerAction> {
    let rows = column![
        marker_header(header_label(words).ellipsis(1), time),
        menu_divider(),
        menu_row(
            Some(Icon::Pencil),
            EDIT_NOTE,
            MarkerAction::EditNote(note_id.to_string()),
        ),
        MenuRow::new(DELETE_NOTE, MarkerAction::DeleteNote(note_id.to_string()))
            .icon(Icon::Trash2)
            .danger(true),
    ];
    menu_card(rows, STUDIO_MENU_WIDTH)
}

/// What a note's or a marker's menu is headed with: its `label`, then its
/// `time`.
fn marker_header<'a>(
    label: impl Into<Element<'a, MarkerAction>>,
    time: &str,
) -> Element<'a, MarkerAction> {
    let time = studio_text(time.to_string())
        .size(type_scale::LABEL)
        .line_height(Pixels(type_scale::LINE))
        .tabular()
        .color(Studio::TEXT_FAINT);
    container(
        row![label.into(), time]
            .spacing(ICON_GAP)
            .align_y(Vertical::Center),
    )
    .height(MENU_ROW_HEIGHT)
    .padding([0.0, ROW_PADDING_X])
    .center_y(MENU_ROW_HEIGHT)
    .into()
}

/// A [`marker_header`]'s label, which takes the room its time leaves.
fn header_label<'a>(text: &str) -> StudioText<'a> {
    studio_text(text.to_string())
        .size(type_scale::BODY)
        .line_height(Pixels(type_scale::LINE))
        .font(font::MEDIUM)
        .color(Studio::TEXT_PRIMARY)
        .width(Length::Fill)
}

/// One entry in a [`studio_menu`] popup.
#[derive(Debug, Clone)]
pub struct StudioMenuItem<M> {
    pub label: String,
    pub on_tap: M,
    pub icon: Option<Icon>,
    /// Optional one-line description shown faintly under the label.
    pub subtitle: Option<String>,
    pub selected: bool,
    pub danger: bool,
    /// Renders a divider above this item.
    pub divider: bool,
    /// The key that does the same without the menu, at the row's end.
    pub key: Option<&'static str>,
}

impl<M> StudioMenuItem<M> {
    pub fn new(label: impl Into<String>, on_tap: M) -> Self {
        Self {
            label: label.into(),
            on_tap,
            icon: None,
            subtitle: None,
            selected: false,
            danger: false,
            divider: false,
            key: None,
        }
    }

    pub fn key(mut self, key: &'static str) -> Self {
        self.key = Some(key);
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Its subtitle, if it has one ([`told_apart`]).
    pub fn subtitle_maybe(mut self, subtitle: Option<String>) -> Self {
        self.subtitle = subtitle;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn divider(mut self, divider: bool) -> Self {
        self.divider = divider;
        self
    }
}

/// `showStudioMenu`: an instant dark studio menu of `items`, `width` wide
/// ([`STUDIO_MENU_WIDTH`] by default) — used by the in-app dropdowns so
/// every menu opens the same way.
pub fn studio_menu<'a, M: Clone + 'a>(items: Vec<StudioMenuItem<M>>, width: f32) -> Element<'a, M> {
    let width = studio_menu_width(&items, width);
    menu_card(studio_rows(items), width)
}

/// The widest a studio menu grows to fit its longest row (the window holds
/// it narrower still).
pub const STUDIO_MENU_MAX_WIDTH: f32 = 360.0;

/// The width a studio menu of `items` takes: `width`, or wider, up to
/// [`STUDIO_MENU_MAX_WIDTH`], where its longest row needs it (its label or
/// its subtitle, icon and check, its insets and the card's). At a fixed 180 px the
/// inspector's Output menu read "Long Reverb Hall Bus Na…" for a bus and
/// its copy alike.
pub fn studio_menu_width<M>(items: &[StudioMenuItem<M>], width: f32) -> f32 {
    let longest = items
        .iter()
        .map(|it| {
            let row = MenuRow::new("", ()).selected(it.selected);
            let label = crate::ui::core::widgets::studio_text::line_width(
                &it.label,
                type_scale::BODY,
                row.font(),
            );
            let subtitle = it.subtitle.as_deref().map_or(0.0, |subtitle| {
                crate::ui::core::widgets::studio_text::line_width(
                    subtitle,
                    type_scale::LABEL,
                    font::REGULAR,
                )
            });
            let icon = if it.icon.is_some() {
                MENU_ICON + ICON_GAP
            } else {
                0.0
            };
            let check = if it.selected {
                ICON_GAP + MENU_ICON
            } else {
                0.0
            };
            let key = it.key.map_or(0.0, |key| {
                let line = crate::ui::core::widgets::studio_text::line_width;
                ICON_GAP + line(key, type_scale::LABEL, font::REGULAR)
            });
            label.max(subtitle) + icon + check + key
        })
        .fold(0.0f32, f32::max);
    let chrome = 2.0 * (ROW_PADDING_X + MENU_PADDING) + 2.0;
    (longest.ceil() + chrome).clamp(width, STUDIO_MENU_MAX_WIDTH.max(width))
}

/// [`studio_menu`] with `actions` (one-line rows) held under its `items`:
/// the items scroll on their own, under the app's scrollbar, and the
/// actions stay in sight below a divider. A long list (twenty
/// interpretations) ran its New, Rename and Delete below the menu's fold.
/// The list's cap ends half a row into the next row, so a list that
/// scrolls reads as one where it is cut.
pub fn studio_menu_with_actions<'a, M: Clone + 'a>(
    items: Vec<StudioMenuItem<M>>,
    actions: Vec<StudioMenuItem<M>>,
    width: f32,
) -> Element<'a, M> {
    let held = actions.len() as f32 * MENU_ROW_HEIGHT + MENU_DIVIDER_HEIGHT;
    let list_max = scrolling_list_cap(MENU_MAX_HEIGHT - 2.0 * MENU_PADDING - held);
    let list = container(fading_scrollbar(scrollable(
        studio_rows(items).width(Length::Fill),
    )))
    .max_height(list_max);
    container(column![list, menu_divider(), studio_rows(actions)])
        .width(width)
        .padding(MENU_PADDING)
        .style(theme::menu)
        .clip(true)
        .into()
}

/// The rows of a studio menu's `items`, each divider above its item.
fn studio_rows<'a, M: Clone + 'a>(items: Vec<StudioMenuItem<M>>) -> Column<'a, M> {
    let mut rows = Column::new();
    for it in items {
        if it.divider {
            rows = rows.push(menu_divider());
        }
        let mut entry = MenuRow::new(it.label, it.on_tap)
            .danger(it.danger)
            .selected(it.selected);
        entry.icon = it.icon;
        entry.subtitle = it.subtitle;
        entry.key = it.key;
        rows = rows.push(entry);
    }
    rows
}

/// `showRenameDialog`: the modal text prompt used to name/rename something —
/// "Rename track" / "Track name" / "Rename", prefilled with `current`.
/// Callers retitle it through [`StudioPrompt`]'s fields and builders (a
/// lane's by what it is called, the bus's "Rename bus" / "Bus name", the
/// interpretations' prompts).
/// Confirm/cancel prompts use the shared [`ConfirmDialog`].
pub fn rename_dialog(current: &str) -> StudioPrompt {
    StudioPrompt::new("Rename track")
        .hint("Track name")
        .initial(current)
        .confirm_label("Rename")
}

/// The space between a menu card's edge and its rows.
pub const MENU_PADDING: f32 = 4.0;

/// A plain row's height (a row with a subtitle grows).
pub const MENU_ROW_HEIGHT: f32 = 26.0;

/// A row's inset, its icon box and the gap after the icon.
const ROW_PADDING_X: f32 = 8.0;
pub const MENU_ICON: f32 = 14.0;
const ICON_GAP: f32 = 8.0;

/// The menu's card (`DESIGN.md`, Menus: `theme::menu`, a `SURFACE` card,
/// radius 8, an inset `BORDER_STRONG` outline, a soft shadow), its rows
/// [`MENU_PADDING`] in; the rows scroll (no scrollbar) inside a
/// [`MENU_MAX_HEIGHT`] cap.
fn menu_card<'a, M: 'a>(rows: Column<'a, M>, width: f32) -> Element<'a, M> {
    container(
        container(no_scrollbar(scrollable(rows.width(Length::Fill)))).max_height(MENU_MAX_HEIGHT),
    )
    .width(width)
    .padding(MENU_PADDING)
    .style(theme::menu)
    .clip(true)
    .into()
}

/// A [`menu_divider`]'s height.
const MENU_DIVIDER_HEIGHT: f32 = 9.0;

/// `_MenuDivider`: a 1 px `BORDER` separator, 4 px clear of the rows each
/// side and as wide as the rows' hover.
fn menu_divider<'a, M: 'a>() -> Element<'a, M> {
    container(
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(theme::fill(Studio::BORDER)),
    )
    .width(Length::Fill)
    .height(MENU_DIVIDER_HEIGHT)
    .align_y(Vertical::Center)
    .into()
}

/// A plain row: `icon` (if any), `label`.
fn menu_row<'a, M: Clone + 'a>(icon: Option<Icon>, label: &str, on_tap: M) -> Element<'a, M> {
    let mut entry = MenuRow::new(label, on_tap);
    entry.icon = icon;
    entry.into()
}

/// `_MenuRow` (`DESIGN.md`, Menus): a 26 px row (`HOVER` under the pointer,
/// radius 4), 8 px in: a 14 px `TEXT_SECONDARY` icon 8 px before the 12 px
/// label (one line), an 11 px `TEXT_FAINT` subtitle under it (two lines at
/// most), and at its end the key that does the same (11 px `TEXT_FAINT`), if
/// one does, and an `ACCENT_BRIGHT` check when selected. A danger row's label and icon are `RECORD_TEXT`; a row that is not enabled is
/// `TEXT_DISABLED` and takes no press.
pub struct MenuRow<M> {
    icon: Option<Icon>,
    label: String,
    on_tap: M,
    enabled: bool,
    danger: bool,
    selected: bool,
    subtitle: Option<String>,
    key: Option<&'static str>,
}

impl<M> MenuRow<M> {
    pub fn new(label: impl Into<String>, on_tap: M) -> Self {
        Self {
            icon: None,
            label: label.into(),
            on_tap,
            enabled: true,
            danger: false,
            selected: false,
            subtitle: None,
            key: None,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// The row's label color.
    pub fn color(&self) -> Color {
        if !self.enabled {
            Studio::TEXT_DISABLED
        } else if self.danger {
            Studio::RECORD_TEXT
        } else {
            Studio::TEXT_PRIMARY
        }
    }

    /// The row's icon color.
    pub fn icon_color(&self) -> Color {
        if !self.enabled {
            Studio::TEXT_DISABLED
        } else if self.danger {
            Studio::RECORD_TEXT
        } else {
            Studio::TEXT_SECONDARY
        }
    }

    /// The label's weight: medium on the current item.
    pub fn font(&self) -> iced::Font {
        if self.selected {
            font::MEDIUM
        } else {
            font::REGULAR
        }
    }
}

/// The check at the end of a menu's current item.
pub const SELECTED_CHECK: Color = Studio::ACCENT_BRIGHT;

impl<'a, M: Clone + 'a> From<MenuRow<M>> for Element<'a, M> {
    fn from(r: MenuRow<M>) -> Self {
        let color = r.color();
        let weight = r.font();
        let mut content = row![].spacing(ICON_GAP).align_y(Vertical::Center);
        if let Some(icon) = r.icon {
            content = content.push(
                container(icons::icon(icon, MENU_ICON, r.icon_color()))
                    .center_x(MENU_ICON)
                    .center_y(MENU_ICON),
            );
        }
        // One line, cut in the middle where too long: its end tells a name
        // from another ("Bus copy"); whole in a tooltip while cut, as a
        // name is wherever it is cut (none could be read whole here).
        let mut labels = column![name_tooltip(
            studio_text(r.label.clone())
                .size(type_scale::BODY)
                .line_height(Pixels(type_scale::LINE))
                .font(weight)
                .color(color)
                .ellipsis_middle(),
            r.label,
        )]
        .width(Length::Fill);
        let two_lines = r.subtitle.is_some();
        if let Some(subtitle) = r.subtitle {
            labels = labels.push(
                // Two lines at most, the second ellipsized.
                studio_text(subtitle)
                    .size(type_scale::LABEL)
                    .line_height(Pixels(14.0))
                    .color(Studio::TEXT_FAINT)
                    .ellipsis(2),
            );
        }
        content = content.push(labels);
        if let Some(key) = r.key {
            content = content.push(
                studio_text(key)
                    .size(type_scale::LABEL)
                    .line_height(Pixels(type_scale::LINE))
                    .color(Studio::TEXT_FAINT),
            );
        }
        if r.selected {
            content = content.push(icons::icon(Icon::Check, MENU_ICON, SELECTED_CHECK));
        }
        let row = button(container(content).center_y(Length::Fill))
            .width(Length::Fill)
            .height(if two_lines {
                Length::Shrink
            } else {
                Length::Fixed(MENU_ROW_HEIGHT)
            })
            .padding(Padding::from([
                if two_lines { 5.0 } else { 0.0 },
                ROW_PADDING_X,
            ]))
            .style(menu_row_style)
            .on_press_maybe(r.enabled.then_some(r.on_tap));
        // The menu opens scrolled to show it (`MenuHost`).
        if r.selected {
            current_row(row)
        } else {
            row.into()
        }
    }
}

/// A menu row's face: `HOVER` under the pointer at once, radius 4.
fn menu_row_style(_: &Theme, status: button::Status) -> button::Style {
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hovered.then_some(Studio::HOVER.into()),
        text_color: Studio::TEXT_PRIMARY,
        border: Border {
            radius: theme::radius::SMALL.into(),
            ..Border::default()
        },
        shadow: iced::Shadow::default(),
        snap: true,
    }
}

/// The color grid's swatches: their side, the gap between them, and how
/// many a row holds.
pub const SWATCH: f32 = 20.0;
pub const SWATCH_GAP: f32 = 10.0;
const SWATCHES_A_ROW: usize = 8;

/// The color grid's inset inside the menu's padding.
pub const COLOR_GRID_PADDING: Padding = Padding {
    top: 6.0,
    right: ROW_PADDING_X,
    bottom: 8.0,
    left: ROW_PADDING_X,
};

/// The automatic swatch: a [`SWATCH`] px tall pill this wide, reading
/// [`AUTO`] on the lane's default colour.
pub const AUTO_SWATCH_WIDTH: f32 = 40.0;
pub const AUTO: &str = "Auto";

/// One swatch of the colour grid: its colour, what a pick stores (`None`
/// clears the lane's tint, back to its default colour), and whether it is
/// the lane's colour now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swatch {
    pub color: Color,
    pub value: Option<i64>,
    pub selected: bool,
}

/// The colour grid's swatches, in order: the automatic one, in the lane's
/// `auto` colour, when it has one; the palette's; and a stored tint the
/// palette does not hold (an earlier palette's), so the lane's colour is
/// always on the grid. The one the lane shows is ringed: `current`'s, else
/// the automatic one. (No swatch was ringed for a lane in its default
/// colour, and none could restore it.)
pub fn swatches(current: Option<i64>, auto: Option<Color>) -> Vec<Swatch> {
    let mut out: Vec<Swatch> = auto
        .map(|color| Swatch {
            color,
            value: None,
            selected: current.is_none(),
        })
        .into_iter()
        .collect();
    out.extend(TRACK_COLOR_PALETTE.iter().map(|&value| Swatch {
        color: argb(value),
        value: Some(value),
        selected: current == Some(value),
    }));
    if let Some(value) = current.filter(|v| !TRACK_COLOR_PALETTE.contains(v)) {
        out.push(Swatch {
            color: argb(value),
            value: Some(value),
            selected: true,
        });
    }
    out
}

/// `_ColorGrid`: the inline lane-color picker — a "Color" section label
/// (11 px semibold `TEXT_SECONDARY`) over the [`swatches`], eight to a row.
/// `auto` is the colour the lane shows with no tint of its own, if it has
/// an automatic swatch.
fn color_grid<'a, M: Clone + 'a>(
    current: Option<i64>,
    auto: Option<Color>,
    on_pick: impl Fn(Option<i64>) -> M,
) -> Element<'a, M> {
    let all = swatches(current, auto);
    let rows = all.chunks(SWATCHES_A_ROW).map(|chunk| {
        Row::with_children(chunk.iter().map(|s| color_swatch(*s, on_pick(s.value))))
            .spacing(SWATCH_GAP)
            .into()
    });
    container(column![
        container(cap_label("Color")).padding(Padding {
            bottom: 8.0,
            ..Padding::ZERO
        }),
        Column::with_children(rows).spacing(SWATCH_GAP),
    ])
    .padding(COLOR_GRID_PADDING)
    .into()
}

/// A swatch's outline: 2 px `TEXT_PRIMARY` round the lane's colour, 2 px of
/// it at half strength under the pointer, else 1 px of faint white so a dark
/// tint keeps its edge on the card.
pub fn swatch_outline(selected: bool, hovered: bool) -> (Color, f32) {
    if selected {
        (Studio::TEXT_PRIMARY, 2.0)
    } else if hovered {
        (theme::alpha(Studio::TEXT_PRIMARY, 0.5), 2.0)
    } else {
        (theme::alpha(Color::WHITE, 0.10), 1.0)
    }
}

/// `_ColorSwatch`: a [`SWATCH`] px disc of the swatch's colour (the
/// automatic one a pill reading [`AUTO`]), outlined by [`swatch_outline`].
fn color_swatch<'a, M: Clone + 'a>(swatch: Swatch, on_tap: M) -> Element<'a, M> {
    let Swatch {
        color, selected, ..
    } = swatch;
    let face: Element<'a, M> = if swatch.value.is_none() {
        container(
            studio_text(AUTO)
                .size(type_scale::AXIS)
                .font(font::SEMIBOLD)
                .color(Studio::BACKGROUND),
        )
        .center_x(AUTO_SWATCH_WIDTH)
        .center_y(SWATCH)
        .into()
    } else {
        Space::new().width(SWATCH).height(SWATCH).into()
    };
    button(face)
        .padding(0)
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (outline, width) = swatch_outline(selected, hovered);
            button::Style {
                background: Some(color.into()),
                text_color: Studio::BACKGROUND,
                border: Border {
                    color: outline,
                    width,
                    radius: (SWATCH / 2.0).into(),
                },
                shadow: iced::Shadow::default(),
                snap: true,
            }
        })
        .on_press(on_tap)
        .into()
}

// -------------------------------------------------------------- the host

/// Where a [`MenuHost`] pops its menu.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum MenuAnchor {
    /// At the last press inside the host: the right-click or tap-down that
    /// opened it (`details.globalPosition`), or just below the control whose
    /// key did.
    #[default]
    Press,
    /// Just below the host's bottom-left corner, `dy` lower
    /// (`menuAnchorBelow(context, dy: 4)`): a dropdown under its trigger.
    Below(f32),
}

/// [`MenuAnchor::Below`]'s default gap.
pub const MENU_ANCHOR_BELOW_DY: f32 = 4.0;

/// `content`, with `menu` popped over the window while `Some` (see the
/// module docs).
pub struct MenuHost<'a, M> {
    content: Element<'a, M>,
    menu: Option<Element<'a, M>>,
    on_dismiss: M,
    anchor: MenuAnchor,
    which: Option<u64>,
}

/// Wraps `content`; while `menu` is `Some` it is open at the last press
/// inside `content`, and a tap outside it or Escape reports `on_dismiss`.
pub fn menu_host<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    menu: Option<Element<'a, M>>,
    on_dismiss: M,
) -> MenuHost<'a, M> {
    MenuHost {
        content: content.into(),
        menu,
        on_dismiss,
        anchor: MenuAnchor::Press,
        which: None,
    }
}

impl<M> MenuHost<'_, M> {
    pub fn anchor(mut self, anchor: MenuAnchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// `which` its menu is, where a pick in one has another take its place:
    /// the pick's double click then picks nothing in the next. The menu of a
    /// technique marker picked from its cluster's list came up under the
    /// pointer, and the second click opened the library.
    pub fn showing(mut self, which: impl std::hash::Hash) -> Self {
        self.which = Some(key_of(which));
        self
    }
}

/// Where `_MenuLayoutDelegate` puts a menu of `menu` size opened at `at` in
/// a window of `window` size: at the point, pulled back inside the
/// [`MENU_MARGIN`] when it would run past the right or bottom edge, and held
/// at the margin. (Dart's `clamp(8, size.width)` threw in a window narrower
/// than the margin; held at the margin here.)
pub fn menu_position(at: Point, menu: Size, window: Size) -> Point {
    let mut x = at.x;
    let mut y = at.y;
    if x + menu.width > window.width - MENU_MARGIN {
        x = window.width - menu.width - MENU_MARGIN;
    }
    if y + menu.height > window.height - MENU_MARGIN {
        y = window.height - menu.height - MENU_MARGIN;
    }
    Point::new(
        x.max(MENU_MARGIN).min(window.width.max(MENU_MARGIN)),
        y.max(MENU_MARGIN).min(window.height.max(MENU_MARGIN)),
    )
}

/// The host's memory: where the last press inside it landed, and the open
/// menu's barrier.
#[derive(Debug, Default)]
struct HostState {
    /// The last press inside the host, from its top-left: a key's counts as
    /// one below what has the keyboard's ring.
    press: Option<Vector>,
    /// What lies around the open menu, a tap on which dismisses it.
    barrier: MenuBarrier,
    /// Whether the menu was open at the last rebuild.
    open: bool,
    /// Which menu that was ([`MenuHost::showing`]).
    which: Option<u64>,
    /// The menu just opened: its next layout scrolls its current item into
    /// view (`mixer_shared::reveal_current`), as the inspector's menus
    /// open. The interpretations' opened at their top, the current one
    /// (the twentieth) checked out of sight.
    reveal: bool,
    /// What the open menu shows under the pointer, for the overlays it
    /// hands on to report (`handed_on`).
    own: mouse::Interaction,
}

impl<'a, M: Clone + 'a> Widget<M, Theme, Renderer> for MenuHost<'a, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HostState>()
    }

    fn state(&self) -> tree::State {
        let open = self.menu.is_some();
        tree::State::new(HostState {
            barrier: MenuBarrier::opened(),
            open,
            which: self.which,
            reveal: open,
            ..HostState::default()
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![
            Tree::new(&self.content),
            self.menu.as_ref().map_or_else(Tree::empty, Tree::new),
        ]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<HostState>();
        let open = self.menu.is_some();
        let opens = open && !state.open;
        state.reveal |= opens;
        if opens || state.which != self.which {
            state.barrier = MenuBarrier::opened();
        }
        state.open = open;
        state.which = self.which;
        tree.children.resize_with(2, Tree::empty);
        tree.children[0].diff(&self.content);
        match &self.menu {
            Some(menu) => tree.children[1].diff(menu),
            None => tree.children[1] = Tree::empty(),
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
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
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let ringed = match event {
            Event::Keyboard(keyboard::Event::KeyPressed { .. }) => {
                ring_in(&mut self.content, &mut tree.children[0], layout, renderer)
            }
            _ => None,
        };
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
        let state = tree.state.downcast_mut::<HostState>();
        // Every press inside counts, the ones a child took too (the ⋯
        // button's tap-down): the last one opened the menu.
        let bounds = layout.bounds();
        if let Some(at) = ringed {
            let below = Point::new(at.x, at.y + at.height + MENU_ANCHOR_BELOW_DY);
            state.press = Some(below - bounds.position());
        }
        let pressed = match event {
            Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. }) => cursor.position_over(bounds),
            _ => None,
        };
        if let Some(p) = pressed {
            state.press = Some(p - bounds.position());
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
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
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        let bounds = layout.bounds();
        let Tree {
            state, children, ..
        } = tree;
        let [content_tree, menu_tree] = children.as_mut_slice() else {
            return None;
        };
        match &mut self.menu {
            Some(menu) => {
                let host = state.downcast_mut::<HostState>();
                // The host as drawn on the window (a scrolled list moves it).
                let origin = bounds.position() + translation;
                let at = match self.anchor {
                    MenuAnchor::Press => origin + host.press.unwrap_or(Vector::ZERO),
                    MenuAnchor::Below(dy) => origin + Vector::new(0.0, bounds.height + dy),
                };
                Some(overlay::Element::new(Box::new(OpenMenu {
                    menu,
                    tree: menu_tree,
                    at,
                    barrier: &mut host.barrier,
                    reveal: &mut host.reveal,
                    own: &mut host.own,
                    seen: handed_on::Seen::default(),
                    on_dismiss: self.on_dismiss.clone(),
                })))
            }
            None => self.content.as_widget_mut().overlay(
                content_tree,
                layout,
                renderer,
                viewport,
                translation,
            ),
        }
    }
}

impl<'a, M: Clone + 'a> From<MenuHost<'a, M>> for Element<'a, M> {
    fn from(mut host: MenuHost<'a, M>) -> Self {
        let which = host.which;
        host.menu = host
            .menu
            .map(|menu| menu_scope(menu_just_placed(which, menu)));
        Element::new(host)
    }
}

/// The open menu over the whole window (`_InstantMenuRoute`).
struct OpenMenu<'a, 'b, M> {
    menu: &'b mut Element<'a, M>,
    tree: &'b mut Tree,
    at: Point,
    barrier: &'b mut MenuBarrier,
    reveal: &'b mut bool,
    /// What the menu shows under the pointer (`HostState::own`).
    own: &'b mut mouse::Interaction,
    /// Where the overlays it hands on saw the pointer (`handed_on`).
    seen: handed_on::Seen,
    on_dismiss: M,
}

impl<M: Clone> overlay::Overlay<M, Theme, Renderer> for OpenMenu<'_, '_, M> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        // Laid out within the window less the margin all round
        // (`BoxConstraints.loose(biggest).deflate(8)`).
        let limits = layout::Limits::new(
            Size::ZERO,
            Size::new(
                (bounds.width - 2.0 * MENU_MARGIN).max(0.0),
                (bounds.height - 2.0 * MENU_MARGIN).max(0.0),
            ),
        );
        let node = self
            .menu
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let at = menu_position(self.at, node.size(), bounds);
        let node = node.move_to(at);
        if std::mem::take(self.reveal) {
            reveal_current(self.menu, self.tree, &node, renderer);
        }
        // The node spans the window (the barrier); its one child is the menu.
        layout::Node::with_children(bounds, vec![node])
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let cursor = handed_on::cursor(cursor, &self.seen);
        let Some(menu) = layout.children().next() else {
            return;
        };
        self.menu.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            menu,
            cursor,
            &layout.bounds(),
        );
    }

    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        if let Some(menu) = layout.children().next() {
            self.menu
                .as_widget_mut()
                .operate(self.tree, menu, renderer, operation);
        }
    }

    // The menu's own overlays: the tooltip of a name its header cuts short.
    // Not handed on, that tip never showed, and the name could not be read
    // whole there.
    //
    // Handed on as they are, a tip showing over the menu took the pointer's
    // interaction from it, and the page beneath had the real cursor
    // (`handed_on`).
    fn overlay<'c>(
        &'c mut self,
        layout: Layout<'c>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'c, M, Theme, Renderer>> {
        self.seen.set(None);
        let menu = layout.children().next()?;
        let overlay = self.menu.as_widget_mut().overlay(
            self.tree,
            menu,
            renderer,
            &layout.bounds(),
            Vector::ZERO,
        )?;
        Some(handed_on::wrap(overlay, *self.own, &self.seen))
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        // The pointer, and what the menu shows under it, for the overlays
        // it hands on to report.
        let cursor = handed_on::cursor(cursor, &self.seen);
        let own = overlay::Overlay::<M, Theme, Renderer>::mouse_interaction(
            self, layout, cursor, renderer,
        );
        *self.own = own;
        let Some(menu) = layout.children().next() else {
            return;
        };
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => {
                shell.publish(self.on_dismiss.clone());
                shell.capture_event();
                return;
            }
            // As a Mac's menu goes with its app's focus.
            Event::Window(iced::window::Event::Unfocused) => {
                shell.publish(self.on_dismiss.clone());
            }
            _ => {
                // The barrier: a tap outside the menu, of any button, on its
                // release within the tap slop.
                let (tapped, taken) = self.barrier.event(event, menu.bounds(), cursor, shell);
                if tapped {
                    shell.publish(self.on_dismiss.clone());
                }
                if taken {
                    shell.capture_event();
                    return;
                }
            }
        }
        self.menu.as_widget_mut().update(
            self.tree,
            event,
            menu,
            cursor,
            renderer,
            clipboard,
            shell,
            &layout.bounds(),
        );
        // The barrier: nothing beneath sees the pointer or the keyboard
        // (but for the modifiers held, `barrier_holds`).
        if barrier_holds(event) {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let interaction =
            layout
                .children()
                .next()
                .map_or_else(mouse::Interaction::default, |menu| {
                    self.menu.as_widget().mouse_interaction(
                        self.tree,
                        menu,
                        cursor,
                        &layout.bounds(),
                        renderer,
                    )
                });
        // Anything but `None` keeps the cursor from the page beneath: the
        // barrier covers the whole window.
        if interaction == mouse::Interaction::None {
            mouse::Interaction::Idle
        } else {
            interaction
        }
    }
}

#[cfg(test)]
mod tests;
