"""Coordinate a manual G0 capture. Records screen ROI and system playback audio."""
import argparse
from pathlib import Path
import queue
import subprocess
import sys
import threading
import time

SCREEN_READY = "G0_SCREEN_READY"
AUDIO_READY = "G0_AUDIO_READY"


def coordinate(commands, duration, ready_timeout=10, min_remaining=15, min_run_after_ready=12, notify=print):
    """Run explicit workers, wait for readiness and fail closed on worker errors."""
    processes = []
    events = queue.Queue()
    started = time.monotonic()

    def reader(name, stream):
        try:
            for line in stream:
                events.put((name, line.strip()))
        finally:
            events.put((name, None))

    try:
        for name in ("screen", "audio"):
            process = subprocess.Popen(commands[name], stdin=subprocess.DEVNULL,
                                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                                       text=True, encoding="utf-8", errors="replace",
                                       creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            processes.append((name, process))
            threading.Thread(target=reader, args=(name, process.stderr), daemon=True).start()
        ready = set()
        closed = set()
        ready_at = None
        ready_deadline = started + ready_timeout
        overall_deadline = started + duration + 15
        announced = False
        while True:
            try:
                name, line = events.get(timeout=0.05)
                if line is None:
                    closed.add(name)
                elif (name, line) in (("screen", SCREEN_READY), ("audio", AUDIO_READY)):
                    ready.add(name)
                elif line:
                    notify(f"{name}: {line}")
            except queue.Empty:
                pass
            now = time.monotonic()
            statuses = {name: process.poll() for name, process in processes}
            if any(code not in (None, 0) for code in statuses.values()):
                raise RuntimeError("a capture worker failed; inspect partial files")
            if not announced:
                if any(code is not None for code in statuses.values()):
                    raise RuntimeError("a capture worker exited before both streams were ready")
                if len(ready) == 2:
                    if started + duration - now < min_remaining:
                        raise RuntimeError("not enough capture time remains for the 12 second source")
                    notify("Both capture streams are ready. Start the 12 second calibration source now.")
                    announced = True
                    ready_at = now
                elif now >= ready_deadline:
                    raise RuntimeError("capture readiness timed out")
            if announced and any(code is not None for code in statuses.values()) and now - ready_at < min_run_after_ready:
                raise RuntimeError("capture ended too soon after readiness")
            if all(code is not None for code in statuses.values()) and len(closed) == 2:
                if not announced:
                    raise RuntimeError("capture ended before readiness")
                return
            if now >= overall_deadline:
                raise RuntimeError("capture workers timed out")
    finally:
        for _, process in processes:
            if process.poll() is None:
                process.terminate()
        for _, process in processes:
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
            if process.stderr:
                process.stderr.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="new output directory (must not already exist)")
    parser.add_argument("x", type=int)
    parser.add_argument("y", type=int)
    parser.add_argument("width", type=int)
    parser.add_argument("height", type=int)
    parser.add_argument("--seconds", type=int, default=45)
    parser.add_argument("--xtask", type=Path, default=Path("target/debug/xtask.exe"))
    args = parser.parse_args()
    if not 25 <= args.seconds <= 60 or args.x < 0 or args.y < 0 or not 1 <= args.width <= 256 or not 1 <= args.height <= 256:
        parser.error("seconds must be 25–60, coordinates nonnegative and dimensions 1–256")
    executable = args.xtask.resolve()
    if not executable.is_file():
        parser.error("xtask executable not found; run cargo build -p xtask first")
    try:
        args.directory.mkdir(parents=False, exist_ok=False)
        screen = args.directory / "screen.rgba"
        audio = args.directory / "audio.raw"
        commands = {
            "screen": [str(executable), "screen", str(screen), str(args.seconds), str(args.x), str(args.y), str(args.width), str(args.height)],
            "audio": [str(executable), "loopback-worker", str(audio), str(args.seconds)],
        }
        print("Recording the specified screen region and all system playback audio; no microphone input is selected.", flush=True)
        coordinate(commands, args.seconds, notify=lambda message: print(message, flush=True))
        print("Capture finished. Audit timestamps and flags before interpreting results.")
        return 0
    except (OSError, RuntimeError) as error:
        print(f"Capture failed: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("Capture interrupted; partial files remain.", file=sys.stderr)
        return 130


if __name__ == "__main__":
    sys.exit(main())

