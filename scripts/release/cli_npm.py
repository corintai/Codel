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
DOCS = Path("docs/packages/cli-npm")


def has_bundle(root):
    return all((root / item).is_file() for item in
               ("spec/README.md", "spec/versions.json", "skills/codel-toolkit/SKILL.md"))


def legacy_readme(version):
    return (DOCS / "legacy.md").read_text().replace("VERSION", version)


def verify_installed(root, version, current):
    modern = has_bundle(root)
    require(modern or parse(version) < parse(current), "Missing CLI offline bundle")
    expected = (DOCS / "README.md").read_bytes() if modern else legacy_readme(version).encode()
    require((root / "README.md").read_bytes() == expected, "Incorrect installed CLI README")
    return modern


def pack(archive, dest, version, platform):
    name = f"codel-cli-{version}-{platform}"
    meta = {
        "name": "@corint/codel-cli",
        "description": "Command-line tools for Codel decision policies",
        "version": version,
        "bin": {"codel": "codel.cjs"},
        "engines": {"node": ">=18"},
    }
    with tempfile.TemporaryDirectory() as tmp, tarfile.open(archive, "r:gz") as tar:
        work = Path(tmp)
        member = tar.getmember(f"{name}/codel")
        require(member.isfile(), f"Invalid executable in {archive}")
        binary = work / "codel"
        binary.write_bytes(tar.extractfile(member).read())
        binary.chmod(0o755)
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
        if has_bundle(work):
            readme = DOCS / "README.md"
        else:
            readme = work / "README.md"
            readme.write_text(legacy_readme(version))
        sources = [ENTRY / "codel.cjs", readme]
        sources.extend(work / directory for directory in ("spec", "skills") if (work / directory).is_dir())
        meta["files"] = [source.name for source in sources]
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
    parser.add_argument("--version", help="version of the archived release to backfill")
    parser.add_argument("--publish", action="store_true", help="publish a verified backfill to npm")
    args = parser.parse_args()
    if args.publish and not args.release_dir:
        parser.error("--publish requires --release-dir")
    out = Path(os.getenv("CODEL_DIST", "dist")).resolve()
    if args.version is not None and not args.release_dir:
        parser.error("--version requires --release-dir")
    version = args.version if args.version is not None else json.loads(VERSION.read_text())["version"]
    if args.release_dir:
        build(args.release_dir, out, version, PLATFORMS, args.release_dir / "SHA256SUMS")
        if args.publish:
            from publish import npm

            npm(version, "codel-cli", out)
    else:
        build(out, out, version, [args.platform], None)
