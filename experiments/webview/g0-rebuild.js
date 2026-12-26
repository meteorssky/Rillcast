/* E6 experiment: explicit synthetic local VOD only, never enabled in the player UI. */
(() => {
  "use strict";
  const video = document.getElementById("video");
  const status = document.getElementById("status");
  let player = null, generation = 0, checkpoint = null, beforeBase = null;
  let currentBase = null, resumedPlaying = false, resumeBaseline = null, startedAt = 0, done = false;
  const fail = () => {
    if (done) return;
    done = true;
    status.textContent = "合成素材重建實驗失敗";
    if (window.ipc) window.ipc.postMessage("g0-rebuild-fail");
  };
  function expectedManifest() {
    const lines = ["#EXTM3U", "#EXT-X-VERSION:7", "#EXT-X-TARGETDURATION:2", "#EXT-X-MEDIA-SEQUENCE:0",
      "#EXT-X-PLAYLIST-TYPE:VOD", '#EXT-X-MAP:URI="init.mp4"',
      "#EXT-X-PROGRAM-DATE-TIME:2026-01-01T00:00:00.000Z"];
    for (let index = 0; index <= 51; index++) {
      if (index) {
        const date = new Date(Date.UTC(2026, 0, 1, 0, 0, index * 2)).toISOString();
        lines.push("#EXT-X-DISCONTINUITY", `#EXT-X-DATERANGE:ID="g0-${String(index).padStart(3, "0")}",CLASS="g0-synthetic",START-DATE="${date}",DURATION=2.0`);
      }
      lines.push("#EXTINF:2.000000,", "segment000.m4s");
    }
    lines.push("#EXT-X-ENDLIST");
    return lines.join("\n") + "\n";
  }
  function start(position) {
    const current = ++generation;
    currentBase = null;
    if (player) player.destroy();
    player = new Hls(position === null ? {} : { startPosition: position });
    player.on(Hls.Events.MANIFEST_PARSED, () => {
      if (current !== generation || done) return;
      video.muted = true;
      video.play().catch(fail);
    });
    player.on(Hls.Events.FRAG_CHANGED, (_, data) => {
      if (current !== generation || done) return;
      const frag = data.frag;
      if (Number.isFinite(frag.programDateTime) && Number.isFinite(frag.start)) {
        currentBase = frag.programDateTime - frag.start * 1000;
      }
    });
    player.on(Hls.Events.ERROR, (_, data) => { if (current === generation && data.fatal) fail(); });
    player.loadSource("index.m3u8");
    player.attachMedia(video);
  }
  function prewarm() {
    const standby = document.getElementById("standby");
    const first = new Hls();
    const second = new Hls({ startPosition: 3 });
    let firstBase = null, secondBase = null, switched = false, playing = false;
    let checkpoint = null, baseline = null, baselineFrames = null, before = null, started = null;
    first.on(Hls.Events.MANIFEST_PARSED, () => { video.muted = true; video.play().catch(fail); });
    const timeline = data => Number.isFinite(data.frag.programDateTime) && Number.isFinite(data.frag.start)
      ? data.frag.programDateTime - data.frag.start * 1000 : null;
    first.on(Hls.Events.FRAG_CHANGED, (_, data) => { firstBase = timeline(data); });
    second.on(Hls.Events.FRAG_CHANGED, (_, data) => { secondBase = timeline(data); });
    for (const hls of [first, second]) hls.on(Hls.Events.ERROR, (_, data) => { if (data.fatal) fail(); });
    video.addEventListener("error", fail);
    video.addEventListener("ended", () => { if (!switched) fail(); });
    standby.addEventListener("error", fail);
    standby.addEventListener("ended", fail);
    standby.addEventListener("playing", () => { if (switched) playing = true; });
    video.addEventListener("timeupdate", () => {
      if (done || switched || video.currentTime < 3 || !Number.isFinite(firstBase)) return;
      let buffered = false;
      for (let i = 0; i < standby.buffered.length; i++) {
        if (standby.buffered.start(i) <= video.currentTime && standby.buffered.end(i) >= video.currentTime + 1) buffered = true;
      }
      if (!buffered) return;
      checkpoint = video.currentTime; before = firstBase; started = performance.now(); switched = true;
      video.pause(); standby.currentTime = checkpoint; standby.muted = true;
      standby.play().catch(fail);
    });
    standby.addEventListener("timeupdate", () => {
      if (done || !switched || !playing) return;
      if (!standby.getVideoPlaybackQuality) { fail(); return; }
      const quality = standby.getVideoPlaybackQuality();
      if (!Number.isSafeInteger(quality.totalVideoFrames) || !Number.isSafeInteger(quality.droppedVideoFrames) ||
          quality.droppedVideoFrames < 0 || quality.totalVideoFrames < quality.droppedVideoFrames) { fail(); return; }
      const frames = quality.totalVideoFrames - quality.droppedVideoFrames;
      if (baseline === null) { baseline = standby.currentTime; baselineFrames = frames; return; }
      if (!Number.isFinite(secondBase) || standby.currentTime < checkpoint + 1 || standby.currentTime < baseline + 0.5) return;
      if (frames <= baselineFrames) return;
      const delta = secondBase - before;
      if (Math.abs(delta) > 100) { fail(); return; }
      done = true;
      status.textContent = "合成素材預備管線切換後已恢復播放";
      if (window.ipc) window.ipc.postMessage(`g0-rebuild-result:${JSON.stringify({ checkpoint, resume_baseline: baseline, resumed: standby.currentTime, presented_baseline: baselineFrames, presented_frames: frames, pdt_delta_ms: delta, elapsed_ms: performance.now() - started })}`);
    });
    first.loadSource("index.m3u8"); first.attachMedia(video);
    second.loadSource("index.m3u8"); second.attachMedia(standby);
  }
  video.addEventListener("playing", () => { if (generation === 2) resumedPlaying = true; });
  video.addEventListener("error", fail);
  video.addEventListener("ended", fail);
  video.addEventListener("timeupdate", () => {
    if (done) return;
    if (generation === 1 && checkpoint === null && video.currentTime >= 3 && Number.isFinite(currentBase)) {
      checkpoint = video.currentTime;
      beforeBase = currentBase;
      startedAt = performance.now();
      start(checkpoint);
    } else if (generation === 2 && resumedPlaying && resumeBaseline === null) {
      resumeBaseline = video.currentTime;
    } else if (generation === 2 && resumedPlaying && Number.isFinite(currentBase) &&
               video.currentTime >= checkpoint + 1 && video.currentTime >= resumeBaseline + 0.5) {
      const delta = currentBase - beforeBase;
      if (Math.abs(delta) > 100) { fail(); return; }
      done = true;
      status.textContent = "合成素材重建後已恢復播放";
      if (window.ipc) window.ipc.postMessage(`g0-rebuild-result:${JSON.stringify({ checkpoint, resume_baseline: resumeBaseline, resumed: video.currentTime, pdt_delta_ms: delta, elapsed_ms: performance.now() - startedAt })}`);
    }
  });
  async function run() {
    try {
      if (!window.Hls || !Hls.isSupported()) { fail(); return; }
      const response = await fetch("index.m3u8", { cache: "no-store" });
      if (!response.ok || (await response.text()).replace(/\r\n/g, "\n") !== expectedManifest()) { fail(); return; }
      if (window.location.search === "?prewarm=1") prewarm(); else start(null);
    } catch (_) { fail(); }
  }
  run();
})();
