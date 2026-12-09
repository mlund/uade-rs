// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

// Runs the emulator off the main thread: booting a player can take seconds,
// and neither the page nor the audio thread may stall for it.
//
// A classic script, so a page that may not load workers from our origin
// (the UnExoticA userscript) can prepend wasm-bindgen's no-modules glue and
// start it from a blob. The first message, `init`, brings the wasm.

if (typeof wasm_bindgen === 'undefined') importScripts('pkg/uade_web.js');

const CHUNK_FRAMES = 4096;
// Chunks queued in the worklet: ~370 ms, enough to ride out a busy page.
const AHEAD = 4;

let archive = null;
let playback = null;
let audio = null; // MessagePort to the worklet
// Bumped on every play and stop, so stale chunks and acks are dropped.
let generation = 0;
let queued = 0;
let played = 0;
let ended = false;
let started = null;

onmessage = async ({ data }) => {
  try {
    if (data.type === 'init') {
      started = wasm_bindgen({ module_or_path: data.wasm });
      await started;
      postMessage({ type: 'ready', rate: wasm_bindgen.framesPerSecond() });
      return;
    }
    // Messages before `init` finishes wait, in order.
    await started;
    handle(data);
  } catch (error) {
    postMessage({ type: 'error', message: String(error.message ?? error), path: data.path });
  }
};

function handle(message) {
  switch (message.type) {
    case 'audio':
      audio = message.port;
      audio.onmessage = ({ data }) => acked(data);
      break;
    case 'open':
      stop();
      archive?.free();
      archive = new wasm_bindgen.WebArchive(new Uint8Array(message.bytes), message.name);
      postMessage({ type: 'opened', name: message.name, files: archive.files(), songs: triples(archive.songs()) });
      break;
    case 'play':
      play(message.path, message.subsong);
      break;
    case 'stop':
      stop();
      break;
  }
}

function triples(flat) {
  const songs = [];
  for (let i = 0; i < flat.length; i += 3) {
    songs.push({ path: flat[i], player: flat[i + 1], byName: flat[i + 2] === 'name' });
  }
  return songs;
}

function play(path, subsong) {
  stop();
  playback = archive.play(path, subsong ?? undefined);
  const [first, last, current] = playback.subsongs ?? [];
  postMessage({
    type: 'playing',
    path,
    title: playback.title,
    player: playback.player,
    format: playback.format,
    subsongs: first === undefined ? null : { first, last, current },
  });
  while (queued < AHEAD && !ended) send();
}

function stop() {
  generation += 1;
  audio?.postMessage({ type: 'flush', generation });
  playback?.free();
  playback = null;
  queued = 0;
  played = 0;
  ended = false;
}

function send() {
  const samples = new Float32Array(2 * CHUNK_FRAMES);
  const playing = playback.render(samples);
  audio.postMessage({ type: 'chunk', generation, samples, last: !playing }, [samples.buffer]);
  queued += 1;
  ended = !playing;
}

function acked({ generation: of, last }) {
  if (of !== generation || !playback) return;
  queued -= 1;
  played += CHUNK_FRAMES;
  postMessage({ type: 'position', seconds: played / wasm_bindgen.framesPerSecond() });
  if (last) {
    postMessage({ type: 'ended' });
    stop();
  } else if (!ended) {
    send();
  }
}
