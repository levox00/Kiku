//! Output only. Neither Discord nor the microphone worker receives this audio.
use super::bridge;
use base64::{Engine, engine::general_purpose::STANDARD};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(super) struct Sample {
    pub id: String,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl Drop for Sample {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Sample {
    pub fn start(provider: String, id: String) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let voice = id.clone();
        let worker = thread::spawn(move || {
            let response = bridge::save_voice(&serde_json::json!({
                "action":"voice-preview", "id":provider, "voice":voice
            }))
            .map_err(|_| "Sample unavailable. Refresh voices and try again.")?;
            if cancelled.load(Ordering::Acquire) {
                return Ok(());
            }
            let bytes = STANDARD
                .decode(response["pcm"].as_str().unwrap_or_default())
                .map_err(|_| "Invalid preview audio.")?;
            if bytes.len() < 2 || bytes.len() > 384000 || bytes.len() % 2 != 0 {
                return Err("Invalid preview audio.".into());
            }
            let samples = bytes
                .chunks_exact(2)
                .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.)
                .collect::<Vec<_>>();
            let error = "Could not play the sample. Check your default output device.";
            let device = cpal::default_host().default_output_device().ok_or(error)?;
            let config = device.default_output_config().map_err(|_| error)?;
            let output: fn(
                &cpal::Device,
                &cpal::StreamConfig,
                Vec<f32>,
                Arc<AtomicBool>,
            ) -> Result<(), ()> = match config.sample_format() {
                SampleFormat::F32 => play::<f32>,
                SampleFormat::I16 => play::<i16>,
                SampleFormat::I32 => play::<i32>,
                SampleFormat::U16 => play::<u16>,
                _ => return Err(error.into()),
            };
            output(&device, &config.config(), samples, cancelled).map_err(|_| error.to_owned())
        });
        Self {
            id,
            stop,
            worker: Some(worker),
        }
    }
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(|job| job.is_finished())
    }
    pub fn finish(mut self) -> Result<(), String> {
        self.worker
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err("Sample playback failed.".into()))
    }
}

fn play<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    pcm: Vec<f32>,
    stop: Arc<AtomicBool>,
) -> Result<(), ()> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let fail = tx.clone();
    let channels = config.channels as usize;
    let step = 24000.0 / config.sample_rate as f64;
    let mut time = 0f64;
    let cancelled = stop.clone();
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                for frame in data.chunks_exact_mut(channels) {
                    let i = time as usize;
                    let value = if cancelled.load(Ordering::Acquire) || i >= pcm.len() {
                        0.
                    } else {
                        let next = pcm.get(i + 1).copied().unwrap_or_default();
                        pcm[i] + (next - pcm[i]) * time.fract() as f32
                    };
                    frame.fill(T::from_sample(value));
                    time += step;
                }
                if time >= pcm.len() as f64 {
                    let _ = tx.try_send(Ok(()));
                }
            },
            move |_| {
                let _ = fail.try_send(Err(()));
            },
            None,
        )
        .map_err(|_| ())?;
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    stream.play().map_err(|_| ())?;
    let start = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if let Ok(result) = rx.recv_timeout(Duration::from_millis(20)) {
            thread::sleep(Duration::from_millis(80));
            return result;
        }
        if start.elapsed() > Duration::from_secs(10) {
            return Err(());
        }
    }
    Ok(())
}
