// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

// The page: pick an archive or module, list what plays, drive the worker.

const worker = new Worker('worker.js');
worker.postMessage({ type: 'init', wasm: new URL('pkg/uade_web_bg.wasm', location.href).href });
const $ = (id) => document.getElementById(id);

let rate = null;
let context = null;
let songs = [];
let files = [];
let current = null; // { path, subsongs }

worker.onmessage = ({ data }) => {
  switch (data.type) {
    case 'ready':
      rate = data.rate;
      status('Ready. Open an .lha archive or a module.');
      openFromQuery();
      break;
    case 'opened':
      songs = data.songs;
      files = data.files;
      current = null;
      render();
      status(`${songs.length} of ${files.length} files play.`);
      break;
    case 'playing':
      current = { path: data.path, subsongs: data.subsongs };
      $('title').textContent = data.title || data.path.split('/').pop();
      $('meta').textContent = [data.format, data.player].filter(Boolean).join(' · ');
      status('');
      render();
      break;
    case 'position':
      $('time').textContent = clock(data.seconds);
      break;
    case 'ended':
      current = null;
      render();
      status('Song ended.');
      break;
    case 'error':
      if (data.path) markFailed(data.path, data.message);
      status(data.message, true);
      break;
  }
};

// The context must be made in a click, at the song's own rate, so the
// browser does any resampling.
async function audio() {
  if (context) return context.resume();
  context = new AudioContext({ sampleRate: rate });
  await context.audioWorklet.addModule('worklet.js');
  const node = new AudioWorkletNode(context, 'chunk-player', { outputChannelCount: [2] });
  node.connect(context.destination);
  const { port1, port2 } = new MessageChannel();
  node.port.postMessage({ port: port1 }, [port1]);
  worker.postMessage({ type: 'audio', port: port2 }, [port2]);
}

async function play(path, subsong = null) {
  try {
    await audio();
  } catch (error) {
    status(`No audio at ${rate} Hz: ${error.message}`, true);
    return;
  }
  status(`Starting ${path}…`);
  worker.postMessage({ type: 'play', path, subsong });
}

function open(bytes, name) {
  status(`Opening ${name}…`);
  worker.postMessage({ type: 'open', bytes, name }, [bytes]);
}

async function openUrl(url) {
  status(`Fetching ${url}…`);
  try {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`${response.status} ${response.statusText}`);
    open(await response.arrayBuffer(), new URL(url, location.href).pathname.split('/').pop());
  } catch (error) {
    status(`Could not fetch ${url}: ${error.message}`, true);
  }
}

function openFromQuery() {
  const url = new URLSearchParams(location.search).get('url');
  if (url) {
    $('url').value = url;
    openUrl(url);
  }
}

function render() {
  const list = $('songs');
  list.replaceChildren();
  const playable = new Map(songs.map((song) => [song.path, song]));
  const shown = $('all').checked ? files : songs.map((song) => song.path);
  for (const path of shown) {
    const song = playable.get(path);
    const row = document.createElement('li');
    row.dataset.path = path;
    const button = document.createElement('button');
    const playing = current?.path === path;
    button.textContent = playing ? '■' : '▶';
    button.disabled = !song;
    button.title = song ? (playing ? 'Stop' : 'Play') : 'No player takes this file';
    button.onclick = () => (playing ? stop() : play(path));
    const name = document.createElement('span');
    name.className = 'name';
    name.textContent = path;
    const player = document.createElement('span');
    player.className = 'player';
    player.textContent = song ? song.player + (song.byName ? ' (by name)' : '') : '';
    row.append(button, name, player);
    row.classList.toggle('playing', playing);
    row.classList.toggle('other', !song);
    list.append(row);
  }
  const subsongs = current?.subsongs;
  $('now').hidden = !current;
  $('prev').disabled = !subsongs || subsongs.current <= subsongs.first;
  $('next').disabled = !subsongs || subsongs.current >= subsongs.last;
  $('subsong').textContent = subsongs ? `subsong ${subsongs.current} of ${subsongs.first}–${subsongs.last}` : '';
}

function stop() {
  worker.postMessage({ type: 'stop' });
  current = null;
  render();
  status('Stopped.');
}

function step(by) {
  const { path, subsongs } = current;
  play(path, subsongs.current + by);
}

function markFailed(path, message) {
  const row = [...$('songs').children].find((li) => li.dataset.path === path);
  if (row) {
    row.classList.add('failed');
    row.title = message;
  }
}

function status(text, error = false) {
  $('status').textContent = text;
  $('status').classList.toggle('error', error);
}

function clock(seconds) {
  const s = Math.floor(seconds);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

async function openFile(file) {
  if (file) open(await file.arrayBuffer(), file.name);
}

$('file').onchange = (event) => openFile(event.target.files[0]);
$('fetch').onsubmit = (event) => {
  event.preventDefault();
  openUrl($('url').value.trim());
};
$('all').onchange = render;
$('stop').onclick = stop;
$('prev').onclick = () => step(-1);
$('next').onclick = () => step(1);
document.body.ondragover = (event) => event.preventDefault();
document.body.ondrop = (event) => {
  event.preventDefault();
  openFile(event.dataTransfer.files[0]);
};
