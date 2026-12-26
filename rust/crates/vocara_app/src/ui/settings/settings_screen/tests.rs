//! The settings page, driven as `settings_screen_test.dart` drove it: the
//! Repair-library flow (confirm → `repair_library` → report toast), the
//! diagnostics export (save panel seam → bundle on disk → toast), the
//! Check-for-updates row (manual check, result line, download dialog), the
//! license page, and the device cards' input-channel and headphones
//! choices. Device enumeration, the update fetch and the save panel are
//! fakes; the settings document lives in a temporary folder.
//!
//! The page alone, over the app's services: its tasks run to completion and
//! their messages are fed back; its timers are fired by hand. The license
//! registry is checked with the licenses (`licenses.rs`), the settings
//! service with the service.

use std::borrow::Cow;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::Size;
use iced_test::selector::{Candidate, Target};
use iced_test::Simulator;
use serde_json::{Map, Value};
use tempfile::TempDir;
use vocara_model::config::environment::AppEnvironment;
use vocara_model::diagnostics::{DiagnosticsLog, DiagnosticsOptions};
use vocara_model::models::audio_device::{AudioDevice, AudioTransport};
use vocara_services::app_settings_service::{DeviceQueries, SettingsStorage};
use vocara_services::local_storage_service::LocalStorageService;
use vocara_services::persistence::RepairReport;
use vocara_services::update_check_service::FetchError;

use super::*;
use crate::router::Navigation;
use crate::ui::core::widgets::confirm_dialog::{Dialog, DialogResult, DialogState, DialogStep};
use crate::ui::home::testing::run_task;
use crate::ui::DialogRequest;

/// Tall enough that every settings section is on screen without scrolling.
const TALL: Size = Size::new(1400.0, 2600.0);

/// The app's fonts (Inter, and the Lucide icons), so text measures as it
/// does in the app.
fn fonts() -> iced::Settings {
    let mut settings = crate::app::settings();
    settings.fonts = font::FACES
        .iter()
        .copied()
        .chain([icons::FONT_BYTES])
        .map(Cow::Borrowed)
        .collect();
    settings
}

fn glyph(icon: Icon) -> String {
    char::from(icon).to_string()
}

/// The `n`-th text reading `label` (0 first), in tree order.
fn nth(label: &str, n: usize) -> impl FnMut(Candidate<'_>) -> Option<Target> + Send {
    let label = label.to_string();
    let mut seen = 0;
    move |candidate: Candidate<'_>| {
        let hit = matches!(&candidate, Candidate::Text { content, .. } if *content == label);
        if !hit {
            return None;
        }
        seen += 1;
        (seen == n + 1).then(|| Target::from(candidate))
    }
}

/// The first text containing `fragment`.
fn containing(fragment: &str) -> impl FnMut(Candidate<'_>) -> Option<Target> + Send {
    let fragment = fragment.to_string();
    move |candidate: Candidate<'_>| {
        let hit =
            matches!(&candidate, Candidate::Text { content, .. } if content.contains(&fragment));
        hit.then(|| Target::from(candidate))
    }
}

// --------------------------------------------------------------- fakes

/// The host's devices, as a test edits them (Dart's `enumerateOutputs`,
/// `enumerateInputs` and `inputChannelCount` closures).
#[derive(Default)]
struct Devices {
    outputs: Mutex<Vec<AudioDevice>>,
    inputs: Mutex<Vec<AudioDevice>>,
    channels: AtomicU32,
    /// How many times the outputs were enumerated.
    reads: AtomicUsize,
}

impl Devices {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn set_outputs(&self, devices: Vec<AudioDevice>) {
        *self.outputs.lock().unwrap() = devices;
    }

    fn set_inputs(&self, devices: Vec<AudioDevice>) {
        *self.inputs.lock().unwrap() = devices;
    }

    fn queries(self: &Arc<Self>) -> DeviceQueries {
        let (outs, ins, channels) = (self.clone(), self.clone(), self.clone());
        DeviceQueries {
            enumerate_outputs: Box::new(move || {
                outs.reads.fetch_add(1, Ordering::SeqCst);
                outs.outputs.lock().unwrap().clone()
            }),
            enumerate_inputs: Box::new(move || ins.inputs.lock().unwrap().clone()),
            input_channel_count: Box::new(move |_| channels.channels.load(Ordering::SeqCst)),
        }
    }
}

fn output(uid: &str, name: &str, transport: AudioTransport) -> AudioDevice {
    AudioDevice {
        transport,
        ..AudioDevice::new(uid, name)
    }
}

fn input(uid: &str, name: &str) -> AudioDevice {
    AudioDevice {
        is_input: true,
        ..AudioDevice::new(uid, name)
    }
}

/// A settings document store whose writes all fail (a full or locked disk).
struct FullDisk;

impl SettingsStorage for FullDisk {
    fn read(&self, _: &str, _: &str) -> io::Result<Option<Map<String, Value>>> {
        Ok(None)
    }

    fn write(&self, _: &str, _: &str, _: &Map<String, Value>) -> io::Result<()> {
        Err(io::Error::other("disk full"))
    }
}

/// An update check against a manifest advertising `latest`, from 1.0.0.
fn updates_to(latest: &str) -> Arc<UpdateCheckService> {
    let body = format!(
        r#"{{"latest": "{latest}", "url": "https://example.com/dl", "notes": "Better vibrato analysis."}}"#
    );
    Arc::new(UpdateCheckService::with_fetcher(
        Box::new(move |_| Ok(body.clone())),
        "1.0.0",
    ))
}

/// What the save panel was asked, and what the bundle hook made.
#[derive(Default)]
struct Calls {
    suggested: Mutex<Vec<String>>,
    bundles: Mutex<Vec<PathBuf>>,
    exports: AtomicUsize,
}

// ------------------------------------------------------------- harness

/// The page over its services, and what it asked of the app.
struct Page {
    screen: SettingsScreen,
    services: Services,
    navigations: Vec<Navigation>,
    dialog: Option<DialogRequest<Message>>,
    _storage: TempDir,
}

/// Makes the page's seams, given the temporary storage folder.
type MakeHooks = Box<dyn FnOnce(&Path) -> SettingsHooks>;

/// Runs on the settings before the page opens.
type Before = Box<dyn FnOnce(&AppSettingsService)>;

/// How a test sets the page up.
struct Setup {
    devices: Arc<Devices>,
    updates: Arc<UpdateCheckService>,
    storage: Option<Arc<dyn SettingsStorage>>,
    hooks: Option<MakeHooks>,
    before: Option<Before>,
}

impl Setup {
    fn new() -> Self {
        Self {
            devices: Devices::new(),
            // Dart's default: the manifest names the running version.
            updates: updates_to("1.0.0"),
            storage: None,
            hooks: None,
            before: None,
        }
    }

    fn devices(mut self, devices: &Arc<Devices>) -> Self {
        self.devices = devices.clone();
        self
    }

    fn updates(mut self, updates: Arc<UpdateCheckService>) -> Self {
        self.updates = updates;
        self
    }

    fn storage(mut self, storage: Arc<dyn SettingsStorage>) -> Self {
        self.storage = Some(storage);
        self
    }

    /// The seams, given the temporary storage folder.
    fn hooks(mut self, hooks: impl FnOnce(&Path) -> SettingsHooks + 'static) -> Self {
        self.hooks = Some(Box::new(hooks));
        self
    }

    fn before(mut self, before: impl FnOnce(&AppSettingsService) + 'static) -> Self {
        self.before = Some(Box::new(before));
        self
    }

    /// Mounts the page and lets its first device refresh land.
    fn mount(self) -> Page {
        let storage = TempDir::new().expect("a temporary folder");
        let mut services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
        let local = Arc::new(LocalStorageService::with_root(storage.path()));
        let document: Arc<dyn SettingsStorage> = self.storage.unwrap_or_else(|| local.clone());
        services.app_settings = Arc::new(AppSettingsService::with_queries(
            document,
            self.devices.queries(),
        ));
        services.local_storage = local;
        services.update_check = self.updates;
        if let Some(before) = self.before {
            before(&services.app_settings);
        }
        let hooks = match self.hooks {
            Some(hooks) => hooks(storage.path()),
            None => test_hooks(storage.path()),
        };
        let (screen, first) = SettingsScreen::with_hooks(&services, hooks);
        let mut page = Page {
            screen,
            services,
            navigations: Vec::new(),
            dialog: None,
            _storage: storage,
        };
        page.drive(first);
        page
    }
}

/// Seams that cancel the save panel and make no bundle; the storage folder
/// is the app's own.
fn test_hooks(root: &Path) -> SettingsHooks {
    let root = root.to_string_lossy().into_owned();
    SettingsHooks {
        pick_save_path: Arc::new(|_| Ok(None)),
        export_diagnostics: Arc::new(|| Err(io::Error::other("no bundle in this test"))),
        app_storage_root: Arc::new(move || Ok(root.clone())),
    }
}

impl Page {
    fn settings(&self) -> &AppSettingsService {
        &self.services.app_settings
    }

    /// Runs `task` to completion, feeding back what it reports.
    fn drive(&mut self, task: Task<Message>) {
        for message in run_task(task) {
            self.send(message);
        }
    }

    /// Handles `message`; its work is run to completion.
    fn send(&mut self, message: Message) {
        let task = self.send_held(message);
        self.drive(task);
    }

    /// Handles `message`, handing back its work unrun.
    fn send_held(&mut self, message: Message) -> Task<Message> {
        let update = self.screen.update(message, &self.services);
        if let Some(navigation) = update.navigation {
            self.navigations.push(navigation);
        }
        if let Some(dialog) = update.dialog {
            assert!(self.dialog.is_none(), "one dialog at a time");
            self.dialog = Some(dialog);
        }
        update.task
    }

    /// Closes the open dialog with `result`.
    fn answer(&mut self, result: DialogResult) {
        let dialog = self.dialog.take().expect("a dialog is open");
        self.send((dialog.on_result)(result));
    }

    fn ui(&self) -> Simulator<'_, Message> {
        Simulator::with_size(fonts(), TALL, self.screen.view())
    }

    /// What clicking the `n`-th `label` reports, unhandled.
    fn clicked_nth(&self, label: &str, n: usize) -> Vec<Message> {
        let mut ui = self.ui();
        ui.click(nth(label, n))
            .unwrap_or_else(|e| panic!("{label} #{n}: {e:?}"));
        ui.into_messages().collect()
    }

    fn clicked(&self, label: &str) -> Vec<Message> {
        self.clicked_nth(label, 0)
    }

    /// Clicks `label` and handles what it reports.
    fn click(&mut self, label: &str) {
        self.click_nth(label, 0);
    }

    fn click_nth(&mut self, label: &str, n: usize) {
        for message in self.clicked_nth(label, n) {
            self.send(message);
        }
    }

    /// Presses Escape and handles what it reports.
    fn escape(&mut self) {
        let messages: Vec<Message> = {
            let mut ui = self.ui();
            let _ = ui.tap_key(iced::keyboard::Key::Named(
                iced::keyboard::key::Named::Escape,
            ));
            ui.into_messages().collect()
        };
        for message in messages {
            self.send(message);
        }
    }

    /// Clicks the widget with `id` and handles what it reports.
    fn click_id(&mut self, id: iced::widget::Id) {
        let messages: Vec<Message> = {
            let mut ui = self.ui();
            ui.click(id).expect("the widget is on screen");
            ui.into_messages().collect()
        };
        for message in messages {
            self.send(message);
        }
    }

    fn shows(&self, label: &str) -> bool {
        self.ui().find(nth(label, 0)).is_ok()
    }

    fn shows_containing(&self, fragment: &str) -> bool {
        self.ui().find(containing(fragment)).is_ok()
    }

    /// How many texts read `label`.
    fn count(&self, label: &str) -> usize {
        let mut ui = self.ui();
        (0..)
            .take_while(|&n| ui.find(nth(label, n)).is_ok())
            .count()
    }
}

// ---------------------------------------------------------------- the page

#[test]
fn the_about_block_shows_the_app_version_and_every_row() {
    let page = Setup::new().mount();
    assert!(page.shows(&format!(
        "Version {} (build {})",
        UpdateCheckService::APP_VERSION,
        UpdateCheckService::APP_BUILD_NUMBER
    )));
    assert!(page.shows("Check for updates"));
    assert!(page.shows("Licenses"));
    assert!(page.shows("Repair library…"));
    assert!(page.shows("Export diagnostics…"));
}

#[test]
fn the_page_lays_out_its_sections_under_the_header() {
    let page = Setup::new().mount();
    assert!(page.shows("Settings"));
    for label in [
        "Audio output",
        "Audio input",
        "Recording",
        "Monitoring",
        "Maintenance",
        "About",
    ] {
        assert!(page.shows(label), "{label}");
    }
    // Each device group offers a System default row and a refresh.
    assert_eq!(page.count(SYSTEM_DEFAULT), 2);
    assert!(page.shows("Follow the macOS output device"));
    assert!(page.shows("Follow the macOS input device"));
    assert_eq!(page.count("Refresh devices"), 2);
    // The monitor reverb, at its default, and the engine's rate.
    assert!(page.ui().find(REVERB_SLIDER).is_ok());
    assert!(page.shows("Reverb"));
    assert!(page.shows("20%"));
    assert!(page.shows(
        "Vocara plays and records at 48 kHz. A device set to another rate works too: its sound \
         is converted. The input device is used for recording and live monitoring."
    ));
    // That footnote sits with the device lists it is about, above
    // Recording, not under the reverb.
    let at = |label: &str| page.ui().find(nth(label, 0)).expect(label).bounds().y;
    let footnote = at(&engine_footnote(48_000.0));
    assert!(at("Audio input") < footnote && footnote < at("Recording"));
    assert!(footnote < at("Reverb"));
    // Nothing to warn about, nothing to mark, nothing to choose between.
    assert!(!page.shows_containing("couldn\u{2019}t be saved"));
    assert!(!page.shows_containing("Bluetooth"));
    assert!(!page.shows("Headphones only"));
    assert!(!page.shows("Input channel"));
}

#[test]
fn the_back_chevron_pops_or_goes_home() {
    let mut page = Setup::new().mount();
    page.click("Back");
    assert_eq!(page.navigations, [Navigation::PopOrGo(Route::Home)]);
}

/// Escape is the back chevron's, as on every page with one: it did
/// nothing.
#[test]
fn escape_pops_or_goes_home_as_the_back_chevron_does() {
    let mut page = Setup::new().mount();
    page.escape();
    assert_eq!(page.navigations, [Navigation::PopOrGo(Route::Home)]);
}

// ------------------------------------------------------------ the devices

#[test]
fn the_device_cards_list_the_devices_and_pick_one() {
    let devices = Devices::new();
    devices.set_outputs(vec![
        AudioDevice {
            rate: 48_000,
            is_default: true,
            ..output("spk", "MacBook Pro Speakers", AudioTransport::BuiltIn)
        },
        AudioDevice {
            rate: 44_100,
            ..output("hdmi", "LG Monitor", AudioTransport::Hdmi)
        },
    ]);
    devices.set_inputs(vec![AudioDevice {
        is_default: true,
        ..input("mic", "MacBook Pro Microphone")
    }]);
    let mut page = Setup::new().devices(&devices).mount();
    assert!(page.shows("MacBook Pro Speakers"));
    assert!(page.shows("48.0 kHz · system default"));
    assert!(page.shows("LG Monitor"));
    assert!(page.shows("44.1 kHz"));
    assert!(page.shows("MacBook Pro Microphone"));
    assert!(page.shows("system default"));
    // System default is the choice in both groups.
    assert_eq!(page.count(&glyph(Icon::Check)), 2);

    page.click("LG Monitor");
    assert_eq!(page.settings().output_device_uid().as_deref(), Some("hdmi"));
    page.click("MacBook Pro Microphone");
    assert_eq!(page.settings().input_device_uid().as_deref(), Some("mic"));
    assert_eq!(page.count(&glyph(Icon::Check)), 2);

    // Back to following the system.
    page.click_nth(SYSTEM_DEFAULT, 0);
    assert_eq!(page.settings().output_device_uid(), None);
    page.click_nth(SYSTEM_DEFAULT, 1);
    assert_eq!(page.settings().input_device_uid(), None);
}

/// The poll had the page drawn twice for every read of the lists, one every
/// 1.5 s, whether anything had changed or not.
#[test]
fn a_device_plugged_in_reaches_the_page_and_an_unchanged_list_says_nothing() {
    let speakers = AudioDevice {
        is_default: true,
        ..output("spk", "MacBook Pro Speakers", AudioTransport::BuiltIn)
    };
    let devices = Devices::new();
    devices.set_outputs(vec![speakers.clone()]);
    let mut page = Setup::new().devices(&devices).mount();
    let a_minute = |page: &Page| {
        crate::ui::at_rest::heard(
            page.screen.subscription(true),
            Instant::now(),
            Duration::from_secs(60),
        )
    };
    let before = devices.reads.load(Ordering::SeqCst);
    assert_eq!(a_minute(&page), []);
    let looks = devices.reads.load(Ordering::SeqCst) - before;
    assert!(looks >= 30, "it goes on looking: {looks}");

    devices.set_outputs(vec![
        speakers,
        output("usb", "USB Audio CODEC", AudioTransport::Usb),
    ]);
    let told = a_minute(&page);
    assert_eq!(told, [Message::SettingsChanged]);
    page.send(Message::SettingsChanged);
    assert!(page.shows("USB Audio CODEC"));
}

#[test]
fn an_unplugged_choice_stays_checked_on_a_disabled_row() {
    let devices = Devices::new();
    devices.set_outputs(vec![
        AudioDevice {
            is_default: true,
            ..output("spk", "MacBook Pro Speakers", AudioTransport::BuiltIn)
        },
        output("usb", "USB Audio CODEC", AudioTransport::Usb),
    ]);
    let mut page = Setup::new().devices(&devices).mount();
    page.click("USB Audio CODEC");
    assert_eq!(page.settings().output_device_uid().as_deref(), Some("usb"));

    // Unplugged: the engine runs on the system default, but the choice is
    // kept, under its last-known name.
    devices.set_outputs(vec![AudioDevice {
        is_default: true,
        ..output("spk", "MacBook Pro Speakers", AudioTransport::BuiltIn)
    }]);
    page.settings().refresh_devices();
    assert!(page.shows("USB Audio CODEC"));
    assert!(page.shows("Unavailable · using system default"));
    assert!(page.shows("Follow the macOS output device · currently active"));
    // Not a live route to pick: its row takes no tap.
    assert!(page.clicked("USB Audio CODEC").is_empty());
    assert_eq!(page.settings().output_device_uid().as_deref(), Some("usb"));
}

#[test]
fn an_unplugged_choice_with_no_known_name_shows_its_uid() {
    let page = Setup::new()
        .before(|settings| settings.set_output_device(Some("AppleUSBAudioEngine:42")))
        .mount();
    assert!(page.shows("AppleUSBAudioEngine:42"));
    assert!(page.shows("Unavailable · using system default"));
}

#[test]
fn refresh_devices_rereads_the_lists_and_one_asked_for_meanwhile_follows() {
    let devices = Devices::new();
    let mut page = Setup::new().devices(&devices).mount();
    assert_eq!(devices.reads.load(Ordering::SeqCst), 1, "once on open");
    assert_eq!(page.screen.toast(), None);
    devices.set_outputs(vec![output("new", "New Headphones", AudioTransport::Usb)]);
    page.click_nth("Refresh devices", 0);
    assert_eq!(devices.reads.load(Ordering::SeqCst), 2);
    assert!(page.shows("New Headphones"));
    // The button's refresh says it ran (a list that did not change looked
    // like a press that did nothing); the poll's, and the one on open,
    // say nothing.
    assert_eq!(page.screen.toast(), Some(DEVICES_REFRESHED));
    page.send(Message::ToastExpired(page.screen.toast_seq().expect("up")));
    assert_eq!(page.screen.toast(), None);

    // One while that refresh runs is owed, not dropped or doubled.
    let running = page.send_held(Message::RefreshDevices);
    let owed = page.send_held(Message::RefreshDevices);
    assert!(run_task(owed).is_empty());
    page.drive(running);
    assert_eq!(devices.reads.load(Ordering::SeqCst), 4);
    assert_eq!(
        page.screen.toast(),
        Some(DEVICES_REFRESHED),
        "once the owed one ran"
    );
    assert_eq!(DEVICE_POLL, Duration::from_millis(1500));
}

// Dart: "offers the input-channel choice for a 2-channel input only".
#[test]
fn the_input_channel_choice_is_offered_for_a_2_channel_input_only() {
    let devices = Devices::new();
    devices.channels.store(2, Ordering::SeqCst);
    let mut page = Setup::new().devices(&devices).mount();
    assert!(page.shows("Input channel"));
    assert!(page.shows("Auto"));
    assert_eq!(
        page.settings().input_channel(),
        GraphAudioPlaybackService::INPUT_CHANNEL_AUTO
    );
    page.click("Input 2");
    assert_eq!(
        page.settings().input_channel(),
        GraphAudioPlaybackService::INPUT_CHANNEL_2
    );
    page.click("Input 1");
    assert_eq!(
        page.settings().input_channel(),
        GraphAudioPlaybackService::INPUT_CHANNEL_1
    );

    // A mono input has nothing to choose between.
    devices.channels.store(1, Ordering::SeqCst);
    page.settings().refresh_devices();
    assert!(!page.shows("Input channel"));
}

// Dart: "names the device the input-channel choice applies to". The chosen
// interface is unplugged, so the default records — and a choice made under
// the chosen one's offline row lands on the default.
#[test]
fn the_input_channel_choice_names_the_device_it_applies_to() {
    let devices = Devices::new();
    devices.set_inputs(vec![AudioDevice {
        is_default: true,
        ..input("second", "Second Interface")
    }]);
    devices.channels.store(2, Ordering::SeqCst);
    let page = Setup::new()
        .devices(&devices)
        .before(|settings| settings.set_input_device(Some("unplugged")))
        .mount();
    assert!(page.shows(
        "Second Interface — Auto follows the input you sing into. Pick one to keep a second \
         source out."
    ));
}

// Dart: "offers the headphones mark for an output no name can tell".
#[test]
fn the_headphones_mark_is_offered_for_an_output_no_name_can_tell() {
    let devices = Devices::new();
    devices.set_outputs(vec![AudioDevice {
        is_default: true,
        ..output("scarlett", "Scarlett 2i2 USB", AudioTransport::Usb)
    }]);
    let mut page = Setup::new().devices(&devices).mount();
    assert!(page.shows("Headphones only"));
    assert!(page.shows_containing("Scarlett 2i2 USB — turn on"));
    assert!(page.shows_containing("Leave it off if speakers ever play from it"));
    assert!(!page.settings().monitor_allowed());

    page.click_id(HEADPHONES_SWITCH);
    assert!(page.settings().output_marked_headphones());
    assert!(page.settings().monitor_allowed());
    // And off again.
    page.click_id(HEADPHONES_SWITCH);
    assert!(!page.settings().output_marked_headphones());

    // The built-in speakers never take the mark.
    devices.set_outputs(vec![AudioDevice {
        is_default: true,
        ..output("spk", "MacBook Pro Speakers", AudioTransport::BuiltIn)
    }]);
    page.settings().refresh_devices();
    assert!(!page.shows("Headphones only"));
}

#[test]
fn the_mark_goes_to_the_output_the_card_showed() {
    // The tap carries the device the card was drawn for, not whatever
    // renders by the time it lands.
    let devices = Devices::new();
    devices.set_outputs(vec![AudioDevice {
        is_default: true,
        ..output("scarlett", "Scarlett 2i2 USB", AudioTransport::Usb)
    }]);
    let mut page = Setup::new().devices(&devices).mount();
    let tap: Vec<Message> = {
        let mut ui = page.ui();
        ui.click(HEADPHONES_SWITCH).expect("the switch");
        ui.into_messages().collect()
    };
    assert_eq!(
        tap,
        [Message::Choose(Choice::Headphones {
            uid: "scarlett".into(),
            on: true
        })]
    );
    devices.set_outputs(vec![AudioDevice {
        is_default: true,
        ..output("focusrite", "Focusrite USB", AudioTransport::Usb)
    }]);
    page.settings().refresh_devices();
    for message in tap {
        page.send(message);
    }
    assert!(!page.settings().output_marked_headphones(), "not this one");
    devices.set_outputs(vec![AudioDevice {
        is_default: true,
        ..output("scarlett", "Scarlett 2i2 USB", AudioTransport::Usb)
    }]);
    page.settings().refresh_devices();
    assert!(page.settings().output_marked_headphones());
}

#[test]
fn a_bluetooth_headset_mic_is_warned_about() {
    let devices = Devices::new();
    let airpods = |is_input| AudioDevice {
        is_default: true,
        is_input,
        is_bluetooth: true,
        ..output("airpods", "AirPods Pro", AudioTransport::Bluetooth)
    };
    devices.set_outputs(vec![airpods(false)]);
    devices.set_inputs(vec![airpods(true)]);
    let page = Setup::new().devices(&devices).mount();
    assert!(page.shows(
        "The microphone is a Bluetooth headset. Bluetooth can\u{2019}t do high-quality sound and a \
         microphone at once, so recording drops the headset to call quality. Pick a different \
         microphone (e.g. the built-in mic)."
    ));
}

#[test]
fn settings_that_did_not_reach_the_disk_say_so() {
    let mut page = Setup::new().storage(Arc::new(FullDisk)).mount();
    assert!(!page.shows_containing("couldn\u{2019}t be saved"));
    page.send(Message::Choose(Choice::MonitorReverb(0.5)));
    assert!(page.settings().persist_failed());
    assert!(page.shows(
        "Your settings couldn\u{2019}t be saved to disk. They are in effect now, but the app will \
         start with the previous ones. Check that the disk is not full or locked."
    ));
    // In effect all the same.
    assert!(page.shows("50%"));
}

// ------------------------------------------------------- the recording offset

#[test]
fn the_take_offset_row_shows_and_sets_the_recording_offset() {
    // What no device reports, the singer sets here: the row starts at no
    // offset, and a drag's last value is what the settings keep.
    let mut page = Setup::new().mount();
    assert!(page.shows("Recording"));
    assert!(page.ui().find(OFFSET_SLIDER).is_ok());
    assert!(page.shows("Take offset"));
    assert!(page.shows("0 ms"));
    assert!(page.shows(OFFSET_FOOTNOTE));
    page.send(Message::Choose(Choice::RecordingOffset(12.0)));
    page.send(Message::Choose(Choice::RecordingOffset(25.0)));
    page.send(Message::OffsetReleased);
    assert_eq!(page.settings().recording_offset_ms(), 25.0);
    assert!(page.shows("+25 ms"));
    // A true minus, as every other reading ("\u{2212}63 dB"), not a hyphen.
    page.send(Message::Choose(Choice::RecordingOffset(-15.0)));
    assert!(page.shows("\u{2212}15 ms"));
    assert!(!page.shows("-15 ms"));
    assert_eq!(offset_label(-0.4), "0 ms");
}

/// A double click on the take offset slider puts it back at no offset.
#[test]
fn a_double_click_resets_the_take_offset_to_zero() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
    let mut page = Setup::new().mount();
    page.send(Message::Choose(Choice::RecordingOffset(40.0)));
    page.send(Message::OffsetReleased);
    let messages: Vec<Message> = {
        let mut ui = page.ui();
        let slider = ui.find(OFFSET_SLIDER).expect("the slider").bounds();
        ui.point_at(iced::Point::new(
            slider.x + slider.width * 0.8,
            slider.center_y(),
        ));
        // 400 ms apart on the clock the slider counts clicks by, however
        // busy the machine.
        for at in [tick(), unhurried_tick()] {
            let _ = handled_at(at, || ui.simulate(iced_test::simulator::click()));
        }
        ui.into_messages().collect()
    };
    assert_eq!(
        messages.last(),
        Some(&Message::OffsetReleased),
        "{messages:?}"
    );
    assert!(messages.contains(&Message::Choose(Choice::RecordingOffset(0.0))));
    for message in messages {
        page.send(message);
    }
    assert_eq!(page.settings().recording_offset_ms(), 0.0);
    assert!(page.shows("0 ms"));
}

/// No key moved the take offset or the monitor reverb: they go by whole ms and
/// whole percents, as they read.
#[test]
fn the_keys_move_the_take_offset_and_the_reverb() {
    use crate::ui::core::widgets::focus_ring::testing::{key, shift, up};
    use crate::ui::core::widgets::focus_ring::RUN_END;
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::key::Named;
    let mut page = Setup::new().mount();
    page.send(Message::Choose(Choice::RecordingOffset(-7.0)));
    page.send(Message::Choose(Choice::MonitorReverb(0.14)));
    let place = |id: iced::widget::Id| {
        let mut ui = page.ui();
        let slider = ui.find(id).expect("the slider");
        slider.bounds().center()
    };
    let (offset, reverb) = (place(OFFSET_SLIDER), place(REVERB_SLIDER));
    let mut window = Window::new(TALL, || page_scope(page.screen.view()));
    for (at, steps, end) in [
        (
            offset,
            [-6.0, -8.0, 0.0].map(Choice::RecordingOffset),
            Message::OffsetReleased,
        ),
        (
            reverb,
            [0.15, 0.13, 0.2].map(Choice::MonitorReverb),
            Message::ReverbReleased,
        ),
    ] {
        window.reach(at);
        let keys = [
            key(Named::ArrowRight),
            key(Named::ArrowLeft),
            shift(Named::ArrowRight),
        ];
        for (event, to) in keys.into_iter().zip(steps) {
            assert_eq!(window.does(event), [Message::Choose(to)]);
        }
        window.does(up(Named::ArrowRight));
        assert_eq!(window.wait(RUN_END), [end]);
    }
}

/// A click on the take offset's knob, then a drag of it, put it at no offset
/// before it moved it.
#[test]
fn a_click_on_the_take_offsets_knob_then_a_drag_moves_it_from_where_it_is() {
    use crate::ui::core::widgets::controls::{thin_slider_knob_x, KNOB};
    use crate::ui::core::widgets::gesture::testing::hand_in;
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
    use iced::mouse::{Button, Event as Mouse};
    let mut page = Setup::new().mount();
    page.send(Message::Choose(Choice::RecordingOffset(100.0)));
    page.send(Message::OffsetReleased);
    let mut ui = page.ui();
    let slider = ui.find(OFFSET_SLIDER).expect("the slider").bounds();
    // 100 ms of 250 either way.
    let knob = iced::Point::new(
        slider.x + thin_slider_knob_x(0.7, slider.width, KNOB),
        slider.center_y(),
    );
    ui.point_at(knob);
    let _ = handled_at(tick(), || ui.simulate(iced_test::simulator::click()));
    let position = iced::Point::new(knob.x + 10.0, knob.y);
    let _ = handled_at(unhurried_tick(), || {
        hand_in(
            &mut ui,
            [
                iced::Event::Mouse(Mouse::ButtonPressed(Button::Left)),
                iced::Event::Mouse(Mouse::CursorMoved { position }),
                iced::Event::Mouse(Mouse::ButtonReleased(Button::Left)),
            ],
        )
    });
    let messages: Vec<Message> = ui.into_messages().collect();
    assert!(
        matches!(
            messages[..],
            [
                Message::Choose(Choice::RecordingOffset(ms)),
                Message::OffsetReleased,
            ] if ms > 100.0
        ),
        "{messages:?}"
    );
}

/// The take offset is bipolar: its fill runs from no offset (the middle)
/// to the knob, either way, not from the left end.
#[test]
fn the_take_offset_slider_fills_from_its_middle() {
    use crate::ui::core::widgets::animated::testing::{near, Frames};
    use crate::ui::core::widgets::controls::{SLIDER_FILL, SLIDER_TRACK};
    use iced::time::Instant;

    // Where the slider lies in the row.
    let slider = {
        let mut ui = Simulator::with_size(
            fonts(),
            Size::new(900.0, 80.0),
            iced::widget::container(offset_row(0.0)).width(900),
        );
        ui.find(OFFSET_SLIDER).expect("the slider").bounds()
    };
    let y = slider.center_y().round();
    let pixel = |window: &mut Frames, ms: f64, x: f32| {
        window.frame(
            iced::widget::container(offset_row(ms)).width(900),
            &[],
            Instant::now(),
        );
        window.pixel(iced::Point::new(x, y))
    };
    let (left, right) = (
        slider.x + slider.width * 0.25,
        slider.x + slider.width * 0.6,
    );
    let mut window = Frames::new(Size::new(900.0, 80.0));
    // Half the most it takes (past the middle): filled between the middle
    // and the knob, not at the left.
    let positive = AppSettingsService::RECORDING_OFFSET_MAX_MS * 0.5;
    assert!(near(pixel(&mut window, positive, right), SLIDER_FILL));
    assert!(near(pixel(&mut window, positive, left), SLIDER_TRACK));
    // Below zero: filled from the knob to the middle.
    let negative = AppSettingsService::RECORDING_OFFSET_MIN_MS * 0.8;
    assert!(near(pixel(&mut window, negative, left), SLIDER_FILL));
    assert!(near(pixel(&mut window, negative, right), SLIDER_TRACK));
}

// ------------------------------------------------------- the monitoring

#[test]
fn choices_apply_one_at_a_time_in_order_and_a_reverb_drag_collapses() {
    let devices = Devices::new();
    devices.channels.store(2, Ordering::SeqCst);
    let mut page = Setup::new().devices(&devices).mount();
    // The first is applied at once; the rest wait their turn.
    let first = page.send_held(Message::Choose(Choice::MonitorReverb(0.3)));
    for later in [
        Message::Choose(Choice::MonitorReverb(0.4)),
        Message::Choose(Choice::MonitorReverb(0.45)),
        Message::Choose(Choice::InputChannel(
            GraphAudioPlaybackService::INPUT_CHANNEL_1,
        )),
        Message::Choose(Choice::MonitorReverb(0.6)),
        Message::Choose(Choice::MonitorReverb(0.7)),
    ] {
        let task = page.send_held(later);
        assert!(run_task(task).is_empty(), "it waits its turn");
    }
    // Drag ticks still waiting collapse into the last; the channel pick
    // between them keeps its place.
    assert_eq!(
        page.screen.pending_choices(),
        [
            Choice::MonitorReverb(0.3),
            Choice::MonitorReverb(0.45),
            Choice::InputChannel(GraphAudioPlaybackService::INPUT_CHANNEL_1),
            Choice::MonitorReverb(0.7),
        ]
    );
    // The slider shows the value asked for while it waits.
    assert!(page.shows("70%"));
    page.drive(first);
    assert!(page.screen.pending_choices().is_empty());
    assert_eq!(page.settings().monitor_reverb_wet(), 0.7);
    assert_eq!(
        page.settings().input_channel(),
        GraphAudioPlaybackService::INPUT_CHANNEL_1
    );
    assert!(page.shows("70%"));
}

/// Waits (bounded) until `count` threads wait in line for their turn to
/// apply choices to `settings`.
fn until_parked_in_line(settings: &Arc<AppSettingsService>, count: usize) {
    let line = turn_line(settings);
    let deadline = Instant::now() + Duration::from_secs(20);
    while line.turns.lock().parked < count {
        assert!(
            Instant::now() < deadline,
            "{count} threads never waited in line"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

// Dart applied each choice the moment it was made: one still waiting when
// the page goes is applied all the same, after the one in flight.
#[test]
fn a_choice_still_waiting_when_the_page_leaves_is_applied_after_the_one_in_flight() {
    let mut page = Setup::new().mount();
    let in_flight = page.send_held(Message::Choose(Choice::MonitorReverb(0.3)));
    let waiting = page.send_held(Message::Choose(Choice::MonitorReverb(0.8)));
    assert!(run_task(waiting).is_empty());
    page.screen.dispose(&page.services);
    // Its turn comes after the one in flight, which has not run yet.
    until_parked_in_line(&page.services.app_settings, 1);
    assert_eq!(page.settings().monitor_reverb_wet(), 0.2);
    page.drive(in_flight);
    let deadline = Instant::now() + Duration::from_secs(20);
    while page.settings().monitor_reverb_wet() != 0.8 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(page.settings().monitor_reverb_wet(), 0.8);
}

// Cmd+Q with a slider still held: only a page that closes saved what waited,
// and the app was gone before the value in flight was written.
#[test]
fn a_quit_waits_for_the_choice_in_flight_and_the_ones_behind_it() {
    let mut page = Setup::new().mount();
    page.screen.finalizer = Arc::new(RecordingFinalizer::for_testing());
    let finalizer = Arc::clone(&page.screen.finalizer);
    let in_flight = page.send_held(Message::Choose(Choice::MonitorReverb(0.3)));
    assert!(finalizer.has_active(), "the first one is held for");
    let waiting = page.send_held(Message::Choose(Choice::MonitorReverb(0.8)));
    assert!(run_task(waiting).is_empty());
    let _ = page.screen.before_quit(&page.services);

    let quit = std::thread::spawn(move || finalizer.finalize_all());
    until_parked_in_line(&page.services.app_settings, 1);
    run_task(in_flight);
    quit.join().expect("the quit guard ran");
    assert!(!page.screen.finalizer.cut_off());
    let stored = page.services.local_storage.read("settings", "audio");
    let stored = stored.expect("read").expect("written");
    assert_eq!(stored["monitorReverbWet"], 0.8);
}

// A page's flush whose thread could not start gives its turn up: the turns
// after it (every later choice on every Settings page, the line being
// shared) go on, where they waited for it for the rest of the run.
#[test]
fn a_turn_given_up_holds_no_turn_after_it() {
    let turns = Arc::new(Turns::default());
    let comes = |turn: u64| {
        let (done, came) = std::sync::mpsc::channel();
        let line = Arc::clone(&turns);
        std::thread::spawn(move || line.take(turn, || done.send(()).unwrap()));
        came.recv_timeout(Duration::from_secs(20)).is_ok()
    };
    // Given up before its turn came.
    turns.give_up(1);
    assert!(comes(0));
    assert!(comes(2), "turn 2 waited for the one given up");
    // Given up as its turn came.
    turns.give_up(3);
    assert!(comes(4), "turn 4 waited for the one given up");
}

// Settings left with a choice still waiting behind one in flight, then
// opened again and a newer choice made: the newer one lands last. (Each page
// kept its own line once, so the reopened page's choice ran at once and the
// left page's older one landed after it.)
#[test]
fn a_choice_on_a_reopened_page_lands_after_the_left_pages_waiting_ones() {
    let mut page = Setup::new().mount();
    let in_flight = page.send_held(Message::Choose(Choice::MonitorReverb(0.3)));
    let waiting = page.send_held(Message::Choose(Choice::MonitorReverb(0.8)));
    assert!(run_task(waiting).is_empty());
    page.screen.dispose(&page.services);
    // Opened again over the same services, and a newer choice made there.
    let hooks = test_hooks(page._storage.path());
    let (reopened, _first) = SettingsScreen::with_hooks(&page.services, hooks);
    page.screen = reopened;
    let newer = page.send_held(Message::Choose(Choice::MonitorReverb(0.5)));
    let newer = std::thread::spawn(move || run_task(newer));
    // It waits for the left page's choices, behind their flush.
    until_parked_in_line(&page.services.app_settings, 2);
    assert_eq!(page.settings().monitor_reverb_wet(), 0.2);
    page.drive(in_flight);
    newer.join().expect("the newer choice applied");
    assert_eq!(page.settings().monitor_reverb_wet(), 0.5);
}

/// A double click on the monitor reverb's slider puts it back at the
/// amount it starts at (it had no double click, where the take offset
/// below and the mixer's levels go back to theirs).
#[test]
fn a_double_click_resets_the_monitor_reverb_to_its_default() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    let mut page = Setup::new().mount();
    page.send(Message::Choose(Choice::MonitorReverb(0.7)));
    page.send(Message::ReverbReleased);
    let messages: Vec<Message> = {
        let mut ui = page.ui();
        let slider = ui.find(REVERB_SLIDER).expect("the slider").bounds();
        ui.point_at(iced::Point::new(
            slider.x + slider.width * 0.9,
            slider.center_y(),
        ));
        // A tick (100 ms) apart on the clock the slider counts clicks by.
        for _ in 0..2 {
            let _ = handled_at(tick(), || ui.simulate(iced_test::simulator::click()));
        }
        ui.into_messages().collect()
    };
    assert_eq!(
        messages.last(),
        Some(&Message::ReverbReleased),
        "{messages:?}"
    );
    assert!(messages.contains(&Message::Choose(Choice::MonitorReverb(0.2))));
    for message in messages {
        page.send(message);
    }
    assert_eq!(page.settings().monitor_reverb_wet(), 0.2);
    assert!(page.shows("20%"));
}

#[test]
fn the_reverb_readout_rounds_the_wet_amount() {
    let mut page = Setup::new().mount();
    page.send(Message::Choose(Choice::MonitorReverb(0.425)));
    assert!(page.shows("43%"));
    page.send(Message::Choose(Choice::MonitorReverb(1.0)));
    assert!(page.shows("100%"));
}

// --------------------------------------------------------- the updates

// Dart: "manual update check surfaces a newer release and its dialog".
#[test]
fn a_manual_update_check_surfaces_a_newer_release_and_its_dialog() {
    let mut page = Setup::new().updates(updates_to("9.9.9")).mount();
    assert!(page.shows("Compares this build against the latest release."));

    // Checking: the row says so and takes no second tap.
    let check = page.send_held(Message::CheckForUpdates);
    assert!(page.shows("Checking…"));
    assert!(page.clicked("Check for updates").is_empty());
    page.drive(check);

    // The download dialog opened; behind it the row shows the result.
    let Some(DialogRequest {
        dialog: Dialog::UpdateDownload(dialog),
        ..
    }) = &page.dialog
    else {
        panic!("the update dialog, through the app's dialog stack")
    };
    assert_eq!(dialog.info().version, "9.9.9");
    let mut state = DialogState::new(Dialog::UpdateDownload(dialog.clone()));
    let later: Vec<_> = {
        let mut ui = Simulator::with_size(fonts(), TALL, state.view());
        crate::ui::core::widgets::confirm_dialog::testing::show(&mut ui);
        assert!(ui.find("Vocara 9.9.9 is available").is_ok());
        assert!(ui.find("Better vibrato analysis.").is_ok());
        ui.click("Later").expect("Later");
        ui.into_messages().collect()
    };
    let steps: Vec<_> = later.into_iter().map(|m| state.step(m)).collect();
    assert_eq!(steps, [DialogStep::Closed(DialogResult::Closed)]);
    page.answer(DialogResult::Closed);
    assert!(page.shows("Vocara 9.9.9 is available. Click for the download."));
    assert!(page.navigations.is_empty());
}

// Dart: "manual update check reports up to date without a dialog".
#[test]
fn a_manual_update_check_reports_up_to_date_without_a_dialog() {
    let mut page = Setup::new().mount();
    page.click("Check for updates");
    assert!(page.shows("You have the latest version."));
    assert!(page.dialog.is_none());
}

// Dart: "a failed manual check degrades to a gentle retry line".
#[test]
fn a_failed_manual_check_degrades_to_a_gentle_retry_line() {
    let offline = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(|_| Err(FetchError("offline".into()))),
        "1.0.0",
    ));
    let mut page = Setup::new().updates(offline).mount();
    page.click("Check for updates");
    assert!(page.shows("Couldn\u{2019}t reach the update server. You can try again later."));
    assert!(page.dialog.is_none());

    // A manifest that was reached but could not be read is not blamed on
    // the network.
    let unreadable = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(|_| Ok(r#"{"latest": "not a version"}"#.to_string())),
        "1.0.0",
    ));
    let mut page = Setup::new().updates(unreadable).mount();
    page.click("Check for updates");
    assert!(page.shows("The update information couldn\u{2019}t be read. You can try again later."));
}

#[test]
fn a_check_started_elsewhere_shows_as_checking_until_it_ends() {
    // Home's auto-check, in flight while Settings is open.
    let (release, parked) = std::sync::mpsc::channel::<()>();
    let parked = Mutex::new(parked);
    let updates = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(move |_| {
            let _ = parked.lock().unwrap().recv();
            Ok(r#"{"latest": "1.0.0", "url": "https://example.com"}"#.to_string())
        }),
        "1.0.0",
    ));
    updates.set_auto_check(true);
    let mut page = Setup::new().updates(updates.clone()).mount();
    let elsewhere = {
        let updates = updates.clone();
        std::thread::spawn(move || updates.auto_check())
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while !updates.checking() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(updates.checking());
    assert!(page.screen.watches_update_check());
    assert!(page.shows("Checking…"));
    assert!(page.clicked("Check for updates").is_empty(), "disabled");

    release.send(()).expect("the check is parked");
    elsewhere.join().expect("the check ends");
    assert!(!page.screen.watches_update_check());
    page.send(Message::UpdateWatch);
    assert!(page.shows("You have the latest version."));
}

/// "Check automatically" reads the answer Home asked for (off until it is
/// given), keeps a new one at once and writes it; turned on, it checks
/// right away, quietly — no dialog: the row and the banner say what it
/// found.
#[test]
fn check_automatically_is_a_switch_that_keeps_its_answer() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&fetches);
    let updates = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(r#"{"latest": "9.9.9", "url": "https://example.com/dl"}"#.to_string())
        }),
        "1.0.0",
    ));
    let mut page = Setup::new().updates(updates.clone()).mount();
    assert!(page.shows("Check automatically"));
    assert!(page.shows(AUTO_CHECK_SUBTITLE));
    assert_eq!(updates.auto_check_preference(), None, "unanswered: off");

    page.click_id(AUTO_CHECK_SWITCH);
    assert_eq!(updates.auto_check_preference(), Some(true));
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "checked right away");
    assert!(page.dialog.is_none(), "quietly");
    assert!(page.shows("Vocara 9.9.9 is available. Click for the download."));
    assert!(page.screen.toast().is_none());

    // Off: kept, and nothing more is fetched.
    page.click_id(AUTO_CHECK_SWITCH);
    assert_eq!(updates.auto_check_preference(), Some(false));
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
}

/// The answer the switch keeps lands in the settings folder, for the next
/// launch to read.
#[test]
fn the_switch_writes_its_answer_for_the_next_launch() {
    let mut page = Setup::new().mount();
    let storage = page.services.local_storage.clone();
    // Kept in the app's storage, as the app's service keeps it (offline
    // here: no test contacts the network).
    let kept_in_storage = || {
        UpdateCheckService::with_fetcher(Box::new(|_| Err(FetchError("offline".into()))), "1.0.0")
            .with_preferences(storage.clone())
    };
    let updates = Arc::new(kept_in_storage());
    page.screen.updates = Arc::clone(&updates);
    page.services.update_check = Arc::clone(&updates);
    page.click_id(AUTO_CHECK_SWITCH);
    let written = storage
        .read("settings", "updates")
        .expect("readable")
        .expect("written");
    assert_eq!(written.get("autoCheck"), Some(&Value::Bool(true)));
    assert_eq!(kept_in_storage().auto_check_preference(), Some(true));
}

/// While an update runs, the row follows it: the download's progress, the
/// install, a failure.
#[test]
fn the_row_follows_an_update_under_way() {
    use crate::ui::home::widgets::update_notice::testing::{image, release, updates};
    use vocara_services::self_update::Phase;
    let fake = updates(true);
    let mut page = Setup::new().mount();
    page.screen.updater = fake.updater.clone();
    fake.updater.prepare();
    fake.updater.start(&release(Some(&image())));
    fake.let_through(1);
    fake.wait_for(&Phase::Downloading {
        done: 1000,
        total: 2500,
    });
    assert!(page.shows("Downloading Vocara 9.9.9… 1 kB of 3 kB"));
    fake.let_through(3);
    fake.settle();
    assert!(page.shows("Installing Vocara 9.9.9… Vocara will relaunch."));

    let failing = updates(false);
    *failing.installer.fails_with.lock().unwrap() = Some("the disk is full".into());
    page.screen.updater = failing.updater.clone();
    failing.updater.start(&release(Some(&image())));
    failing.settle();
    assert!(page.shows("Update failed: the disk is full"));
}

/// A release with its image, on a copy that can replace itself: the row
/// says a click updates, and the dialog the check opens offers "Update now".
#[test]
fn a_release_vocara_can_install_itself_is_offered_as_an_update() {
    use crate::ui::home::widgets::update_notice::testing::{image, manifest, updates};
    let body = manifest("9.9.9", "Better vibrato analysis.", Some(&image()));
    let checks = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(move |_| Ok(body.clone())),
        "1.0.0",
    ));
    let fake = updates(false);
    let mut page = Setup::new().updates(checks).mount();
    page.screen.updater = fake.updater.clone();
    page.click("Check for updates");
    assert!(page.shows("Vocara 9.9.9 is available. Click to update."));
    let Some(DialogRequest {
        dialog: Dialog::UpdateDownload(dialog),
        ..
    }) = &page.dialog
    else {
        panic!("the update dialog")
    };
    let state = DialogState::new(Dialog::UpdateDownload(dialog.clone()));
    let mut ui = Simulator::with_size(fonts(), TALL, state.view());
    assert!(ui.find("Update now").is_ok());
    assert!(ui.find("Open download page").is_err());
}

// ----------------------------------------------------------- the repair

// Dart: "Repair library confirms, runs repairLibrary and toasts the report".
#[test]
fn repair_library_confirms_runs_the_repair_and_toasts_the_report() {
    let mut page = Setup::new().mount();
    page.click("Repair library…");
    // A plain-language confirmation.
    let Some(DialogRequest {
        dialog: Dialog::Confirm(confirm),
        ..
    }) = &page.dialog
    else {
        panic!("the repair confirmation")
    };
    assert_eq!(confirm.title, "Repair library?");
    assert!(confirm.body.as_deref().is_some_and(
        |b| b.contains("whose practice or take is gone is removed. You are asked first")
    ));
    assert_eq!(confirm.confirm_label, "Repair");
    assert!(!confirm.destructive);
    assert!(matches!(confirm.icon, Some(Icon::Wrench)));
    // One confirmation at a time.
    assert!(page.clicked("Repair library…").len() == 1);
    let again = page.send_held(Message::RepairLibrary);
    assert!(run_task(again).is_empty());

    let dialog = page.dialog.take().expect("open");
    let repair = page.send_held((dialog.on_result)(DialogResult::Confirmed(true)));
    assert!(page.screen.repairing());
    assert!(page.shows("Repairing…"));
    assert!(
        page.clicked("Repair library…").is_empty(),
        "disabled while it runs"
    );
    page.drive(repair);

    // A clean in-memory store: nothing found, nothing swept.
    assert!(!page.screen.repairing());
    assert_eq!(
        page.screen.toast(),
        Some("Repair finished. Everything looks consistent.")
    );
    assert!(page.shows("Repair finished. Everything looks consistent."));
    assert!(page.shows("Checks the library for inconsistencies and reclaims unused space."));
}

// Dart: "Repair library cancel runs nothing".
#[test]
fn repair_library_cancel_runs_nothing() {
    let mut page = Setup::new().mount();
    page.click("Repair library…");
    page.answer(DialogResult::Confirmed(false));
    assert!(!page.screen.repairing());
    assert!(page.screen.toast().is_none());
    assert!(!page.shows_containing("Repair finished"));
    // And it can be asked again.
    page.click("Repair library…");
    assert!(page.dialog.is_some());
}

/// A page whose library still has six interpretations of deleted practices.
fn with_leftovers() -> Page {
    let page = Setup::new().mount();
    let songs = &page.services.library.song_repo;
    for n in 0..6 {
        songs.create_practice(&format!("Song {n}")).unwrap();
    }
    let db = page.services.library.persistence().db().clone();
    db.execute("UPDATE practices SET deleted_at = 1", [])
        .unwrap();
    page
}

fn interpretations(page: &Page) -> i64 {
    let live = "SELECT COUNT(*) FROM interpretations WHERE deleted_at IS NULL";
    let db = page.services.library.persistence().db();
    db.query_row(live, [], |r| r.get(0)).unwrap()
}

/// The open dialog, which stays open.
fn told(page: &Page) -> &ConfirmDialog {
    match &page.dialog.as_ref().expect("a dialog is open").dialog {
        Dialog::Confirm(told) => told,
        _ => panic!("a plain dialog"),
    }
}

// It removed 41 items without a word, and counted them as issues repaired.
#[test]
fn a_repair_asks_before_it_removes_more_than_a_few_items_and_says_what_it_removed() {
    let mut page = with_leftovers();
    page.click("Repair library…");
    page.answer(DialogResult::Confirmed(true));
    assert_eq!(told(&page).title, "Remove 6 items from the library?");
    let body = told(&page).body.clone().unwrap();
    assert!(body.starts_with("6 interpretations belong to something that was deleted."));
    assert_eq!(told(&page).confirm_label, "Remove");
    assert!(told(&page).destructive);
    // One question at a time.
    let again = page.send_held(Message::RepairLibrary);
    assert!(run_task(again).is_empty());

    page.answer(DialogResult::Confirmed(false));
    assert_eq!(page.screen.toast(), Some("Nothing was removed."));
    assert_eq!(interpretations(&page), 6);

    page.click("Repair library…");
    page.answer(DialogResult::Confirmed(true));
    page.answer(DialogResult::Confirmed(true));
    assert_eq!(interpretations(&page), 0);
    assert_eq!(told(&page).title, "Repair finished");
    let body = told(&page).body.clone().unwrap();
    assert!(body.starts_with("Removed 6 interpretations"), "{body}");
    assert!(body.contains("\u{201c}backups\u{201d}"), "{body}");
    assert_eq!(told(&page).confirm_label, REVEAL_LIBRARY);
    assert!(!told(&page).destructive);
}

// It said that nothing was removed, of a question about putting names back.
#[test]
fn a_library_that_is_not_to_be_mended_is_said_to_be_unchanged() {
    use vocara_services::persistence::{OpenOptions, Persistence};
    use vocara_store::repositories::SongPracticeRepository;
    let dir = tempfile::tempdir().expect("a temp dir");
    let library = Persistence::open(OpenOptions::new(dir.path())).expect("the library opens");
    library
        .song_repo()
        .create_practice("Better")
        .expect("saved");
    // Its first letter, which its index still has.
    let damage = "UPDATE practices SET title = CAST(x'C26574746572' AS TEXT)";
    library.db().execute(damage, []).expect("damaged");
    let asks = library.repair_library(None).expect("asked");

    let mut page = Setup::new().mount();
    page.send(Message::Repaired(Ok(Box::new(asks))));
    assert_eq!(told(&page).title, "Mend the library?");
    page.answer(DialogResult::Confirmed(false));
    assert_eq!(page.screen.toast(), Some("Nothing was changed."));
}

// They could not be listened to first.
#[test]
fn a_repair_that_asks_about_audio_files_offers_to_show_them() {
    let mut page = Setup::new().mount();
    let mut repairs = Repairs::default();
    repairs.loose.files = vec!["/library/assets/a.wav".into()];
    let mended = None;
    page.send(Message::Repaired(Ok(Box::new(RepairOutcome::Asks {
        repairs: repairs.clone(),
        mended,
    }))));
    assert_eq!(told(&page).title, "Move 1 audio file to the trash?");
    assert_eq!(told(&page).files, repairs.loose.files);
    page.answer(DialogResult::Confirmed(false));
    assert!(!page.screen.repairing());
    assert_eq!(page.screen.toast(), Some("Nothing was removed."));
}

// It said "Everything looks consistent.", in a toast.
#[test]
fn a_repair_that_misses_audio_files_names_them_until_it_is_closed() {
    use vocara_services::persistence::{FilesIn, FilesOf};
    let mut page = Setup::new().mount();
    let take = "the take \u{201c}Take 1\u{201d} of \u{201c}Song\u{201d}";
    let of = || FilesOf {
        files: 1,
        of: vec![FilesIn {
            owner: "\u{201c}Song\u{201d}".to_string(),
            named: vec!["the take \u{201c}Take 1\u{201d}".to_string()],
        }],
        ..FilesOf::default()
    };
    let missing = RepairReport {
        missing: of(),
        ..RepairReport::default()
    };
    let damaged = RepairReport {
        corrupt_pool_files: 1,
        corrupt: of(),
        ..RepairReport::default()
    };
    let unreadable = RepairReport {
        unreadable: of(),
        ..RepairReport::default()
    };
    // Each matter on its own.
    let both = RepairReport {
        missing: of(),
        ..damaged.clone()
    };
    page.send(Message::Repaired(Ok(Box::new(RepairOutcome::Finished(
        both,
    )))));
    let body = told(&page).body.as_deref().expect("what it found");
    assert_eq!(body.matches("\n\n").count(), 1, "{body}");
    page.answer(DialogResult::Confirmed(false));
    for report in [missing, damaged, unreadable] {
        page.send(Message::Repaired(Ok(Box::new(RepairOutcome::Finished(
            report,
        )))));
        assert_eq!(told(&page).title, "Repair finished");
        let body = told(&page).body.as_deref().expect("what it found");
        assert!(body.contains(take), "{body}");
        assert!(!body.contains("consistent"), "{body}");
        assert_eq!(told(&page).confirm_label, REVEAL_LIBRARY);
        assert!(!told(&page).destructive);
        page.answer(DialogResult::Confirmed(false));
        assert!(page.screen.toast().is_none());
    }
}

// The loss of all the audio files passed by in a toast.
#[test]
fn a_repair_that_misses_the_folder_of_the_audio_files_says_so_until_it_is_closed() {
    let mut page = Setup::new().mount();
    let report = RepairReport {
        folder_missing: true,
        ..RepairReport::default()
    };
    let finished = RepairOutcome::Finished(report);
    page.send(Message::Repaired(Ok(Box::new(finished))));
    assert_eq!(told(&page).title, "Repair finished");
    let body = told(&page).body.as_deref().expect("what it found");
    assert!(body.contains("folder \u{201c}assets\u{201d}"), "{body}");
    assert_eq!(told(&page).confirm_label, REVEAL_LIBRARY);
    assert!(page.screen.toast().is_none());
}

// It said "It is safe to try again later.", which nothing had told it, in a
// toast, and left the user there.
#[test]
fn a_repair_that_fails_says_what_may_help_and_offers_the_library_folder() {
    let mut page = Setup::new().mount();
    page.send(Message::Repaired(Err(RepairFailure::Damaged)));
    assert_eq!(told(&page).title, REPAIR_FAILED_TITLE);
    let body = told(&page).body.as_deref().expect("why, and what next");
    assert!(body.contains("couldn\u{2019}t be read") && body.contains("backup"));
    assert!(!body.contains("safe"), "{body}");
    assert_eq!(told(&page).confirm_label, REVEAL_LIBRARY);
    assert!(!told(&page).destructive);
    // The folder is shown only when asked for.
    let on_result = page.dialog.take().expect("the failure").on_result;
    let units = |page: &mut Page, message: Message| page.send_held(message).units();
    let closed = on_result(DialogResult::Confirmed(false));
    assert_eq!(units(&mut page, closed), 0);
    assert_eq!(units(&mut page, Message::RepairTold(true)), 1);
    assert!(!page.screen.repairing(), "it can be tried again");
}

// ------------------------------------------------------ the diagnostics

/// A diagnostics log of the test's own under `dir/log`, holding one entry.
fn own_log(dir: &Path) -> Arc<DiagnosticsLog> {
    let log_dir = dir.join("log");
    std::fs::create_dir_all(&log_dir).expect("the log folder");
    let log = DiagnosticsLog::for_testing(DiagnosticsOptions {
        directory: Some(log_dir),
        ..DiagnosticsOptions::default()
    });
    log.log("settings-test", "one entry for the bundle");
    Arc::new(log)
}

/// Seams that pick `destination` and bundle `log`, recording both.
fn exporting_to(
    destination: PathBuf,
    log: Arc<DiagnosticsLog>,
    calls: &Arc<Calls>,
) -> SettingsHooks {
    let (picks, bundles) = (calls.clone(), calls.clone());
    let destination = destination.to_string_lossy().into_owned();
    SettingsHooks {
        pick_save_path: Arc::new(move |suggested| {
            picks.suggested.lock().unwrap().push(suggested.to_string());
            Ok(Some(destination.clone()))
        }),
        export_diagnostics: Arc::new(move || {
            bundles.exports.fetch_add(1, Ordering::SeqCst);
            let bundle = log.export_archive()?;
            bundles.bundles.lock().unwrap().push(bundle.clone());
            Ok(bundle)
        }),
        app_storage_root: Arc::new(|| {
            Ok(std::env::temp_dir()
                .join("vocara-no-such-root")
                .to_string_lossy()
                .into_owned())
        }),
    }
}

// A copy to a slow drive outlives the page, and what it fails of is said on
// the one open by then.
#[test]
fn an_export_that_fails_once_settings_is_closed_is_said() {
    let dir = TempDir::new().expect("a temporary folder");
    // Into a folder that is gone by then.
    let destination = dir.path().join("gone").join("vocara-diagnostics.txt");
    let hooks = exporting_to(
        destination,
        own_log(dir.path()),
        &Arc::new(Calls::default()),
    );
    let mut page = Setup::new().hooks(move |_| hooks).mount();
    let mut export = Task::none();
    let pick = page.send_held(Message::ExportDiagnostics);
    for message in run_task(pick) {
        export = page.send_held(message);
    }
    page.screen.dispose(&page.services);
    assert!(page.screen.lingers());
    let mut failed = Vec::new();
    for message in run_task(export) {
        failed.extend(page.screen.update(message, &page.services).failed);
    }
    assert_eq!(failed, [DIAGNOSTICS_FAILED]);
    assert!(!page.screen.lingers());
}

// Dart: "Export diagnostics writes the bundle to the picked path".
#[test]
fn export_diagnostics_writes_the_bundle_to_the_picked_path() {
    let dir = TempDir::new().expect("a temporary folder");
    let destination = dir.path().join("vocara-diagnostics.txt");
    let calls = Arc::new(Calls::default());
    let hooks = exporting_to(destination.clone(), own_log(dir.path()), &calls);
    let mut page = Setup::new().hooks(move |_| hooks).mount();

    // The save panel first, then the export once it gave a destination.
    let pick = page.send_held(Message::ExportDiagnostics);
    let picked = run_task(pick);
    assert_eq!(*calls.suggested.lock().unwrap(), ["vocara-diagnostics.txt"]);
    assert!(!page.screen.exporting(), "not while the panel is up");
    let mut export = Task::none();
    for message in picked {
        export = page.send_held(message);
    }
    assert!(page.screen.exporting());
    assert!(page.shows("Exporting…"));
    assert!(
        page.clicked("Export diagnostics…").is_empty(),
        "disabled while it runs"
    );
    page.drive(export);

    assert!(!page.screen.exporting());
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_SAVED));
    assert!(page.shows_containing("Diagnostics saved"));
    let exported = std::fs::read_to_string(&destination).expect("the bundle was written");
    assert!(exported.contains("Vocara diagnostics bundle"));
    assert!(exported.contains("one entry for the bundle"));
}

// Dart: "Export diagnostics refuses the app's own storage". The library
// database and the take pool live there: replacing one of their files with
// the bundle broke the library.
#[test]
fn export_diagnostics_refuses_the_apps_own_storage() {
    let dir = TempDir::new().expect("a temporary folder");
    let library = dir.path().join("library");
    std::fs::create_dir_all(&library).expect("the library folder");
    let db = library.join("vocara.db");
    std::fs::write(&db, "DB").expect("the database");
    let calls = Arc::new(Calls::default());
    let mut hooks = exporting_to(db.clone(), own_log(dir.path()), &calls);
    let root = library.to_string_lossy().into_owned();
    hooks.app_storage_root = Arc::new(move || Ok(root.clone()));
    let mut page = Setup::new().hooks(move |_| hooks).mount();

    page.click("Export diagnostics…");
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_INTO_APP_STORAGE));
    assert!(page.shows_containing("Vocara\u{2019}s own files"));
    assert_eq!(std::fs::read_to_string(&db).expect("the database"), "DB");
    assert_eq!(calls.exports.load(Ordering::SeqCst), 0);
    assert!(!page.screen.exporting());
}

#[test]
fn the_apps_own_storage_is_the_folder_the_services_store_under() {
    let dir = TempDir::new().expect("a temporary folder");
    let calls = Arc::new(Calls::default());
    let log = own_log(dir.path());
    let mut page = Setup::new()
        .hooks(move |root| {
            // Production's root, with the panel and the bundle faked.
            let destination = root.join("vocara-diagnostics.txt");
            SettingsHooks {
                app_storage_root: Arc::new({
                    let root = root.to_string_lossy().into_owned();
                    move || Ok(root.clone())
                }),
                ..exporting_to(destination, log, &calls)
            }
        })
        .mount();
    let production = SettingsHooks::production(&page.services);
    assert_eq!(
        (production.app_storage_root)().expect("the root"),
        page.services
            .local_storage
            .root_dir()
            .expect("the root")
            .to_string_lossy()
    );
    page.click("Export diagnostics…");
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_INTO_APP_STORAGE));
}

// Dart: "a save panel that fails to open says so". Thrown out of the tap,
// it said nothing (a take's export says this).
#[test]
fn a_save_panel_that_fails_to_open_says_so() {
    for pick in [
        Arc::new(|_: &str| Err("panel failed".to_string())) as PickSavePath,
        Arc::new(|_: &str| -> Result<Option<String>, String> { panic!("panel failed") })
            as PickSavePath,
    ] {
        let mut page = Setup::new()
            .hooks(move |root| SettingsHooks {
                pick_save_path: pick,
                ..test_hooks(root)
            })
            .mount();
        page.click("Export diagnostics…");
        assert_eq!(
            page.screen.toast(),
            Some("Couldn\u{2019}t open the save dialog.")
        );
        assert!(page.shows("Couldn\u{2019}t open the save dialog."));
        assert!(!page.screen.exporting());
    }
}

// Dart: "Export diagnostics leaves no temporary bundle behind". The bundle
// is built in a fresh temp folder and then copied to the picked path; every
// export used to leave that folder and its copy of the logs behind.
#[test]
fn export_diagnostics_leaves_no_temporary_bundle_behind() {
    let dir = TempDir::new().expect("a temporary folder");
    let calls = Arc::new(Calls::default());
    let hooks = exporting_to(
        dir.path().join("vocara-diagnostics.txt"),
        own_log(dir.path()),
        &calls,
    );
    let mut page = Setup::new().hooks(move |_| hooks).mount();
    page.click("Export diagnostics…");
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_SAVED));
    let bundles = calls.bundles.lock().unwrap().clone();
    assert_eq!(bundles.len(), 1);
    assert!(!bundles[0].exists(), "temp bundle");
    assert!(
        !bundles[0].parent().expect("its folder").exists(),
        "its temp folder"
    );
}

#[test]
fn a_copy_that_fails_says_so_and_still_drops_the_bundle() {
    let dir = TempDir::new().expect("a temporary folder");
    let calls = Arc::new(Calls::default());
    let hooks = exporting_to(
        dir.path()
            .join("no-such-folder")
            .join("vocara-diagnostics.txt"),
        own_log(dir.path()),
        &calls,
    );
    let mut page = Setup::new().hooks(move |_| hooks).mount();
    page.click("Export diagnostics…");
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_FAILED));
    assert!(page.shows("Couldn\u{2019}t save the diagnostics file."));
    let bundles = calls.bundles.lock().unwrap().clone();
    assert_eq!(bundles.len(), 1);
    assert!(
        !bundles[0].exists(),
        "a failed copy leaves no bundle either"
    );
}

#[test]
fn a_bundle_that_cannot_be_made_says_so() {
    let mut page = Setup::new()
        .hooks(|root| SettingsHooks {
            pick_save_path: Arc::new({
                let destination = root.join("out").to_string_lossy().into_owned();
                move |_| Ok(Some(destination.clone()))
            }),
            app_storage_root: Arc::new(|| Err(io::Error::other("no folder to judge by"))),
            ..test_hooks(root)
        })
        .mount();
    page.click("Export diagnostics…");
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_FAILED));
}

// Dart: "Export diagnostics does nothing when the save panel is cancelled".
#[test]
fn export_diagnostics_does_nothing_when_the_save_panel_is_cancelled() {
    let picks = Arc::new(AtomicUsize::new(0));
    let counted = picks.clone();
    let mut page = Setup::new()
        .hooks(move |root| SettingsHooks {
            pick_save_path: Arc::new(move |_| {
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }),
            ..test_hooks(root)
        })
        .mount();
    page.click("Export diagnostics…");
    assert!(page.screen.toast().is_none());
    assert!(!page.shows_containing("Diagnostics saved"));
    assert!(!page.screen.exporting());
    // One panel at a time, and another once it closed.
    let pick = page.send_held(Message::ExportDiagnostics);
    let second = page.send_held(Message::ExportDiagnostics);
    assert!(run_task(second).is_empty());
    page.drive(pick);
    page.click("Export diagnostics…");
    assert_eq!(picks.load(Ordering::SeqCst), 3);
}

// -------------------------------------------------- the toast, licenses

#[test]
fn a_toast_stays_its_time_and_a_new_one_replaces_it() {
    let mut page = Setup::new().mount();
    let nothing_to_do = RepairOutcome::Finished(RepairReport::default());
    page.send(Message::Repaired(Ok(Box::new(nothing_to_do))));
    let first = page.screen.toast_seq().expect("a toast");
    page.send(Message::Exported(Exported::Saved));
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_SAVED));
    // The replaced toast's time changes nothing.
    page.send(Message::ToastExpired(first));
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_SAVED));
    let second = page.screen.toast_seq().expect("a toast");
    page.send(Message::ToastExpired(second));
    assert!(page.screen.toast().is_none());
    // (Drawn while it leaves.)
    let left = std::time::Instant::now() + crate::ui::snack::TRANSITION;
    page.send(Message::ToastFrame(left));
    assert!(!page.shows_containing("Diagnostics saved"), "gone");
}

#[test]
fn a_toast_swiped_away_goes_at_once_with_its_time() {
    let mut page = Setup::new().mount();
    page.send(Message::Exported(Exported::Saved));
    let seq = page.screen.toast_seq().expect("a toast");
    // Its `Dismissible` reports it once it has slid out: it goes with no
    // exit of its own (`removeCurrentSnackBar(reason: swipe)`).
    page.send(Message::ToastSwiped(seq));
    assert!(page.screen.toast().is_none());
    assert!(page.screen.toast_timer().is_none(), "its timer with it");
    assert!(
        !page.shows_containing("Diagnostics saved"),
        "not drawn leaving"
    );
    // A stale report takes down nothing.
    page.send(Message::Exported(Exported::Saved));
    page.send(Message::ToastSwiped(seq));
    assert_eq!(page.screen.toast(), Some(DIAGNOSTICS_SAVED));
}

#[test]
fn the_toast_stays_3_5_s_from_the_end_of_its_entrance() {
    let mut page = Setup::new().mount();
    page.send(Message::Exported(Exported::Saved));
    let timer = page.screen.toast_timer().expect("its timer");
    assert_eq!(TOAST_DURATION, Duration::from_millis(3500));
    let entered = snack::now() + snack::TRANSITION;
    assert_eq!(timer.deadline, entered + TOAST_DURATION);
}

// Dart: "Licenses opens the license page with the hand-maintained
// bundled-component entries registered" (the registry itself is checked in
// licenses.rs).
#[test]
fn licenses_opens_the_license_page_and_its_back_returns_to_settings() {
    let mut page = Setup::new().mount();
    page.click("Licenses");
    assert!(page.screen.licenses_open());
    assert!(page.shows("Powered by iced"));
    assert!(page.shows("Inter (font)"));
    assert!(!page.shows("Check for updates"), "the page covers Settings");
    page.click_id(licenses::BACK);
    assert!(!page.screen.licenses_open());
    assert!(page.shows("Check for updates"));
    assert!(page.navigations.is_empty(), "Settings stays");
}

/// Escape on the license page is its back button's: back to Settings, and
/// no further (the page ignored the key).
#[test]
fn escape_on_the_license_page_returns_to_settings() {
    let mut page = Setup::new().mount();
    page.click("Licenses");
    page.escape();
    assert!(!page.screen.licenses_open());
    assert!(page.navigations.is_empty(), "Settings stays");
}

/// Back from the license page puts Settings back where it was scrolled:
/// the page took Settings' widgets, and with them its scroll.
#[test]
fn back_from_the_licenses_keeps_the_settings_scroll() {
    use iced::advanced::widget::operation::{self, Operation};
    use iced::advanced::widget::Id as WidgetId;
    use iced::{Rectangle, Vector};
    use iced_test::runtime::user_interface::{Cache, UserInterface};

    /// Reads how far the settings' scroll view is scrolled.
    struct Offset(Option<f32>);
    impl Operation for Offset {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn scrollable(
            &mut self,
            id: Option<&WidgetId>,
            _bounds: Rectangle,
            _content_bounds: Rectangle,
            translation: Vector,
            _state: &mut dyn operation::Scrollable,
        ) {
            if id == Some(&SCROLL) {
                self.0 = Some(translation.y);
            }
        }
    }

    let mut page = Setup::new().mount();
    page.send(Message::Scrolled(240.0));
    page.click("Licenses");
    let back = page.send_held(Message::Licenses(licenses::Message::Back));
    assert!(!page.screen.licenses_open());
    let operations: Vec<_> = match iced_test::runtime::task::into_stream(back) {
        Some(stream) => {
            use iced::futures::StreamExt;
            iced::futures::executor::block_on(
                stream
                    .filter_map(|action| async move {
                        match action {
                            iced_test::runtime::Action::Widget(op) => Some(op),
                            _ => None,
                        }
                    })
                    .collect(),
            )
        }
        None => Vec::new(),
    };
    assert!(!operations.is_empty(), "Back scrolls Settings back");
    // Settings, rebuilt in a short window: its scroll view comes back at
    // the offset it had.
    let mut renderer = iced::futures::executor::block_on(
        <iced::Renderer as iced::advanced::renderer::Headless>::new(
            font::REGULAR,
            theme::DEFAULT_TEXT_SIZE.into(),
            None,
        ),
    )
    .expect("a headless renderer");
    let mut ui = UserInterface::build(
        page.screen.view(),
        Size::new(1100.0, 600.0),
        Cache::default(),
        &mut renderer,
    );
    for mut op in operations {
        ui.operate(&renderer, op.as_mut());
    }
    let mut offset = Offset(None);
    ui.operate(&renderer, &mut offset);
    assert_eq!(offset.0, Some(240.0));
}

/// ...and keeps it there once the license page has slid all out, the page
/// run as the app runs it: each frame's view rebuilt into the last one's
/// tree, what it reports handled. Settings bare after the slide was a new
/// scroll view, at the top, which reported 0 back.
#[test]
fn settings_stays_where_it_was_scrolled_once_the_license_page_has_gone() {
    use iced::advanced::widget::operation::{self, Operation};
    use iced::advanced::widget::Id as WidgetId;
    use iced::{Rectangle, Vector};
    use iced_test::runtime::user_interface::{Cache, UserInterface};
    use std::time::Instant;

    use crate::ui::core::widgets::slide::PAGE_TRANSITION;

    /// Reads how far the settings' scroll view is scrolled.
    struct Offset(Option<f32>);
    impl Operation for Offset {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn scrollable(
            &mut self,
            id: Option<&WidgetId>,
            _bounds: Rectangle,
            _content_bounds: Rectangle,
            translation: Vector,
            _state: &mut dyn operation::Scrollable,
        ) {
            if id == Some(&SCROLL) {
                self.0 = Some(translation.y);
            }
        }
    }

    /// The widget operations `task` asks for.
    fn operations(task: Task<Message>) -> Vec<Box<dyn Operation>> {
        let Some(stream) = iced_test::runtime::task::into_stream(task) else {
            return Vec::new();
        };
        use iced::futures::StreamExt;
        iced::futures::executor::block_on(
            stream
                .filter_map(|action| async move {
                    match action {
                        iced_test::runtime::Action::Widget(op) => Some(op),
                        _ => None,
                    }
                })
                .collect(),
        )
    }

    /// A window of 1100 by 600 drawing the page frame by frame.
    struct Window {
        renderer: iced::Renderer,
        cache: Cache,
    }
    impl Window {
        /// Builds the page's view into the last frame's tree, performs
        /// `operations` on it, draws a frame and hands the page what it
        /// reports: how far Settings is scrolled, where it is shown.
        fn frame(&mut self, page: &mut Page, operations: Vec<Box<dyn Operation>>) -> Option<f32> {
            let mut ui = UserInterface::build(
                page.screen.view(),
                Size::new(1100.0, 600.0),
                std::mem::take(&mut self.cache),
                &mut self.renderer,
            );
            for mut op in operations {
                ui.operate(&self.renderer, op.as_mut());
            }
            let mut messages = Vec::new();
            let _ = ui.update(
                &[iced::Event::Window(iced::window::Event::RedrawRequested(
                    Instant::now(),
                ))],
                iced::mouse::Cursor::Unavailable,
                &mut self.renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
            let mut offset = Offset(None);
            ui.operate(&self.renderer, &mut offset);
            self.cache = ui.into_cache();
            for message in messages {
                page.send(message);
            }
            offset.0
        }
    }

    let mut window = Window {
        renderer: iced::futures::executor::block_on(
            <iced::Renderer as iced::advanced::renderer::Headless>::new(
                font::REGULAR,
                theme::DEFAULT_TEXT_SIZE.into(),
                None,
            ),
        )
        .expect("a headless renderer"),
        cache: Cache::default(),
    };
    let mut page = Setup::new().mount();
    assert_eq!(window.frame(&mut page, Vec::new()), Some(0.0));
    // Scrolled down: the view reports where it is.
    let down = iced::widget::operation::scroll_to(
        SCROLL,
        iced::widget::scrollable::AbsoluteOffset {
            x: None,
            y: Some(240.0),
        },
    );
    assert_eq!(window.frame(&mut page, operations(down)), Some(240.0));
    assert_eq!(page.screen.scroll, 240.0);
    // The license page slides in and covers Settings.
    page.send(Message::OpenLicenses);
    window.frame(&mut page, Vec::new());
    page.send(Message::Frame(Instant::now() + PAGE_TRANSITION));
    assert_eq!(window.frame(&mut page, Vec::new()), None);
    // Back: Settings slides back in where it was...
    let back = page.send_held(Message::Licenses(licenses::Message::Back));
    assert_eq!(window.frame(&mut page, operations(back)), Some(240.0));
    // ...and stays there once the license page has gone.
    page.send(Message::Frame(Instant::now() + PAGE_TRANSITION));
    assert!(page.screen.closed_licenses.is_none(), "the slide is over");
    assert_eq!(window.frame(&mut page, Vec::new()), Some(240.0));
    assert_eq!(window.frame(&mut page, Vec::new()), Some(240.0));
    assert_eq!(page.screen.scroll, 240.0);
}

/// The diagnostics bundle names the version About shows when there is no
/// app bundle to read it from (it wrote "app version: unknown").
#[test]
fn the_diagnostics_bundle_names_the_built_version() {
    assert_eq!(
        built_version(),
        format!(
            "{} ({})",
            UpdateCheckService::APP_VERSION,
            UpdateCheckService::APP_BUILD_NUMBER
        )
    );
    let dir = TempDir::new().expect("a temporary folder");
    let log = own_log(dir.path());
    let bundle = log
        .export_archive_with_version(&built_version())
        .expect("a bundle");
    let text = std::fs::read_to_string(&bundle).expect("the bundle");
    DiagnosticsLog::discard_archive(&bundle);
    assert!(text.contains(&format!("app version: {}\n", built_version())));
}

#[test]
fn the_license_page_slides_in_over_settings_and_back_out() {
    use crate::ui::core::motion::Curve;
    use crate::ui::core::widgets::slide::{cupertino, PAGE_TRANSITION};
    use std::time::Instant;

    let mut page = Setup::new().mount();
    assert!(!page.screen.is_animating(Instant::now()), "idle: no frames");
    let t0 = Instant::now();
    page.send(Message::OpenLicenses);
    let after = Instant::now();
    assert!(page.screen.licenses_open(), "open at once");
    assert!(page.screen.is_animating(t0), "frames while it slides");
    let route = |page: &Page, t| {
        let route = page.screen.licenses_route.as_ref().expect("sliding");
        cupertino(route, t)
    };
    let (moving, covered, _) = route(&page, t0);
    assert!((moving - 1.0).abs() < 1e-3 && covered.abs() < 1e-3, "start");
    // It started between the two, and moves one way.
    let half = PAGE_TRANSITION / 2;
    let (late, _, _) = route(&page, after + half);
    let (early, _, _) = route(&page, t0 + half);
    let expected = 1.0 - Curve::FastEaseInToSlowEaseOut.transform(0.5);
    assert!(
        (late - 1e-3..early + 1e-3).contains(&expected),
        "middle: {late} to {early}"
    );
    let (moving, covered, _) = route(&page, after + PAGE_TRANSITION);
    assert!(
        moving.abs() < 1e-3 && (covered + 1.0 / 3.0).abs() < 1e-3,
        "end"
    );
    page.send(Message::Frame(Instant::now() + PAGE_TRANSITION));
    assert!(page.screen.licenses_route.is_none());

    // Back: it slides out, drawn (not reachable) until it has.
    let t1 = Instant::now();
    page.send(Message::Licenses(licenses::Message::Back));
    let after = Instant::now();
    assert!(!page.screen.licenses_open(), "closed at once");
    assert!(page.screen.closed_licenses.is_some());
    assert!(
        !page.shows("Powered by iced"),
        "the page going takes no part"
    );
    let (moving, _, _) = route(&page, t1);
    assert!(moving.abs() < 1e-3, "it starts all in");
    let (moving, _, _) = route(&page, after + PAGE_TRANSITION);
    assert!((moving - 1.0).abs() < 1e-3, "and ends all out");
    page.send(Message::Frame(Instant::now() + PAGE_TRANSITION));
    assert!(page.screen.closed_licenses.is_none(), "let go");
    assert!(!page.screen.is_animating(Instant::now()));
}

#[test]
fn a_license_page_whose_last_frame_came_late_still_slides_all_out() {
    // Its last frame handled just before the end, the clock past it: the
    // frames go on until one at the end lets the page go. Judged by the
    // clock alone, it stayed drawn part-way out over Settings.
    use crate::ui::core::widgets::slide::PAGE_TRANSITION;
    use std::time::{Duration, Instant};

    let mut page = Setup::new().mount();
    page.send(Message::OpenLicenses);
    page.send(Message::Frame(Instant::now() + PAGE_TRANSITION));
    // The motion starts between `before` and `after`: a frame 5 ms short of
    // `before`'s end is short of its end, and 30 ms past `after`'s is past.
    let before = Instant::now();
    page.send(Message::Licenses(licenses::Message::Back));
    let after = Instant::now();
    page.send(Message::Frame(
        before + PAGE_TRANSITION - Duration::from_millis(5),
    ));
    let late = after + PAGE_TRANSITION + Duration::from_millis(30);
    assert!(!page.screen.is_animating(late), "the clock is past the end");
    assert!(page.screen.closed_licenses.is_some(), "still drawn");
    assert!(page.screen.wants_frames(late), "so the frames go on");
    page.send(Message::Frame(late));
    assert!(page.screen.closed_licenses.is_none(), "let go");
    assert!(!page.screen.wants_frames(late), "and the frames stop");
}

#[test]
fn the_page_hears_the_settings_notify() {
    let page = Setup::new().mount();
    let feed = SettingsFeed(page.services.app_settings.clone());
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let mut changes = Box::pin(settings_changes(&feed));
    // A change made anywhere (the settings load, an engine's report).
    page.settings().set_monitor_reverb(0.9);
    assert_eq!(rt.block_on(changes.next()), Some(()));
    // Dropped with the page: its listener is removed, and a change after it
    // goes nowhere.
    drop(changes);
    page.settings().set_monitor_reverb(0.1);
    assert_eq!(page.settings().monitor_reverb_wet(), 0.1);
}

// --------------------------------------------------------------- rows

#[test]
fn a_cards_rows_show_no_ink_but_take_taps_under_the_click_cursor() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use iced::{mouse, Event, Point};

    // Dart's rows were InkWells inside the card's opaque Container, with no
    // Material between: their ink went on the Scaffold's Material, under
    // the card. So neither hovering nor pressing a row tints it.
    let view = || {
        group(vec![
            action_row(
                Icon::Wrench,
                "Repair library…",
                "Checks.",
                Some(Message::RepairLibrary),
                false,
            ),
            separator(ICON_ROW_INSET),
            action_row(Icon::FileDown, "Export", "Saves.", None, false),
        ])
    };
    let mut window = Frames::new(Size::new(400.0, 160.0));
    let t0 = Instant::now();
    // Over the first row, clear of its text and chevron.
    let spot = Point::new(300.0, 10.0);
    window.point_at(spot);
    window.frame(view(), &[], t0);
    window.frame(view(), &[], t0 + 200 * MS);
    // Studio.hover is a few steps off the group's color: compare exactly.
    let card_color = Studio::SURFACE.into_rgba8();
    assert_eq!(window.pixel(spot).into_rgba8(), card_color, "hovered");
    assert_eq!(window.interaction(), mouse::Interaction::Pointer);

    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let (_, messages) = window.frame_messages(view(), std::slice::from_ref(&press), t0 + 300 * MS);
    assert!(messages.is_empty());
    window.frame(view(), &[], t0 + 600 * MS);
    assert_eq!(window.pixel(spot).into_rgba8(), card_color, "pressed");
    let (_, messages) =
        window.frame_messages(view(), std::slice::from_ref(&release), t0 + 700 * MS);
    assert!(matches!(messages.as_slice(), [Message::RepairLibrary]));

    // A disabled row: no tap, and no click cursor.
    window.point_at(Point::new(300.0, 100.0));
    let (_, messages) = window.frame_messages(view(), &[press, release], t0 + 800 * MS);
    assert!(messages.is_empty());
    assert_ne!(window.interaction(), mouse::Interaction::Pointer);
}

// Settings → Take offset: a double click put it back at 0 ms, and nothing
// said so.
#[test]
fn the_take_offset_says_a_double_click_resets_it() {
    use crate::ui::core::widgets::controls::with_reset_hint;
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    let size = Size::new(640.0, 120.0);
    let bounds = Simulator::with_size(iced::Settings::default(), size, offset_row(12.0))
        .find(OFFSET_SLIDER)
        .expect("the slider")
        .bounds();
    assert!(tip_reads(
        size,
        bounds.center(),
        offset_row(12.0),
        &with_reset_hint(OFFSET_TIP)
    ));
}

// Settings → Reverb: the slider's tooltip read "Double-click to reset" with
// nothing above it to say what it would reset.
#[test]
fn the_monitor_reverb_tip_names_it_above_its_reset() {
    use crate::ui::core::widgets::controls::with_reset_hint;
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    let size = Size::new(640.0, 120.0);
    let bounds = Simulator::with_size(iced::Settings::default(), size, reverb_row(0.4))
        .find(REVERB_SLIDER)
        .expect("the slider")
        .bounds();
    assert!(tip_reads(
        size,
        bounds.center(),
        reverb_row(0.4),
        &with_reset_hint(REVERB_TIP)
    ));
}
