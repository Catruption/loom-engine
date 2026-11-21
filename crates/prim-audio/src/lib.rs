//! Audio source, voice, listener, and software mixdown primitives.
//!
//! The mixer returns ordinary interleaved stereo samples. An output-device
//! backend can consume those samples without changing authored sounds or the
//! voice state model.

use prim_math::{Pose, Vec3};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub struct AudioClip {
    pub sample_rate: u32,
    pub channels: u16,
    /// Interleaved normalized floating-point samples.
    pub samples: Vec<f32>,
}

impl AudioClip {
    pub fn new(sample_rate: u32, channels: u16, samples: Vec<f32>) -> Result<Self, AudioError> {
        if sample_rate == 0 || !(1..=2).contains(&channels) {
            return Err(AudioError::InvalidFormat);
        }
        if samples.is_empty() || samples.len() % channels as usize != 0 {
            return Err(AudioError::InvalidSampleCount);
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err(AudioError::NonFiniteSample);
        }
        Ok(Self { sample_rate, channels, samples })
    }

    pub fn frame_count(&self) -> usize {
        self.samples.len() / self.channels as usize
    }

    /// Decode the common uncompressed WAV forms: PCM 8/16/24/32-bit and
    /// IEEE float32, mono or stereo. Compressed codecs remain asset decoders.
    pub fn from_wav(bytes: &[u8]) -> Result<Self, AudioError> {
        if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
            return Err(AudioError::InvalidWave);
        }
        let mut cursor = 12usize;
        let mut format = None;
        let mut data = None;
        while cursor + 8 <= bytes.len() {
            let id = &bytes[cursor..cursor + 4];
            let size = u32::from_le_bytes(bytes[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
            let start = cursor + 8;
            let end = start.checked_add(size).ok_or(AudioError::InvalidWave)?;
            if end > bytes.len() {
                return Err(AudioError::InvalidWave);
            }
            if id == b"fmt " {
                if size < 16 {
                    return Err(AudioError::InvalidWave);
                }
                format = Some((
                    u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap()),
                    u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap()),
                    u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap()),
                    u16::from_le_bytes(bytes[start + 12..start + 14].try_into().unwrap()),
                    u16::from_le_bytes(bytes[start + 14..start + 16].try_into().unwrap()),
                ));
            } else if id == b"data" {
                data = Some(&bytes[start..end]);
            }
            cursor = end + (size & 1);
        }

        let (encoding, channels, sample_rate, block_align, bits) = format.ok_or(AudioError::InvalidWave)?;
        let payload = data.ok_or(AudioError::InvalidWave)?;
        if !(1..=2).contains(&channels) || sample_rate == 0 || block_align == 0 {
            return Err(AudioError::InvalidFormat);
        }
        let bytes_per_sample = (bits / 8) as usize;
        if !matches!((encoding, bits), (1, 8 | 16 | 24 | 32) | (3, 32))
            || bytes_per_sample == 0
            || block_align as usize != bytes_per_sample * channels as usize
            || payload.len() % block_align as usize != 0
        {
            return Err(AudioError::UnsupportedWaveFormat { encoding, bits });
        }
        let mut samples = Vec::with_capacity(payload.len() / bytes_per_sample);
        for sample in payload.chunks_exact(bytes_per_sample) {
            let value = match (encoding, bits) {
                (1, 8) => (sample[0] as f32 - 128.0) / 128.0,
                (1, 16) => i16::from_le_bytes(sample.try_into().unwrap()) as f32 / 32768.0,
                (1, 24) => {
                    let value = (sample[0] as i32) | ((sample[1] as i32) << 8) | ((sample[2] as i32) << 16);
                    let signed = (value << 8) >> 8;
                    signed as f32 / 8_388_608.0
                }
                (1, 32) => i32::from_le_bytes(sample.try_into().unwrap()) as f32 / 2_147_483_648.0,
                (3, 32) => f32::from_le_bytes(sample.try_into().unwrap()),
                _ => unreachable!(),
            };
            if !value.is_finite() {
                return Err(AudioError::NonFiniteSample);
            }
            samples.push(value.clamp(-1.0, 1.0));
        }
        Self::new(sample_rate, channels, samples)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioListener {
    pub pose: Pose,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialAudio {
    pub min_distance: f32,
    pub max_distance: f32,
}

impl Default for SpatialAudio {
    fn default() -> Self {
        Self { min_distance: 2.0, max_distance: 100.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Voice {
    pub clip_id: String,
    pub position: Vec3,
    pub gain: f32,
    pub playback_rate: f32,
    pub looping: bool,
    pub spatial: Option<SpatialAudio>,
    pub cursor_frames: f64,
    pub playing: bool,
}

impl Voice {
    pub fn new(clip_id: impl Into<String>) -> Self {
        Self {
            clip_id: clip_id.into(),
            position: Vec3::ZERO,
            gain: 1.0,
            playback_rate: 1.0,
            looping: false,
            spatial: None,
            cursor_frames: 0.0,
            playing: true,
        }
    }

    pub fn restart(&mut self) {
        self.cursor_frames = 0.0;
        self.playing = true;
    }
}

/// Mix a block of output frames from active voices. Voice cursors advance in
/// their source sample rates and linearly resample into `output_rate`.
pub fn mix_stereo(
    clips: &BTreeMap<String, AudioClip>,
    voices: &mut [Voice],
    listener: AudioListener,
    output_rate: u32,
    output_frames: usize,
) -> Vec<[f32; 2]> {
    let mut output = vec![[0.0, 0.0]; output_frames];
    if output_rate == 0 {
        return output;
    }
    for voice in voices.iter_mut().filter(|voice| voice.playing) {
        let Some(clip) = clips.get(&voice.clip_id) else { continue };
        if clip.frame_count() == 0 || clip.sample_rate == 0 || !(1..=2).contains(&clip.channels) {
            voice.playing = false;
            continue;
        }
        let (gain, pan) = spatial_gain_pan(voice, listener);
        let pan_angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
        let left_gain = gain * pan_angle.cos();
        let right_gain = gain * pan_angle.sin();
        let step = clip.sample_rate as f64 / output_rate as f64 * voice.playback_rate.max(0.0) as f64;
        for frame in &mut output {
            if !voice.playing {
                break;
            }
            let frame_count = clip.frame_count();
            if voice.cursor_frames >= frame_count as f64 {
                if voice.looping {
                    voice.cursor_frames %= frame_count as f64;
                } else {
                    voice.playing = false;
                    break;
                }
            }
            let first = voice.cursor_frames.floor() as usize;
            let second = if first + 1 < frame_count { first + 1 } else if voice.looping { 0 } else { first };
            let fraction = (voice.cursor_frames - first as f64) as f32;
            let sample = |index: usize, channel: usize| -> f32 {
                let source_channel = if clip.channels == 1 { 0 } else { channel };
                clip.samples[index * clip.channels as usize + source_channel]
            };
            let left = sample(first, 0) + (sample(second, 0) - sample(first, 0)) * fraction;
            let right = if clip.channels == 1 {
                left
            } else {
                sample(first, 1) + (sample(second, 1) - sample(first, 1)) * fraction
            };
            if voice.spatial.is_some() {
                let mono = (left + right) * 0.5;
                frame[0] += mono * left_gain;
                frame[1] += mono * right_gain;
            } else {
                frame[0] += left * gain;
                frame[1] += right * gain;
            }
            voice.cursor_frames += step;
        }
    }
    for frame in &mut output {
        frame[0] = frame[0].clamp(-1.0, 1.0);
        frame[1] = frame[1].clamp(-1.0, 1.0);
    }
    output
}

fn spatial_gain_pan(voice: &Voice, listener: AudioListener) -> (f32, f32) {
    let gain = voice.gain.max(0.0);
    let Some(spatial) = voice.spatial else { return (gain, 0.0) };
    let delta = voice.position - listener.pose.position;
    let distance = delta.length();
    let min_distance = spatial.min_distance.max(0.01);
    let max_distance = spatial.max_distance.max(min_distance);
    if distance >= max_distance {
        return (0.0, 0.0);
    }
    let attenuated = gain * min_distance / min_distance.max(distance);
    let pan = if distance > 1.0e-6 {
        delta.normalize().dot(listener.pose.frame.right).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (attenuated, pan)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioError {
    InvalidFormat,
    InvalidSampleCount,
    NonFiniteSample,
    InvalidWave,
    UnsupportedWaveFormat { encoding: u16, bits: u16 },
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFormat => write!(f, "audio sample rate or channel count is invalid"),
            Self::InvalidSampleCount => write!(f, "audio clip has no complete sample frames"),
            Self::NonFiniteSample => write!(f, "audio clip contains a non-finite sample"),
            Self::InvalidWave => write!(f, "invalid or truncated WAV file"),
            Self::UnsupportedWaveFormat { encoding, bits } => write!(f, "unsupported WAV encoding {encoding} with {bits}-bit samples"),
        }
    }
}

impl std::error::Error for AudioError {}
