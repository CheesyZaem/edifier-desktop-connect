#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod protocol;

use backend::{BackendCommand, BackendEvent};
use iced::widget::{
    button, column, container, row, rule, slider, text, text_input, tooltip, vertical_slider, Space,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Subscription, Task, Theme};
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
    Mode(u8),
    EqPreview(usize, u8),
    EqCommit(usize),
    LowCut(u8),
    LowCutCommit,
    Slope(u8),
    AcousticSpace(u8),
    AcousticSpaceCommit,
    DesktopControl(bool),
}

struct App {
    page: Page,
    status: String,
    connected_devices: Vec<String>,
    selected_model: String,
    speaker: protocol::SpeakerState,
    low_cut: u8,
    slope: u8,
    acoustic_space: u8,
    desktop_control: bool,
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
}

impl App {
    fn boot() -> Self {
        let (backend_tx, backend_events, cancel_connect) = backend::spawn_backend();
        Self {
            page: Page::Overview,
            status: "Not connected".into(),
            connected_devices: Vec::new(),
            selected_model: "Edifier speaker".into(),
            speaker: protocol::SpeakerState::default(),
            low_cut: 20,
            slope: 0,
            acoustic_space: 0,
            desktop_control: false,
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
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectPage(page) => self.page = page,
            Message::FindSpeaker => self.find_speaker(),
            Message::StopConnect => {
                self.cancel_connect.store(true, Ordering::Relaxed);
                self.device_query = None;
                self.connecting = true;
                self.status = "Stopping connection…".into();
                let _ = self.backend_tx.send(BackendCommand::Disconnect);
            }
            Message::Tick => self.poll(),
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
            Message::Mode(mode) => {
                self.pending_mode = Some(mode);
                self.next_revision();
                let _ = self.backend_tx.send(BackendCommand::SetMode {
                    mode,
                    revision: self.edit_revision,
                });
            }
            Message::EqPreview(index, gain) => {
                if let Some(band) = self.speaker.eq_bands.get_mut(index) {
                    band.gain = gain;
                }
                if let Some(pending) = self.pending_eq.get_mut(index) {
                    *pending = Some(gain);
                }
            }
            Message::EqCommit(index) => {
                if let Some(band) = self.speaker.eq_bands.get(index) {
                    let gain = band.gain;
                    if let Some(pending) = self.pending_eq.get_mut(index) {
                        *pending = Some(gain);
                    }
                    self.next_revision();
                    let _ = self.backend_tx.send(BackendCommand::SetEqBand {
                        index,
                        gain,
                        revision: self.edit_revision,
                    });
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
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        iced::time::every(Duration::from_millis(100)).map(|_| Message::Tick)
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

    fn poll(&mut self) {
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
                BackendEvent::Error(error) => {
                    self.connecting = false;
                    self.speaker.connected = false;
                    self.status = error;
                }
            }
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
            self.status.chars().take(56).collect()
        };
        let header = container(
            row![
                text("EDIFIER").size(20),
                text(if self.speaker.model.is_empty() {
                    "Speaker"
                } else {
                    &self.speaker.model
                })
                .size(20),
                Space::new().width(Length::Fill),
                tooltip(
                    text(status_caption).size(14),
                    text("Connection and synchronization status"),
                    tooltip::Position::Bottom,
                ),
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
        .padding([16, 24])
        .width(Length::Fill);

        let navigation = container(
            column![
                text("WORKSPACE")
                    .size(12)
                    .color(Color::from_rgba(0.72, 0.76, 0.84, 0.62)),
                nav_button("Overview", Page::Overview, self.page),
                nav_button("Equalizer", Page::Equalizer, self.page),
                nav_button("Room", Page::Room, self.page),
                nav_button("Device", Page::Device, self.page),
                Space::new().height(Length::Fill),
                text(if self.speaker.connected {
                    "● Connected"
                } else {
                    "○ Disconnected"
                })
                .size(14)
                .color(Color::from_rgba(0.72, 0.76, 0.84, 0.72)),
            ]
            .spacing(8)
            .padding(24)
            .height(Length::Fill),
        )
        .width(Length::Fixed(220.0))
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.075, 0.087, 0.105))),
            ..container::Style::default()
        });

        let content: Element<'_, Message> = match self.page {
            Page::Overview => self.overview(),
            Page::Equalizer => self.equalizer(),
            Page::Room => self.room(),
            Page::Device => self.device(),
        };
        let content_area = container(content)
            .padding(24)
            .width(Length::Fill)
            .max_width(920)
            .center_x(Length::Fill)
            .height(Length::Fill);
        let body = row![navigation, rule::vertical(1), content_area].height(Length::Fill);

        container(column![header, body].height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn overview(&self) -> Element<'_, Message> {
        if !self.speaker.connected {
            return self.connection_empty_state();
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
        let connection = card(
            column![
                text("SPEAKER").size(16),
                text(if self.speaker.connected {
                    format!("{} connected", self.speaker.model)
                } else {
                    self.selected_model.clone()
                })
                .size(24),
                tooltip(
                    text(address),
                    text("Windows audio endpoint"),
                    tooltip::Position::Bottom
                ),
            ]
            .spacing(12),
        );
        let controls = card(
            column![
                text("CURRENT SOUND").size(16),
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
            ]
            .spacing(16),
        );
        column![
            text("Overview").size(24),
            row![connection, controls].spacing(16)
        ]
        .spacing(16)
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
                text("◉").size(32).color(Color::from_rgb(0.48, 0.68, 0.98)),
                text(title).size(24),
                text(detail)
                    .size(14)
                    .color(Color::from_rgba(0.78, 0.81, 0.87, 0.72)),
                action,
            ]
            .align_x(Alignment::Center)
            .spacing(16)
            .padding(24),
        )
        .max_width(560)
        .width(Length::Fill)
        .style(card_style);
        column![
            text("Overview").size(24),
            Space::new().height(Length::Fill),
            container(panel).center_x(Length::Fill),
            Space::new().height(Length::Fill),
        ]
        .spacing(16)
        .into()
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
            let slider = vertical_slider(
                0u8..=self.speaker.eq_gain_max.max(1),
                band.gain,
                move |gain| Message::EqPreview(index, gain),
            )
            .on_release(Message::EqCommit(index))
            .height(Length::Fixed(205.0));
            let item = column![
                text(format!("{}", band.gain)).size(14),
                slider,
                tooltip(
                    text(format_freq(band.frequency)),
                    text(format!("{} Hz", band.frequency)),
                    tooltip::Position::Bottom
                ),
            ]
            .align_x(Alignment::Center)
            .spacing(8)
            .width(Length::Fill);
            bands = bands.push(item);
        }
        let eq_controls: Element<'_, Message> = if self.speaker.connected {
            container(bands).width(Length::Fill).into()
        } else {
            self.connection_prompt("Connect to edit EQ")
        };
        let eq_panel = card(
            column![
                row![
                    text("CUSTOM EQ").size(16),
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
            ]
            .spacing(16),
        );
        column![
            text("Equalizer").size(24),
            card(column![text("SOUND MODE").size(16), modes].spacing(12)),
            card(column![text("VOLUME").size(16), self.volume_row()].spacing(12)),
            eq_panel,
        ]
        .spacing(16)
        .into()
    }

    fn room(&self) -> Element<'_, Message> {
        if !self.speaker.connected {
            return column![
                text("Room tuning").size(24),
                self.connection_prompt("Connect to edit room tuning"),
            ]
            .spacing(16)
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
                tooltip(
                    text("LOW CUT").size(16),
                    text("High-pass filter cutoff frequency."),
                    tooltip::Position::Bottom
                ),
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
                tooltip(
                    text("ACOUSTIC SPACE").size(16),
                    text("Reduces bass buildup from nearby boundaries."),
                    tooltip::Position::Bottom
                ),
                text(format!("{} dB", -(self.acoustic_space as i8))).size(22),
                space_control,
            ]
            .spacing(12),
        );
        let desktop = card(
            column![
                tooltip(
                    text("DESKTOP CONTROL").size(16),
                    text("Compensates for reflections from the work surface."),
                    tooltip::Position::Bottom
                ),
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
            text("Room tuning").size(24),
            row![low, space, desktop].spacing(16),
        ]
        .spacing(16)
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
            text("Device").size(24),
            card(row![model, firmware, metric("Windows device", endpoint)].spacing(24)),
            tooltip(text("About control support").size(12).color(Color::from_rgba(0.78, 0.81, 0.87, 0.68)), text("Profiles currently cover the MR3 and MR5. Other ConneX speakers use different BLE services or settings and need their own verified profile."), tooltip::Position::Bottom),
        ].spacing(16).into()
    }

    fn connection_prompt(&self, title: &'static str) -> Element<'_, Message> {
        card(
            column![
                text("◉").size(28).color(Color::from_rgb(0.48, 0.68, 0.98)),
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
        let value = if self.speaker.volume_max > 0 {
            self.speaker.volume_max.to_string()
        } else {
            "—".into()
        };
        let minus = button(text("−").size(18))
            .on_press_maybe(enabled.then_some(Message::VolumeDown))
            .padding([8, 16])
            .style(button::secondary);
        let input = text_input("0", &self.volume_input)
            .on_input_maybe(enabled.then_some(Message::VolumeInput as fn(String) -> Message))
            .on_submit_maybe(enabled.then_some(Message::VolumeCommit))
            .size(14)
            .width(Length::Fixed(76.0));
        let plus = button(text("+").size(18)).on_press_maybe(enabled.then_some(Message::VolumeUp));
        let plus = plus.padding([8, 16]).style(button::secondary);
        row![
            tooltip(
                minus,
                text("Decrease by one step").size(12),
                tooltip::Position::Bottom
            ),
            input,
            tooltip(
                plus,
                text("Increase by one step").size(12),
                tooltip::Position::Bottom
            ),
            text(format!("/ {value}")).size(14),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }
}

fn nav_button(label: &'static str, page: Page, selected: Page) -> Element<'static, Message> {
    let control = button(text(label).size(14))
        .on_press(Message::SelectPage(page))
        .width(Length::Fill)
        .padding([12, 16]);
    if page == selected {
        control.style(button::primary).into()
    } else {
        control.style(button::text).into()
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

fn slope_button(index: u8, selected: u8, enabled: bool) -> Element<'static, Message> {
    let db = [6, 12, 18, 24][index as usize];
    let button = button(text(format!("−{db}")).size(14))
        .on_press_maybe(enabled.then_some(Message::Slope(index)))
        .padding([8, 16]);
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
        format!("{}k", frequency / 1000)
    } else {
        frequency.to_string()
    }
}

fn card<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(16)
        .width(Length::Fill)
        .style(card_style)
        .into()
}

fn card_style(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(Color::from_rgb(0.105, 0.12, 0.145))),
        border: Border {
            color: Color::from_rgba(0.68, 0.73, 0.82, 0.15),
            width: 1.0,
            radius: 8.0.into(),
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

fn main() -> iced::Result {
    iced::application(App::boot, App::update, App::view)
        .title("Edifier Speaker Control")
        .window_size(iced::Size::new(1040.0, 740.0))
        .window(iced::window::Settings {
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
        .theme(|_: &App| Theme::Dark)
        .subscription(App::subscription)
        .run()
}
