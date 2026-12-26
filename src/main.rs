#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod media_controls;
mod protocol;
mod spectrum;
mod storage;
mod tray;

use backend::{BackendCommand, BackendEvent};
use iced::widget::{
    button, canvas, column, container, image, row, rule, scrollable, slider, stack, svg, text,
    text_input, tooltip, vertical_slider, Space,
};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Point, Rectangle, Size, Subscription,
    Task, Theme,
};
use media_controls::MediaAction;
use spectrum::{CaptureCommand, CaptureEvent, DISPLAY_RANGE_DB};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Page {
    Overview,
    Equalizer,
    Room,
    Device,
    Settings,
}

#[derive(Default)]
struct DeviceInventory {
    rows: Vec<String>,
    edifier_classic_address: Option<u64>,
    edifier_model: Option<String>,
}

#[derive(Clone, Debug)]
enum Message {
    SelectPage(Page),
    FindSpeaker,
    StopConnect,
    Tick,
    VolumeInput(String),
    VolumeCommit,
    VolumeDown,
    VolumeUp,
    ToggleSpeakerMute,
    Mode(u8),
    EqPreview(usize, u8),
    EqCommit(usize),
    Preset(EqPreset),
    UndoEq,
    RedoEq,
    ProfileName(String),
    SaveProfile,
    LoadProfile(usize),
    DeleteProfile(usize),
    LowCut(u8),
    LowCutCommit,
    Slope(u8),
    AcousticSpace(u8),
    AcousticSpaceCommit,
    DesktopControl(bool),
    Playback(MediaAction),
    AutoConnectOnStartup(bool),
    OpenOnStartup(bool),
    MinimizeToTray(bool),
    WindowOpened(iced::window::Id),
    LatestWindow(Option<iced::window::Id>),
    WindowHandle(Result<u64, String>),
    CloseRequested(iced::window::Id),
}

#[derive(Clone, Copy, Debug)]
enum EqPreset {
    Bass,
    Jazz,
    Rock,
    Vocals,
    Acoustic,
    Flat,
}

struct App {
    page: Page,
    status: String,
    connected_devices: Vec<String>,
    selected_model: String,
    speaker: protocol::SpeakerState,
    last_nonzero_volume: Option<u8>,
    low_cut: u8,
    slope: u8,
    acoustic_space: u8,
    desktop_control: bool,
    is_playing: bool,
    playback_error: Option<String>,
    playback_status_error: Option<String>,
    playback_status_events: Receiver<Result<bool, String>>,
    spectrum_tx: Sender<CaptureCommand>,
    spectrum_events: Receiver<CaptureEvent>,
    spectrum_capture_active: bool,
    spectrum_frequencies: Vec<u16>,
    spectrum_levels: Vec<f32>,
    spectrum_output: Option<String>,
    spectrum_error: Option<String>,
    volume_input: String,
    volume_input_dirty: bool,
    pending_volume: Option<u8>,
    pending_mode: Option<u8>,
    pending_eq: Vec<Option<u8>>,
    pending_low_cut: Option<u8>,
    pending_slope: Option<u8>,
    pending_space: Option<u8>,
    pending_desktop: Option<bool>,
    edit_revision: u64,
    applied_revision: u64,
    connecting: bool,
    device_query: Option<Receiver<DeviceInventory>>,
    backend_tx: Sender<BackendCommand>,
    backend_events: Receiver<BackendEvent>,
    cancel_connect: Arc<AtomicBool>,
    user_data: storage::UserData,
    settings_error: Option<String>,
    settings_toggle_progress: [f32; 3],
    start_hidden: bool,
    tray: Option<tray::Tray>,
    window_handle: Option<u64>,
    window_handle_lookup_pending: bool,
    pending_hide_window: Option<iced::window::Id>,
    profile_name: String,
    drag_start: Option<storage::EqSnapshot>,
}

impl App {
    fn boot(start_hidden: bool) -> Self {
        let (backend_tx, backend_events, cancel_connect) = backend::spawn_backend();
        let playback_status_events = media_controls::monitor();
        let (spectrum_tx, spectrum_events) = spectrum::spawn();
        let user_data = storage::UserData::load();
        let startup_error = user_data
            .settings
            .open_on_startup
            .then(|| storage::set_launch_on_startup(true).err())
            .flatten();
        let settings_toggle_progress = setting_toggle_targets(user_data.settings);
        let mut app = Self {
            page: Page::Overview,
            status: "Not connected".into(),
            connected_devices: Vec::new(),
            selected_model: "Edifier speaker".into(),
            speaker: protocol::SpeakerState::default(),
            last_nonzero_volume: None,
            low_cut: 20,
            slope: 0,
            acoustic_space: 0,
            desktop_control: false,
            is_playing: false,
            playback_error: None,
            playback_status_error: None,
            playback_status_events,
            spectrum_tx,
            spectrum_events,
            spectrum_capture_active: false,
            spectrum_frequencies: Vec::new(),
            spectrum_levels: Vec::new(),
            spectrum_output: None,
            spectrum_error: None,
            volume_input: String::new(),
            volume_input_dirty: false,
            pending_volume: None,
            pending_mode: None,
            pending_eq: vec![None; 9],
            pending_low_cut: None,
            pending_slope: None,
            pending_space: None,
            pending_desktop: None,
            edit_revision: 0,
            applied_revision: 0,
            connecting: false,
            device_query: None,
            backend_tx,
            backend_events,
            cancel_connect,
            user_data,
            settings_error: startup_error,
            settings_toggle_progress,
            start_hidden,
            tray: None,
            window_handle: None,
            window_handle_lookup_pending: false,
            pending_hide_window: None,
            profile_name: String::new(),
            drag_start: None,
        };
        if start_hidden {
            if let Err(error) = app.ensure_tray() {
                app.settings_error = Some(error);
            }
        }
        if app.user_data.settings.auto_connect {
            app.find_speaker();
        }
        app
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectPage(page) => {
                self.page = page;
                self.sync_spectrum_capture();
            }
            Message::FindSpeaker => self.find_speaker(),
            Message::StopConnect => {
                self.cancel_connect.store(true, Ordering::Relaxed);
                self.device_query = None;
                self.connecting = true;
                self.status = "Stopping connection…".into();
                let _ = self.backend_tx.send(BackendCommand::Disconnect);
            }
            Message::Tick => return self.poll(),
            Message::VolumeInput(value) => {
                self.volume_input = value.chars().filter(char::is_ascii_digit).take(3).collect();
                self.volume_input_dirty = true;
            }
            Message::VolumeCommit => self.commit_volume_input(),
            Message::VolumeDown => {
                self.commit_volume_input();
                self.set_volume(self.speaker.volume.saturating_sub(1));
            }
            Message::VolumeUp => {
                self.commit_volume_input();
                self.set_volume(
                    self.speaker
                        .volume
                        .saturating_add(1)
                        .min(self.speaker.volume_max),
                );
            }
            Message::ToggleSpeakerMute => {
                if let Some(volume) =
                    mute_target_volume(self.speaker.volume, self.last_nonzero_volume)
                {
                    self.set_volume(volume);
                }
            }
            Message::Mode(mode) => {
                self.pending_mode = Some(mode);
                self.next_revision();
                let _ = self.backend_tx.send(BackendCommand::SetMode {
                    mode,
                    revision: self.edit_revision,
                });
            }
            Message::EqPreview(index, gain) => {
                if self.drag_start.is_none() {
                    self.drag_start = Some(self.eq_snapshot());
                }
                if let Some(band) = self.speaker.eq_bands.get_mut(index) {
                    band.gain = gain;
                }
                if let Some(pending) = self.pending_eq.get_mut(index) {
                    *pending = Some(gain);
                }
            }
            Message::EqCommit(index) => {
                if let Some(previous) = self.drag_start.take() {
                    self.remember_eq(previous);
                }
                if let Some(band) = self.speaker.eq_bands.get(index) {
                    let gain = band.gain;
                    if let Some(pending) = self.pending_eq.get_mut(index) {
                        *pending = Some(gain);
                    }
                    self.next_revision();
                    let _ = self.backend_tx.send(BackendCommand::SetEqBand {
                        index,
                        gain,
                        custom: self.pending_mode.or(self.speaker.mode) != Some(2),
                        revision: self.edit_revision,
                    });
                }
            }
            Message::Preset(preset) => {
                let gains = self.preset_gains(preset);
                self.apply_eq_gains(gains, true);
            }
            Message::UndoEq => self.undo_eq(),
            Message::RedoEq => self.redo_eq(),
            Message::ProfileName(value) => self.profile_name = value.chars().take(32).collect(),
            Message::SaveProfile => self.save_profile(),
            Message::LoadProfile(index) => {
                if let Some(profile) = self.user_data.profiles.get(index).cloned() {
                    if profile.model == self.speaker.model {
                        self.apply_eq_gains(profile.gains, true);
                    }
                }
            }
            Message::DeleteProfile(index) => {
                if index < self.user_data.profiles.len() {
                    self.user_data.profiles.remove(index);
                    self.persist_data();
                }
            }
            Message::LowCut(value) => {
                self.low_cut = value;
                self.pending_low_cut = Some(value);
            }
            Message::LowCutCommit => {
                self.pending_low_cut = Some(self.low_cut);
                self.send_tuning(Some(self.low_cut), None, None, None);
            }
            Message::Slope(value) => {
                self.slope = value;
                self.pending_slope = Some(value);
                self.send_tuning(None, Some(value), None, None);
            }
            Message::AcousticSpace(value) => {
                self.acoustic_space = value;
                self.pending_space = Some(value);
            }
            Message::AcousticSpaceCommit => {
                self.pending_space = Some(self.acoustic_space);
                self.send_tuning(None, None, Some(self.acoustic_space), None);
            }
            Message::DesktopControl(value) => {
                self.desktop_control = value;
                self.pending_desktop = Some(value);
                self.send_tuning(None, None, None, Some(value));
            }
            Message::Playback(action) => {
                self.playback_error = media_controls::send(action).err();
            }
            Message::AutoConnectOnStartup(enabled) => {
                let previous = self.user_data.settings;
                self.user_data.settings.auto_connect = enabled;
                self.persist_settings(previous);
            }
            Message::OpenOnStartup(enabled) => {
                let previous = self.user_data.settings;
                if let Err(error) = storage::set_launch_on_startup(enabled) {
                    self.settings_error = Some(error);
                } else {
                    self.user_data.settings.open_on_startup = enabled;
                    if !self.persist_settings(previous) {
                        if let Err(error) = storage::set_launch_on_startup(previous.open_on_startup)
                        {
                            self.settings_error = Some(format!(
                                "{} Windows startup registration could not be restored: {error}",
                                self.settings_error
                                    .as_deref()
                                    .unwrap_or("Settings could not be saved.")
                            ));
                        }
                    }
                }
            }
            Message::MinimizeToTray(enabled) => {
                let previous = self.user_data.settings;
                if enabled {
                    if let Err(error) = self.ensure_tray() {
                        self.settings_error = Some(error);
                        return Task::none();
                    }
                }
                self.user_data.settings.minimize_to_tray = enabled;
                if self.persist_settings(previous) {
                    if !enabled {
                        self.tray = None;
                    }
                } else if !previous.minimize_to_tray {
                    self.tray = None;
                }
            }
            Message::WindowOpened(id) => {
                self.window_handle_lookup_pending = true;
                return window_handle_task(id);
            }
            Message::LatestWindow(Some(id)) => {
                self.window_handle_lookup_pending = true;
                return window_handle_task(id);
            }
            Message::LatestWindow(None) => self.window_handle_lookup_pending = false,
            Message::WindowHandle(result) => match result {
                Ok(raw_handle) => {
                    self.window_handle = Some(raw_handle);
                    self.window_handle_lookup_pending = false;
                    if self.start_hidden {
                        match self
                            .ensure_tray()
                            .and_then(|()| tray::hide_window(raw_handle))
                        {
                            Ok(()) => self.start_hidden = false,
                            Err(error) => {
                                self.settings_error = Some(match tray::show_window(raw_handle) {
                                    Ok(()) => error,
                                    Err(show_error) => {
                                        format!("{error}; could not show the window: {show_error}")
                                    }
                                });
                                self.start_hidden = false;
                            }
                        }
                    }
                    if let Some(id) = self.pending_hide_window.take() {
                        if self.user_data.settings.minimize_to_tray {
                            if let Err(error) = self.ensure_tray() {
                                self.settings_error = Some(error);
                                return Task::none();
                            }
                            if let Err(error) = tray::hide_window(raw_handle) {
                                self.settings_error = Some(error);
                            }
                        } else {
                            return iced::window::close(id);
                        }
                    }
                    self.sync_tray();
                }
                Err(error) => {
                    self.settings_error = Some(error);
                    self.window_handle_lookup_pending = true;
                    self.pending_hide_window = None;
                }
            },
            Message::CloseRequested(id) => {
                if self.user_data.settings.minimize_to_tray {
                    if let Err(error) = self.ensure_tray() {
                        self.settings_error = Some(error);
                        return Task::none();
                    }
                    if let Some(raw_handle) = self.window_handle {
                        if let Err(error) = tray::hide_window(raw_handle) {
                            self.settings_error = Some(error);
                        }
                        return Task::none();
                    }
                    self.pending_hide_window = Some(id);
                    self.window_handle_lookup_pending = true;
                    return window_handle_task(id);
                }
                return iced::window::close(id);
            }
        }
        Task::none()
    }

    fn eq_snapshot(&self) -> storage::EqSnapshot {
        storage::EqSnapshot {
            model: self.speaker.model.clone(),
            mode: self.pending_mode.or(self.speaker.mode),
            gains: self.speaker.eq_bands.iter().map(|b| b.gain).collect(),
        }
    }

    fn remember_eq(&mut self, snapshot: storage::EqSnapshot) {
        if snapshot.gains.is_empty() {
            return;
        }
        self.user_data.undo.push(snapshot);
        self.user_data.undo.truncate(50);
        self.user_data.redo.clear();
        self.persist_data();
    }

    fn persist_data(&mut self) {
        if let Err(error) = self.user_data.save() {
            self.status = format!("Local EQ save failed: {error}");
        }
    }

    fn apply_eq_gains(&mut self, gains: Vec<u8>, record: bool) {
        if !self.speaker.connected || gains.len() != self.speaker.eq_bands.len() {
            return;
        }
        let old = self.eq_snapshot();
        if record {
            self.remember_eq(old);
        }
        let custom = self.pending_mode.or(self.speaker.mode) != Some(2);
        self.speaker.mode = Some(2);
        for (index, gain) in gains.iter().copied().enumerate() {
            let gain = gain.min(self.speaker.eq_gain_max);
            if let Some(band) = self.speaker.eq_bands.get_mut(index) {
                band.gain = gain;
            }
            if let Some(pending) = self.pending_eq.get_mut(index) {
                *pending = Some(gain);
            }
        }
        self.next_revision();
        let _ = self.backend_tx.send(BackendCommand::SetEqBands {
            gains: gains
                .into_iter()
                .map(|gain| gain.min(self.speaker.eq_gain_max))
                .collect(),
            custom,
            revision: self.edit_revision,
        });
    }

    fn undo_eq(&mut self) {
        let model = self.speaker.model.clone();
        if let Some(pos) = self.user_data.undo.iter().rposition(|s| s.model == model) {
            let previous = self.user_data.undo.remove(pos);
            self.user_data.redo.push(self.eq_snapshot());
            self.persist_data();
            self.apply_eq_gains(previous.gains, false);
        }
    }
    fn redo_eq(&mut self) {
        let model = self.speaker.model.clone();
        if let Some(pos) = self.user_data.redo.iter().rposition(|s| s.model == model) {
            let next = self.user_data.redo.remove(pos);
            self.user_data.undo.push(self.eq_snapshot());
            self.persist_data();
            self.apply_eq_gains(next.gains, false);
        }
    }
    fn save_profile(&mut self) {
        let name = self.profile_name.trim().to_owned();
        if name.is_empty()
            || self.user_data.profiles.len() >= 10
            || self.speaker.eq_bands.is_empty()
        {
            return;
        }
        self.user_data.profiles.push(storage::EqProfile {
            name,
            model: self.speaker.model.clone(),
            gains: self.speaker.eq_bands.iter().map(|b| b.gain).collect(),
        });
        self.profile_name.clear();
        self.persist_data();
    }
    fn preset_gains(&self, preset: EqPreset) -> Vec<u8> {
        let center = i16::from(self.speaker.eq_gain_max / 2);
        self.speaker
            .eq_bands
            .iter()
            .map(|band| {
                let f = band.frequency as f32;
                let db: f32 = match preset {
                    EqPreset::Flat => 0.0,
                    EqPreset::Bass => {
                        if f <= 100.0 {
                            3.0
                        } else if f <= 250.0 {
                            2.0
                        } else if f <= 500.0 {
                            1.0
                        } else {
                            0.0
                        }
                    }
                    EqPreset::Jazz => {
                        if f <= 200.0 {
                            1.5
                        } else if (500.0..=1500.0).contains(&f) {
                            -0.5
                        } else if f >= 4000.0 {
                            1.0
                        } else {
                            0.5
                        }
                    }
                    EqPreset::Rock => {
                        if f <= 250.0 {
                            2.0
                        } else if f <= 500.0 {
                            -0.5
                        } else if f <= 2000.0 {
                            0.5
                        } else {
                            1.5
                        }
                    }
                    EqPreset::Vocals => {
                        if f < 250.0 {
                            -1.5
                        } else if f < 1000.0 {
                            0.5
                        } else if f < 6000.0 {
                            2.0
                        } else {
                            1.0
                        }
                    }
                    EqPreset::Acoustic => {
                        if f < 250.0 || f >= 6000.0 {
                            1.0
                        } else if f < 2000.0 {
                            -0.5
                        } else {
                            0.5
                        }
                    }
                };
                (center + (db * 2.0).round() as i16).clamp(0, i16::from(self.speaker.eq_gain_max))
                    as u8
            })
            .collect()
    }

    fn subscription(&self) -> Subscription<Message> {
        let toggles_animating = self
            .settings_toggle_progress
            .iter()
            .zip(setting_toggle_targets(self.user_data.settings))
            .any(|(progress, target)| (progress - target).abs() > 0.01);
        let refresh_interval = if toggles_animating {
            Duration::from_millis(16)
        } else if self.spectrum_capture_active {
            Duration::from_millis(33)
        } else {
            Duration::from_millis(100)
        };
        Subscription::batch([
            iced::time::every(refresh_interval).map(|_| Message::Tick),
            iced::window::open_events().map(Message::WindowOpened),
            iced::window::close_requests().map(Message::CloseRequested),
        ])
    }

    fn find_speaker(&mut self) {
        if self.connecting || self.device_query.is_some() {
            return;
        }
        self.connecting = true;
        self.cancel_connect.store(false, Ordering::Relaxed);
        self.status = "Checking Windows for connected Edifier speakers…".into();
        self.speaker.connected = false;
        self.pending_volume = None;
        self.pending_mode = None;
        self.pending_eq.fill(None);
        self.pending_low_cut = None;
        self.pending_slope = None;
        self.pending_space = None;
        self.pending_desktop = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.device_query = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(find_connected_devices());
        });
    }

    fn poll(&mut self) -> Task<Message> {
        self.advance_settings_toggle_animations();
        if (self.start_hidden || self.user_data.settings.minimize_to_tray)
            && self.window_handle.is_none()
            && !self.window_handle_lookup_pending
        {
            self.window_handle_lookup_pending = true;
            return iced::window::latest().map(Message::LatestWindow);
        }
        for event in tray::poll_events() {
            match event {
                tray::Event::Open => {
                    if let Some(raw_handle) = self.window_handle {
                        if let Err(error) = tray::show_window(raw_handle) {
                            self.settings_error = Some(error);
                        }
                    }
                }
                tray::Event::Quit => return iced::exit(),
            }
        }
        while let Ok(status) = self.playback_status_events.try_recv() {
            match status {
                Ok(is_playing) => {
                    self.is_playing = is_playing;
                    self.playback_status_error = None;
                }
                Err(error) => self.playback_status_error = Some(error),
            }
        }
        if let Some(rx) = &self.device_query {
            if let Ok(inventory) = rx.try_recv() {
                self.connected_devices = inventory.rows;
                self.device_query = None;
                if let Some(model) = inventory.edifier_model {
                    self.selected_model = model;
                }
                if let Some(classic_address) = inventory.edifier_classic_address {
                    self.connecting = true;
                    self.status = format!("Connecting to {}…", self.selected_model);
                    let _ = self
                        .backend_tx
                        .send(BackendCommand::Connect { classic_address });
                } else {
                    self.connecting = false;
                    self.status = "No connected Edifier speaker found".into();
                }
            }
        }
        while let Ok(event) = self.backend_events.try_recv() {
            match event {
                BackendEvent::Connecting => {
                    self.connecting = true;
                    self.status = format!("Connecting to {}…", self.selected_model);
                }
                BackendEvent::Progress(message) => {
                    self.connecting = true;
                    self.status = message;
                }
                BackendEvent::Disconnected => {
                    self.connecting = false;
                    self.speaker.connected = false;
                    self.status = "Disconnected".into();
                }
                BackendEvent::State { state, revision } => {
                    if let Some(revision) = revision {
                        if revision < self.edit_revision {
                            continue;
                        }
                        self.applied_revision = revision;
                    } else if self.applied_revision < self.edit_revision {
                        continue;
                    }
                    self.connecting = false;
                    self.merge_speaker_state(state);
                    self.status = "Connected".into();
                }
                BackendEvent::RefreshError(error) => {
                    self.status = format!("Connected · refresh failed: {error}");
                }
                BackendEvent::Error(error) => {
                    self.connecting = false;
                    self.speaker.connected = false;
                    self.status = error;
                }
            }
        }
        while let Ok(event) = self.spectrum_events.try_recv() {
            match event {
                CaptureEvent::Started(output) => {
                    self.spectrum_output = Some(output);
                    self.spectrum_error = None;
                }
                CaptureEvent::Levels(levels) => self.spectrum_levels = levels,
                CaptureEvent::Error(error) => {
                    self.spectrum_output = None;
                    self.spectrum_levels.fill(0.0);
                    self.spectrum_error = Some(error);
                }
            }
        }
        self.sync_spectrum_capture();
        Task::none()
    }

    fn advance_settings_toggle_animations(&mut self) {
        for (progress, target) in self
            .settings_toggle_progress
            .iter_mut()
            .zip(setting_toggle_targets(self.user_data.settings))
        {
            *progress += (target - *progress) * 0.35;
            if (target - *progress).abs() < 0.01 {
                *progress = target;
            }
        }
    }

    fn persist_settings(&mut self, previous: storage::AppSettings) -> bool {
        match self.user_data.save() {
            Ok(()) => {
                self.settings_error = None;
                true
            }
            Err(error) => {
                self.user_data.settings = previous;
                self.settings_error = Some(format!("Could not save settings: {error}"));
                false
            }
        }
    }

    fn ensure_tray(&mut self) -> Result<(), String> {
        if self.tray.is_none() {
            self.tray = Some(tray::create()?);
        }
        Ok(())
    }

    fn sync_tray(&mut self) {
        if self.user_data.settings.minimize_to_tray {
            if let Err(error) = self.ensure_tray() {
                self.settings_error = Some(error);
            }
        } else {
            self.tray = None;
        }
    }

    fn sync_spectrum_capture(&mut self) {
        let frequencies: Vec<u16> = self
            .speaker
            .eq_bands
            .iter()
            .map(|band| band.frequency)
            .collect();
        let should_capture = self.page == Page::Equalizer
            && self.speaker.connected
            && !self.connecting
            && !frequencies.is_empty();

        if should_capture
            && (!self.spectrum_capture_active || self.spectrum_frequencies != frequencies)
        {
            self.spectrum_frequencies = frequencies.clone();
            self.spectrum_capture_active = true;
            self.spectrum_levels = vec![0.0; frequencies.len()];
            self.spectrum_output = None;
            self.spectrum_error = None;
            if self
                .spectrum_tx
                .send(CaptureCommand::Start { frequencies })
                .is_err()
            {
                self.spectrum_error = Some("The local audio analyzer is unavailable.".into());
            }
        } else if !should_capture && self.spectrum_capture_active {
            if self.spectrum_tx.send(CaptureCommand::Stop).is_err() {
                self.spectrum_error = Some("The local audio analyzer stopped unexpectedly.".into());
            }
            self.spectrum_capture_active = false;
            self.spectrum_frequencies.clear();
            self.spectrum_levels.clear();
            self.spectrum_output = None;
        }
    }

    fn merge_speaker_state(&mut self, mut state: protocol::SpeakerState) {
        if let Some(expected) = self.pending_volume {
            if state.volume == expected {
                self.pending_volume = None;
            } else {
                state.volume = expected;
            }
        }
        if let Some(expected) = self.pending_mode {
            if state.mode == Some(expected) {
                self.pending_mode = None;
            } else {
                state.mode = Some(expected);
            }
        }
        for index in 0..self.pending_eq.len() {
            if let (Some(expected), Some(band)) =
                (self.pending_eq[index], state.eq_bands.get_mut(index))
            {
                if band.gain == expected {
                    self.pending_eq[index] = None;
                } else {
                    band.gain = expected;
                }
            }
        }
        if let Some(expected) = self.pending_low_cut {
            if state.low_cutoff_hz == Some(expected) {
                self.pending_low_cut = None;
            } else {
                state.low_cutoff_hz = Some(expected);
            }
        }
        if let Some(expected) = self.pending_slope {
            if state.low_cutoff_slope == Some(expected) {
                self.pending_slope = None;
            } else {
                state.low_cutoff_slope = Some(expected);
            }
        }
        if let Some(expected) = self.pending_space {
            if state.acoustic_space == Some(expected) {
                self.pending_space = None;
            } else {
                state.acoustic_space = Some(expected);
            }
        }
        if let Some(expected) = self.pending_desktop {
            if state.desktop_control == Some(expected) {
                self.pending_desktop = None;
            } else {
                state.desktop_control = Some(expected);
            }
        }
        if state.volume > 0 {
            self.last_nonzero_volume = Some(state.volume);
        }
        self.speaker = state;
        if !self.volume_input_dirty {
            self.volume_input = self.speaker.volume.to_string();
        }
        self.low_cut = self.speaker.low_cutoff_hz.unwrap_or(self.low_cut);
        self.slope = self.speaker.low_cutoff_slope.unwrap_or(self.slope);
        self.acoustic_space = self.speaker.acoustic_space.unwrap_or(self.acoustic_space);
        self.desktop_control = self.speaker.desktop_control.unwrap_or(self.desktop_control);
    }

    fn set_volume(&mut self, value: u8) {
        let value = value.min(self.speaker.volume_max);
        if value > 0 {
            self.last_nonzero_volume = Some(value);
        }
        self.speaker.volume = value;
        self.volume_input = value.to_string();
        self.volume_input_dirty = false;
        self.pending_volume = Some(value);
        self.next_revision();
        let _ = self.backend_tx.send(BackendCommand::SetVolume {
            value,
            revision: self.edit_revision,
        });
    }

    fn commit_volume_input(&mut self) {
        if !self.volume_input_dirty {
            return;
        }
        if let Ok(value) = self.volume_input.parse::<u8>() {
            self.set_volume(value.min(self.speaker.volume_max));
        } else {
            self.volume_input = self.speaker.volume.to_string();
            self.volume_input_dirty = false;
        }
    }

    fn send_tuning(
        &mut self,
        low_cutoff_hz: Option<u8>,
        low_cutoff_slope: Option<u8>,
        acoustic_space: Option<u8>,
        desktop_control: Option<bool>,
    ) {
        self.next_revision();
        let _ = self.backend_tx.send(BackendCommand::SetTuning {
            low_cutoff_hz,
            low_cutoff_slope,
            acoustic_space,
            desktop_control,
            revision: self.edit_revision,
        });
    }

    fn next_revision(&mut self) {
        self.edit_revision = self.edit_revision.wrapping_add(1);
    }

    fn view(&self) -> Element<'_, Message> {
        let status_caption = if self.speaker.connected {
            "Connected".to_owned()
        } else {
            self.status.clone()
        };
        let model_name = if self.speaker.model.is_empty() {
            "Speaker"
        } else {
            self.speaker.model.as_str()
        };
        let header = container(
            row![
                column![
                    text("EDIFIER")
                        .size(11)
                        .color(Color::from_rgb(0.48, 0.68, 0.98)),
                    text("Desktop Connect").size(19),
                ]
                .spacing(2),
                text(model_name)
                    .size(13)
                    .color(Color::from_rgba(0.78, 0.84, 0.92, 0.68)),
                Space::new().width(Length::Fill),
                status_pill(status_caption, self.speaker.connected),
                button(text(if self.connecting {
                    "Stop"
                } else if self.speaker.connected {
                    "Disconnect"
                } else {
                    "Connect speaker"
                }))
                .on_press(if self.connecting || self.speaker.connected {
                    Message::StopConnect
                } else {
                    Message::FindSpeaker
                })
                .padding([8, 16])
                .style(button::primary),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding([14, 24])
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.055, 0.071, 0.094))),
            ..container::Style::default()
        });

        let navigation = container(
            column![
                text("WORKSPACE")
                    .size(12)
                    .color(Color::from_rgba(0.72, 0.76, 0.84, 0.62)),
                nav_button(
                    include_bytes!("../assets/icons/nav-overview.svg"),
                    "Overview",
                    Page::Overview,
                    self.page
                ),
                nav_button(
                    include_bytes!("../assets/icons/nav-equalizer.svg"),
                    "Equalizer",
                    Page::Equalizer,
                    self.page
                ),
                nav_button(
                    include_bytes!("../assets/icons/nav-room.svg"),
                    "Room",
                    Page::Room,
                    self.page
                ),
                nav_button(
                    include_bytes!("../assets/icons/nav-device.svg"),
                    "Device",
                    Page::Device,
                    self.page
                ),
                nav_button(
                    include_bytes!("../assets/icons/nav-settings.svg"),
                    "Settings",
                    Page::Settings,
                    self.page
                ),
                Space::new().height(Length::Fill),
                status_pill(
                    if self.speaker.connected {
                        "Connected".to_owned()
                    } else {
                        "Disconnected".to_owned()
                    },
                    self.speaker.connected,
                ),
            ]
            .spacing(8)
            .padding([22, 16])
            .height(Length::Fill),
        )
        .width(Length::Fixed(220.0))
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.047, 0.063, 0.082))),
            ..container::Style::default()
        });

        let content: Element<'_, Message> = match self.page {
            Page::Overview => self.overview(),
            Page::Equalizer => self.equalizer(),
            Page::Room => self.room(),
            Page::Device => self.device(),
            Page::Settings => self.settings_page(),
        };
        let center_empty_state = self.page == Page::Overview && !self.speaker.connected;
        let content_area = if center_empty_state {
            let centered = column![
                Space::new().height(Length::Fill),
                container(content)
                    .width(Length::Fill)
                    .center_x(Length::Fill),
                Space::new().height(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fill);
            container(centered)
                .padding(24)
                .width(Length::Fill)
                .height(Length::Fill)
        } else {
            container(scrollable(content).width(Length::Fill).height(Length::Fill))
                .padding(24)
                .width(Length::Fill)
                .max_width(920)
                .center_x(Length::Fill)
                .height(Length::Fill)
        };
        let body = row![navigation, rule::vertical(1), content_area].height(Length::Fill);

        container(column![header, rule::horizontal(1), body].height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgb(0.055, 0.071, 0.094))),
                ..container::Style::default()
            })
            .into()
    }

    fn overview(&self) -> Element<'_, Message> {
        if !self.speaker.connected {
            return column![
                page_heading("Overview", "Speaker status and controls"),
                self.connection_empty_state(),
            ]
            .spacing(20)
            .into();
        }
        let address = self
            .connected_devices
            .iter()
            .find(|entry| entry.starts_with('★'))
            .map(|entry| entry.split("  ·  ").take(4).collect::<Vec<_>>().join(" · "))
            .unwrap_or_else(|| "No connected Edifier speaker found".into());
        let current_mode = self
            .speaker
            .mode
            .map(|mode| ["Monitor", "Music", "Custom"][mode.min(2) as usize])
            .unwrap_or("—");
        let volume = if self.speaker.volume_max > 0 {
            format!("{} / {}", self.speaker.volume, self.speaker.volume_max)
        } else {
            "—".into()
        };
        let device_model = if self.speaker.model.is_empty() {
            self.selected_model.as_str()
        } else {
            self.speaker.model.as_str()
        };
        let device_visual = device_visual(device_model, 230.0);
        let connection = card(
            column![
                section_label("CONNECTED SPEAKER"),
                device_visual,
                text(device_model).size(23),
                text(address)
                    .size(12)
                    .color(Color::from_rgba(0.78, 0.84, 0.92, 0.62)),
            ]
            .spacing(10),
        );
        let controls = card(
            column![
                section_label("SOUND CONTROLS"),
                row![
                    metric("Mode", current_mode),
                    metric("Volume", volume),
                    metric(
                        "EQ",
                        if self.speaker.eq_name.is_empty() {
                            "Custom"
                        } else {
                            &self.speaker.eq_name
                        }
                    ),
                ]
                .spacing(16),
                self.volume_row(),
                row![
                    button(text("Equalizer").size(14))
                        .padding([8, 16])
                        .on_press(Message::SelectPage(Page::Equalizer))
                        .style(button::secondary),
                    button(text("Room tuning").size(14))
                        .padding([8, 16])
                        .on_press(Message::SelectPage(Page::Room))
                        .style(button::secondary),
                ]
                .spacing(12),
                section_label("PLAYBACK"),
                row![
                    button(svg_icon(include_bytes!("../assets/icons/previous.svg")))
                        .on_press(Message::Playback(MediaAction::Previous))
                        .padding(12)
                        .style(button::secondary),
                    button(svg_icon(if self.is_playing {
                        include_bytes!("../assets/icons/pause.svg")
                    } else {
                        include_bytes!("../assets/icons/play.svg")
                    }))
                    .on_press(Message::Playback(MediaAction::PlayPause))
                    .padding(12)
                    .style(button::primary),
                    button(svg_icon(include_bytes!("../assets/icons/next.svg")))
                        .on_press(Message::Playback(MediaAction::Next))
                        .padding(12)
                        .style(button::secondary),
                ]
                .spacing(8),
                if let Some(error) = self
                    .playback_error
                    .as_ref()
                    .or(self.playback_status_error.as_ref())
                {
                    text(error.as_str())
                        .size(12)
                        .color(Color::from_rgb(0.95, 0.42, 0.38))
                } else {
                    text("")
                },
            ]
            .spacing(16),
        );
        column![
            page_heading("Overview", "Speaker status and controls"),
            row![connection, controls].spacing(16)
        ]
        .spacing(20)
        .height(Length::Fill)
        .into()
    }

    fn connection_empty_state(&self) -> Element<'_, Message> {
        let title = if self.connecting {
            "Connecting to your speaker"
        } else if self.status == "No connected Edifier speaker found" {
            "No speaker connected"
        } else {
            "Connect an Edifier speaker"
        };
        let detail = if self.connecting {
            self.status.as_str()
        } else {
            "Connect the speaker to Windows over Bluetooth, then connect its control link here."
        };
        let action = if self.connecting {
            button(text("Stop connection").size(14))
                .on_press(Message::StopConnect)
                .padding([8, 16])
                .style(button::secondary)
        } else {
            button(text("Connect speaker").size(14))
                .on_press(Message::FindSpeaker)
                .padding([8, 16])
                .style(button::primary)
        };
        let panel = container(
            column![
                svg_icon_sized(include_bytes!("../assets/icons/nav-device.svg"), 34.0),
                text(title).size(22),
                text(detail)
                    .size(14)
                    .color(Color::from_rgba(0.78, 0.81, 0.87, 0.72)),
                action,
            ]
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .spacing(14)
            .padding(28),
        )
        .max_width(560)
        .width(Length::Fill)
        .style(card_style);
        panel.into()
    }

    fn equalizer(&self) -> Element<'_, Message> {
        let modes = row![
            mode_button("Monitor", 0, self),
            mode_button("Music", 1, self),
            mode_button("Custom", 2, self),
        ]
        .spacing(8);
        let mut bands = row![]
            .spacing(12)
            .align_y(Alignment::End)
            .height(Length::Fixed(280.0));
        for (index, band) in self.speaker.eq_bands.iter().enumerate() {
            let spectrum_level = self.spectrum_levels.get(index).copied().unwrap_or(0.0);
            let gain_db = eq_gain_db(band.gain, self.speaker.eq_gain_max);
            let slider = vertical_slider(
                0u8..=self.speaker.eq_gain_max.max(1),
                band.gain,
                move |gain| Message::EqPreview(index, gain),
            )
            .on_release(Message::EqCommit(index))
            .width(EQ_BAND_BAR_WIDTH)
            .height(Length::Fixed(205.0));
            let item = column![
                text(format!("{gain_db:+.1}")).size(14),
                stack![
                    spectrum_backdrop(spectrum_level, gain_db > 0.0),
                    spectrum_adjustment(spectrum_level, gain_db),
                    slider
                ]
                .width(Length::Fixed(EQ_BAND_BAR_WIDTH))
                .height(Length::Fixed(205.0)),
                text(format_freq(band.frequency))
                    .size(12)
                    .color(Color::from_rgba(0.78, 0.84, 0.92, 0.68)),
            ]
            .align_x(Alignment::Center)
            .spacing(8)
            .width(Length::Fill);
            bands = bands.push(item);
        }
        let eq_controls: Element<'_, Message> = if self.speaker.connected {
            let spectrum_status: Element<'_, Message> = if let Some(error) = &self.spectrum_error {
                text(error.as_str())
                    .size(12)
                    .color(Color::from_rgb(0.95, 0.42, 0.38))
                    .into()
            } else if let Some(output) = &self.spectrum_output {
                text(format!(
                    "Live input from {output} · darker = boost estimate, lighter = cut estimate · audio local, not saved"
                ))
                .size(12)
                .color(Color::from_rgba(0.78, 0.81, 0.87, 0.62))
                .into()
            } else {
                text("Starting local spectrum analysis…")
                    .size(12)
                    .color(Color::from_rgba(0.78, 0.81, 0.87, 0.62))
                    .into()
            };
            container(column![bands, spectrum_status].spacing(8))
                .width(Length::Fill)
                .into()
        } else {
            self.connection_prompt("Connect to edit EQ")
        };
        let preset_row = row![
            preset_button("Bass", EqPreset::Bass),
            preset_button("Jazz", EqPreset::Jazz),
            preset_button("Rock", EqPreset::Rock),
            preset_button("Vocals", EqPreset::Vocals),
            preset_button("Acoustic", EqPreset::Acoustic),
            preset_button("Flat", EqPreset::Flat),
        ]
        .spacing(8);
        let history = row![
            button(text("Undo").size(13))
                .on_press(Message::UndoEq)
                .padding([6, 12]),
            button(text("Redo").size(13))
                .on_press(Message::RedoEq)
                .padding([6, 12]),
            text("Up to 10 saved sets on this PC")
                .size(12)
                .color(Color::from_rgba(0.78, 0.81, 0.87, 0.62)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let save_row = row![
            text_input("Name this EQ", &self.profile_name)
                .on_input(Message::ProfileName)
                .width(Length::Fixed(220.0)),
            button(text("Save set").size(13))
                .on_press(Message::SaveProfile)
                .padding([6, 12]),
            text(format!("{}/10", self.user_data.profiles.len())).size(12),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let saved_sets = self
            .user_data
            .profiles
            .iter()
            .enumerate()
            .filter(|(_, p)| p.model == self.speaker.model)
            .fold(column!().spacing(6), |list, (index, profile)| {
                list.push(
                    row![
                        text(&profile.name).size(14),
                        Space::new().width(Length::Fill),
                        button(text("Apply").size(12))
                            .on_press(Message::LoadProfile(index))
                            .padding([4, 10]),
                        button(text("×").size(12))
                            .on_press(Message::DeleteProfile(index))
                            .padding([4, 10])
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
            });
        let mode = self.pending_mode.or(self.speaker.mode);
        let eq_panel: Element<'_, Message> = if self.speaker.connected && mode != Some(2) {
            container(
                column![
                    row![
                        section_label("CUSTOM EQ"),
                        Space::new().width(Length::Fill),
                        text(if mode == Some(0) {
                            "Monitor mode"
                        } else {
                            "Music mode"
                        })
                        .size(12)
                        .color(Color::from_rgba(0.78, 0.81, 0.87, 0.48)),
                    ],
                    text(format!(
                        "{} bands · {} saved sets",
                        self.speaker.eq_bands.len(),
                        self.user_data
                            .profiles
                            .iter()
                            .filter(|p| p.model == self.speaker.model)
                            .count()
                    ))
                    .size(14)
                    .color(Color::from_rgba(0.78, 0.81, 0.87, 0.48)),
                    row![
                        text("Switch to Custom mode to edit equalizer settings.")
                            .size(13)
                            .color(Color::from_rgba(0.78, 0.81, 0.87, 0.55)),
                        Space::new().width(Length::Fill),
                        button(text("Switch to Custom").size(14))
                            .on_press(Message::Mode(2))
                            .padding([8, 16])
                            .style(button::primary),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                ]
                .spacing(16),
            )
            .padding(20)
            .width(Length::Fill)
            .style(inactive_card_style)
            .into()
        } else {
            card(
                column![
                    row![
                        section_label("CUSTOM EQ"),
                        Space::new().width(Length::Fill),
                        text(if self.speaker.connected {
                            &self.speaker.eq_name
                        } else {
                            "Connect speaker"
                        })
                        .size(12)
                        .color(Color::from_rgba(0.78, 0.81, 0.87, 0.62))
                    ],
                    eq_controls,
                    section_label("PRESETS"),
                    preset_row,
                    history,
                    save_row,
                    saved_sets,
                ]
                .spacing(16),
            )
        };
        column![
            page_heading("Equalizer", "Shape the speaker response"),
            card(column![section_label("SOUND MODE"), modes].spacing(12)),
            card(column![section_label("VOLUME"), self.volume_row()].spacing(12)),
            eq_panel,
        ]
        .spacing(20)
        .into()
    }

    fn room(&self) -> Element<'_, Message> {
        if !self.speaker.connected {
            return column![
                page_heading("Room tuning", "Adjust placement compensation and filters"),
                self.connection_prompt("Connect to edit room tuning"),
            ]
            .spacing(20)
            .into();
        }
        let low_control: Element<'_, Message> = if self.speaker.connected {
            slider(20u8..=100u8, self.low_cut, Message::LowCut)
                .step(5)
                .on_release(Message::LowCutCommit)
                .into()
        } else {
            text("Connect speaker").into()
        };
        let space_control: Element<'_, Message> = if self.speaker.connected {
            slider(0u8..=4u8, self.acoustic_space, Message::AcousticSpace)
                .on_release(Message::AcousticSpaceCommit)
                .into()
        } else {
            text("Connect speaker").into()
        };
        let low = card(
            column![
                section_label("LOW CUT"),
                text(format!("{} Hz", self.low_cut)).size(22),
                low_control,
                text("Slope").size(14),
                row![
                    slope_button(0, self.slope, self.speaker.connected),
                    slope_button(1, self.slope, self.speaker.connected),
                    slope_button(2, self.slope, self.speaker.connected),
                    slope_button(3, self.slope, self.speaker.connected),
                ]
                .spacing(8),
            ]
            .spacing(12),
        );
        let space = card(
            column![
                section_label("ACOUSTIC SPACE"),
                text(format!("{} dB", -(self.acoustic_space as i8))).size(22),
                space_control,
            ]
            .spacing(12),
        );
        let desktop = card(
            column![
                section_label("DESKTOP CONTROL"),
                text(if self.desktop_control { "On" } else { "Off" }).size(22),
                button(if self.desktop_control {
                    "Turn off"
                } else {
                    "Turn on"
                })
                .on_press_maybe(
                    self.speaker
                        .connected
                        .then_some(Message::DesktopControl(!self.desktop_control))
                )
                .style(button::secondary),
            ]
            .spacing(12),
        );
        column![
            page_heading("Room tuning", "Adjust placement compensation and filters"),
            row![
                container(low).width(Length::FillPortion(2)),
                container(space).width(Length::FillPortion(1)),
                container(desktop).width(Length::FillPortion(1)),
            ]
            .spacing(20),
        ]
        .spacing(20)
        .into()
    }

    fn device(&self) -> Element<'_, Message> {
        let model = metric(
            "Model",
            if self.speaker.model.is_empty() {
                &self.selected_model
            } else {
                &self.speaker.model
            },
        );
        let firmware = metric("Firmware", self.speaker.firmware.as_deref().unwrap_or("—"));
        let endpoint = self
            .connected_devices
            .iter()
            .find(|entry| entry.starts_with('★'))
            .map(|entry| entry.split("  ·  ").take(4).collect::<Vec<_>>().join(" · "))
            .unwrap_or_else(|| "—".into());
        column![
            page_heading("Device", "Connection and firmware details"),
            card(row![model, firmware, metric("Windows device", endpoint)].spacing(24)),
            card(
                column![
                    section_label("CONTROL SUPPORT"),
                    text("Verified controls are available for the MR3 and MR5. Other ConneX models need a tested profile.")
                        .size(14)
                        .color(Color::from_rgba(0.78, 0.84, 0.92, 0.72)),
                ]
                .spacing(8),
            ),
        ]
        .spacing(20)
        .into()
    }

    fn settings_page(&self) -> Element<'_, Message> {
        let startup_and_tray = card(
            column![
                section_label("STARTUP"),
                settings_row(
                    "Auto connect to device",
                    "Look for the connected speaker and control link when the app starts.",
                    self.user_data.settings.auto_connect,
                    self.settings_toggle_progress[0],
                    Message::AutoConnectOnStartup,
                ),
                rule::horizontal(1),
                settings_row(
                    "Open application on startup",
                    "Launch Edifier Desktop Connect when you sign in to Windows.",
                    self.user_data.settings.open_on_startup,
                    self.settings_toggle_progress[1],
                    Message::OpenOnStartup,
                ),
                rule::horizontal(1),
                settings_row(
                    "Close to system tray",
                    "Keep the app running when its window is closed. Use the tray menu to reopen or exit.",
                    self.user_data.settings.minimize_to_tray,
                    self.settings_toggle_progress[2],
                    Message::MinimizeToTray,
                ),
            ]
            .spacing(16),
        );
        let feedback: Element<'_, Message> = if let Some(error) = &self.settings_error {
            text(error.as_str())
                .size(13)
                .color(Color::from_rgb(0.95, 0.42, 0.38))
                .into()
        } else {
            Space::new().height(Length::Fixed(1.0)).into()
        };
        column![
            page_heading("Settings", "Choose how the app starts and stays available"),
            startup_and_tray,
            feedback,
        ]
        .spacing(20)
        .into()
    }

    fn connection_prompt(&self, title: &'static str) -> Element<'_, Message> {
        card(
            column![
                svg_icon_sized(include_bytes!("../assets/icons/nav-device.svg"), 30.0),
                text(title).size(18),
                text("Connect the speaker over Bluetooth to load its controls.")
                    .size(14)
                    .color(Color::from_rgba(0.78, 0.81, 0.87, 0.72)),
                button(text("Connect speaker").size(14))
                    .on_press(Message::FindSpeaker)
                    .padding([8, 16])
                    .style(button::primary),
            ]
            .align_x(Alignment::Center)
            .spacing(12),
        )
    }

    fn volume_row(&self) -> Element<'_, Message> {
        let enabled = self.speaker.connected;
        let muted = self.speaker.volume == 0;
        let mute_enabled = enabled && (!muted || self.last_nonzero_volume.is_some());
        let value = if self.speaker.volume_max > 0 {
            self.speaker.volume_max.to_string()
        } else {
            "—".into()
        };
        let minus = button(svg_icon(include_bytes!("../assets/icons/volume-minus.svg")))
            .on_press_maybe(enabled.then_some(Message::VolumeDown))
            .padding(12)
            .style(button::secondary);
        let input = text_input("0", &self.volume_input)
            .on_input_maybe(enabled.then_some(Message::VolumeInput as fn(String) -> Message))
            .on_submit_maybe(enabled.then_some(Message::VolumeCommit))
            .size(14)
            .width(Length::Fixed(76.0));
        let plus = button(svg_icon(include_bytes!("../assets/icons/volume-plus.svg")))
            .on_press_maybe(enabled.then_some(Message::VolumeUp))
            .padding(12)
            .style(button::secondary);
        let mute = tooltip(
            button(svg_icon(if muted {
                include_bytes!("../assets/icons/volume.svg")
            } else {
                include_bytes!("../assets/icons/volume-muted.svg")
            }))
            .on_press_maybe(mute_enabled.then_some(Message::ToggleSpeakerMute))
            .padding(12)
            .style(button::secondary),
            text(if muted {
                "Restore speaker volume"
            } else {
                "Mute speaker"
            }),
            tooltip::Position::Bottom,
        );
        row![
            minus,
            input,
            plus,
            mute,
            text(format!("/ {value}")).size(14),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }
}

fn svg_icon(bytes: &'static [u8]) -> Element<'static, Message> {
    svg_icon_sized(bytes, 20.0)
}

fn window_handle_task(id: iced::window::Id) -> Task<Message> {
    iced::window::run(id, |window| {
        use iced::window::raw_window_handle::RawWindowHandle;

        let result = window
            .window_handle()
            .map_err(|error| format!("Could not access the application window: {error}"))
            .and_then(|handle| match handle.as_raw() {
                RawWindowHandle::Win32(handle) => Ok(handle.hwnd.get() as usize as u64),
                _ => Err("The system tray requires a Windows application window.".into()),
            });
        Message::WindowHandle(result)
    })
}

fn svg_icon_sized(bytes: &'static [u8], size: f32) -> Element<'static, Message> {
    svg(svg::Handle::from_memory(bytes.to_vec()))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

const EQ_BAND_BAR_WIDTH: f32 = 64.0;
const EQ_BAND_BAR_HEIGHT: f32 = 205.0;

fn spectrum_backdrop(level: f32, opaque: bool) -> Element<'static, Message> {
    let level = level.clamp(0.0, 1.0);
    let shade_height = EQ_BAND_BAR_HEIGHT * level;
    let shade = if opaque {
        Color::from_rgb(0.45, 0.72, 0.96)
    } else {
        Color::from_rgba(0.45, 0.72, 0.96, 0.3)
    };
    spectrum_segment(
        EQ_BAND_BAR_HEIGHT - shade_height,
        shade_height,
        Background::Color(shade),
    )
}

fn spectrum_adjustment(level: f32, gain_db: f32) -> Element<'static, Message> {
    let level = level.clamp(0.0, 1.0);
    let adjusted_level = expected_spectrum_level(level, gain_db);
    let (top_offset, fill_height, background) = if gain_db > 0.0 {
        (
            EQ_BAND_BAR_HEIGHT * (1.0 - adjusted_level),
            EQ_BAND_BAR_HEIGHT * (adjusted_level - level),
            spectrum_gradient(
                Color::from_rgb(0.15, 0.37, 0.65),
                Color::from_rgb(0.12, 0.3, 0.56),
            ),
        )
    } else if gain_db < 0.0 {
        (
            EQ_BAND_BAR_HEIGHT * (1.0 - adjusted_level),
            EQ_BAND_BAR_HEIGHT * adjusted_level,
            spectrum_gradient(
                Color::from_rgba(0.78, 0.92, 1.0, 0.72),
                Color::from_rgba(0.56, 0.8, 1.0, 0.48),
            ),
        )
    } else {
        (
            EQ_BAND_BAR_HEIGHT,
            0.0,
            Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.0)),
        )
    };
    spectrum_segment(top_offset, fill_height, background)
}

fn spectrum_segment(
    top_offset: f32,
    fill_height: f32,
    background: Background,
) -> Element<'static, Message> {
    container(
        column![
            Space::new().height(Length::Fixed(top_offset)),
            container(Space::new().height(Length::Fixed(fill_height)))
                .width(Length::Fixed(EQ_BAND_BAR_WIDTH))
                .style(move |_| container::Style {
                    background: Some(background),
                    border: Border {
                        radius: 4.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
        ]
        .width(Length::Fixed(EQ_BAND_BAR_WIDTH))
        .height(Length::Fixed(EQ_BAND_BAR_HEIGHT)),
    )
    .width(Length::Fixed(EQ_BAND_BAR_WIDTH))
    .height(Length::Fixed(EQ_BAND_BAR_HEIGHT))
    .into()
}

fn spectrum_gradient(top: Color, bottom: Color) -> Background {
    Background::Gradient(
        iced::gradient::Linear::new(std::f32::consts::FRAC_PI_2)
            .add_stop(0.0, top)
            .add_stop(1.0, bottom)
            .into(),
    )
}

fn eq_gain_db(gain: u8, gain_max: u8) -> f32 {
    (f32::from(gain) - f32::from(gain_max) / 2.0) * 0.5
}

fn expected_spectrum_level(level: f32, gain_db: f32) -> f32 {
    (level.clamp(0.0, 1.0) + gain_db / DISPLAY_RANGE_DB).clamp(0.0, 1.0)
}

fn mute_target_volume(current: u8, last_nonzero: Option<u8>) -> Option<u8> {
    if current > 0 {
        Some(0)
    } else {
        last_nonzero.filter(|volume| *volume > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::{eq_gain_db, expected_spectrum_level, mute_target_volume, DISPLAY_RANGE_DB};

    #[test]
    fn mute_sets_speaker_volume_to_zero() {
        assert_eq!(mute_target_volume(18, Some(18)), Some(0));
    }

    #[test]
    fn unmute_restores_last_nonzero_speaker_volume() {
        assert_eq!(mute_target_volume(0, Some(18)), Some(18));
    }

    #[test]
    fn mute_cannot_restore_without_a_previous_level() {
        assert_eq!(mute_target_volume(0, None), None);
        assert_eq!(mute_target_volume(0, Some(0)), None);
    }

    #[test]
    fn eq_gain_steps_map_to_expected_decibels() {
        assert_eq!(eq_gain_db(10, 20), 0.0);
        assert_eq!(eq_gain_db(16, 20), 3.0);
        assert_eq!(eq_gain_db(4, 20), -3.0);
    }

    #[test]
    fn expected_spectrum_level_applies_and_clamps_eq_gain() {
        let raw_level = 0.5;
        let boosted = expected_spectrum_level(raw_level, 3.0);
        let cut = expected_spectrum_level(raw_level, -3.0);

        assert!((boosted - (raw_level + 3.0 / DISPLAY_RANGE_DB)).abs() < f32::EPSILON * 4.0);
        assert!((cut - (raw_level - 3.0 / DISPLAY_RANGE_DB)).abs() < f32::EPSILON * 4.0);
        assert_eq!(expected_spectrum_level(0.99, 3.0), 1.0);
        assert_eq!(expected_spectrum_level(0.01, -3.0), 0.0);
    }

    #[test]
    fn startup_argument_requests_hidden_launch() {
        let args = [
            std::ffi::OsString::from("edifier-desktop-connect.exe"),
            std::ffi::OsString::from(super::storage::START_MINIMIZED_ARGUMENT),
        ];

        assert!(super::starts_in_tray(args));
    }

    #[test]
    fn ordinary_launch_does_not_start_hidden() {
        let args = [std::ffi::OsString::from("edifier-desktop-connect.exe")];

        assert!(!super::starts_in_tray(args));
    }
}

fn nav_button(
    icon: &'static [u8],
    label: &'static str,
    page: Page,
    selected: Page,
) -> Element<'static, Message> {
    let control = button(
        row![svg_icon(icon), text(label).size(14),]
            .spacing(12)
            .align_y(Alignment::Center),
    )
    .on_press(Message::SelectPage(page))
    .width(Length::Fill)
    .padding([11, 13]);
    if page == selected {
        control.style(nav_selected_style).into()
    } else {
        control.style(nav_idle_style).into()
    }
}

fn nav_selected_style(_: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Color::from_rgb(0.13, 0.22, 0.34),
        button::Status::Pressed => Color::from_rgb(0.09, 0.16, 0.25),
        button::Status::Active | button::Status::Disabled => Color::from_rgb(0.105, 0.18, 0.28),
    };
    button::Style {
        background: Some(Background::Color(background)),
        text_color: Color::from_rgb(0.82, 0.9, 1.0),
        border: Border {
            color: Color::from_rgba(0.45, 0.64, 0.88, 0.14),
            width: 1.0,
            radius: 10.0.into(),
        },
        ..button::Style::default()
    }
}

fn nav_idle_style(_: &Theme, status: button::Status) -> button::Style {
    let (background, text_color) = match status {
        button::Status::Hovered => (
            Some(Background::Color(Color::from_rgb(0.09, 0.12, 0.16))),
            Color::from_rgb(0.88, 0.91, 0.96),
        ),
        button::Status::Pressed => (
            Some(Background::Color(Color::from_rgb(0.075, 0.1, 0.14))),
            Color::from_rgb(0.88, 0.91, 0.96),
        ),
        button::Status::Active => (None, Color::from_rgb(0.67, 0.73, 0.82)),
        button::Status::Disabled => (None, Color::from_rgb(0.42, 0.47, 0.55)),
    };
    button::Style {
        background,
        text_color,
        border: Border {
            radius: 10.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

fn device_image(model: &str) -> Option<image::Handle> {
    use std::sync::OnceLock;

    static IMAGES: OnceLock<Vec<(&str, image::Handle)>> = OnceLock::new();
    let images = IMAGES.get_or_init(|| {
        vec![
            (
                "MR3",
                image::Handle::from_rgba(
                    360,
                    360,
                    include_bytes!("../assets/devices/mr3.rgba").to_vec(),
                ),
            ),
            (
                "MR4.5",
                image::Handle::from_rgba(
                    360,
                    360,
                    include_bytes!("../assets/devices/mr4-5.rgba").to_vec(),
                ),
            ),
            (
                "MR5",
                image::Handle::from_rgba(
                    360,
                    360,
                    include_bytes!("../assets/devices/mr5.rgba").to_vec(),
                ),
            ),
            (
                "M60",
                image::Handle::from_rgba(
                    360,
                    360,
                    include_bytes!("../assets/devices/m60.rgba").to_vec(),
                ),
            ),
            (
                "M90",
                image::Handle::from_rgba(
                    360,
                    360,
                    include_bytes!("../assets/devices/m90.rgba").to_vec(),
                ),
            ),
            (
                "S880DB MKII",
                image::Handle::from_rgba(
                    360,
                    360,
                    include_bytes!("../assets/devices/s880db-mkii.rgba").to_vec(),
                ),
            ),
            (
                "R2750DB MKII",
                image::Handle::from_rgba(
                    360,
                    360,
                    include_bytes!("../assets/devices/r2750db-mkii.rgba").to_vec(),
                ),
            ),
        ]
    });

    let model = model.to_ascii_uppercase();
    let key = if model.contains("MR4.5") || model.contains("MR4-5") {
        "MR4.5"
    } else if model.contains("MR3") {
        "MR3"
    } else if model.contains("MR5") {
        "MR5"
    } else if model.contains("M60") {
        "M60"
    } else if model.contains("M90") {
        "M90"
    } else if model.contains("S880DB") {
        "S880DB MKII"
    } else if model.contains("R2750DB") {
        "R2750DB MKII"
    } else {
        return None;
    };

    images
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, handle)| handle.clone())
}

fn device_visual(model: &str, height: f32) -> Element<'static, Message> {
    if let Some(handle) = device_image(model) {
        canvas::Canvas::new(ProductImage { handle })
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .into()
    } else {
        container(svg_icon_sized(
            include_bytes!("../assets/icons/nav-device.svg"),
            48.0,
        ))
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    }
}

struct ProductImage {
    handle: image::Handle,
}

impl canvas::Program<Message> for ProductImage {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let image_size = bounds.width.min(bounds.height);
        frame.draw_image(
            Rectangle::new(
                Point::new(
                    (bounds.width - image_size) / 2.0,
                    (bounds.height - image_size) / 2.0,
                ),
                Size::new(image_size, image_size),
            ),
            &self.handle,
        );

        vec![frame.into_geometry()]
    }
}

fn mode_button(label: &'static str, mode: u8, app: &App) -> Element<'static, Message> {
    let selected = app.pending_mode.or(app.speaker.mode) == Some(mode);
    let button = button(text(label).size(14))
        .on_press(Message::Mode(mode))
        .padding([8, 16]);
    if !app.speaker.connected {
        button.on_press_maybe(None).style(button::secondary).into()
    } else if selected {
        button.style(button::primary).into()
    } else {
        button.style(button::secondary).into()
    }
}

fn preset_button(label: &'static str, preset: EqPreset) -> Element<'static, Message> {
    button(text(label).size(13))
        .on_press(Message::Preset(preset))
        .padding([7, 12])
        .style(button::secondary)
        .into()
}

fn slope_button(index: u8, selected: u8, enabled: bool) -> Element<'static, Message> {
    let db = [6, 12, 18, 24][index as usize];
    let button = button(text(format!("−{db}")).size(14))
        .on_press_maybe(enabled.then_some(Message::Slope(index)))
        .padding([8, 10]);
    if index == selected {
        button.style(button::primary).into()
    } else {
        button.style(button::secondary).into()
    }
}

fn metric(label: impl ToString, value: impl ToString) -> Element<'static, Message> {
    column![
        text(label.to_string())
            .size(12)
            .color(Color::from_rgba(0.78, 0.81, 0.87, 0.62)),
        text(value.to_string()).size(16)
    ]
    .spacing(4)
    .into()
}

fn format_freq(frequency: u16) -> String {
    if frequency >= 1000 {
        let khz = f32::from(frequency) / 1000.0;
        if frequency % 1000 == 0 {
            format!("{} kHz", frequency / 1000)
        } else {
            format!("{khz:.1} kHz")
        }
    } else {
        format!("{frequency} Hz")
    }
}

fn page_heading(title: &'static str, subtitle: &'static str) -> Element<'static, Message> {
    column![
        text(title).size(28),
        text(subtitle)
            .size(14)
            .color(Color::from_rgba(0.72, 0.79, 0.89, 0.68)),
    ]
    .spacing(4)
    .into()
}

fn section_label(label: &'static str) -> Element<'static, Message> {
    text(label)
        .size(12)
        .color(Color::from_rgba(0.68, 0.76, 0.88, 0.68))
        .into()
}

fn settings_row<'a>(
    title: &'static str,
    description: &'static str,
    enabled: bool,
    toggle_progress: f32,
    on_toggle: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    row![
        column![
            text(title).size(15),
            text(description)
                .size(13)
                .color(Color::from_rgba(0.72, 0.79, 0.89, 0.68)),
        ]
        .spacing(4)
        .width(Length::Fill),
        settings_toggle(toggle_progress, enabled, on_toggle),
    ]
    .spacing(18)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

fn settings_toggle<'a>(
    progress: f32,
    enabled: bool,
    on_toggle: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    let progress = progress.clamp(0.0, 1.0);
    let track_color = Color::from_rgb(
        0.19 + progress * 0.13,
        0.23 + progress * 0.45,
        0.29 + progress * 0.18,
    );
    let track = container(
        row![
            Space::new().width(Length::Fixed(progress * 20.0)),
            container(Space::new())
                .width(Length::Fixed(16.0))
                .height(Length::Fixed(16.0))
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::from_rgb(0.94, 0.96, 0.99))),
                    border: Border {
                        radius: 8.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
        ]
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(16.0))
        .align_y(Alignment::Center),
    )
    .width(Length::Fixed(42.0))
    .height(Length::Fixed(24.0))
    .padding(3)
    .style(move |_| container::Style {
        background: Some(Background::Color(track_color)),
        border: Border {
            radius: 12.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    button(track)
        .width(Length::Fixed(42.0))
        .height(Length::Fixed(24.0))
        .padding(0)
        .style(|_, _| button::Style {
            background: None,
            border: Border::default(),
            ..button::Style::default()
        })
        .on_press(on_toggle(!enabled))
        .into()
}

fn setting_toggle_targets(settings: storage::AppSettings) -> [f32; 3] {
    [
        if settings.auto_connect { 1.0 } else { 0.0 },
        if settings.open_on_startup { 1.0 } else { 0.0 },
        if settings.minimize_to_tray { 1.0 } else { 0.0 },
    ]
}

fn status_pill(label: String, connected: bool) -> Element<'static, Message> {
    let dot_color = if connected {
        Color::from_rgb(0.35, 0.82, 0.61)
    } else {
        Color::from_rgb(0.48, 0.56, 0.68)
    };
    let background = if connected {
        Color::from_rgba(0.14, 0.34, 0.27, 0.42)
    } else {
        Color::from_rgba(0.18, 0.23, 0.3, 0.5)
    };
    container(
        row![
            container(
                Space::new()
                    .width(Length::Fixed(7.0))
                    .height(Length::Fixed(7.0))
            )
            .style(move |_| container::Style {
                background: Some(Background::Color(dot_color)),
                border: Border {
                    radius: 4.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            }),
            text(label)
                .size(12)
                .color(Color::from_rgba(0.88, 0.92, 0.97, 0.88)),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([7, 10])
    .style(move |_| container::Style {
        background: Some(Background::Color(background)),
        border: Border {
            radius: 8.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    })
    .into()
}

fn card<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(20)
        .width(Length::Fill)
        .style(card_style)
        .into()
}

fn card_style(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgb(0.078, 0.098, 0.125))),
        border: Border {
            color: Color::from_rgba(0.55, 0.65, 0.8, 0.14),
            width: 1.0,
            radius: 14.0.into(),
        },
        ..container::Style::default()
    }
}

fn inactive_card_style(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgb(0.063, 0.078, 0.098))),
        border: Border {
            color: Color::from_rgba(0.55, 0.65, 0.8, 0.1),
            width: 1.0,
            radius: 14.0.into(),
        },
        ..container::Style::default()
    }
}

#[cfg(windows)]
fn find_connected_devices() -> DeviceInventory {
    use windows::Devices::Bluetooth::{
        BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice,
    };
    use windows::Devices::Enumeration::DeviceInformation;

    let mut inventory = DeviceInventory::default();
    let connected = BluetoothConnectionStatus::Connected;
    let selectors = [
        (
            "Connected Bluetooth",
            BluetoothDevice::GetDeviceSelectorFromConnectionStatus(connected),
        ),
        (
            "Connected BLE",
            BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(connected),
        ),
        (
            "Paired BLE",
            BluetoothLEDevice::GetDeviceSelectorFromPairingState(true),
        ),
    ];
    for (kind, selector) in selectors {
        let selector = match selector {
            Ok(selector) => selector,
            Err(error) => {
                inventory.rows.push(format!("{kind} query error: {error}"));
                continue;
            }
        };
        let devices =
            match DeviceInformation::FindAllAsyncAqsFilter(&selector).and_then(|op| op.get()) {
                Ok(devices) => devices,
                Err(error) => {
                    inventory.rows.push(format!("{kind} query error: {error}"));
                    continue;
                }
            };
        for index in 0..devices.Size().unwrap_or(0) {
            let Ok(device) = devices.GetAt(index) else {
                continue;
            };
            let name = device
                .Name()
                .map(|v| v.to_string())
                .unwrap_or_else(|_| "(unnamed Bluetooth device)".into());
            let is_edifier = name.to_ascii_lowercase().contains("edifier");
            if kind != "Connected Bluetooth" && !is_edifier {
                continue;
            }
            let id_value = device.Id().ok();
            let id = id_value
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default();
            let address = if kind == "Connected Bluetooth" && is_edifier {
                id_value
                    .as_ref()
                    .and_then(|id| {
                        BluetoothDevice::FromIdAsync(id)
                            .and_then(|op| op.get())
                            .ok()
                    })
                    .and_then(|bluetooth| bluetooth.BluetoothAddress().ok())
            } else {
                None
            };
            if is_edifier
                && kind == "Connected Bluetooth"
                && inventory.edifier_classic_address.is_none()
            {
                inventory.edifier_classic_address = address;
                inventory.edifier_model = Some(name.clone());
            }
            let address_label = address
                .map(format_bt_address)
                .unwrap_or_else(|| "address unavailable".into());
            inventory.rows.push(format!(
                "{}{}  ·  {}  ·  {}  ·  {}",
                if is_edifier { "★ " } else { "" },
                name,
                kind,
                address_label,
                id
            ));
        }
    }
    inventory.rows.sort();
    inventory.rows.dedup();
    inventory
}

#[cfg(not(windows))]
fn find_connected_devices() -> DeviceInventory {
    DeviceInventory::default()
}

#[cfg(windows)]
fn format_bt_address(address: u64) -> String {
    let bytes = address.to_be_bytes();
    bytes[2..]
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

fn starts_in_tray(args: impl IntoIterator<Item = std::ffi::OsString>) -> bool {
    args.into_iter()
        .any(|arg| arg == storage::START_MINIMIZED_ARGUMENT)
}

fn main() -> iced::Result {
    let start_hidden = starts_in_tray(std::env::args_os().skip(1));
    iced::application(move || App::boot(start_hidden), App::update, App::view)
        .title("Edifier Desktop Connect")
        .window_size(iced::Size::new(1040.0, 740.0))
        .window(iced::window::Settings {
            visible: !start_hidden,
            icon: Some(
                iced::window::icon::from_rgba(
                    include_bytes!("../assets/edifier-icon.rgba").to_vec(),
                    256,
                    256,
                )
                .expect("valid embedded application icon"),
            ),
            ..Default::default()
        })
        .exit_on_close_request(false)
        .theme(|_: &App| Theme::Dark)
        .subscription(App::subscription)
        .run()
}
