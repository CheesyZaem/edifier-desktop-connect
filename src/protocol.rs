//! BLE profiles for Edifier MR-series speakers using the ConneX control link.
//! The framing is based on community-documented MR3/MR5 protocol references.

pub const MR5_SERVICE_UUID: &str = "48093a01-1a48-11e9-ab14-d663bd873d93";
pub const MR3_SERVICE_UUID: &str = "4809f301-1a48-11e9-ab14-d663bd873d93";
pub const READ_UUID: &str = "48090001-1a48-11e9-ab14-d663bd873d93";
pub const WRITE_UUID: &str = "48090002-1a48-11e9-ab14-d663bd873d93";
pub const EDIFIER_MANUFACTURER_ID: u16 = 0x07E0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    Mr3,
    Mr5,
}

impl Profile {
    pub fn from_service(service: &uuid::Uuid) -> Option<Self> {
        if *service == uuid::Uuid::parse_str(MR3_SERVICE_UUID).ok()? {
            Some(Self::Mr3)
        } else if *service == uuid::Uuid::parse_str(MR5_SERVICE_UUID).ok()? {
            Some(Self::Mr5)
        } else {
            None
        }
    }

    pub fn model(self) -> &'static str {
        match self {
            Self::Mr3 => "MR3",
            Self::Mr5 => "MR5",
        }
    }

    pub fn eq_gain_max(self) -> u8 {
        match self {
            Self::Mr3 => 12,
            Self::Mr5 => 20,
        }
    }

    pub fn eq_band_count(self) -> usize {
        match self {
            Self::Mr3 => 6,
            Self::Mr5 => 9,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EqBand {
    pub frequency: u16,
    /// Device-specific DSP gain step.
    pub gain: u8,
}

#[derive(Clone, Debug, Default)]
pub struct SpeakerState {
    pub connected: bool,
    pub firmware: Option<String>,
    pub volume: u8,
    pub volume_max: u8,
    pub mode: Option<u8>,
    pub tuning_index: u8,
    pub tuning_byte0: u8,
    pub low_cutoff_hz: Option<u8>,
    pub low_cutoff_slope: Option<u8>,
    pub acoustic_space: Option<u8>,
    pub desktop_control: Option<bool>,
    pub eq_bands: Vec<EqBand>,
    pub eq_byte0: u8,
    pub eq_date: [u8; 4],
    pub eq_name: String,
    pub model: String,
    pub eq_gain_max: u8,
}

pub fn build_command(command: u8, payload: &[u8]) -> Vec<u8> {
    let len = payload.len();
    let mut frame = vec![0xAA, 0x06, command, (len >> 8) as u8, len as u8];
    frame.extend_from_slice(payload);
    frame.push(frame.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)));
    frame
}

pub fn parse_response(frame: &[u8]) -> Option<(u8, Vec<u8>)> {
    if frame.len() < 6 || frame[0] != 0xBB {
        return None;
    }
    let payload_len = u16::from_be_bytes([frame[3], frame[4]]) as usize;
    if frame.len() != payload_len + 6 {
        return None;
    }
    let checksum = frame[..frame.len() - 1]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    if checksum != frame[frame.len() - 1] {
        return None;
    }
    Some((frame[2], frame[5..frame.len() - 1].to_vec()))
}

pub fn update_from_response(
    state: &mut SpeakerState,
    command: u8,
    payload: &[u8],
    profile: Profile,
) {
    match command {
        0xC6 if !payload.is_empty() => {
            state.firmware = Some(
                payload
                    .iter()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join("."),
            );
        }
        0x66 if payload.len() >= 2 => {
            state.volume_max = payload[0];
            state.volume = payload[1].min(state.volume_max);
        }
        0xD5 if !payload.is_empty() => {
            state.mode = Some(payload[0].min(2));
            if payload.len() >= 7 {
                state.tuning_index = payload[1];
                state.tuning_byte0 = payload[2];
                state.low_cutoff_hz = Some(payload[3]);
                state.low_cutoff_slope = Some(payload[4].min(3));
                state.acoustic_space = Some(payload[5].min(4));
                state.desktop_control = Some(payload[6] == 1);
            }
        }
        0x43 => parse_custom_eq(state, payload, profile),
        _ => {}
    }
}

fn parse_custom_eq(state: &mut SpeakerState, payload: &[u8], profile: Profile) {
    let bands = profile.eq_band_count();
    const BAND_BYTES: usize = 4;
    let band_data_len = 1 + bands * BAND_BYTES;
    if payload.len() < 2 || usize::from(payload[1]) < bands || payload.len() < 2 + band_data_len {
        return;
    }
    let band_data = &payload[2..2 + band_data_len];
    state.eq_bands = (0..bands)
        .map(|index| {
            let base = index * BAND_BYTES;
            EqBand {
                frequency: u16::from_be_bytes([band_data[base + 2], band_data[base + 3]]),
                gain: band_data[base + 4].min(profile.eq_gain_max()),
            }
        })
        .collect();
    state.eq_byte0 = band_data[0];
    let tail = &payload[2 + band_data_len..];
    if tail.len() >= 4 {
        state.eq_date.copy_from_slice(&tail[..4]);
        state.eq_name = String::from_utf8_lossy(&tail[4..])
            .trim_matches(['\0', ' '])
            .to_owned();
    }
}

pub fn tuning_payload(state: &SpeakerState, mode: u8) -> Vec<u8> {
    vec![
        mode.min(2),
        state.tuning_index,
        state.tuning_byte0,
        state.low_cutoff_hz.unwrap_or(20).clamp(20, 100),
        state.low_cutoff_slope.unwrap_or(0).min(3),
        state.acoustic_space.unwrap_or(0).min(4),
        u8::from(state.desktop_control.unwrap_or(false)),
    ]
}

pub fn eq_band_payload(state: &SpeakerState, index: usize, gain: u8) -> Option<Vec<u8>> {
    let band = state.eq_bands.get(index)?;
    Some(vec![
        state.eq_byte0,
        index as u8,
        (band.frequency >> 8) as u8,
        band.frequency as u8,
        gain.min(state.eq_gain_max.max(1)),
    ])
}
