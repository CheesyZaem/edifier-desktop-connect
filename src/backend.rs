use crate::protocol::{self, SpeakerState};
use btleplug::api::{
    Central, CentralEvent, Characteristic, Manager as _, Peripheral as _, ScanFilter, WriteType,
};
use btleplug::platform::{Manager, Peripheral};
use futures::StreamExt;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use uuid::Uuid;

#[derive(Debug)]
pub enum BackendCommand {
    Connect {
        classic_address: u64,
    },
    Disconnect,
    SetMode {
        mode: u8,
        revision: u64,
    },
    SetVolume {
        value: u8,
        revision: u64,
    },
    SetEqBand {
        index: usize,
        gain: u8,
        custom: bool,
        revision: u64,
    },
    SetEqBands {
        gains: Vec<u8>,
        custom: bool,
        revision: u64,
    },
    SetTuning {
        low_cutoff_hz: Option<u8>,
        low_cutoff_slope: Option<u8>,
        acoustic_space: Option<u8>,
        desktop_control: Option<bool>,
        revision: u64,
    },
}

#[derive(Clone, Debug)]
pub enum BackendEvent {
    Connecting,
    Progress(String),
    State {
        state: SpeakerState,
        revision: Option<u64>,
    },
    RefreshError(String),
    Error(String),
    Disconnected,
}

pub fn spawn_backend() -> (
    Sender<BackendCommand>,
    Receiver<BackendEvent>,
    Arc<AtomicBool>,
) {
    let (command_tx, command_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let cancel_connect = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel_connect.clone();
    std::thread::spawn(move || {
        let runtime = match Runtime::new() {
            Ok(runtime) => runtime,
            Err(error) => {
                let _ = event_tx.send(BackendEvent::Error(format!(
                    "Could not start Bluetooth runtime: {error}"
                )));
                return;
            }
        };
        let mut backend = Backend {
            session: None,
            events: event_tx,
            cancel_connect: worker_cancel,
        };
        loop {
            match command_rx.recv_timeout(Duration::from_secs(1)) {
                Ok(command) => runtime.block_on(backend.handle(command)),
                Err(mpsc::RecvTimeoutError::Timeout) if backend.session.is_some() => {
                    runtime.block_on(backend.refresh_controls());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    (command_tx, event_rx, cancel_connect)
}

struct Backend {
    session: Option<Session>,
    events: Sender<BackendEvent>,
    cancel_connect: Arc<AtomicBool>,
}

impl Backend {
    async fn refresh_controls(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        match session.refresh_controls().await {
            Ok(()) => self.publish_state(None),
            Err(error) => {
                let _ = self.events.send(BackendEvent::RefreshError(error));
            }
        }
    }

    async fn handle(&mut self, command: BackendCommand) {
        match command {
            BackendCommand::Connect { classic_address } => self.connect(classic_address).await,
            BackendCommand::Disconnect => {
                self.cancel_connect.store(true, Ordering::Relaxed);
                if let Some(session) = self.session.take() {
                    let _ = session.peripheral.disconnect().await;
                }
                let _ = self.events.send(BackendEvent::Disconnected);
            }
            other => {
                let revision = other.revision();
                let Some(session) = &mut self.session else {
                    let _ = self.events.send(BackendEvent::Error(
                        "Connect a supported Edifier control profile first.".into(),
                    ));
                    return;
                };
                let result = session.apply(other).await;
                match result {
                    Ok(()) => self.publish_state(Some(revision)),
                    Err(error) => {
                        let _ = self.events.send(BackendEvent::Error(error));
                    }
                }
            }
        }
    }

    async fn connect(&mut self, classic_address: u64) {
        let _ = self.events.send(BackendEvent::Connecting);
        if let Some(old) = self.session.take() {
            let _ = old.peripheral.disconnect().await;
        }
        match Session::connect(classic_address, &self.events, &self.cancel_connect).await {
            Ok(mut session) => match session.load_initial_state().await {
                Ok(()) => {
                    session.state.connected = true;
                    self.session = Some(session);
                    self.publish_state(None);
                }
                Err(error) => {
                    let _ = session.peripheral.disconnect().await;
                    let _ = self.events.send(BackendEvent::Error(error));
                }
            },
            Err(error) => {
                if error == "Connection cancelled." {
                    let _ = self.events.send(BackendEvent::Disconnected);
                } else {
                    let _ = self.events.send(BackendEvent::Error(error));
                }
            }
        }
    }

    fn publish_state(&self, revision: Option<u64>) {
        if let Some(session) = &self.session {
            let _ = self.events.send(BackendEvent::State {
                state: session.state.clone(),
                revision,
            });
        }
    }
}

impl BackendCommand {
    fn revision(&self) -> u64 {
        match self {
            Self::SetMode { revision, .. }
            | Self::SetVolume { revision, .. }
            | Self::SetEqBand { revision, .. }
            | Self::SetEqBands { revision, .. }
            | Self::SetTuning { revision, .. } => *revision,
            _ => 0,
        }
    }
}

struct Session {
    peripheral: Peripheral,
    write_characteristic: Characteristic,
    notifications: Receiver<Vec<u8>>,
    state: SpeakerState,
    profile: protocol::Profile,
}

impl Session {
    async fn connect(
        classic_address: u64,
        events: &Sender<BackendEvent>,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        check_cancel(cancel)?;
        let _ = events.send(BackendEvent::Progress("Starting Windows Bluetooth…".into()));
        let manager = tokio::time::timeout(Duration::from_secs(5), Manager::new())
            .await
            .map_err(|_| "Timed out opening the Windows Bluetooth manager.".to_string())?
            .map_err(|e| format!("Bluetooth manager: {e}"))?;
        let _ = events.send(BackendEvent::Progress(
            "Checking Bluetooth adapters…".into(),
        ));
        let adapters = tokio::time::timeout(Duration::from_secs(5), manager.adapters())
            .await
            .map_err(|_| "Timed out reading Windows Bluetooth adapters.".to_string())?
            .map_err(|e| format!("Bluetooth adapters: {e}"))?;
        let classic_mac = address_bytes(classic_address);
        let mut matched: Option<Peripheral> = None;
        let mut unreadable_advertisements = 0usize;

        for adapter in adapters {
            check_cancel(cancel)?;
            // Audio (A2DP) does not expose the speaker's GATT address. Discover
            // only long enough to match this exact speaker's manufacturer payload;
            // do not surface or connect to unrelated nearby devices.
            let _ = events.send(BackendEvent::Progress(
                "Opening the Edifier control lookup…".into(),
            ));
            let mut advertisements = tokio::time::timeout(Duration::from_secs(5), adapter.events())
                .await
                .map_err(|_| "Timed out opening the BLE advertisement stream.".to_string())?
                .map_err(|error| format!("BLE advertisement stream: {error}"))?;
            tokio::time::timeout(
                Duration::from_secs(5),
                adapter.start_scan(ScanFilter::default()),
            )
            .await
            .map_err(|_| "Timed out starting the Edifier control-link lookup.".to_string())?
            .map_err(|e| format!("BLE control-link lookup: {e}"))?;
            let scan_started = Instant::now();
            let scan_deadline = scan_started + Duration::from_secs(20);
            let mut next_progress = Instant::now() + Duration::from_secs(2);
            let _ = events.send(BackendEvent::Progress(
                "Listening for the speaker control advertisement…".into(),
            ));
            while Instant::now() < scan_deadline {
                if cancel.load(Ordering::Relaxed) {
                    let _ = tokio::time::timeout(Duration::from_secs(2), adapter.stop_scan()).await;
                    return Err("Connection cancelled.".into());
                }
                let remaining = scan_deadline.saturating_duration_since(Instant::now());
                let wait = remaining.min(Duration::from_millis(200));
                match tokio::time::timeout(wait, advertisements.next()).await {
                    Ok(Some(
                        CentralEvent::DeviceDiscovered(id)
                        | CentralEvent::DeviceUpdated(id)
                        | CentralEvent::ManufacturerDataAdvertisement { id, .. }
                        | CentralEvent::ServiceDataAdvertisement { id, .. }
                        | CentralEvent::ServicesAdvertisement { id, .. },
                    )) => {
                        let peripheral = match tokio::time::timeout(
                            Duration::from_secs(1),
                            adapter.peripheral(&id),
                        )
                        .await
                        {
                            Ok(Ok(peripheral)) => peripheral,
                            Ok(Err(_)) | Err(_) => {
                                unreadable_advertisements += 1;
                                continue;
                            }
                        };
                        let properties = match tokio::time::timeout(
                            Duration::from_secs(1),
                            peripheral.properties(),
                        )
                        .await
                        {
                            Ok(Ok(Some(properties))) => properties,
                            Ok(Ok(None)) | Ok(Err(_)) | Err(_) => {
                                unreadable_advertisements += 1;
                                continue;
                            }
                        };
                        let manufacturer_match = properties
                            .manufacturer_data
                            .get(&protocol::EDIFIER_MANUFACTURER_ID)
                            .is_some_and(|manufacturer| {
                                manufacturer_matches(manufacturer, &classic_mac)
                            });
                        let name = properties.local_name.as_deref().unwrap_or_default();
                        if manufacturer_match || name.to_ascii_lowercase().contains("edifier ble") {
                            matched = Some(peripheral);
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        let _ =
                            tokio::time::timeout(Duration::from_secs(2), adapter.stop_scan()).await;
                        return Err("BLE advertisement event stream ended unexpectedly.".into());
                    }
                    Err(_) => {}
                }
                if matched.is_some() {
                    break;
                }
                if Instant::now() >= next_progress {
                    let elapsed = Instant::now()
                        .duration_since(scan_started)
                        .as_secs()
                        .min(20);
                    let _ = events.send(BackendEvent::Progress(format!(
                        "Looking for speaker control link · {elapsed}/20 seconds…"
                    )));
                    next_progress = Instant::now() + Duration::from_secs(2);
                }
            }
            let _ = tokio::time::timeout(Duration::from_secs(2), adapter.stop_scan()).await;
            if matched.is_some() {
                break;
            }
        }

        let peripheral = matched.ok_or_else(|| {
            let mut message = "Windows sees the Edifier audio device, but its control link was not found. Briefly press the speaker's Bluetooth button, close ConneX on other devices, and retry.".to_string();
            if unreadable_advertisements > 0 {
                message.push_str(&format!(
                    " Windows also failed to inspect {unreadable_advertisements} nearby BLE advertisement(s)."
                ));
            }
            message
        })?;

        let mut connected = false;
        let mut last_error = String::new();
        for attempt in 1..=3 {
            check_cancel(cancel)?;
            let _ = events.send(BackendEvent::Progress(format!(
                "Connecting to speaker · attempt {attempt}/3…"
            )));
            match tokio::time::timeout(Duration::from_secs(6), peripheral.connect()).await {
                Ok(Ok(())) => {
                    connected = true;
                    break;
                }
                Ok(Err(error)) => last_error = error.to_string(),
                Err(_) => last_error = "timed out".into(),
            }
            if attempt < 3 {
                tokio::time::sleep(Duration::from_millis(600)).await;
            }
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = peripheral.disconnect().await;
            return Err("Connection cancelled.".into());
        }
        if !connected {
            return Err(format!(
                "Could not open the BLE control link after 3 attempts: {last_error}"
            ));
        }
        let _ = events.send(BackendEvent::Progress("Reading speaker controls…".into()));
        tokio::time::timeout(Duration::from_secs(10), peripheral.discover_services())
            .await
            .map_err(|_| "Timed out reading speaker control services.".to_string())?
            .map_err(|e| format!("Could not read speaker control services: {e}"))?;
        let profile = peripheral
            .services()
            .iter()
            .find_map(|service| protocol::Profile::from_service(&service.uuid));
        let Some(profile) = profile else {
            let _ = peripheral.disconnect().await;
            return Err(
                "This Edifier speaker uses a control profile that is not supported yet.".into(),
            );
        };
        let read_uuid = Uuid::parse_str(protocol::READ_UUID).map_err(|e| e.to_string())?;
        let write_uuid = Uuid::parse_str(protocol::WRITE_UUID).map_err(|e| e.to_string())?;
        let characteristics = peripheral.characteristics();
        let read_characteristic = characteristics
            .iter()
            .find(|c| c.uuid == read_uuid)
            .cloned()
            .ok_or_else(|| "Speaker notification characteristic was not found.".to_string())?;
        let write_characteristic = characteristics
            .iter()
            .find(|c| c.uuid == write_uuid)
            .cloned()
            .ok_or_else(|| "Speaker command characteristic was not found.".to_string())?;
        tokio::time::timeout(
            Duration::from_secs(8),
            peripheral.subscribe(&read_characteristic),
        )
        .await
        .map_err(|_| "Timed out subscribing to speaker state notifications.".to_string())?
        .map_err(|e| format!("Could not subscribe to speaker state: {e}"))?;
        let mut stream = peripheral
            .notifications()
            .await
            .map_err(|e| format!("Could not receive speaker notifications: {e}"))?;
        let (notification_tx, notification_rx) = mpsc::channel();
        tokio::spawn(async move {
            while let Some(notification) = stream.next().await {
                if notification_tx.send(notification.value).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            peripheral,
            write_characteristic,
            notifications: notification_rx,
            state: SpeakerState {
                model: profile.model().into(),
                eq_gain_max: profile.eq_gain_max(),
                ..SpeakerState::default()
            },
            profile,
        })
    }

    async fn load_initial_state(&mut self) -> Result<(), String> {
        self.refresh().await
    }

    async fn refresh(&mut self) -> Result<(), String> {
        for command in [0xC6, 0x66, 0xD5, 0x43] {
            self.query(command).await?;
        }
        if self.state.volume_max == 0
            || self.state.mode.is_none()
            || self.state.eq_bands.len() != self.profile.eq_band_count()
        {
            return Err(
                "The speaker control link opened, but it did not return complete control state."
                    .into(),
            );
        }
        Ok(())
    }

    async fn refresh_controls(&mut self) -> Result<(), String> {
        for command in [0x66, 0xD5] {
            self.query(command).await?;
        }
        Ok(())
    }

    async fn apply(&mut self, command: BackendCommand) -> Result<(), String> {
        match command {
            BackendCommand::SetVolume { value, .. } => {
                let desired = value.min(self.state.volume_max);
                self.write(0x67, &[desired]).await?;
                let _ = self
                    .query_until(0x66, |state| state.volume == desired)
                    .await?;
            }
            BackendCommand::SetMode { mode, .. } => {
                self.write(0xC4, &protocol::tuning_payload(&self.state, mode))
                    .await?;
                tokio::time::sleep(Duration::from_millis(100)).await;
                self.query(0xD5).await?;
            }
            BackendCommand::SetEqBand {
                index,
                gain,
                custom,
                ..
            } => {
                if custom {
                    self.write(0xC4, &protocol::tuning_payload(&self.state, 2))
                        .await?;
                    self.state.mode = Some(2);
                }
                let payload = protocol::eq_band_payload(&self.state, index, gain)
                    .ok_or_else(|| "EQ band state is not available.".to_string())?;
                self.write(0x44, &payload).await?;
                tokio::time::sleep(Duration::from_millis(40)).await;
                self.query(0x43).await?;
            }
            BackendCommand::SetEqBands { gains, custom, .. } => {
                if gains.len() != self.profile.eq_band_count() {
                    return Err("EQ band count does not match the connected speaker.".into());
                }
                if custom {
                    self.write(0xC4, &protocol::tuning_payload(&self.state, 2))
                        .await?;
                    self.state.mode = Some(2);
                }
                for (index, gain) in gains.into_iter().enumerate() {
                    let payload = protocol::eq_band_payload(&self.state, index, gain)
                        .ok_or_else(|| "EQ band state is not available.".to_string())?;
                    self.write(0x44, &payload).await?;
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
                self.query(0x43).await?;
            }
            BackendCommand::SetTuning {
                low_cutoff_hz,
                low_cutoff_slope,
                acoustic_space,
                desktop_control,
                ..
            } => {
                if let Some(value) = low_cutoff_hz {
                    self.state.low_cutoff_hz = Some(value.clamp(20, 100));
                }
                if let Some(value) = low_cutoff_slope {
                    self.state.low_cutoff_slope = Some(value.min(3));
                }
                if let Some(value) = acoustic_space {
                    self.state.acoustic_space = Some(value.min(4));
                }
                if let Some(value) = desktop_control {
                    self.state.desktop_control = Some(value);
                }
                let mode = self.state.mode.unwrap_or(0);
                self.write(0xC4, &protocol::tuning_payload(&self.state, mode))
                    .await?;
                tokio::time::sleep(Duration::from_millis(100)).await;
                self.query(0xD5).await?;
            }
            BackendCommand::Connect { .. } | BackendCommand::Disconnect => unreachable!(),
        }
        Ok(())
    }

    async fn write(&self, command: u8, payload: &[u8]) -> Result<(), String> {
        let frame = protocol::build_command(command, payload);
        self.peripheral
            .write(
                &self.write_characteristic,
                &frame,
                WriteType::WithoutResponse,
            )
            .await
            .map_err(|e| format!("Speaker command write failed: {e}"))
    }

    async fn query(&mut self, command: u8) -> Result<(), String> {
        // Discard notifications queued before this request; otherwise an old
        // response for the same opcode can be mistaken for the fresh readback.
        while self.notifications.try_recv().is_ok() {}
        self.write(command, &[]).await?;
        let deadline = Instant::now() + Duration::from_millis(1200);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("Speaker did not answer command 0x{command:02X}."));
            }
            let notification = self
                .notifications
                .recv_timeout(remaining)
                .map_err(|_| format!("Speaker did not answer command 0x{command:02X}."))?;
            if let Some((response_command, payload)) = protocol::parse_response(&notification) {
                protocol::update_from_response(
                    &mut self.state,
                    response_command,
                    &payload,
                    self.profile,
                );
                if response_command == command {
                    return Ok(());
                }
            }
        }
    }

    async fn query_until<F>(&mut self, command: u8, mut matches: F) -> Result<bool, String>
    where
        F: FnMut(&SpeakerState) -> bool,
    {
        for delay_ms in [80, 180, 350, 700] {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            if self.query(command).await.is_ok() && matches(&self.state) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn address_bytes(address: u64) -> [u8; 6] {
    let bytes = address.to_be_bytes();
    bytes[2..].try_into().unwrap_or_default()
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err("Connection cancelled.".into())
    } else {
        Ok(())
    }
}

fn manufacturer_matches(data: &[u8], classic_address: &[u8; 6]) -> bool {
    let Some(mac) = data.get(..6) else {
        return false;
    };
    mac == classic_address
        || mac
            .iter()
            .rev()
            .copied()
            .eq(classic_address.iter().copied())
}
