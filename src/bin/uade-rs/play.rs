// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Playing through the sound card. The song renders on its own thread,
//! ahead of the card, into a short queue; the card's callback only copies,
//! so emulation hiccups never block it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use uade::{FRAMES_PER_SECOND, Song, Status, StereoFrame};

use crate::resample::{Frame, Resampler};

/// Machine frames rendered per queued block: about 23 ms.
const BLOCK_FRAMES: usize = 1024;
/// Blocks queued ahead of the card.
const QUEUED_BLOCKS: usize = 4;
/// Magnitude of `i16::MIN`, so the most negative sample maps to exactly -1.0.
const FULL_SCALE: f32 = -(i16::MIN as f32);
/// How often the main thread checks whether playback has finished.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Time for the card to play out what it holds once the queue is empty.
const DRAIN_TIME: Duration = Duration::from_millis(250);

/// Plays `song` until it ends or `seconds` have played.
pub(crate) fn play(song: Song, seconds: Option<f64>) -> Result<(), String> {
    start(song, seconds)?.wait();
    Ok(())
}

/// A song playing in the background. Dropping it stops the sound at once.
pub(crate) struct Playback {
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    /// Held to keep the card's stream open.
    _stream: cpal::Stream,
}

impl Playback {
    /// Whether the song has ended, its time is up, or the card failed.
    pub(crate) fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }

    /// Returns once the song has finished and the card has played it out.
    pub(crate) fn wait(self) {
        while !self.is_finished() {
            std::thread::sleep(POLL_INTERVAL);
        }
        std::thread::sleep(DRAIN_TIME);
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        // The renderer may be mid-block, not waiting on the queue.
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts `song` playing, for at most `seconds`.
pub(crate) fn start(song: Song, seconds: Option<f64>) -> Result<Playback, String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or("no audio output device")?;
    let supported = device
        .default_output_config()
        .map_err(|error| format!("audio device: {error}"))?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let (blocks, queue) = sync_channel(QUEUED_BLOCKS);
    let rate = f64::from(config.sample_rate);
    let limit = seconds.map(|seconds| (seconds * FRAMES_PER_SECOND) as usize);
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    std::thread::spawn(move || produce(song, limit, rate, &blocks, &stopped));

    let finished = Arc::new(AtomicBool::new(false));
    let stream = match format {
        SampleFormat::F32 => open::<f32>(&device, &config, queue, Arc::clone(&finished)),
        SampleFormat::I16 => open::<i16>(&device, &config, queue, Arc::clone(&finished)),
        SampleFormat::U16 => open::<u16>(&device, &config, queue, Arc::clone(&finished)),
        // The queue is dropped with it, so the renderer stops too.
        other => Err(format!("unsupported sample format {other}")),
    }?;
    stream
        .play()
        .map_err(|error| format!("audio stream: {error}"))?;
    Ok(Playback {
        stop,
        finished,
        _stream: stream,
    })
}

/// Renders, resamples and queues blocks until the song ends, the limit is
/// reached or the card is gone.
fn produce(
    mut song: Song,
    limit: Option<usize>,
    rate: f64,
    blocks: &std::sync::mpsc::SyncSender<Vec<Frame>>,
    stop: &AtomicBool,
) {
    let mut resampler = Resampler::new(FRAMES_PER_SECOND, rate);
    let mut rendered = vec![StereoFrame::default(); BLOCK_FRAMES];
    let mut input: Vec<Frame> = Vec::with_capacity(BLOCK_FRAMES);
    let mut played = 0;
    while !stop.load(Ordering::Relaxed) {
        let length = limit.map_or(BLOCK_FRAMES, |limit| BLOCK_FRAMES.min(limit - played));
        let Some(frames) = rendered
            .get_mut(..length)
            .filter(|frames| !frames.is_empty())
        else {
            return;
        };
        let result = song.render(frames);
        played += length;
        input.clear();
        input.extend(
            frames
                .iter()
                .take(result.played)
                .map(|frame| [frame.left, frame.right].map(|side| f32::from(side) / FULL_SCALE)),
        );
        let mut block = Vec::with_capacity(input.len() * 2);
        resampler.push(&input, &mut block);
        if blocks.send(block).is_err() || matches!(result.status, Status::Ended(_)) {
            return;
        }
    }
}

/// An output stream fed from `queue`; sets `finished` once the queue is
/// drained and closed, or the stream fails (the callback may then never
/// run again).
fn open<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &StreamConfig,
    queue: Receiver<Vec<Frame>>,
    finished: Arc<AtomicBool>,
) -> Result<cpal::Stream, String> {
    let channels = usize::from(config.channels);
    let mut current = Vec::new().into_iter();
    let failed = Arc::clone(&finished);
    let fill = move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
        for slot in data.chunks_mut(channels) {
            let next = current.next().or_else(|| match queue.try_recv() {
                Ok(block) => {
                    current = block.into_iter();
                    current.next()
                }
                Err(TryRecvError::Disconnected) => {
                    finished.store(true, Ordering::Relaxed);
                    None
                }
                Err(TryRecvError::Empty) => None,
            });
            let [left, right] = next.unwrap_or([0.0; 2]);
            for (channel, sample) in slot.iter_mut().enumerate() {
                let level = match (channels, channel) {
                    (1, _) => (left + right) / 2.0,
                    (_, 0) => left,
                    (_, 1) => right,
                    _ => 0.0,
                };
                *sample = T::from_sample(level);
            }
        }
    };
    device
        .build_output_stream(
            *config,
            fill,
            move |error| {
                eprintln!("audio: {error}");
                failed.store(true, Ordering::Relaxed);
            },
            None,
        )
        .map_err(|error| format!("audio stream: {error}"))
}
