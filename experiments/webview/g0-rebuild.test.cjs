const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");
const { execFileSync } = require("node:child_process");

const manifest = execFileSync("python", ["-c", "import sys;sys.path.insert(0,'scripts');from new_g0_boundary_fixture import playlist;print(playlist(),end='')"], { encoding: "utf8" });

function harness(content = manifest) {
  const handlers = {}, messages = [], instances = [];
  const video = { currentTime: 0, addEventListener: (event, callback) => { handlers[event] = callback; }, play: () => Promise.resolve() };
  const status = {};
  class Hls {
    static Events = { MANIFEST_PARSED: "manifest", FRAG_CHANGED: "fragment", ERROR: "error" };
    static isSupported() { return true; }
    constructor(options) { this.options = options; this.events = {}; instances.push(this); }
    on(event, callback) { this.events[event] = callback; }
    loadSource(url) { this.url = url; }
    attachMedia(media) { this.media = media; }
    destroy() { this.destroyed = true; }
  }
  let clock = 100;
  const context = {
    document: { getElementById: id => id === "video" ? video : status },
    window: { Hls, location: { search: "" }, ipc: { postMessage: message => messages.push(message) } },
    Hls, fetch: async () => ({ ok: true, text: async () => content }),
    performance: { now: () => { clock += 500; return clock; } },
    Date, Number, String, Math,
  };
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-rebuild.js`, "utf8"), context);
  return { handlers, messages, instances, video };
}

async function ready() { await new Promise(resolve => setImmediate(resolve)); }

test("rebuilds only the exact synthetic manifest and preserves timeline mapping", async () => {
  const h = harness();
  await ready();
  assert.equal(h.instances.length, 1);
  const first = h.instances[0];
  first.events.manifest();
  first.events.fragment(null, { frag: { start: 2, programDateTime: 1_000_002_000 } });
  h.video.currentTime = 3.25;
  h.handlers.timeupdate();
  assert.equal(h.instances.length, 2);
  assert.equal(first.destroyed, true);
  const second = h.instances[1];
  assert.equal(second.options.startPosition, 3.25);
  assert.equal(first.url, second.url);
  second.events.manifest();
  h.handlers.playing();
  second.events.fragment(null, { frag: { start: 2, programDateTime: 1_000_002_000 } });
  h.video.currentTime = 4.5;
  h.handlers.timeupdate();
  assert.equal(h.messages.length, 0);
  h.video.currentTime = 5.1;
  h.handlers.timeupdate();
  assert.equal(h.messages.length, 1);
  const result = JSON.parse(h.messages[0].slice("g0-rebuild-result:".length));
  assert.equal(result.checkpoint, 3.25);
  assert.equal(result.resume_baseline, 4.5);
  assert.equal(result.resumed, 5.1);
  assert.equal(result.pdt_delta_ms, 0);
  assert.equal(h.video.muted, true);
});

test("rejects a non-synthetic manifest before creating a player", async () => {
  const h = harness("#EXTM3U\n#EXT-X-ENDLIST\n");
  await ready();
  assert.equal(h.instances.length, 0);
  assert.deepEqual(h.messages, ["g0-rebuild-fail"]);
});

test("rejects misaligned program dates after rebuild", async () => {
  const h = harness();
  await ready();
  h.instances[0].events.fragment(null, { frag: { start: 2, programDateTime: 1_000_002_000 } });
  h.video.currentTime = 3;
  h.handlers.timeupdate();
  h.handlers.playing();
  h.instances[1].events.fragment(null, { frag: { start: 2, programDateTime: 1_000_003_000 } });
  h.handlers.timeupdate();
  h.video.currentTime = 4.5;
  h.handlers.timeupdate();
  assert.deepEqual(h.messages, ["g0-rebuild-fail"]);
});

test("prewarms a second pipeline before switching and checks resumed timeline", async () => {
  const messages = [], instances = [];
  function media() {
    const handlers = {};
    return { handlers, currentTime: 0, frames: 0, buffered: { length: 0, start: () => 3, end: () => 10 },
      addEventListener(name, cb) { (handlers[name] ||= []).push(cb); },
      emit(name) { for (const cb of handlers[name] || []) cb(); },
      getVideoPlaybackQuality() { return { totalVideoFrames: this.frames, droppedVideoFrames: this.dropped || 0 }; },
      play() { return Promise.resolve(); }, pause() { this.paused = true; } };
  }
  const video = media(), standby = media();
  class Hls {
    static Events = { MANIFEST_PARSED: "manifest", FRAG_CHANGED: "fragment", ERROR: "error" };
    static isSupported() { return true; }
    constructor(options) { this.options = options; this.events = {}; instances.push(this); }
    on(name, callback) { this.events[name] = callback; }
    loadSource(url) { this.url = url; }
    attachMedia(element) { this.media = element; }
  }
  let clock = 0;
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-rebuild.js`, "utf8"), {
    document: { getElementById: id => id === "video" ? video : id === "standby" ? standby : {} },
    window: { Hls, location: { search: "?prewarm=1" }, ipc: { postMessage: message => messages.push(message) } },
    Hls, fetch: async () => ({ ok: true, text: async () => manifest }),
    performance: { now: () => clock += 500 }, Date, Number, String, Math,
  });
  await ready();
  assert.equal(instances.length, 2);
  assert.equal(instances[1].options.startPosition, 3);
  assert.equal(instances[0].url, instances[1].url);
  instances[0].events.fragment(null, { frag: { start: 2, programDateTime: 1_000_002_000 } });
  video.currentTime = 3.5;
  video.emit("timeupdate");
  assert.equal(video.paused, undefined);
  standby.buffered.length = 1;
  video.emit("timeupdate");
  assert.equal(video.paused, true);
  assert.equal(standby.currentTime, 3.5);
  standby.emit("playing");
  instances[1].events.fragment(null, { frag: { start: 2, programDateTime: 1_000_002_000 } });
  standby.emit("timeupdate");
  standby.currentTime = 4.6;
  standby.emit("timeupdate");
  assert.equal(messages.length, 0);
  standby.frames = 2;
  standby.dropped = 2;
  standby.emit("timeupdate");
  assert.equal(messages.length, 0);
  standby.dropped = 1;
  standby.emit("timeupdate");
  assert.equal(messages.length, 1);
  assert.equal(JSON.parse(messages[0].slice("g0-rebuild-result:".length)).pdt_delta_ms, 0);
});
