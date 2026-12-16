"""Embedded adapter for optional image tools. Invoked once per batch, never for native PNGs."""

import hashlib
import json
import math
import os
import re
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

CACHE = Path.home() / ".cache/mdw"
IMAGES = CACHE / "img"
DIAGRAMS = CACHE / "mermaid"
DEADLINE = time.monotonic() + 65
MAX_BYTES = 100_000_000


def key(text):
    return hashlib.sha1(text.encode("utf-8")).hexdigest()


def dimensions(path):
    if not path or not path.is_file() or path.stat().st_size > MAX_BYTES:
        return None
    with path.open("rb") as f:
        header = f.read(24)
    if len(header) != 24 or header[:16] != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR":
        return None
    w, h = struct.unpack(">II", header[16:])
    return (w, h) if w and h else None


def run(cmd, seconds):
    remaining = min(seconds, DEADLINE - time.monotonic())
    if remaining <= 0:
        return False
    try:
        process = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        try:
            return process.wait(timeout=remaining) == 0
        except subprocess.TimeoutExpired:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
    except OSError:
        pass
    return False


def fetch(url, tmp):
    if os.getenv("MDW_IMG_REMOTE") != "1" or not re.match(
        r"^https?://", url, re.IGNORECASE
    ):
        return None
    dest = IMAGES / ("url-" + key(url))
    if dest.is_file() and 0 < dest.stat().st_size <= MAX_BYTES:
        return dest
    failed = dest.with_suffix(".fail")
    if failed.exists() and time.time() - failed.stat().st_mtime < 3600:
        return None
    part = tmp / dest.name
    if (
        run(
            [
                "curl",
                "-q",
                "--globoff",
                "--proto",
                "=http,https",
                "--proto-redir",
                "=http,https",
                "-fsSL",
                "--max-time",
                "6",
                "--max-filesize",
                str(MAX_BYTES),
                "-o",
                part,
                "--",
                url,
            ],
            8,
        )
        and part.exists()
        and 0 < part.stat().st_size <= MAX_BYTES
    ):
        part.replace(dest)
        return dest
    failed.touch()
    return None


def convert(path, pixels, tmp):
    info = path.stat()
    if not path.is_file() or info.st_size > MAX_BYTES:
        return None
    wh = dimensions(path)
    if wh and math.prod(wh) <= pixels:
        return path
    identity = f"{path}\0{info.st_mtime_ns}\0{info.st_size}"
    if pixels < 24_000_000:
        identity += f"\0{pixels}"
    dest = IMAGES / (key(identity) + ".png")
    old = dimensions(dest)
    if old and math.prod(old) <= pixels:
        return dest
    part = tmp / dest.name
    if not wh:
        with path.open("rb") as f:
            svg = b"<svg" in f.read(1024)
        if svg or path.suffix.lower() == ".svg":
            ok = run(["rsvg-convert", "-w", "1600", "-o", part, path], 15)
        elif shutil.which("sips"):
            ok = run(["sips", "-s", "format", "png", path, "--out", part], 15)
        else:
            ok = run(["magick", f"{path}[0]", "-resize", f"{pixels}@", part], 15)
        if not ok:
            return None
        wh = dimensions(part)
        if not wh:
            return None
        path = part
    if math.prod(wh) > pixels:
        # Keep the largest safe long edge, including for a tall scrolling page.
        edge = max(1, int(max(wh) * math.sqrt(pixels / math.prod(wh))) - 1)
        part = tmp / ("fit-" + dest.name)
        if shutil.which("sips"):
            ok = run(["sips", "-Z", str(edge), path, "--out", part], 30)
        else:
            ok = run(["magick", path, "-resize", f"{edge}x{edge}>", part], 30)
        wh = dimensions(part)
        if not ok or not wh or math.prod(wh) > pixels:
            return None
    part.replace(dest)
    return dest


LIGHT = {
    "accent": "#a14b10",
    "done": "#3f7049",
    "label": "#6e5596",
    "quiet": "#65617f",
    "rule": "#9893a5",
    "alert": "#9a4569",
    "link": "#1f5a73",
    "bg": "#faf4ed",
    "fg": "#575279",
}
DARK = {
    "accent": "#f6c177",
    "done": "#a8c98f",
    "label": "#c4a7e7",
    "quiet": "#a5a1bf",
    "rule": "#6e6a86",
    "alert": "#f07f9e",
    "link": "#9ccfd8",
    "bg": "#191724",
    "fg": "#e0def4",
}
MERMAID_ROLES = {
    "primary": "link",
    "success": "done",
    "warning": "accent",
    "error": "alert",
    "highlight": "label",
    "standard": "quiet",
}
MERMAID_TINT = 0.18  # a node fill is this share of its role ink over the page


def _mix(a, b, t):
    """#rrggbb that is t of color a laid over color b."""
    pa = [int(a[i : i + 2], 16) for i in (1, 3, 5)]
    pb = [int(b[i : i + 2], 16) for i in (1, 3, 5)]
    return "#" + "".join(f"{round(x * t + y * (1 - t)):02x}" for x, y in zip(pa, pb))


def mermaid_colors(pal):
    """{role: (fill, stroke, text)} for one palette column."""
    return {
        r: (_mix(pal[k], pal["bg"], MERMAID_TINT), pal[k], pal["fg"])
        for r, k in MERMAID_ROLES.items()
    }


def _mermaid_theme(pal):
    t = lambda k, s=MERMAID_TINT: _mix(pal[k], pal["bg"], s)
    v = {
        "background": pal["bg"],
        "dropShadow": "none",
        "fontFamily": "Helvetica, Arial, sans-serif",
        "primaryColor": t("quiet", 0.12),
        "primaryTextColor": pal["fg"],
        "primaryBorderColor": pal["rule"],
        "lineColor": pal["quiet"],
        "textColor": pal["fg"],
        "secondaryColor": t("link"),
        "tertiaryColor": t("done"),
        "edgeLabelBackground": t("quiet", 0.12),
        "clusterBkg": t("quiet", 0.06),
        "clusterBorder": pal["rule"],
        "actorBkg": t("quiet", 0.12),
        "actorBorder": pal["rule"],
        "actorTextColor": pal["fg"],
        "actorLineColor": pal["rule"],
        "signalColor": pal["fg"],
        "signalTextColor": pal["fg"],
        "labelBoxBkgColor": t("quiet", 0.12),
        "labelBoxBorderColor": pal["rule"],
        "labelTextColor": pal["fg"],
        "loopTextColor": pal["fg"],
        "noteBkgColor": t("accent"),
        "noteBorderColor": pal["accent"],
        "noteTextColor": pal["fg"],
        "activationBkgColor": t("link"),
        "activationBorderColor": pal["link"],
    }
    return {"theme": "base", "themeVariables": v}


def _mermaid_night_map(PAL):
    day = LIGHT
    dm, nm = mermaid_colors(day), mermaid_colors(PAL)
    pairs = {day["bg"]: PAL["bg"], day["fg"]: PAL["fg"]}
    for r in dm:
        pairs.update(zip(dm[r], nm[r]))
    return {k.lower(): v for k, v in pairs.items()}


def diagrams(jobs, dark, tmp):
    palette = DARK if dark else LIGHT
    remap = _mermaid_night_map(palette) if dark else {}
    theme = json.dumps(_mermaid_theme(palette), sort_keys=True)
    ready = {}
    pending = {}
    for i, (kind, source) in enumerate(jobs):
        if kind != "diagram":
            continue
        body = re.sub(r"%%\{.*?\}%%", "", source, flags=re.DOTALL).strip("\n")
        if remap:
            body = re.sub(
                r"#[\da-fA-F]{6}\b", lambda m: remap.get(m[0].lower(), m[0]), body
            )
        dest = DIAGRAMS / (key(body + "\0" + theme) + ".png")
        if dimensions(dest):
            ready[i] = dest
        elif (
            len(pending) < 64
            and "```" not in body
            and not re.search(
                r"(?i)\b(?:https?|file|ftp):|<img\b|\bimg\s*:|url\s*\(", body
            )
        ):
            pending[i] = (body, dest)
    if not pending or not shutil.which("mmdc"):
        return ready
    chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    opts = {
        "args": [
            "--disable-background-networking",
            "--host-resolver-rules=MAP * ~NOTFOUND",
            "--proxy-server=http://127.0.0.1:0",
            "--proxy-bypass-list=<-loopback>",
        ]
    }
    if Path(chrome).is_file():
        opts.update(executablePath=chrome, headless="shell")
    (tmp / "puppeteer.json").write_text(json.dumps(opts))
    (tmp / "theme.json").write_text(theme)
    src = tmp / "in.md"
    src.write_text(
        "\n\n".join(f"```mermaid\n{body}\n```" for body, _ in pending.values()),
        encoding="utf-8",
    )
    run(
        [
            "mmdc",
            "-q",
            "-i",
            src,
            "-o",
            tmp / "out.md",
            "-c",
            tmp / "theme.json",
            "-p",
            tmp / "puppeteer.json",
            "-e",
            "png",
            "-s",
            "2",
            "-b",
            "transparent",
        ],
        60,
    )
    for n, (i, (_, dest)) in enumerate(pending.items(), 1):
        output = tmp / f"out-{n}.png"
        if dimensions(output):
            output.replace(dest)
            ready[i] = dest
    return ready


def main(request):
    os.umask(0o077)
    jobs = request["jobs"]
    IMAGES.mkdir(parents=True, exist_ok=True)
    DIAGRAMS.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=CACHE) as work:
        tmp = Path(work)
        made = diagrams(jobs, request["dark"], tmp)
        output = []
        downloads = 0
        for i, (kind, target) in enumerate(jobs):
            path = None
            try:
                if kind == "diagram":
                    path = made.get(i)
                elif kind == "url" and downloads < 24:
                    downloads += 1
                    path = fetch(target, tmp)
                elif kind == "convert":
                    path = Path(target)
                if path:
                    path = convert(path, request["pixels"], tmp)
            except (OSError, ValueError):
                path = None
            output.append(str(path) if path else None)
        return output


if __name__ == "__main__":
    json.dump(main(json.load(sys.stdin)), sys.stdout)
