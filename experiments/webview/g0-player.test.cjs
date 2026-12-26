const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const vm = require("node:vm");

test("loads the local manifest, reports events and never skips ad fragments", () => {
  const handlers = {};
  const elements = {};
  for (const id of ["video", "status", "diagnostics", "quality", "load", "capabilities"]) {
    elements[id] = { textContent: "", value: "-1", buffered: { length: 0 },
      addEventListener: (name, callback) => { handlers[`${id}:${name}`] = callback; },
      replaceChildren() {}, add() {}, getVideoPlaybackQuality: () => ({ droppedVideoFrames: 2 }) };
  }
  class Hls {
    static Events = { MANIFEST_PARSED: "manifest", FRAG_CHANGED: "fragment", LEVEL_UPDATED: "level", LEVEL_SWITCHED: "switch", ERROR: "error" };
    static isSupported() { return true; }
    constructor() { Hls.last = this; this.events = {}; }
    on(event, handler) { this.events[event] = handler; }
    loadSource(source) { this.source = source; }
    attachMedia(media) { this.media = media; }
    destroy() { this.destroyed = true; }
  }
  const context = { document: { getElementById: id => elements[id] },
    window: { Hls, location: { search: "" }, addEventListener() {} }, URLSearchParams, Hls, Option: class {} };
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), context);
  handlers["load:click"]();
  assert.equal(Hls.last.source, "index.m3u8");
  assert.equal(Hls.last.media, elements.video);
  Hls.last.events.fragment(null, { frag: { cc: 1 } });
  elements.video.currentTime = 12.5;
  Hls.last.events.fragment(null, { frag: { cc: 2 } });
  Hls.last.events.level(null, { details: { dateRanges: { "stitched-ad-1": {} } } });
  Hls.last.events.level(null, { details: { dateRanges: { "stitched-ad-1": {} } } });
  assert.match(elements.diagnostics.textContent, /DISCONTINUITY：1/);
  assert.match(elements.diagnostics.textContent, /DATERANGE：1/);
  assert.match(elements.diagnostics.textContent, /12\.50 秒：DISCONTINUITY/);
  assert.equal((elements.diagnostics.textContent.match(/發現 DATERANGE/g) || []).length, 1);
  assert.doesNotMatch(elements.diagnostics.textContent, /stitched-ad-1/);
  for (let cc = 3; cc <= 14; cc++) Hls.last.events.fragment(null, { frag: { cc } });
  assert.equal((elements.diagnostics.textContent.match(/秒：DISCONTINUITY/g) || []).length, 10);
  assert.equal(Hls.last.destroyed, undefined);
  const oldPlayer = Hls.last;
  handlers["load:click"]();
  assert.equal(Hls.last.source, "index.m3u8");
  assert.match(elements.diagnostics.textContent, /最近邊界事件：\n尚無/);
  const status = elements.status.textContent;
  const diagnostics = elements.diagnostics.textContent;
  oldPlayer.events.manifest(null, { levels: [{ height: 720 }] });
  oldPlayer.events.fragment(null, { frag: { cc: 100 } });
  oldPlayer.events.level(null, { details: { dateRanges: { old: {} } } });
  oldPlayer.events.switch(null, { level: 0 });
  oldPlayer.events.error(null, { fatal: true, type: "old", details: "old" });
  assert.equal(elements.status.textContent, status);
  assert.equal(elements.diagnostics.textContent, diagnostics);
});

test("reports unsupported MSE without constructing player", () => {
  const events = {};
  const elements = Object.fromEntries(["video", "status", "diagnostics", "quality", "load", "capabilities"].map(id => [id, { addEventListener: (name, cb) => { events[`${id}:${name}`] = cb; } }]));
  const Hls = class { static isSupported() { return false; } };
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), { document: { getElementById: id => elements[id] }, window: { Hls, location: { search: "" }, addEventListener() {} }, URLSearchParams, Hls });
  events["load:click"]();
  assert.match(elements.status.textContent, /不支援/);
});


test("smoke requires presented frames and reports failures once", async () => {
  const handlers = {};
  const messages = [];
  const elements = {};
  for (const id of ["video", "status", "diagnostics", "quality", "load", "capabilities"]) {
    elements[id] = { textContent: "", value: "-1", currentTime: 0, videoWidth: 0,
      buffered: { length: 0 }, addEventListener: (event, cb) => { handlers[`${id}:${event}`] = cb; },
      replaceChildren() {}, add() {}, getVideoPlaybackQuality: () => ({ droppedVideoFrames: 0, totalVideoFrames: 0 }),
      play: () => Promise.resolve() };
  }
  elements.load.click = () => handlers["load:click"]();
  class Hls {
    static Events = { MANIFEST_PARSED: "manifest", FRAG_CHANGED: "fragment", LEVEL_UPDATED: "level", LEVEL_SWITCHED: "switch", ERROR: "error" };
    static isSupported() { return true; }
    constructor() { Hls.last = this; this.events = {}; }
    on(name, cb) { this.events[name] = cb; }
    loadSource() {} attachMedia() {} destroy() {}
  }
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { Hls, location: { search: "?smoke=1" }, ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} },
    URLSearchParams, Hls, Option: class {},
  });
  Hls.last.events.manifest(null, { levels: [] });
  assert.equal(elements.video.muted, true);
  elements.video.currentTime = 2;
  handlers["video:timeupdate"]();
  assert.deepEqual(messages, []);
  elements.video.videoWidth = 640;
  elements.video.getVideoPlaybackQuality = () => ({ droppedVideoFrames: 1, totalVideoFrames: 1 });
  handlers["video:timeupdate"]();
  assert.deepEqual(messages, []);
  elements.video.getVideoPlaybackQuality = () => ({ droppedVideoFrames: 0, totalVideoFrames: 1 });
  handlers["video:timeupdate"]();
  handlers["video:timeupdate"]();
  Hls.last.events.error(null, { fatal: true, type: "media", details: "failure" });
  assert.deepEqual(messages, ["g0-smoke-pass"]);
});

test("smoke reports unsupported MSE", () => {
  const handlers = {}, messages = [], elements = {};
  for (const id of ["video", "status", "diagnostics", "quality", "load", "capabilities"]) {
    elements[id] = { addEventListener: (name, cb) => { handlers[`${id}:${name}`] = cb; } };
  }
  elements.load.click = () => handlers["load:click"]();
  const Hls = class { static isSupported() { return false; } };
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { Hls, location: { search: "?smoke=1" }, ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} },
    Hls, URLSearchParams,
  });
  assert.deepEqual(messages, ["g0-smoke-fail"]);
});

test("live smoke requires two forward playlist updates and continued presented frames", () => {
  const handlers = {}, messages = [], elements = {};
  let now = 0;
  for (const id of ["video", "status", "diagnostics", "quality", "load", "capabilities"]) {
    elements[id] = { currentTime: 0, videoWidth: 640, frames: 1, dropped: 0, buffered: { length: 0 },
      addEventListener: (name, cb) => { handlers[`${id}:${name}`] = cb; },
      replaceChildren() {}, add() {}, play: () => Promise.resolve(),
      getVideoPlaybackQuality() { return { totalVideoFrames: this.frames + this.dropped, droppedVideoFrames: this.dropped }; } };
  }
  elements.load.click = () => handlers["load:click"]();
  class Hls {
    static Events = { MANIFEST_PARSED: "manifest", FRAG_CHANGED: "fragment", LEVEL_UPDATED: "level", LEVEL_SWITCHED: "switch", ERROR: "error" };
    static isSupported() { return true; }
    constructor() { Hls.last = this; this.events = {}; }
    on(name, cb) { this.events[name] = cb; }
    loadSource() {} attachMedia() {} destroy() {}
  }
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { Hls, location: { search: "?live-smoke=1" }, ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} },
    Hls, URLSearchParams, Option: class {}, performance: { now: () => now },
  });
  Hls.last.events.manifest(null, { levels: [] });
  assert.equal(elements.video.muted, true);
  const level = (sequence, live = true) => Hls.last.events.level(null, { details: { live, startSN: sequence } });
  level(5); elements.video.currentTime = 10; handlers["video:timeupdate"]();
  level(5); level(4); level(6); level(7, false);
  elements.video.currentTime = 11; elements.video.frames = 10;
  handlers["video:timeupdate"]();
  assert.deepEqual(messages, []);
  level(7); handlers["video:timeupdate"]();
  assert.deepEqual(messages, []);
  elements.video.currentTime = 22; now = 9_999;
  handlers["video:timeupdate"]();
  assert.deepEqual(messages, []);
  now = 10_000; elements.video.dropped = 3; handlers["video:timeupdate"]();
  assert.equal(messages.length, 2);
  const metrics = JSON.parse(messages[0].slice("g0-live-metrics:".length));
  assert.deepEqual(metrics, { presented_frames: 9, dropped_frames: 3, updates: 2, media_seconds: 12, elapsed_ms: 10000 });
  assert.equal(messages[1], "g0-smoke-pass");
});


test("decoding capability probe reports both codecs and handles rejection", async () => {
  const handlers = {}, messages = [], elements = {};
  for (const id of ["video", "status", "diagnostics", "quality", "load", "capabilities"]) {
    elements[id] = { addEventListener: (name, cb) => { handlers[`${id}:${name}`] = cb; } };
  }
  const calls = [];
  const navigator = { mediaCapabilities: { decodingInfo: async config => {
    calls.push(config);
    if (calls.length === 2) throw new Error("unavailable");
    return { supported: true, smooth: false, powerEfficient: true };
  } } };
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { location: { search: "?first-run=1&probe=1" }, ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} },
    navigator, URLSearchParams,
  });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(calls.length, 2);
  assert.equal(calls[0].type, "media-source");
  assert.equal(calls[0].video.width, 1920);
  assert.match(calls[1].video.contentType, /hvc1/);
  const data = JSON.parse(messages[0].slice("g0-capabilities:".length));
  assert.deepEqual(data.results, [
    { codec: "avc1", status: "ok", supported: true, smooth: false, powerEfficient: true },
    { codec: "hevc", status: "error" },
  ]);
});

test("decoding capability probe treats unavailable API as unknown", async () => {
  const elements = Object.fromEntries(["video", "status", "diagnostics", "quality", "load", "capabilities"].map(id => [id, { addEventListener() {} }]));
  const messages = [];
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { location: { search: "?first-run=1&probe=1" }, ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} },
    URLSearchParams,
  });
  await new Promise(resolve => setImmediate(resolve));
  const data = JSON.parse(messages[0].slice("g0-capabilities:".length));
  assert.deepEqual(data.results.map(item => item.status), ["unavailable", "unavailable"]);
});


test("first run probes encoding and decoding with both acceleration preferences", async () => {
  const elements = Object.fromEntries(["video", "status", "diagnostics", "quality", "load", "capabilities"].map(id => [id, { addEventListener() {} }]));
  const calls = [], messages = [];
  const api = { isConfigSupported: async config => { calls.push(config); return { supported: true, config }; } };
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { location: { search: "?first-run=1" }, VideoDecoder: api, VideoEncoder: api,
      ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} }, URLSearchParams,
  });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(calls.length, 16);
  const data = JSON.parse(messages[0].slice("g0-capabilities:".length));
  assert.equal(data.webCodecs.length, 16);
  assert.equal(data.webCodecs.filter(row => row.operation === "encode").length, 8);
  assert.equal(data.webCodecs.filter(row => row.preference === "prefer-hardware").length, 8);
  assert.ok(data.webCodecs.every(row => row.preferenceRecognized && row.supported));
});

test("existing settings prevent any capability probe", async () => {
  const elements = Object.fromEntries(["video", "status", "diagnostics", "quality", "load", "capabilities"].map(id => [id, { addEventListener() {} }]));
  let calls = 0;
  const api = { isConfigSupported: () => { calls++; } };
  const navigator = { mediaCapabilities: { decodingInfo: () => { calls++; } } };
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { location: { search: "" }, __RILLCAST_CAPABILITIES__: { cached: true },
      VideoDecoder: api, VideoEncoder: api, addEventListener() {} }, navigator, URLSearchParams,
  });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(calls, 0);
  assert.match(elements.capabilities.textContent, /cached/);
});

test("synthetic boundary smoke requires 50 forward changes and 51 ranges", () => {
  const handlers = {}, messages = [], elements = {};
  for (const id of ["video", "status", "diagnostics", "quality", "load", "capabilities"]) {
    elements[id] = { currentTime: 0, buffered: { length: 0 },
      addEventListener: (event, cb) => { handlers[`${id}:${event}`] = cb; },
      replaceChildren() {}, add() {}, getVideoPlaybackQuality: () => ({ droppedVideoFrames: 0 }),
      play: () => Promise.resolve() };
  }
  elements.load.click = () => handlers["load:click"]();
  class Hls {
    static Events = { MANIFEST_PARSED: "manifest", FRAG_CHANGED: "fragment", LEVEL_UPDATED: "level", LEVEL_SWITCHED: "switch", ERROR: "error" };
    static isSupported() { return true; }
    constructor() { Hls.last = this; this.events = {}; }
    on(name, cb) { this.events[name] = cb; }
    loadSource() {} attachMedia() {} destroy() {}
  }
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { Hls, location: { search: "?boundary-smoke=1" }, ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} },
    Hls, URLSearchParams, Option: class {},
  });
  Hls.last.events.manifest(null, { levels: [] });
  assert.equal(elements.video.muted, true);
  assert.equal(elements.video.playbackRate, 4);
  const ranges = Object.fromEntries(Array.from({ length: 51 }, (_, i) => [`g0-${i}`, {}]));
  Hls.last.events.level(null, { details: { dateRanges: ranges } });
  elements.video.currentTime = 100;
  for (let i = 0; i < 60; i++) {
    Hls.last.events.fragment(null, { frag: { cc: 0 } });
    Hls.last.events.fragment(null, { frag: { cc: 1 } });
  }
  assert.deepEqual(messages, []);
  for (let cc = 0; cc < 50; cc++) Hls.last.events.fragment(null, { frag: { cc } });
  assert.deepEqual(messages, []);
  Hls.last.events.fragment(null, { frag: { cc: 50 } });
  assert.deepEqual(messages, ["g0-boundary-pass"]);
});

test("synthetic boundary smoke fails if playback ends before observing boundaries", () => {
  const handlers = {}, messages = [], elements = {};
  for (const id of ["video", "status", "diagnostics", "quality", "load", "capabilities"]) {
    elements[id] = { addEventListener: (event, cb) => { handlers[`${id}:${event}`] = cb; }, replaceChildren() {} };
  }
  elements.video.buffered = { length: 0 };
  elements.load.click = () => handlers["load:click"]();
  class Hls {
    static Events = { MANIFEST_PARSED: "manifest", FRAG_CHANGED: "fragment", LEVEL_UPDATED: "level", LEVEL_SWITCHED: "switch", ERROR: "error" };
    static isSupported() { return true; }
    on() {} loadSource() {} attachMedia() {}
  }
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] },
    window: { Hls, location: { search: "?boundary-smoke=1" }, ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} },
    Hls, URLSearchParams, Option: class {},
  });
  assert.deepEqual(messages, []);
  handlers["video:ended"]();
  assert.deepEqual(messages, ["g0-boundary-fail"]);
});





test("backend bridge controls local player and emits sanitized events", async () => {
  const handlers = {}, messages = [], elements = {};
  for (const id of ["video", "status", "diagnostics", "quality", "load", "capabilities"]) {
    elements[id] = { currentTime: 0, buffered: { length: 0 },
      addEventListener: (event, cb) => { handlers[`${id}:${event}`] = cb; },
      replaceChildren() {}, add() {}, getVideoPlaybackQuality: () => ({ droppedVideoFrames: 1, totalVideoFrames: 42 }),
      play: () => Promise.resolve(), pause() { handlers["video:pause"](); } };
  }
  class Hls {
    static Events = { MANIFEST_PARSED: "manifest", FRAG_CHANGED: "fragment", LEVEL_UPDATED: "level", LEVEL_SWITCHED: "switch", ERROR: "error" };
    static isSupported() { return true; }
    constructor() { Hls.last = this; this.events = {}; this.levels = [{ height: 720 }]; }
    on(name, cb) { this.events[name] = cb; }
    loadSource(url) { this.url = url; } attachMedia() {} destroy() {}
  }
  const browser = { Hls, location: { search: "?backend-smoke=1" }, ipc: { postMessage: msg => messages.push(msg) }, addEventListener() {} };
  vm.runInNewContext(fs.readFileSync(`${__dirname}/g0-player.js`, "utf8"), {
    document: { getElementById: id => elements[id] }, window: browser, Hls, URLSearchParams, Option: class {},
  });
  assert.equal(messages.shift(), "g0-bridge-ready");
  browser.rillcastDispatch({ action: "load", url: "http://127.0.0.1:8765/index.m3u8" });
  assert.equal(Hls.last.url, "http://127.0.0.1:8765/index.m3u8");
  Hls.last.events.manifest(null, { levels: Hls.last.levels });
  Hls.last.events.switch(null, { level: 0 });
  browser.rillcastDispatch({ action: "volume", value: 0 });
  assert.equal(elements.video.muted, true);
  browser.rillcastDispatch({ action: "play" });
  handlers["video:playing"]();
  elements.video.currentTime = 2.5;
  handlers["video:timeupdate"]();
  browser.rillcastDispatch({ action: "pause" });
  browser.rillcastDispatch({ action: "quality", id: "0" });
  assert.equal(Hls.last.currentLevel, 0);
  const previous = Hls.last;
  let rejectOldPlay;
  elements.video.play = () => new Promise((_, reject) => { rejectOldPlay = reject; });
  browser.rillcastDispatch({ action: "play" });
  browser.rillcastDispatch({ action: "load", url: "http://127.0.0.1:8765/index.m3u8" });
  const count = messages.length;
  rejectOldPlay(new Error("old playback request"));
  await new Promise(resolve => setImmediate(resolve));
  previous.events.manifest(null, { levels: previous.levels });
  previous.events.switch(null, { level: 0 });
  previous.events.error(null, { fatal: true, type: "old", details: "old" });
  assert.equal(messages.length, count);
  browser.rillcastDispatch({ action: "load", url: "https://invalid.example/?token=secret" });
  const emitted = messages.filter(x => x.startsWith("g0-player:")).map(x => JSON.parse(x.slice(10)));
  assert.ok(emitted.some(event => event.type === "ready"));
  assert.ok(emitted.some(event => event.type === "quality_active" && event.id === "0"));
  assert.ok(emitted.some(event => event.type === "playing"));
  assert.ok(emitted.some(event => event.type === "paused"));
  assert.ok(emitted.some(event => event.type === "diagnostics" && event.presented_frames === 41));
  assert.equal(emitted.at(-1).type, "error");
  assert.ok(!messages.join(" ").includes("secret"));
});

