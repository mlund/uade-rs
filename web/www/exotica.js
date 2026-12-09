// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

// Play buttons for ExoticA's UnExoticA wiki pages. Load it on a wiki page,
// e.g. from MediaWiki:Common.js:
//
//   if (document.querySelector('table.filetable')) {
//     mw.loader.load('https://mlund.github.io/uade-rs/exotica.js');
//   }
//
// It adds ▶ to the files of every archive table; the first click loads the
// player (from beside this script) and the archive. Browsers start workers
// and worklets only from the page's own origin, so they run from blobs.
//
// The download server must allow this: a CORS header for the wiki, with
// credentials, and the visitor's browser check passing for downloads.

(() => {
  'use strict';

  // Loaded twice (a gadget and a test, say): set up once.
  if (document.documentElement.dataset.uadePlayer) return;
  document.documentElement.dataset.uadePlayer = 'on';

  // The player's files lie beside this script (web/www).
  const ASSETS = new URL('.', document.currentScript?.src ?? location.href).href;
  // Where files.exotica.org.uk's download links redirect.
  const DOWNLOADS = 'https://malus.exotica.org.uk/pub/';
  // uade::FRAMES_PER_SECOND. Needed before the wasm loads: the audio
  // context must be made in the click itself. Checked against the worker.
  const RATE = 3546895 / 80;

  const tables = [...document.querySelectorAll('table.filetable')]
    .map(archiveTable)
    .filter(Boolean);
  if (tables.length === 0) return;

  const cache = new Map(); // archive URL → bytes
  const waiting = []; // { type, resolve, reject }
  let context = null;
  let engine = null; // Promise<Worker>, while starting
  let worker = null; // once started
  let opened = null; // URL of the archive the worker holds
  let current = null; // { table, entry, subsongs }

  addStyle();
  const bar = playerBar();

  // --- The page ---------------------------------------------------------

  // The table's archive and each file's path in it. The tree is drawn with
  // one image per level, so a row's image count is its depth.
  function archiveTable(table) {
    const link = archiveLink(table);
    if (!link) return null;
    const url = downloadUrl(link.href);
    const folders = [];
    const entries = [];
    for (const row of table.rows) {
      const cell = row.cells[0];
      if (!cell || cell.tagName !== 'TD') continue;
      const depth = cell.querySelectorAll('img').length;
      const name = ownText(cell);
      if (row.classList.contains('dir')) {
        folders.length = depth;
        folders.push(name);
        continue;
      }
      const entry = { row, path: [...folders.slice(0, depth), name].join('/'), song: undefined };
      entry.button = document.createElement('button');
      entry.button.className = 'uade-play';
      entry.button.textContent = '▶';
      entry.button.title = 'Play';
      entry.button.onclick = (event) => {
        event.preventDefault();
        click(table.info, entry);
      };
      cell.prepend(entry.button);
      entries.push(entry);
    }
    table.info = { url, name: archiveName(url), entries, songs: null };
    return table.info;
  }

  // The cell's own text: not the tree images' links, nor our button.
  function ownText(cell) {
    return [...cell.childNodes]
      .filter((node) => node.nodeType === Node.TEXT_NODE)
      .map((node) => node.textContent)
      .join('')
      .replace(/ /g, ' ')
      .trim();
  }

  function archiveLink(table) {
    for (let el = table.previousElementSibling; el && !el.matches('h2, h3'); el = el.previousElementSibling) {
      const link = el.querySelector('a[href*="files.exotica.org.uk/?file="]');
      if (link) return link;
    }
    return null;
  }

  function archiveName(url) {
    return decodeURIComponent(new URL(url).pathname.split('/').pop());
  }

  // The link names the file in a query; the redirect's target is fetched
  // directly, so only one host needs CORS.
  function downloadUrl(href) {
    const file = new URL(href).searchParams.get('file') ?? '';
    return new URL(file.split('/').map(encodeURIComponent).join('/'), DOWNLOADS).href;
  }

  // --- Clicks -----------------------------------------------------------

  function click(table, entry) {
    if (current?.entry === entry) {
      stop();
      return;
    }
    // Browsers allow audio only from a click, so the context is made now,
    // before anything is awaited.
    context ??= new AudioContext({ sampleRate: RATE });
    context.resume();
    play(table, entry).catch((error) => show(error.message ?? String(error), true));
  }

  async function play(table, entry, subsong = null) {
    show(engine ? 'Opening…' : 'Loading the player…');
    worker ??= await (engine ??= start().catch((error) => {
      engine = null;
      throw error;
    }));
    await open(table);
    if (!entry.song) {
      show(`No player takes ${entry.path}`, true);
      return;
    }
    show(`Starting ${entry.path.split('/').pop()}…`);
    const playing = expect('playing');
    worker.postMessage({ type: 'play', path: entry.song, subsong });
    try {
      const info = await playing;
      current = { table, entry, subsongs: info.subsongs };
      nowPlaying(info);
    } catch (error) {
      entry.row.classList.add('uade-failed');
      entry.row.title = error.message;
      throw error;
    }
  }

  async function open(table) {
    if (opened === table.url) return;
    let bytes = cache.get(table.url);
    if (!bytes) {
      show(`Downloading ${table.name}…`);
      bytes = await download(table.url);
      checkArchive(bytes);
      cache.set(table.url, bytes);
    }
    stop();
    const done = expect('opened');
    worker.postMessage({ type: 'open', bytes: bytes.slice(0), name: table.name });
    const { songs } = await done;
    opened = table.url;
    if (!table.songs) markSongs(table, songs.map((song) => song.path));
  }

  // UnExoticA serves only LHA archives. Anything else is most likely the
  // download host's browser check, served in the archive's place.
  function checkArchive(bytes) {
    const head = new Uint8Array(bytes, 0, Math.min(bytes.byteLength, 512));
    const method = String.fromCharCode(...head.subarray(2, 7));
    if (/^-l[hz].-$/.test(method)) return;
    const text = new TextDecoder().decode(head);
    console.warn('uade-rs: the download is not an LHA archive:', text);
    throw new Error(
      /verifying/i.test(text)
        ? 'ExoticA answered with its browser check, not the archive.'
        : `The download is not an LHA archive (${bytes.byteLength} bytes).`,
    );
  }

  // Which rows play, by the archive's own paths. The wiki's names normally
  // match exactly; a unique name anywhere in the archive is the fallback.
  function markSongs(table, songs) {
    table.songs = songs;
    for (const entry of table.entries) {
      entry.song = matchSong(entry.path, songs);
      if (!entry.song) {
        entry.button.remove();
        entry.row.title = 'No player takes this file';
      }
    }
  }

  function matchSong(path, songs) {
    const lower = path.toLowerCase();
    const exact = songs.find((song) => song.toLowerCase() === lower);
    if (exact) return exact;
    const name = '/' + lower.split('/').pop();
    const ends = songs.filter((song) => ('/' + song.toLowerCase()).endsWith(name));
    return ends.length === 1 ? ends[0] : undefined;
  }

  function stop() {
    worker?.postMessage({ type: 'stop' });
    current = null;
    nowPlaying(null);
  }

  function step(by) {
    const { table, entry, subsongs } = current;
    play(table, entry, subsongs.current + by).catch((error) => show(error.message, true));
  }

  // After a song, the next one in its table.
  function next() {
    const { table, entry } = current;
    const later = table.entries.slice(table.entries.indexOf(entry) + 1).find((e) => e.song);
    current = null;
    if (later) {
      play(table, later).catch((error) => show(error.message, true));
    } else {
      nowPlaying(null);
    }
  }

  // --- The engine -------------------------------------------------------

  async function start() {
    const asset = async (path) => {
      const response = await fetch(ASSETS + path);
      if (!response.ok) throw new Error(`${ASSETS + path}: ${response.status}`);
      return response;
    };
    const [glue, workerSource, workletSource, wasm] = await Promise.all([
      asset('pkg/uade_web.js').then((r) => r.text()),
      asset('worker.js').then((r) => r.text()),
      asset('worklet.js').then((r) => r.text()),
      asset('pkg/uade_web_bg.wasm').then((r) => r.arrayBuffer()),
    ]);
    const started = new Worker(blob(glue + '\n' + workerSource));
    started.onmessage = ({ data }) => receive(data);
    const ready = expect('ready');
    started.postMessage({ type: 'init', wasm }, [wasm]);
    const { rate } = await ready;
    if (Math.abs(rate - context.sampleRate) > 0.01) {
      console.warn(`uade-rs: audio runs at ${context.sampleRate} Hz, songs at ${rate} Hz`);
    }
    await context.audioWorklet.addModule(blob(workletSource));
    const node = new AudioWorkletNode(context, 'chunk-player', { outputChannelCount: [2] });
    node.connect(context.destination);
    const { port1, port2 } = new MessageChannel();
    node.port.postMessage({ port: port1 }, [port1]);
    started.postMessage({ type: 'audio', port: port2 }, [port2]);
    return started;
  }

  function receive(data) {
    switch (data.type) {
      case 'position':
        bar.time.textContent = clock(data.seconds);
        return;
      case 'ended':
        if (current) next();
        return;
    }
    const index = waiting.findIndex((w) => w.type === data.type || data.type === 'error');
    if (index < 0) return;
    const [w] = waiting.splice(index, 1);
    if (data.type === 'error') w.reject(new Error(data.message));
    else w.resolve(data);
  }

  // The worker's next message of `type`; its next error rejects instead.
  function expect(type) {
    return new Promise((resolve, reject) => waiting.push({ type, resolve, reject }));
  }

  function blob(source) {
    return URL.createObjectURL(new Blob([source], { type: 'text/javascript' }));
  }

  // With the visitor's cookies: the download server's browser check
  // knows them by one.
  async function download(url) {
    let response;
    try {
      response = await fetch(url, { credentials: 'include' });
    } catch {
      // A CORS refusal is a network error, with no more said.
      throw new Error("ExoticA's download server does not let this page fetch archives.");
    }
    if (!response.ok) throw new Error(`${archiveName(url)}: ${response.status} ${response.statusText}`);
    return response.arrayBuffer();
  }

  // --- The player bar ---------------------------------------------------

  function playerBar() {
    const root = document.createElement('div');
    root.id = 'uade-bar';
    root.hidden = true;
    const part = (tag, className, text = '') => {
      const el = document.createElement(tag);
      el.className = className;
      el.textContent = text;
      root.append(el);
      return el;
    };
    const parts = {
      root,
      title: part('span', 'uade-title'),
      meta: part('span', 'uade-meta'),
      stop: part('button', 'uade-stop', '■'),
      prev: part('button', 'uade-prev', '◀'),
      sub: part('span', 'uade-sub'),
      next: part('button', 'uade-next', '▶'),
      time: part('span', 'uade-time', '0:00'),
    };
    parts.stop.title = 'Stop';
    parts.prev.title = 'Previous subsong';
    parts.next.title = 'Next subsong';
    parts.stop.onclick = stop;
    parts.prev.onclick = () => step(-1);
    parts.next.onclick = () => step(1);
    document.body.append(root);
    return parts;
  }

  function nowPlaying(info) {
    for (const table of tables) {
      for (const entry of table.entries) {
        const playing = current?.entry === entry;
        entry.row.classList.toggle('uade-playing', playing);
        entry.button.textContent = playing ? '■' : '▶';
        entry.button.title = playing ? 'Stop' : 'Play';
      }
    }
    if (!info) {
      bar.root.hidden = true;
      return;
    }
    bar.root.hidden = false;
    bar.root.classList.remove('uade-error');
    bar.title.textContent = info.title || current.entry.path.split('/').pop();
    bar.meta.textContent = [info.format, info.player].filter(Boolean).join(' · ');
    bar.time.textContent = '0:00';
    const s = info.subsongs;
    const several = s && s.last > s.first;
    for (const el of [bar.prev, bar.sub, bar.next]) el.hidden = !several;
    if (several) {
      bar.sub.textContent = `${s.current}/${s.last}`;
      bar.prev.disabled = s.current <= s.first;
      bar.next.disabled = s.current >= s.last;
    }
  }

  function show(text, error = false) {
    bar.root.hidden = false;
    bar.root.classList.toggle('uade-error', error);
    bar.title.textContent = text;
    bar.meta.textContent = '';
    for (const el of [bar.prev, bar.sub, bar.next]) el.hidden = true;
  }

  function clock(seconds) {
    const s = Math.floor(seconds);
    return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
  }

  function addStyle() {
    const style = document.createElement('style');
    style.textContent = `
      .uade-play { font-size: 11px; width: 2em; margin-right: .4em; cursor: pointer; }
      tr.uade-playing td { background: #d6d6ff; font-weight: bold; }
      tr.uade-failed td:first-child { text-decoration: line-through; }
      #uade-bar { position: fixed; right: 1em; bottom: 1em; z-index: 1000; display: flex;
        gap: .5em; align-items: center; max-width: 40em; padding: .5em .8em;
        font: 13px sans-serif; color: #fff; background: #223; border-radius: 6px;
        box-shadow: 0 2px 8px #0006; }
      #uade-bar[hidden], #uade-bar [hidden] { display: none; }
      #uade-bar.uade-error { background: #822; }
      #uade-bar .uade-title { font-weight: bold; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
      #uade-bar .uade-meta, #uade-bar .uade-sub { opacity: .7; white-space: nowrap; }
      #uade-bar .uade-time { font-variant-numeric: tabular-nums; }
      #uade-bar button { cursor: pointer; }
    `;
    document.head.append(style);
  }
})();
