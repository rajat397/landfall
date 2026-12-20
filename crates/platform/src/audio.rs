//! Microphone input through cpal (ALSA on this host).
//!
//! The callback converts the device's samples to 16-bit PCM and sends chunks
//! over a channel; `next_chunk` is the blocking pull side. Nothing is stored:
//! chunks live only as long as the consumer keeps them.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use landfall_io::{AudioChunk, AudioIn, IoError, IoResult};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct CpalAudioIn {
    chunks: Receiver<AudioChunk>,
    _stream: cpal::Stream,
}

impl CpalAudioIn {
    pub fn open() -> IoResult<Self> {
        let host = cpal::default_host();
        let device = host.default_input_device().ok_or(IoError::Unavailable)?;
        let supported = device.default_input_config().map_err(other)?;
        let sample_rate = supported.sample_rate().0;
        let channels = supported.channels().min(u16::from(u8::MAX)) as u8;
        let config: cpal::StreamConfig = supported.clone().into();
        let (tx, chunks) = std::sync::mpsc::channel::<AudioChunk>();
        let seq = Arc::new(AtomicU64::new(0));
        let err_fn = |err: cpal::StreamError| eprintln!("microphone error: {err}");

        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => {
                let tx = tx.clone();
                let seq = Arc::clone(&seq);
                device.build_input_stream(
                    &config,
                    move |data: &[f32], _| {
                        let samples: Vec<i16> = data
                            .iter()
                            .map(|s| (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
                            .collect();
                        let _ = tx.send(AudioChunk {
                            seq: seq.fetch_add(1, Ordering::Relaxed),
                            sample_rate,
                            channels,
                            ts_ms: now_ms(),
                            samples,
                        });
                    },
                    err_fn,
                    None,
                )
            }
            cpal::SampleFormat::I16 => {
                let tx = tx.clone();
                let seq = Arc::clone(&seq);
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        let _ = tx.send(AudioChunk {
                            seq: seq.fetch_add(1, Ordering::Relaxed),
                            sample_rate,
                            channels,
                            ts_ms: now_ms(),
                            samples: data.to_vec(),
                        });
                    },
                    err_fn,
                    None,
                )
            }
            other => return Err(IoError::Other(format!("unsupported sample format {other:?}"))),
        }
        .map_err(other)?;
        stream.play().map_err(other)?;
        Ok(Self { chunks, _stream: stream })
    }
}

impl AudioIn for CpalAudioIn {
    fn next_chunk(&mut self) -> IoResult<Option<AudioChunk>> {
        self.chunks
            .recv_timeout(std::time::Duration::from_secs(2))
            .map(Some)
            .map_err(|_| IoError::Closed)
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn other(err: impl std::fmt::Debug) -> IoError {
    IoError::Other(format!("{err:?}"))
}
