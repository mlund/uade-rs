// This file is part of uade-rs.
// SPDX-License-Identifier: GPL-2.0-or-later

// Plays the worker's interleaved chunks. Never waits: an empty queue is
// silence, so a slow worker is a gap, not a stall of the audio thread.

class ChunkPlayer extends AudioWorkletProcessor {
  constructor() {
    super();
    this.queue = [];
    this.offset = 0; // frames of queue[0] already played
    this.generation = 0;
    this.worker = null;
    this.port.onmessage = ({ data }) => {
      this.worker = data.port;
      this.worker.onmessage = ({ data: message }) => this.receive(message);
    };
  }

  receive(message) {
    if (message.type === 'flush') {
      this.generation = message.generation;
      this.queue = [];
      this.offset = 0;
    } else if (message.generation === this.generation) {
      this.queue.push(message);
    }
  }

  process(_inputs, outputs) {
    const [left, right] = outputs[0];
    for (let i = 0; i < left.length; ) {
      const chunk = this.queue[0];
      if (!chunk) {
        left.fill(0, i);
        right.fill(0, i);
        break;
      }
      const frames = chunk.samples.length / 2;
      const n = Math.min(left.length - i, frames - this.offset);
      for (let k = 0; k < n; k++) {
        const at = 2 * (this.offset + k);
        left[i + k] = chunk.samples[at];
        right[i + k] = chunk.samples[at + 1];
      }
      i += n;
      this.offset += n;
      if (this.offset === frames) {
        this.queue.shift();
        this.offset = 0;
        this.worker.postMessage({ generation: chunk.generation, last: chunk.last });
      }
    }
    return true;
  }
}

registerProcessor('chunk-player', ChunkPlayer);
