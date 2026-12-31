"""Check the tagged commit, assemble one immutable set, and reuse it on retries."""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

from bindings import PLATFORMS
from github import api, baseline, check_mode, git, green, latest, release_for, releases
from version import CRATES, REPO, VERSION, check, parse, require, validate

DIST = Path("dist")
SUMS = DIST / "SHA256SUMS"
MANIFEST = DIST / "release-manifest.json"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def guard(data, sha, *, promoting=False):
    validate(data)
    tag = "v" + data["version"]
    recovery = os.environ["GITHUB_REF"] == "refs/heads/main"
    if recovery:
        require(sha == git("rev-parse", "origin/main"), "Recovery must use current main")
        green(sha)
        sha = os.environ["EXPECTED_SHA"]
    else:
        require(os.environ["GITHUB_REF"] == "refs/tags/" + tag, "Unexpected release ref")
    require(
        git("rev-parse", f"refs/tags/{tag}^{{commit}}") == sha == os.environ["EXPECTED_SHA"]
        and data["version"] == os.environ["EXPECTED_VERSION"]
        and str(data["build"]) == os.environ["EXPECTED_BUILD"],
        "Mismatched release inputs",
    )
    git("merge-base", "--is-ancestor", sha, "origin/main")
    require(json.loads(git("show", f"{sha}:version.json")) == data, "Tag metadata mismatch")
    require(json.loads(git("show", "origin/main:version.json")) == data, "Superseded release")
    if recovery:
        changes = git("diff", "--name-only", "--no-renames", sha, "origin/main").splitlines()
        require(
            all(
                path.startswith("scripts/release/")
                or path in {".github/workflows/release.yml", "docs/runbooks/releasing.md"}
                for path in changes
            ),
            "Recovery permits only changes to publication tooling and its runbook",
        )
    rows = releases()
    existing = release_for(rows, tag)
    last = latest(rows)
    previous = baseline(last, sha)
    published = last == tag
    if published:
        require(previous == data, "Public release metadata changed")
    elif previous:
        require(
            parse(data["version"]) > parse(previous["version"]) and data["build"] > previous["build"],
            "Release must advance",
        )
    green(sha)
    reuse = False
    if existing:
        require(not existing["prerelease"], "Cannot promote a prerelease")
        require(existing["draft"] == (not published), "Release changed during validation")
        names = {asset["name"] for asset in existing["assets"]}
        reuse = SUMS.name in names
        if reuse:
            check_mode(names, os.environ.get("GITHUB_ONLY") == "true")
    require(not promoting or reuse, "Promotion requires a frozen release with SHA256SUMS")
    require(not published or reuse, "Public release must have frozen assets")
    require(not recovery or reuse, "Recovery requires a verified draft or release with SHA256SUMS")
    with open(os.environ["GITHUB_OUTPUT"], "a") as out:
        print("reuse=" + str(reuse).lower(), file=out)
    return published


def promote(data, sha):
    """Publish the verified CLI before any registry upload. Reruns reuse its assets."""
    published = guard(data, sha, promoting=True)
    verify(data, os.environ["EXPECTED_SHA"])
    tag = "v" + data["version"]
    # Registry retries must never promote an intentionally non-Latest public release.
    if not published:
        subprocess.run([
            "gh", "release", "edit", tag, "-R", REPO, "--verify-tag", "--draft=false", "--latest"
        ], check=True)
    for attempt in range(5):
        if attempt:
            time.sleep(3)
        try:
            actual = api("releases/latest")["tag_name"]
        except subprocess.CalledProcessError:
            if attempt == 4:
                raise
            continue
        if actual == tag:
            return
    raise SystemExit(f"Expected GitHub Latest {tag}, got {actual}. Inspect the release before retrying.")


def payload(version):
    names = {"version.json", "RELEASE_NOTES.md"}
    for platform in PLATFORMS:
        names.add(f"codel-cli-{version}-{platform}.tar.gz")
        names.add(f"codel-cli-{version}-{platform}-full.tar.gz")
    if os.environ.get("GITHUB_ONLY") == "true":
        return sorted(names)
    names.add(f"corint-codel-{version}.tgz")
    names.add(f"corint-codel-cli-{version}.tgz")
    names.update(f"{name}-{version}.crate" for name in CRATES)
    for platform in PLATFORMS:
        names.add(f"corint-codel-{platform}-{version}.tgz")
        names.add(f"corint-codel-cli-{platform}-{version}.tgz")
        os_name, cpu = platform.split("-")
        prefix = "manylinux" if os_name == "linux" else "macosx"
        arch = "x86_64" if cpu == "x64" else ("arm64" if os_name == "darwin" else "aarch64")
        wheels = list(DIST.glob(f"corint_codel-{version}-py3-none-{prefix}*_{arch}.whl"))
        require(len(wheels) == 1, f"Expected one {platform} wheel, got {wheels}")
        names.add(wheels[0].name)
    return sorted(names)


def manifest(data, sha):
    require((DIST / VERSION).read_bytes() == VERSION.read_bytes(), "Metadata drift")
    return {
        "version": data["version"],
        "build": data["build"],
        "commit": sha,
        "artifacts": [{"file": f, "sha256": digest(DIST / f)} for f in payload(data["version"])],
    }


def checksums(meta):
    files = [x["file"] for x in meta["artifacts"]] + [MANIFEST.name]
    return "".join(f"{digest(DIST / f)}  {f}\n" for f in files)


def verify(data, sha):
    check_mode((p.name for p in DIST.iterdir()), os.environ.get("GITHUB_ONLY") == "true")
    meta = manifest(data, sha)
    require(
        json.loads(MANIFEST.read_text()) == meta and SUMS.read_text() == checksums(meta),
        "Release checksum, version or commit mismatch",
    )
    expected = {x["file"] for x in meta["artifacts"]} | {MANIFEST.name, SUMS.name}
    require({p.name for p in DIST.iterdir()} == expected, "Unexpected release assets")


def draft(data, sha):
    tag = "v" + data["version"]
    shutil.copy(VERSION, DIST)
    notes = DIST / "RELEASE_NOTES.md"
    install = f"curl -fsSL https://raw.githubusercontent.com/corintai/Codel/{tag}/scripts/install.sh | bash -s -- --version {data['version']}"
    lines = [
        *data["changelog"], "", "## Installation", "",
        f"- Standard CLI `{install}`",
        f"- Full CLI `{install} --full`",
        "- Run `codel capabilities` to check installed connectors and `codel playground --examples` to try them.",
        "- Standalone installations support `codel upgrade --full` and `codel upgrade --standard` at the same version.",
        "- CLI downloads and SHA256SUMS are attached below.",
        "- Standard CLI via Homebrew after the tap syncs `brew install corintai/tap/codel`.",
    ]
    if os.environ.get("GITHUB_ONLY") != "true":
        lines.extend([
            "", "## Package registries", "",
            "Registry packages publish separately after the CLI. Check availability before installing.", "",
            f"- CLI via npm `npm install -g @corint/codel-cli@{data['version']}`",
            f"- Rust SDK `cargo add codel@{data['version']}`",
            f"- Python SDK `pip install corint-codel=={data['version']}`",
            f"- TypeScript SDK `npm install @corint/codel@{data['version']}`",
            "- Full CLI archives are exclusive to GitHub Releases. npm, Homebrew and PyPI distribute Standard.",
        ])
    notes.write_text("\n".join(lines) + "\n")
    meta = manifest(data, sha)
    MANIFEST.write_text(json.dumps(meta, indent=2) + "\n")
    SUMS.write_text(checksums(meta))
    verify(data, sha)
    info = release_for(releases(), tag)
    if info:
        require(
            info["draft"] and not info["prerelease"] and all(a["name"] != SUMS.name for a in info["assets"]),
            "Refusing to replace a complete or public release",
        )
        # Only interrupted drafts can reach this point. Never overwrite existing files.
        for asset in info["assets"]:
            path = DIST / asset["name"]
            require(
                path.parent == DIST
                and path.is_file()
                and asset.get("digest") == "sha256:" + digest(path),
                "Interrupted draft differs. Inspect it before retrying.",
            )
        uploaded = {a["name"] for a in info["assets"]}
    else:
        subprocess.run(
            [
                "gh",
                "release",
                "create",
                tag,
                "-R",
                REPO,
                "--verify-tag",
                "--draft",
                "--title",
                f"Codel {tag}",
                "--notes-file",
                notes,
            ],
            check=True,
        )
        uploaded = set()
    remaining = [p for p in DIST.iterdir() if p != SUMS and p.name not in uploaded]
    if remaining:
        subprocess.run(["gh", "release", "upload", tag, "-R", REPO, *remaining], check=True)
    subprocess.run(["gh", "release", "upload", tag, "-R", REPO, SUMS], check=True)


if __name__ == "__main__":
    action = {"guard": guard, "draft": draft, "verify": verify, "promote": promote}[sys.argv[1]]
    action(check(), git("rev-parse", "HEAD"))
