"""Shared product-version invariants. No changes to spec/versions.json."""

import json
import re
import subprocess
import time
import tomllib
from datetime import datetime, timedelta, timezone
from pathlib import Path

REPO = "corintai/Codel"
CRATES = ("codel-lang", "codel-compiler", "codel-engine", "codel-connectors", "codel-inference", "codel-runtime", "codel")
VERSION = Path("version.json")
PYTHON = Path("packages/codel-sdk-python/pyproject.toml")
NODE = Path("packages/codel-sdk-typescript")
SHANGHAI = timezone(timedelta(hours=8))


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def parse(value):
    require(
        isinstance(value, str) and re.fullmatch(r"(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}", value),
        f"Expected a stable X.Y.Z version, got {value!r}",
    )
    return tuple(map(int, value.split(".")))


def bump(version, kind):
    x, y, z = parse(version)
    return {"major": f"{x + 1}.0.0", "minor": f"{x}.{y + 1}.0", "patch": f"{x}.{y}.{z + 1}"}[kind]


def validate(data, initial=False):
    parse(data["version"])
    build = data["build"]
    require(type(build) is int, "Build must be an integer")
    if initial and build == 0 and data["date"] is None and data["changelog"] == []:
        return
    require(len(str(build)) == 12, "Build must have 12 digits")
    dt = datetime.strptime(str(build), "%Y%m%d%H%M")
    require(data["date"] == dt.date().isoformat(), "Build and date disagree")
    lines = data["changelog"]
    require(
        isinstance(lines, list)
        and all(isinstance(line, str) for line in lines)
        and "\n".join(lines).strip(),
        "Empty or invalid changelog",
    )


def metadata(version, notes, previous):
    while True:
        now = datetime.now(SHANGHAI)
        build = int(now.strftime("%Y%m%d%H%M"))
        require(build >= previous, "System time predates the last build")
        if build > previous:
            break
        time.sleep(60 - now.second)
    data = {
        "version": version,
        "build": build,
        "date": now.date().isoformat(),
        "changelog": notes.strip("\n").split("\n"),
    }
    validate(data)
    return data


def replacements(data):
    """Produce only the release-owned edits. Keep dependency versions intact."""
    old = json.loads(VERSION.read_text())["version"]
    new = data["version"]
    changed = {VERSION: json.dumps(data, ensure_ascii=False, indent=2) + "\n"}
    for path in (Path("Cargo.toml"), PYTHON):
        text = path.read_text()
        require(f'version = "{old}"' in text, f"Version drift in {path}")
        text = text.replace(f'version = "{old}"', f'version = "{new}"', 1)
        if path.name == "Cargo.toml":
            text = text.replace(
                f'version = "={old}", path = "packages/', f'version = "={new}", path = "packages/'
            )
        changed[path] = text
    lock = Path("Cargo.lock")
    modules = (*CRATES, "codel-ffi", "codel-cli", "codel-adapter-contract", "codel-plugin-host")
    text = lock.read_text()
    for name in modules:
        key = f'name = "{name}"\nversion = '
        require(key + f'"{old}"' in text, f"Version drift in {lock} for {name}")
        text = text.replace(key + f'"{old}"', key + f'"{new}"')
    changed[lock] = text
    for file in ("package.json", "package-lock.json"):
        path = NODE / file
        if new == old:
            continue
        obj = json.loads(path.read_text())
        obj["version"] = new
        if file == "package-lock.json":
            obj["packages"][""]["version"] = new
        changed[path] = json.dumps(obj, indent=2, ensure_ascii=False) + "\n"
    return {p: text for p, text in changed.items() if text != p.read_text()}


def check():
    data = json.loads(VERSION.read_text())
    validate(data, initial=True)
    v = data["version"]
    workspace = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]
    npm = json.loads((NODE / "package.json").read_text())
    lock = json.loads((NODE / "package-lock.json").read_text())
    require(
        v
        == workspace["package"]["version"]
        == npm["version"]
        == lock["version"]
        == lock["packages"][""]["version"]
        == tomllib.loads(PYTHON.read_text())["project"]["version"],
        "Inconsistent package versions",
    )
    for crate in CRATES:
        require(workspace["dependencies"][crate]["version"] == "=" + v, f"Check {crate} version")
    subprocess.run(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        stdout=subprocess.DEVNULL,
        check=True,
    )
    return data


if __name__ == "__main__":
    check()
