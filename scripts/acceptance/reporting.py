"""Identify a checkout including local edits. Keep raw process logs private."""
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
from statistics import median
import subprocess


def snapshot(out):
    files = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"])
    root, out = Path.cwd().resolve(), out.resolve()
    digest = hashlib.sha256()
    for entry in sorted(set(files.split(b"\0")) - {b""}):
        path = Path(os.fsdecode(entry))
        if (root / path).is_relative_to(out):
            continue
        if path.is_symlink():
            content = b"link:" + os.fsencode(os.readlink(path))
        elif path.is_file():
            content = (b"exec:" if path.stat().st_mode & 0o111 else b"file:") + path.read_bytes()
        else:
            continue
        digest.update(entry + b"\0" + hashlib.sha256(content).digest())
    return digest.hexdigest()


def diagnostics(text):
    # Retain test identifiers and error categories. Omit requests, SQL, URLs,
    # environment values, arguments, source excerpts and exception messages.
    lines = []
    for line in text.splitlines():
        failed = (re.fullmatch(r"test ([\w:]+) \.\.\. FAILED", line)
                  or re.match(r"(?:FAIL|ERROR): (test_\w+) ", line))
        location = re.search(r"(?:panicked at |--> )?((?:packages|scripts|tests|examples)/[\w./-]+\.(?:rs|py)):(\d+)", line)
        error = re.match(r"^(?:error\[(E\d+)\]|([A-Za-z]+(?:Error|Exception))):", line)
        spawn = re.match(r"^cannot spawn upgrade fixture: Os \{ code: ([0-9]{1,5}), kind: ([A-Za-z]+),", line)
        if spawn:
            lines.append(f"Upgrade fixture spawn failed: {spawn[2]} (OS error {spawn[1]})")
        elif failed:
            lines.append(f"Failed test {failed[1]}")
        elif location:
            lines.append(f"{location[1]} line {location[2]}")
        elif error:
            lines.append(error[1] or error[2])
        elif re.fullmatch(r"test result: (?:ok|FAILED)\. [0-9a-z.; ]+", line):
            lines.append(line)
    return "\n".join(lines[-100:])


def shareable_log(out, row):
    # Reports and *.diagnostic.txt are uploaded together. Never publish raw logs.
    # The suite arguments and fuzz settings are in the run metadata.
    # Subprocess command lines can contain inline code or private arguments.
    row.pop("command", None)
    name = row.pop("log", None)
    if name and row["status"] == "failed":
        file = out / name
        excerpt = diagnostics(file.read_text(errors="replace")) if file.exists() else ""
        row["log"] = row["name"] + ".diagnostic.txt"
        (out / row["log"]).write_text(f"{row['name']} failed (exit {row.get('exit_code', 'unavailable')})\n"
                                      + excerpt + "\n")


def duration(seconds):
    if seconds < 60:
        return f"{seconds:.1f}s"
    minutes, seconds = divmod(round(seconds), 60)
    return f"{minutes}m {seconds:02d}s"


def estimate(argv, base=Path("dist/acceptance")):
    """Median of up to five recent successes on this platform for the same selection."""
    samples = []
    host = platform.platform()
    for path in base.glob("*/report.json"):
        try:
            data = json.loads(path.read_text())
            if (data.get("passed") is not True or data.get("platform") != host
                    or data.get("mode") != argv[0] or data.get("retries")):
                continue
            if data.get("arguments") != argv:
                # Older reports have no arguments. Only use them for fixed suites.
                if "arguments" in data or len(argv) > 1 or argv[0] in ("scenario", "stress", "all"):
                    continue
            seconds = data.get("elapsed_seconds")
            if seconds is None:
                seconds = sum(row.get("seconds", 0) for row in data["checks"])
            if seconds > 0 and math.isfinite(seconds):
                samples.append((path.stat().st_mtime, seconds))
        except (OSError, KeyError, TypeError, ValueError, AttributeError, OverflowError):
            continue
    return median(t for _, t in sorted(samples, reverse=True)[:5]) if samples else None
