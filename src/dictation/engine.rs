//! Speech to text: the voice detector that cuts audio into phrases and the model that
//! transcribes each phrase.

use std::path::Path;

use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig, SileroVadModelConfig,
    VadModelConfig, VoiceActivityDetector,
};

use super::model::PARAKEET_V3;

pub const SAMPLE_RATE: i32 = 16_000;
/// A phrase longer than this is cut, so no single wait for text gets long.
const MAX_SEGMENT_SECONDS: f32 = 20.0;

/// The seam that lets another model replace Parakeet (whisper small is the fallback).
pub trait Transcriber {
    fn transcribe(&self, samples_16k: &[f32]) -> String;
}

pub struct ParakeetEngine {
    recognizer: OfflineRecognizer,
}

impl ParakeetEngine {
    pub fn load(dir: &Path, threads: i32) -> Result<Self, String> {
        let file = |name: &str| -> Result<Option<String>, String> {
            let path = dir.join(name);
            if !path.is_file() {
                return Err(format!("the speech model is missing {name}"));
            }
            Ok(Some(path.to_string_lossy().into_owned()))
        };
        let [encoder, decoder, joiner, tokens] = [0, 1, 2, 3].map(|i| PARAKEET_V3.files[i].name);
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer = OfflineTransducerModelConfig {
            encoder: file(encoder)?,
            decoder: file(decoder)?,
            joiner: file(joiner)?,
        };
        config.model_config.tokens = file(tokens)?;
        config.model_config.model_type = Some("nemo_transducer".to_owned());
        config.model_config.num_threads = threads;
        let recognizer = OfflineRecognizer::create(&config)
            .ok_or_else(|| "the speech model could not be loaded".to_owned())?;
        Ok(Self { recognizer })
    }
}

impl Transcriber for ParakeetEngine {
    fn transcribe(&self, samples_16k: &[f32]) -> String {
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE, samples_16k);
        self.recognizer.decode(&stream);
        stream
            .get_result()
            .map(|r| r.text.trim().to_owned())
            .unwrap_or_default()
    }
}

pub struct Segmenter {
    vad: VoiceActivityDetector,
}

impl Segmenter {
    pub fn load(vad_path: &Path) -> Result<Self, String> {
        if !vad_path.is_file() {
            return Err(format!(
                "the voice detector is missing: {}",
                vad_path.display()
            ));
        }
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(vad_path.to_string_lossy().into_owned()),
                threshold: 0.5,
                min_silence_duration: 0.5,
                min_speech_duration: 0.25,
                window_size: 512,
                max_speech_duration: MAX_SEGMENT_SECONDS,
            },
            sample_rate: SAMPLE_RATE,
            num_threads: 1,
            ..Default::default()
        };
        let vad = VoiceActivityDetector::create(&config, MAX_SEGMENT_SECONDS + 10.0)
            .ok_or_else(|| "the voice detector could not be loaded".to_owned())?;
        Ok(Self { vad })
    }

    /// Feeds audio and returns the phrases that ended in it.
    pub fn push(&mut self, samples_16k: &[f32]) -> Vec<Vec<f32>> {
        self.vad.accept_waveform(samples_16k);
        self.drain()
    }

    /// Closes the phrase in progress, if any.
    pub fn flush(&mut self) -> Vec<Vec<f32>> {
        self.vad.flush();
        let segments = self.drain();
        self.vad.reset();
        segments
    }

    fn drain(&mut self) -> Vec<Vec<f32>> {
        let mut segments = Vec::new();
        while let Some(segment) = self.vad.front() {
            segments.push(segment.samples().to_vec());
            self.vad.pop();
        }
        segments
    }
}
