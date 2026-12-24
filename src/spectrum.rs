use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

const FFT_SIZE: usize = 2048;
const SAMPLE_RATE: usize = 48_000;
pub const DISPLAY_RANGE_DB: f32 = 55.0;

#[derive(Debug)]
pub enum CaptureCommand {
    Start { frequencies: Vec<u16> },
    Stop,
}

#[derive(Debug)]
pub enum CaptureEvent {
    Started(String),
    Levels(Vec<f32>),
    Error(String),
}

struct CaptureConfig {
    frequencies: Vec<u16>,
}

pub fn spawn() -> (Sender<CaptureCommand>, Receiver<CaptureEvent>) {
    let (command_tx, command_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Err(error) = wasapi::initialize_mta().ok() {
            let _ = event_tx.send(CaptureEvent::Error(format!(
                "Could not initialize Windows audio capture: {error}"
            )));
            return;
        }
        while let Ok(command) = command_rx.recv() {
            if let CaptureCommand::Start { frequencies } = command {
                let mut config = Some(CaptureConfig { frequencies });
                while let Some(active) = config {
                    match capture(&active, &command_rx, &event_tx) {
                        Ok(next) => config = next,
                        Err(error) => {
                            let _ = event_tx.send(CaptureEvent::Error(error));
                            config = None;
                        }
                    }
                }
            }
        }
        unsafe { wasapi::deinitialize() };
    });
    (command_tx, event_rx)
}

fn capture(
    config: &CaptureConfig,
    commands: &Receiver<CaptureCommand>,
    events: &Sender<CaptureEvent>,
) -> Result<Option<CaptureConfig>, String> {
    let enumerator =
        DeviceEnumerator::new().map_err(|error| format!("Audio device lookup failed: {error}"))?;
    let device = enumerator
        .get_default_device(Direction::Render)
        .map_err(|error| format!("Windows default audio output is unavailable: {error}"))?;
    let endpoint_name = device
        .get_friendlyname()
        .map_err(|error| format!("Could not read audio output name: {error}"))?;
    let mut client = device
        .get_iaudioclient()
        .map_err(|error| format!("Could not open the audio output: {error}"))?;
    let format = WaveFormat::new(32, 32, SampleType::Float, SAMPLE_RATE, 2, None);
    client
        .initialize_client(
            &format,
            Direction::Capture,
            StreamMode::PollingShared {
                autoconvert: true,
                buffer_duration_hns: 200_000,
            },
            None,
        )
        .map_err(|error| format!("Could not start Windows audio loopback: {error}"))?;
    let capture = client
        .get_audiocaptureclient()
        .map_err(|error| format!("Could not read Windows audio loopback: {error}"))?;
    client
        .start_stream()
        .map_err(|error| format!("Could not start Windows audio loopback: {error}"))?;
    events
        .send(CaptureEvent::Started(endpoint_name))
        .map_err(|_| "Spectrum display was closed.".to_string())?;

    let mut samples = Vec::with_capacity(FFT_SIZE * 2);
    let mut smoothed = vec![0.0; config.frequencies.len()];
    let mut packet = Vec::new();
    loop {
        match commands.try_recv() {
            Ok(CaptureCommand::Stop) | Err(TryRecvError::Disconnected) => {
                client
                    .stop_stream()
                    .map_err(|error| format!("Could not stop Windows audio loopback: {error}"))?;
                return Ok(None);
            }
            Ok(CaptureCommand::Start { frequencies }) => {
                client.stop_stream().map_err(|error| {
                    format!("Could not restart Windows audio loopback: {error}")
                })?;
                return Ok(Some(CaptureConfig { frequencies }));
            }
            Err(TryRecvError::Empty) => {}
        }

        if let Some(frames) = capture
            .get_next_packet_size()
            .map_err(|error| format!("Audio loopback read failed: {error}"))?
        {
            if frames > 0 {
                packet.resize(frames as usize * 2 * size_of::<f32>(), 0);
                let (read_frames, _) = capture
                    .read_from_device(&mut packet)
                    .map_err(|error| format!("Audio loopback read failed: {error}"))?;
                for frame in packet
                    .chunks_exact(2 * size_of::<f32>())
                    .take(read_frames as usize)
                {
                    let left = f32::from_le_bytes(frame[..4].try_into().unwrap_or_default());
                    let right = f32::from_le_bytes(frame[4..8].try_into().unwrap_or_default());
                    let mono = (left + right) * 0.5;
                    samples.push(if mono.is_finite() { mono } else { 0.0 });
                }
            }
        }

        if samples.len() >= FFT_SIZE {
            let offset = samples.len() - FFT_SIZE;
            let levels = analyze(&samples[offset..], SAMPLE_RATE as f32, &config.frequencies);
            for (previous, next) in smoothed.iter_mut().zip(levels) {
                *previous = *previous * 0.65 + next * 0.35;
            }
            if events.send(CaptureEvent::Levels(smoothed.clone())).is_err() {
                client
                    .stop_stream()
                    .map_err(|error| format!("Could not stop Windows audio loopback: {error}"))?;
                return Ok(None);
            }
            samples.drain(..FFT_SIZE / 2);
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn analyze(samples: &[f32], sample_rate: f32, frequencies: &[u16]) -> Vec<f32> {
    if samples.len() != FFT_SIZE || sample_rate <= 0.0 {
        return vec![0.0; frequencies.len()];
    }

    let mut real: Vec<f32> = samples
        .iter()
        .enumerate()
        .map(|(index, sample)| {
            let window =
                0.5 - 0.5 * (std::f32::consts::TAU * index as f32 / (FFT_SIZE - 1) as f32).cos();
            sample * window
        })
        .collect();
    let mut imaginary = vec![0.0; FFT_SIZE];
    fft(&mut real, &mut imaginary);

    frequencies
        .iter()
        .enumerate()
        .map(|(index, frequency)| {
            let center = f32::from(*frequency);
            let lower = if index == 0 {
                center / std::f32::consts::SQRT_2
            } else {
                (f32::from(frequencies[index - 1]) * center).sqrt()
            };
            let upper = if index + 1 == frequencies.len() {
                center * std::f32::consts::SQRT_2
            } else {
                (center * f32::from(frequencies[index + 1])).sqrt()
            };
            let first_bin =
                ((lower * FFT_SIZE as f32 / sample_rate).floor() as usize).clamp(1, FFT_SIZE / 2);
            let last_bin = ((upper * FFT_SIZE as f32 / sample_rate).ceil() as usize)
                .clamp(first_bin, FFT_SIZE / 2);
            let mut power = 0.0;
            let mut count = 0;
            for bin in first_bin..=last_bin {
                let magnitude =
                    (real[bin].powi(2) + imaginary[bin].powi(2)).sqrt() * 4.0 / FFT_SIZE as f32;
                power += magnitude * magnitude;
                count += 1;
            }
            let rms = (power / count as f32).sqrt().max(1e-6);
            ((20.0 * rms.log10() + 70.0) / DISPLAY_RANGE_DB).clamp(0.0, 1.0)
        })
        .collect()
}

fn fft(real: &mut [f32], imaginary: &mut [f32]) {
    let mut reversed = 0;
    for index in 1..FFT_SIZE {
        let mut bit = FFT_SIZE >> 1;
        while reversed & bit != 0 {
            reversed ^= bit;
            bit >>= 1;
        }
        reversed ^= bit;
        if index < reversed {
            real.swap(index, reversed);
            imaginary.swap(index, reversed);
        }
    }

    let mut size = 2;
    while size <= FFT_SIZE {
        let angle = -std::f32::consts::TAU / size as f32;
        let step_real = angle.cos();
        let step_imaginary = angle.sin();
        for start in (0..FFT_SIZE).step_by(size) {
            let mut factor_real = 1.0;
            let mut factor_imaginary = 0.0;
            for offset in 0..size / 2 {
                let even = start + offset;
                let odd = even + size / 2;
                let odd_real = real[odd] * factor_real - imaginary[odd] * factor_imaginary;
                let odd_imaginary = real[odd] * factor_imaginary + imaginary[odd] * factor_real;
                real[odd] = real[even] - odd_real;
                imaginary[odd] = imaginary[even] - odd_imaginary;
                real[even] += odd_real;
                imaginary[even] += odd_imaginary;
                let next_real = factor_real * step_real - factor_imaginary * step_imaginary;
                factor_imaginary = factor_real * step_imaginary + factor_imaginary * step_real;
                factor_real = next_real;
            }
        }
        size *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::{analyze, FFT_SIZE};

    #[test]
    fn spectrum_concentrates_energy_near_tone_frequency() {
        let samples: Vec<f32> = (0..FFT_SIZE)
            .map(|index| (std::f32::consts::TAU * 1000.0 * index as f32 / 48_000.0).sin() * 0.5)
            .collect();
        let levels = analyze(&samples, 48_000.0, &[125, 1000, 4000]);
        assert!(levels[1] > levels[0]);
        assert!(levels[1] > levels[2]);
    }

    #[test]
    fn silence_produces_no_spectrum_level() {
        let levels = analyze(&vec![0.0; FFT_SIZE], 48_000.0, &[62, 125, 250]);
        assert_eq!(levels, vec![0.0; 3]);
    }
}
