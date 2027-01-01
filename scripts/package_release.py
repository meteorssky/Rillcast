"""Build the portable Windows release: python scripts/package_release.py <output directory>

Produces Rillcast-v<version>-windows-x64.zip and its .sha256 file. Run `npm ci --ignore-scripts
--prefix experiments/webview` first. Uses only the standard library.
"""

import hashlib
import json
import os
import re
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = "x86_64-pc-windows-msvc"
HLS = ROOT / "experiments/webview/node_modules/hls.js"
# License texts for shipped code whose package does not contain one.
EXTRA_LICENSES = ROOT / "scripts/licenses"
LICENSE_FILE = re.compile(r"^(licen[sc]e|copying|notice|unlicense)", re.IGNORECASE)

README = """Rillcast {version} (Windows x64, portable)

1. Extract the whole folder, then double-click Rillcast.exe.
2. Requires Windows 10 or 11 with the Microsoft Edge WebView2 Runtime.
3. Settings, logs and downloads are kept in the data folder next to Rillcast.exe.
   Sign-in tokens are kept in Windows Credential Manager.

1. 解壓縮整個資料夾，再雙擊 Rillcast.exe。
2. 需要 Windows 10 或 11，以及 Microsoft Edge WebView2 Runtime。
3. 設定、日誌與下載檔案存放在 Rillcast.exe 旁的 data 資料夾；
   登入權杖存放在 Windows 認證管理員。

https://github.com/meteorssky/Rillcast
"""


def cargo_json(*args):
    command = ["cargo", "metadata", "--format-version", "1", "--locked", *args]
    return json.loads(subprocess.check_output(command, cwd=ROOT))


def release_flags(cargo_home):
    """Link the C runtime statically and keep local paths out of the executable."""
    flags = ["-Ctarget-feature=+crt-static"]
    # The last matching prefix wins, so the most specific paths come last.
    for path, name in [(Path.home(), "home"), (cargo_home, "cargo"), (ROOT, "rillcast")]:
        flags.append(f"--remap-path-prefix={path}={name}")
    return "\x1f".join(flags)


def shipped_packages(metadata):
    """Third-party packages linked into rillcast-app, without dev and build dependencies."""
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    todo = [p["id"] for p in metadata["packages"] if p["name"] == "rillcast-app"]
    seen = set()
    while todo:
        package_id = todo.pop()
        if package_id in seen:
            continue
        seen.add(package_id)
        todo += [
            dep["pkg"]
            for dep in nodes[package_id]["deps"]
            if any(kind["kind"] is None for kind in dep["dep_kinds"])
        ]
    shipped = [packages[i] for i in seen if packages[i]["source"]]
    return sorted(shipped, key=lambda p: (p["name"], p["version"]))


def license_texts(directory):
    return [
        path.read_text(encoding="utf-8", errors="replace").strip()
        for path in sorted(directory.iterdir())
        if path.is_file() and LICENSE_FILE.match(path.name)
    ]


def notices(packages):
    hls = json.loads((HLS / "package.json").read_text(encoding="utf-8"))
    entries = [(f"hls.js {hls['version']}", hls["license"], HLS)]
    for package in packages:
        name = f"{package['name']} {package['version']}"
        entries.append((name, package["license"], Path(package["manifest_path"]).parent))
    extra = {p.stem: p.read_text(encoding="utf-8").strip() for p in EXTRA_LICENSES.iterdir()}
    # Most packages share the same few texts, so each text is printed once.
    loader = "Microsoft WebView2 Loader"
    by_text = {extra["webview2-loader"]: [loader]}
    for name, expression, directory in entries:
        found = license_texts(directory)
        if not found and name.startswith("webview2-com"):
            found = [extra["webview2-com"]]
        if not found:
            sys.exit(f"{name} has no license file; add its text to {EXTRA_LICENSES}")
        for text in found:
            by_text.setdefault(text, []).append(name)
    lines = ["Third-party software in Rillcast", ""]
    lines += [f"{name}: {expression}" for name, expression, _ in entries]
    lines += [f"{loader}: BSD-3-Clause", "Rust standard library: MIT OR Apache-2.0"]
    for text, names in by_text.items():
        lines += ["", "=" * 78, "Applies to: " + ", ".join(names), "", text]
    return "\n".join(lines) + "\n"


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = Path(sys.argv[1]).resolve()
    out.mkdir(parents=True, exist_ok=True)

    metadata = cargo_json("--filter-platform", TARGET)
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "rillcast-app")
    cargo_home = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
    env = {**os.environ, "CARGO_ENCODED_RUSTFLAGS": release_flags(cargo_home)}
    subprocess.check_call(
        ["cargo", "build", "--release", "--locked", "-p", "rillcast-app", "--target", TARGET],
        cwd=ROOT,
        env=env,
    )
    exe = Path(metadata["target_directory"]) / TARGET / "release/rillcast-app.exe"
    binary = exe.read_bytes()
    for private in {str(Path.home()), Path.home().as_posix()}:
        if private.lower().encode() in binary.lower():
            sys.exit("the executable contains the local user path")
    if b"VCRUNTIME140" in binary:
        sys.exit("the executable needs the Visual C++ runtime")

    text = notices(shipped_packages(metadata))
    name = f"Rillcast-v{version}-windows-x64"
    files = {
        "Rillcast.exe": binary,
        "hls.min.js": (HLS / "dist/hls.min.js").read_bytes(),
        "portable.txt": b"",
        "README.txt": README.format(version=version).encode("utf-8-sig"),
        "LICENSE.txt": (ROOT / "LICENSE").read_bytes(),
        "THIRD-PARTY-NOTICES.txt": text.encode("utf-8"),
    }
    archive = out / f"{name}.zip"
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as bundle:
        for file, content in files.items():
            bundle.writestr(f"{name}/{file}", content)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    (out / f"{name}.zip.sha256").write_text(f"{digest}  {archive.name}\n", encoding="ascii")
    print(f"{archive}\nsha256 {digest}")


if __name__ == "__main__":
    main()
