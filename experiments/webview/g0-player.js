/* G0 experiment: all media comes from the local replay directory. */
(() => {
  "use strict";
  const video = document.getElementById("video");
  const status = document.getElementById("status");
  const diagnostics = document.getElementById("diagnostics");
  const quality = document.getElementById("quality");
  const params = new URLSearchParams(window.location.search);
  const smoke = params.has("smoke");
  const liveSmoke = params.has("live-smoke");
  const boundarySmoke = params.has("boundary-smoke");
  const backendSmoke = params.has("backend-smoke");
  const emitPlayer = (event) => {
    if (backendSmoke && window.ipc) window.ipc.postMessage(`g0-player:${JSON.stringify(event)}`);
  };
  const firstRun = params.has("first-run");
  const capabilityOutput = document.getElementById("capabilities");
  const configurations = [
    { name: "avc1", contentType: 'video/mp4; codecs="avc1.640028"' },
    { name: "hevc", contentType: 'video/mp4; codecs="hvc1.1.6.L120.B0"' },
  ];
  const webCodecs = [
    { name: "avc1", codec: "avc1.640028" },
    { name: "hevc", codec: "hvc1.1.6.L120.B0" },
    { name: "vp9", codec: "vp09.00.10.08" },
    { name: "av1", codec: "av01.0.08M.08" },
  ];
  async function probeWebCodecs() {
    const results = [];
    for (const codec of webCodecs) {
      for (const operation of ["decode", "encode"]) {
        for (const preference of ["prefer-hardware", "prefer-software"]) {
          const api = operation === "decode" ? window.VideoDecoder : window.VideoEncoder;
          const base = { codec: codec.codec, hardwareAcceleration: preference };
          const config = operation === "decode"
            ? { ...base, codedWidth: 1920, codedHeight: 1080 }
            : { ...base, width: 1920, height: 1080, bitrate: 6000000, framerate: 30 };
          const result = { codec: codec.name, operation, preference };
          if (!api || typeof api.isConfigSupported !== "function") {
            result.status = "unavailable";
          } else {
            try {
              const info = await api.isConfigSupported(config);
              result.status = "ok";
              result.supported = !!info.supported;
              // A preference is a request, not proof of which implementation is used.
              result.preferenceRecognized = info.config?.hardwareAcceleration === preference;
            } catch (_) { result.status = "error"; }
          }
          results.push(result);
        }
      }
    }
    return results;
  }
  async function probeCapabilities() {
    const api = typeof navigator !== "undefined" && navigator.mediaCapabilities;
    const results = [];
    for (const codec of configurations) {
      if (!api || typeof api.decodingInfo !== "function") {
        results.push({ codec: codec.name, status: "unavailable" });
        continue;
      }
      try {
        const info = await api.decodingInfo({ type: "media-source", video: {
          contentType: codec.contentType, width: 1920, height: 1080, bitrate: 6000000, framerate: 30,
        } });
        results.push({ codec: codec.name, status: "ok", supported: !!info.supported,
          smooth: !!info.smooth, powerEfficient: !!info.powerEfficient });
      } catch (_) {
        results.push({ codec: codec.name, status: "error" });
      }
    }
    const result = { configuration: "1920x1080 30fps 6Mbps", results, webCodecs: await probeWebCodecs() };
    capabilityOutput.textContent = `解碼能力（預測）：${JSON.stringify(result)}`;
    if (window.ipc) window.ipc.postMessage(`g0-capabilities:${JSON.stringify(result)}`);
    if (window.history && window.location.pathname) window.history.replaceState(null, "", window.location.pathname);
  }
  if (firstRun) { probeCapabilities(); }
  else { capabilityOutput.textContent = window.__RILLCAST_CAPABILITIES__ ? `已儲存的解碼與編碼能力（預測）：${JSON.stringify(window.__RILLCAST_CAPABILITIES__)}` : "未執行能力探測"; }
  let smokeFinished = false;
  const reportSmoke = (passed) => {
    if ((smoke || boundarySmoke || liveSmoke) && !smokeFinished && window.ipc) {
      smokeFinished = true;
      const prefix = boundarySmoke ? "g0-boundary-" : "g0-smoke-";
      window.ipc.postMessage(prefix + (passed ? "pass" : "fail"));
    }
  };
  let player = null;
  let lastCc = null;
  let discontinuities = 0;
  let boundaryForwardChanges = 0;
  let boundarySeenCc = new Set();
  let dateRanges = 0;
  let seenDateRanges = new Set();
  let boundaryEvents = [];
  let liveLastSequence = null, liveChanges = 0, liveBaseline = null;
  const frameCounts = () => {
    if (!video.getVideoPlaybackQuality) return null;
    const frames = video.getVideoPlaybackQuality();
    return Number.isSafeInteger(frames.totalVideoFrames) && Number.isSafeInteger(frames.droppedVideoFrames) &&
      frames.droppedVideoFrames >= 0 && frames.totalVideoFrames >= frames.droppedVideoFrames
      ? { presented: frames.totalVideoFrames - frames.droppedVideoFrames, dropped: frames.droppedVideoFrames } : null;
  };
  const recordBoundary = (kind, count = 1) => {
    const position = Number.isFinite(video.currentTime) ? `${video.currentTime.toFixed(2)} 秒` : "時間未知";
    boundaryEvents.push(`${position}：${kind}${count > 1 ? `（${count} 個）` : ""}`);
    if (boundaryEvents.length > 10) boundaryEvents.shift();
  };
  const checkBoundarySmoke = () => {
    if (boundarySmoke && boundaryForwardChanges >= 50 && dateRanges >= 51 && video.currentTime >= 100) reportSmoke(true);
  };
  const update = () => {
    let buffered = 0;
    for (let i = 0; i < video.buffered.length; i++) {
      if (video.buffered.start(i) <= video.currentTime && video.buffered.end(i) >= video.currentTime) {
        buffered = video.buffered.end(i) - video.currentTime;
      }
    }
    const frames = video.getVideoPlaybackQuality ? video.getVideoPlaybackQuality() : null;
    const presented = frames && Number.isSafeInteger(frames.totalVideoFrames) &&
      Number.isSafeInteger(frames.droppedVideoFrames) && frames.droppedVideoFrames >= 0 &&
      frames.totalVideoFrames >= frames.droppedVideoFrames
      ? frames.totalVideoFrames - frames.droppedVideoFrames : null;
    diagnostics.textContent = `音畫偏移：尚未量測\n緩衝：${buffered.toFixed(2)} 秒\n掉幀：${frames ? frames.droppedVideoFrames : "未知"}\nDISCONTINUITY：${discontinuities}\nDATERANGE：${dateRanges}\n最近邊界事件：\n${boundaryEvents.length ? boundaryEvents.join("\n") : "尚無"}`;
    emitPlayer({ type: "diagnostics", buffered_seconds: buffered,
      dropped_frames: frames?.droppedVideoFrames ?? null, position_seconds: video.currentTime,
      presented_frames: presented });
  };
  const loadSource = (url) => {
    if (!window.Hls || !Hls.isSupported()) { status.textContent = "此 WebView 不支援 hls.js／MSE。"; reportSmoke(false); emitPlayer({ type: "error" }); return; }
    const oldPlayer = player;
    player = null;
    if (oldPlayer) oldPlayer.destroy();
    lastCc = null; discontinuities = 0; boundaryForwardChanges = 0; boundarySeenCc = new Set(); dateRanges = 0;
    seenDateRanges = new Set(); boundaryEvents = [];
    liveLastSequence = null; liveChanges = 0; liveBaseline = null;
    quality.replaceChildren(new Option("自動", "-1"));
    player = new Hls();
    const currentPlayer = player;
    player.on(Hls.Events.MANIFEST_PARSED, (_, data) => {
      if (player !== currentPlayer) return;
      data.levels.forEach((level, index) => quality.add(new Option(`${level.height || "?"}p / ${Math.round((level.bitrate || 0) / 1000)} kbps`, String(index))));
      status.textContent = "清單已載入；按播放開始。";
      emitPlayer({ type: "qualities", items: data.levels.map((level, index) => ({ id: String(index), label: `${level.height || "?"}p` })) });
      emitPlayer({ type: "ready" });
      if (smoke || boundarySmoke || liveSmoke) {
        video.muted = true;
        if (boundarySmoke) video.playbackRate = 4;
        video.play().catch(() => { if (player === currentPlayer) reportSmoke(false); });
      }
    });
    player.on(Hls.Events.FRAG_CHANGED, (_, data) => {
      if (player !== currentPlayer) return;
      const cc = data.frag.cc;
      if (lastCc !== null && cc !== lastCc) { discontinuities++; recordBoundary("DISCONTINUITY"); }
      if (lastCc !== null && cc > lastCc && !boundarySeenCc.has(cc)) boundaryForwardChanges++;
      boundarySeenCc.add(cc);
      lastCc = cc;
      update();
      checkBoundarySmoke();
    });
    player.on(Hls.Events.LEVEL_UPDATED, (_, data) => {
      if (player !== currentPlayer) return;
      if (liveSmoke && data.details.live && Number.isSafeInteger(data.details.startSN) && data.details.startSN >= 0) {
        const sequence = data.details.startSN;
        if (liveLastSequence !== null && sequence > liveLastSequence) liveChanges++;
        if (liveLastSequence === null || sequence > liveLastSequence) liveLastSequence = sequence;
      }
      const ids = Object.keys(data.details.dateRanges || {});
      dateRanges = ids.length;
      const added = ids.filter(id => !seenDateRanges.has(id));
      seenDateRanges = new Set(ids);
      if (added.length) recordBoundary("發現 DATERANGE", added.length);
      update();
      checkBoundarySmoke();
    });
    player.on(Hls.Events.LEVEL_SWITCHED, (_, data) => {
      if (player !== currentPlayer) return;
      if (Number.isInteger(data.level) && data.level >= 0) {
        emitPlayer({ type: "quality_active", id: String(data.level) });
      }
    });
    player.on(Hls.Events.ERROR, (_, data) => {
      if (player !== currentPlayer) return;
      if (data.fatal) { status.textContent = `播放失敗：${data.type} / ${data.details}`; reportSmoke(false); emitPlayer({ type: "error" }); }
    });
    player.loadSource(url);
    player.attachMedia(video);
    status.textContent = "正在載入本機清單…";
    update();
  };
  document.getElementById("load").addEventListener("click", () => loadSource("index.m3u8"));
  if (backendSmoke) {
    window.rillcastDispatch = (command) => {
      try {
        switch (command.action) {
          // The G0 bridge intentionally accepts only the local replay source.
          case "load":
            if (command.url !== "http://127.0.0.1:8765/index.m3u8") throw new Error("invalid source");
            loadSource(command.url); break;
          case "play": {
            const active = player;
            video.play().catch(() => { if (player === active) emitPlayer({ type: "error" }); });
            break;
          }
          case "pause": video.pause(); break;
          case "volume":
            if (!Number.isFinite(command.value) || command.value < 0 || command.value > 1) throw new Error("invalid volume");
            video.volume = command.value; video.muted = command.value === 0; break;
          case "quality": {
            if (!player) throw new Error("player not loaded");
            const index = command.id === null ? -1 : Number(command.id);
            if (!Number.isInteger(index) || index < -1 || index >= player.levels.length) throw new Error("invalid quality");
            player.currentLevel = index; break;
          }
          default: throw new Error("unknown command");
        }
      } catch (_) { emitPlayer({ type: "error" }); }
    };
    video.addEventListener("playing", () => emitPlayer({ type: "playing" }));
    video.addEventListener("pause", () => emitPlayer({ type: "paused" }));
    video.addEventListener("ended", () => emitPlayer({ type: "ended" }));
    if (window.ipc) window.ipc.postMessage("g0-bridge-ready");
  }
  quality.addEventListener("change", () => { if (player) player.currentLevel = Number(quality.value); });
  video.addEventListener("timeupdate", () => {
    update();
    if (liveSmoke && liveLastSequence !== null && video.videoWidth > 0) {
      const counts = frameCounts();
      if (Number.isFinite(video.currentTime) && counts !== null && counts.presented > 0) {
        const frames = counts.presented, dropped = counts.dropped;
        if (liveBaseline === null) liveBaseline = { time: video.currentTime, frames, dropped, changes: liveChanges, observedAt: performance.now() };
        else if (liveChanges >= 2 && liveChanges > liveBaseline.changes && video.currentTime >= liveBaseline.time + 12 &&
                 performance.now() - liveBaseline.observedAt >= 10_000 && frames > liveBaseline.frames) {
          if (dropped < liveBaseline.dropped) { reportSmoke(false); return; }
          if (window.ipc) window.ipc.postMessage(`g0-live-metrics:${JSON.stringify({ presented_frames: frames - liveBaseline.frames,
            dropped_frames: dropped - liveBaseline.dropped, updates: liveChanges,
            media_seconds: video.currentTime - liveBaseline.time, elapsed_ms: performance.now() - liveBaseline.observedAt })}`);
          reportSmoke(true);
        }
      }
    }
    if (smoke && video.currentTime >= 2 && video.videoWidth > 0 && video.getVideoPlaybackQuality) {
      const frames = video.getVideoPlaybackQuality();
      if (Number.isSafeInteger(frames.totalVideoFrames) && Number.isSafeInteger(frames.droppedVideoFrames) &&
          frames.droppedVideoFrames >= 0 && frames.totalVideoFrames > frames.droppedVideoFrames) reportSmoke(true);
    }
  });
  video.addEventListener("error", () => { reportSmoke(false); emitPlayer({ type: "error" }); });
  video.addEventListener("ended", () => { if (boundarySmoke || liveSmoke) reportSmoke(false); });
  video.addEventListener("progress", update);
  window.addEventListener("beforeunload", () => { if (player) player.destroy(); });
  if (smoke || boundarySmoke || liveSmoke) document.getElementById("load").click();
})();







