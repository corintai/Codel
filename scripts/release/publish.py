"""Publish missing versions only. Repeating an upload must never mask a collision."""

import base64
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from artifacts import DIST, digest, verify
from bindings import PLATFORMS
from github import git
from version import CRATES, check, require


def fetch(url):
    try:
        req = Request(url, headers={"User-Agent": "Codel-Release (https://github.com/corintai/Codel)"})
        with urlopen(req, timeout=30) as response:
            return json.load(response)
    except HTTPError as exc:
        if exc.code == 404:
            return None
        raise


def matching(file, actual, expected):
    if actual is None:
        return False
    require(actual == expected, f"Registry content differs for {file.name}. Refusing to continue.")
    print("Verified", file.name, flush=True)
    return True


def wait_for(check_uploaded, *, attempts=24, interval=5):
    for _ in range(attempts):
        time.sleep(interval)
        if check_uploaded():
            return
    raise SystemExit("Registry update not visible yet. Retry with --resume.")


def rust(version):
    for name in CRATES:
        path = DIST / f"{name}-{version}.crate"
        expected = digest(path)

        def uploaded(name=name, path=path, expected=expected):
            info = fetch(f"https://crates.io/api/v1/crates/{name}/{version}")
            return matching(path, info["version"]["checksum"] if info else None, expected)

        if not uploaded():
            # Cargo uploads from a checkout. Confirm it reproduces the reviewed archive first.
            subprocess.run(["cargo", "package", "--locked", "--no-verify", "-p", name], check=True)
            require(digest(Path("target/package") / path.name) == expected, "Cargo package changed")
            subprocess.run(["cargo", "publish", "--locked", "--no-verify", "-p", name], check=True)
            wait_for(uploaded)


def npm(version, name="codel", dist=DIST):
    # New npm packages can remain in processing for several minutes.
    # Submit independent runtimes together, then verify all before publishing the SDK.
    def submit(suffix):
        path = dist / f"corint-{name}{suffix}-{version}.tgz"
        expected = "sha512-" + base64.b64encode(hashlib.sha512(path.read_bytes()).digest()).decode()

        def uploaded(suffix=suffix, path=path, expected=expected):
            info = fetch(f"https://registry.npmjs.org/@corint%2f{name}{suffix}")
            record = info and info["versions"].get(version)
            return matching(path, record["dist"]["integrity"] if record else None, expected)

        if not uploaded():
            # npm interprets dist/name.tgz as a GitHub owner/repository shorthand.
            subprocess.run(
                ["npm", "publish", path.resolve(), "--access", "public", "--ignore-scripts"],
                check=True,
            )
            return uploaded
        return None

    def wait_pending(checks):
        pending = [check for check in checks if check]

        def complete():
            pending[:] = [check for check in pending if not check()]
            return not pending

        if pending:
            wait_for(complete, attempts=80, interval=15)

    wait_pending([submit("-" + platform) for platform in PLATFORMS])
    wait_pending([submit("")])


def missing_wheels(version):
    info = fetch(f"https://pypi.org/pypi/corint-codel/{version}/json")
    records = {f["filename"]: f["digests"]["sha256"] for f in info["urls"]} if info else {}
    return [p for p in DIST.glob("*.whl") if not matching(p, records.get(p.name), digest(p))]


def python(version):
    missing = missing_wheels(version)
    out = Path("pending-wheels")
    out.mkdir()
    for p in missing:
        shutil.copy(p, out)
    with open(os.environ["GITHUB_OUTPUT"], "a") as file:
        print(f"pending={len(missing)}", file=file)


if __name__ == "__main__":
    data = check()
    verify(data, git("rev-parse", "HEAD"))
    if sys.argv[1] == "npm-cli":
        npm(data["version"], "codel-cli")
    elif sys.argv[1] == "verify-python":
        wait_for(lambda: not missing_wheels(data["version"]))
    else:
        {"rust": rust, "npm": npm, "python": python}[sys.argv[1]](data["version"])
