"""Package the exact release CLI for npm, including previously released binaries."""

import argparse
import hashlib
import json
import os
import tarfile
import tempfile
from pathlib import Path

from bindings import PLATFORMS, pack_node_packages
from version import VERSION, parse, require

ENTRY = Path("packages/codel-cli/npm")


def pack(archive, dest, version, platform):
    name = f"codel-cli-{version}-{platform}"
    meta = {
        "name": "@corint/codel-cli",
        "description": "Command-line tools for Codel decision policies",
        "version": version,
        "bin": {"codel": "codel.cjs"},
        "files": ["codel.cjs", "README.md"],
        "engines": {"node": ">=18"},
    }
    with tempfile.TemporaryDirectory() as tmp, tarfile.open(archive, "r:gz") as tar:
        work = Path(tmp)
        member = tar.getmember(f"{name}/codel")
        require(member.isfile(), f"Invalid executable in {archive}")
        binary = work / "codel"
        binary.write_bytes(tar.extractfile(member).read())
        binary.chmod(0o755)
        sources = [ENTRY / f for f in meta["files"]]
        # Backfills must use the verified release's documents, never the
        # current checkout. Older CLI archives contained only a binary.
        for entry in tar:
            path = Path(entry.name)
            if path.parts[:2] not in ((name, "spec"), (name, "skills")):
                continue
            if entry.isdir():
                continue
            require(entry.isfile() and ".." not in path.parts, f"Invalid asset {path}")
            file = work / path.relative_to(name)
            file.parent.mkdir(parents=True, exist_ok=True)
            with file.open("xb") as output:
                output.write(tar.extractfile(entry).read())
        for directory in ("spec", "skills"):
            if (work / directory).is_dir():
                sources.append(work / directory)
                meta["files"].append(directory)
        pack_node_packages(work, dest, meta, sources, platform, binary)


def build(source, dest, version, platforms, sums):
    parse(version)
    dest.mkdir(parents=True, exist_ok=True)
    for platform in platforms:
        archive = source / f"codel-cli-{version}-{platform}.tar.gz"
        checksums = sums or source / (archive.name + ".sha256")
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        entries = [line.split() for line in checksums.read_text().splitlines()]
        require(
            [row for row in entries if row[1:] == [archive.name]] == [[digest, archive.name]],
            f"Missing, duplicate or mismatched checksum for {archive.name}",
        )
        pack(archive, dest, version, platform)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--platform", choices=PLATFORMS, help="package a local CLI build")
    source.add_argument("--release-dir", type=Path, help="use four archives and SHA256SUMS")
    parser.add_argument("--publish", action="store_true", help="publish a verified backfill to npm")
    args = parser.parse_args()
    if args.publish and not args.release_dir:
        parser.error("--publish requires --release-dir")
    out = Path(os.getenv("CODEL_DIST", "dist")).resolve()
    version = json.loads(VERSION.read_text())["version"]
    if args.release_dir:
        build(args.release_dir, out, version, PLATFORMS, args.release_dir / "SHA256SUMS")
        if args.publish:
            from publish import npm

            npm(version, "codel-cli", out)
    else:
        build(out, out, version, [args.platform], None)
