//! Windows audio endpoint for a one-person call. The same executable runs as
//! a piped worker. Only the worker opens streams, never the device picker.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, SyncSender};

const RATE: u32 = 24000;
const SAMPLES: usize = 480;
type Block = [u8; SAMPLES * 2];

pub fn inputs() -> Vec<(String, String)> {
    devices(true)
}
pub fn outputs() -> Vec<(String, String)> {
    devices(false)
}

fn devices(input: bool) -> Vec<(String, String)> {
    let host = cpal::default_host();
    let mut list = Vec::new();
    if let Some(device) = if input {
        host.default_input_device()
    } else {
        host.default_output_device()
    } {
        let name = label(&device);
        list.push(("default".into(), format!("System default · {name}")));
    }
    if let Ok(devices) = if input {
        host.input_devices()
    } else {
        host.output_devices()
    } {
        for device in devices {
            if let Ok(id) = device.id() {
                list.push((id.to_string(), label(&device)));
            }
        }
    }
    list
}

fn label(d: &Device) -> String {
    d.description()
        .map(|v| v.name().to_owned())
        .unwrap_or_else(|_| "Audio device".into())
}

enum Packet {
    Mic(Block),
    Pull,
}

// Keep the audio callbacks independent of pipe latency. The output hardware
// clocks playback, so input and output devices may have different sample rates.
struct Capture {
    phase: u32,
    block: Block,
    pos: usize,
    sum: f32,
    count: u32,
}

impl Capture {
    fn new() -> Self {
        Self {
            phase: 0,
            block: [0; 960],
            pos: 0,
            sum: 0.,
            count: 0,
        }
    }
    fn push(&mut self, value: f32, rate: u32, mut emit: impl FnMut(Block)) {
        self.sum += value;
        self.count += 1;
        self.phase += RATE;
        while self.phase >= rate {
            self.phase -= rate;
            let sample = if self.count > 0 {
                self.sum / self.count as f32
            } else {
                value
            };
            let bytes = i16::from_sample(sample.clamp(-1., 1.)).to_le_bytes();
            self.block[self.pos..self.pos + 2].copy_from_slice(&bytes);
            self.pos += 2;
            if self.pos == self.block.len() {
                emit(self.block);
                self.pos = 0;
            }
            self.sum = 0.;
            self.count = 0;
        }
    }
}

fn failed(_: cpal::StreamError) {
    std::process::exit(4);
}

fn input<T: SizedSample>(
    d: &Device,
    c: &StreamConfig,
    tx: SyncSender<Packet>,
) -> Result<Stream, cpal::BuildStreamError>
where
    f32: FromSample<T>,
{
    let channels = c.channels as usize;
    let rate = c.sample_rate;
    let mut capture = Capture::new();
    d.build_input_stream(
        c,
        move |data: &[T], _| {
            for frame in data.chunks_exact(channels) {
                let value =
                    frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32;
                capture.push(value, rate, |b| {
                    let _ = tx.try_send(Packet::Mic(b));
                });
            }
        },
        failed,
        None,
    )
}

fn output<T: SizedSample + FromSample<f32>>(
    d: &Device,
    c: &StreamConfig,
    tx: SyncSender<Packet>,
    rx: Receiver<Block>,
) -> Result<Stream, cpal::BuildStreamError> {
    let channels = c.channels as usize;
    let rate = c.sample_rate;
    let mut phase = 0;
    let mut block = [0; 960];
    let mut pos = block.len();
    let (mut last, mut next) = (0f32, 0f32);
    let mut requests = 3;
    d.build_output_stream(
        c,
        move |data: &mut [T], _| {
            for frame in data.chunks_exact_mut(channels) {
                while requests > 0 && tx.try_send(Packet::Pull).is_ok() {
                    requests -= 1;
                }
                let value = last + (next - last) * (phase as f32 / rate as f32);
                frame.fill(T::from_sample(value));
                phase += RATE;
                while phase >= rate {
                    phase -= rate;
                    if pos == block.len()
                        && let Ok(b) = rx.try_recv()
                    {
                        block = b;
                        pos = 0;
                        requests += 1;
                    }
                    last = next;
                    next = if pos < block.len() {
                        let v = i16::from_le_bytes([block[pos], block[pos + 1]]);
                        pos += 2;
                        f32::from_sample(v)
                    } else {
                        0.
                    };
                }
            }
        },
        failed,
        None,
    )
}

fn run(id: &str, out: &str) -> Result<(), Box<dyn std::error::Error>> {
    let host = cpal::default_host();
    let mic = if id == "default" {
        host.default_input_device()
    } else {
        host.input_devices()?
            .find(|d| d.id().is_ok_and(|v| v.to_string() == id))
    }
    .ok_or("input")?;
    let sink = if out == "default" {
        host.default_output_device()
    } else {
        host.output_devices()?
            .find(|d| d.id().is_ok_and(|v| v.to_string() == out))
    }
    .ok_or("output")?;
    let ic = mic.default_input_config()?;
    let oc = sink.default_output_config()?;
    let (tx, rx) = mpsc::sync_channel(16);
    let (audio_tx, audio_rx) = mpsc::sync_channel(4);
    macro_rules! stream {
        ($f:ident,$d:expr,$c:ident,$($arg:expr),+) => {
            match $c.sample_format() {
                SampleFormat::F32=>$f::<f32>($d,&$c.config(),$($arg),+),
                SampleFormat::I16=>$f::<i16>($d,&$c.config(),$($arg),+),
                SampleFormat::I32=>$f::<i32>($d,&$c.config(),$($arg),+),
                SampleFormat::U16=>$f::<u16>($d,&$c.config(),$($arg),+),
                _=>return Err("format".into()),
            }?
        }
    }
    let speaker = stream!(output, &sink, oc, tx.clone(), audio_rx);
    let microphone = stream!(input, &mic, ic, tx);
    std::thread::spawn(move || {
        let mut reader = std::io::stdin().lock();
        let mut block = [0; 960];
        while reader.read_exact(&mut block).is_ok() {
            if audio_tx.send(block).is_err() {
                break;
            }
        }
        // EOF also handles an unexpected host exit.
        std::process::exit(0);
    });
    let mut writer = std::io::stdout().lock();
    speaker.play()?;
    microphone.play()?;
    writer.write_all(&[0])?;
    writer.flush()?;
    for packet in rx {
        match packet {
            Packet::Mic(block) => {
                writer.write_all(&[1])?;
                writer.write_all(&block)?;
            }
            Packet::Pull => writer.write_all(&[2])?,
        }
        writer.flush()?;
    }
    Ok(())
}

pub fn worker(id: &str, out: &str) {
    // A shell invocation without the host's input pipe must not open the mic.
    let mut start = [0; 4];
    if std::io::stdin().read_exact(&mut start).is_err() || &start != b"KIKU" {
        std::process::exit(2);
    }
    if run(id, out).is_err() {
        std::process::exit(3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_input_produces_exact_twenty_ms_blocks_at_common_device_rates() {
        for rate in [16000, 24000, 44100, 48000, 96000] {
            let mut capture = Capture::new();
            let mut blocks = 0;
            for _ in 0..rate {
                capture.push(0.5, rate, |b| {
                    assert_eq!(i16::from_le_bytes([b[0], b[1]]), 16384);
                    blocks += 1;
                });
            }
            assert_eq!(blocks, 50);
        }
    }
}
