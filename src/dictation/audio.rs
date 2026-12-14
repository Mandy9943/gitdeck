//! Microphone capture: mono samples at the device's own rate.

use std::sync::mpsc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, SizedSample, Stream, StreamConfig};

pub enum AudioChunk {
    Samples(Vec<f32>),
    /// The device stopped delivering audio (unplugged, taken by another program).
    Failed(String),
}

/// Opens the input device (`None` = the system default) and sends its audio, mixed
/// down to mono, through `tx`. Returns the running stream and its sample rate; the
/// caller resamples, because sherpa's resampler cannot live in the audio callback.
pub fn open_input(
    device: Option<&str>,
    tx: mpsc::Sender<AudioChunk>,
) -> Result<(Stream, u32), String> {
    let host = cpal::default_host();
    let device = match device {
        None => host
            .default_input_device()
            .ok_or_else(|| "no microphone found".to_owned())?,
        Some(name) => host
            .input_devices()
            .map_err(|e| format!("cannot list microphones: {e}"))?
            .find(|d| d.description().is_ok_and(|desc| desc.name() == name))
            .ok_or_else(|| format!("microphone not found: {name}"))?,
    };
    let supported = device
        .default_input_config()
        .map_err(|e| format!("the microphone cannot record: {e}"))?;
    let config = supported.config();
    let rate = config.sample_rate;
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config, tx, |s| s),
        SampleFormat::I16 => build::<i16>(&device, config, tx, |s| f32::from(s) / 32_768.0),
        other => return Err(format!("unsupported microphone sample format: {other}")),
    }?;
    stream
        .play()
        .map_err(|e| format!("the microphone cannot start: {e}"))?;
    Ok((stream, rate))
}

fn build<T: SizedSample + Copy + 'static>(
    device: &cpal::Device,
    config: StreamConfig,
    tx: mpsc::Sender<AudioChunk>,
    to_f32: fn(T) -> f32,
) -> Result<Stream, String> {
    let channels = usize::from(config.channels).max(1);
    let errors = tx.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                let mono = data
                    .chunks(channels)
                    .map(|frame| frame.iter().map(|&s| to_f32(s)).sum::<f32>() / channels as f32)
                    .collect();
                let _ = tx.send(AudioChunk::Samples(mono));
            },
            move |e| {
                let _ = errors.send(AudioChunk::Failed(format!("the microphone stopped: {e}")));
            },
            None,
        )
        .map_err(|e| format!("the microphone cannot be opened: {e}"))
}
