// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

//! Playing through the sound card. The song renders on its own thread,
//! ahead of the card, into a short queue; the card's callback only copies,
//! so emulation hiccups never block it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use uade::{FRAMES_PER_SECOND, Song, Status, StereoFrame};

use crate::jukebox::{Finish, Finishes};
use crate::resample::{Frame, Resampler};

/// Machine frames rendered per queued block: about 23 ms.
const BLOCK_FRAMES: usize = 1024;
/// Blocks queued ahead of the card.
const QUEUED_BLOCKS: usize = 4;
/// Magnitude of `i16::MIN`, so the most negative sample maps to exactly -1.0.
const FULL_SCALE: f32 = -(i16::MIN as f32);
/// A song playing in the background. Dropping it stops the sound at once.
pub(crate) struct Playback {
    stop: Arc<AtomicBool>,
    outcome: Arc<Outcome>,
    /// When the queue was first seen empty, to time the card's play-out.
    drained: OnceLock<Instant>,
    /// Held to keep the card's stream open.
    _stream: cpal::Stream,
}

/// Time for the card to play out what it holds once the queue is empty.
const DRAIN_TIME: Duration = Duration::from_millis(250);

impl Finishes for Playback {
    fn finish(&self) -> Option<Finish> {
        if let Some(error) = self.outcome.failure.get() {
            return Some(Finish::Failed(error.clone()));
        }
        if !self.outcome.drained.load(Ordering::Relaxed) {
            return None;
        }
        let drained = self.drained.get_or_init(Instant::now);
        (drained.elapsed() >= DRAIN_TIME).then_some(Finish::Ended)
    }
}

/// What the card's callbacks report, read from the main thread.
#[derive(Default)]
struct Outcome {
    /// The queue ran dry after the renderer stopped.
    drained: AtomicBool,
    /// The stream failed; this wins over `drained`.
    failure: OnceLock<String>,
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

    let outcome = Arc::new(Outcome::default());
    let stream = match format {
        SampleFormat::F32 => open::<f32>(&device, &config, queue, Arc::clone(&outcome)),
        SampleFormat::I16 => open::<i16>(&device, &config, queue, Arc::clone(&outcome)),
        SampleFormat::U16 => open::<u16>(&device, &config, queue, Arc::clone(&outcome)),
        // The queue is dropped with it, so the renderer stops too.
        other => Err(format!("unsupported sample format {other}")),
    }?;
    stream
        .play()
        .map_err(|error| format!("audio stream: {error}"))?;
    Ok(Playback {
        stop,
        outcome,
        drained: OnceLock::new(),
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

/// An output stream fed from `queue`; reports to `outcome` once the queue
/// is drained and closed, or the stream fails (the callback may then never
/// run again).
fn open<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &StreamConfig,
    queue: Receiver<Vec<Frame>>,
    outcome: Arc<Outcome>,
) -> Result<cpal::Stream, String> {
    let channels = usize::from(config.channels);
    let mut current = Vec::new().into_iter();
    let failed = Arc::clone(&outcome);
    let fill = move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
        for slot in data.chunks_mut(channels) {
            let next = current.next().or_else(|| match queue.try_recv() {
                Ok(block) => {
                    current = block.into_iter();
                    current.next()
                }
                Err(TryRecvError::Disconnected) => {
                    outcome.drained.store(true, Ordering::Relaxed);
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
            // Kept for the status line: printing would land on the browser.
            move |error| {
                let _ = failed.failure.set(format!("audio: {error}"));
            },
            None,
        )
        .map_err(|error| format!("audio stream: {error}"))
}
