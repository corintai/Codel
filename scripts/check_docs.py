"""Check the checkout and the offline CLI layout without executing commands from Markdown."""

import argparse
import json
import os
import re
import shutil
import subprocess
from functools import lru_cache
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import unquote, urlsplit

from release.check_bundle import check as check_bundle

ROOT = Path(__file__).resolve().parents[1]
FENCE = re.compile(r"^ *(```|~~~)([^\n]*)\n(.*?)^ *\1 *$", re.M | re.S)
LINK = re.compile(
    r"""\]\(\s*<?([^\s)>]+)>?(?:[ \t]+["'][^\n]*?["'])?\s*\)"""
    r"""|^ {0,3}\[[^\]\n]+\]:[ \t]*<?([^\s>]+)"""
    r"""|<(?:a|img)\s+[^>]*?(?:href|src)=["']([^"']+)["']"""
    r"""|<(https?://[^>\s]+)>""", re.M | re.I
)
GITHUB_MAIN = re.compile(
    r"/corintai/Codel/(blob|tree|raw)/(?:refs/heads/)?(?:main|HEAD)(?:/(.*))?", re.I
)
DOC_SUFFIXES = {".md", ".mdx", ".markdown", ".mdown", ".mkd", ".rst", ".adoc", ".asciidoc"}
CLI_README = "docs/packages/cli/README.md"
PACKAGE_DOCS = {
    CLI_README, "docs/packages/README.md", "docs/packages/cli-npm/README.md",
    "docs/packages/cli-npm/legacy.md", "docs/packages/typescript/README.md",
    "docs/packages/python/README.md",
}
COMMAND = re.compile(
    r"^ *(?:\(cd \S+ && )?(?:\.\./)*(?:target/(?:debug|release)/)?"
    r"codel (?:--home \S+ )?([a-z][\w-]*)(.*)", re.M
)
OPTIONS = re.compile(r"(?<!\S)--?[a-zA-Z][\w-]*\b")


def prose(text):
    return FENCE.sub(lambda m: "\n" * m[0].count("\n"), text)


def headings(path):
    body = prose(path.read_text())
    result = set(re.findall(r'<a (?:id|name)="([^"]+)"', body))
    for title in re.findall(r"^#+ (.+)$", body, re.M):
        title = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", title)
        result.add(re.sub(r"[^\w -]", "", title.strip().lower()).replace(" ", "-"))
    return result


def is_docs_archive(name):
    name = name.casefold()
    return name == "docs/archive" or name.startswith("docs/archive/")


def documents(root):
    """Check both the proposed Git tree and new, unignored files."""
    def listed(*args):
        raw = subprocess.check_output(["git", "ls-files", "-z", *args], cwd=root)
        return {os.fsdecode(item) for item in raw.split(b"\0") if item}

    tracked = listed("--cached")
    missing = sorted(PACKAGE_DOCS - tracked)
    if missing:
        raise ValueError("Package documentation missing from the Git index: " + ", ".join(missing))
    for name in sorted(tracked | listed("--others", "--exclude-standard")):
        # Check the directory itself, including symlinks, assets and placeholders.
        if is_docs_archive(name):
            raise ValueError(f"{name}: keep superseded proposals in Git history and stage the removal")
        path = root / name
        if path.suffix.lower() not in DOC_SUFFIXES and path.name.lower() != "readme":
            continue
        if path.is_symlink():
            raise ValueError(f"{name}: documentation must be a regular file")
        if name not in ("README.md", "AGENTS.md") and not name.startswith(("docs/", "spec/", "skills/")):
            raise ValueError(f"{name}: keep project documentation under docs/ and stage the removal")
        if not path.is_file():
            raise ValueError(f"{name}: missing documentation file (stage deletions with git add -u)")
        yield name


def repository_link(url, name, fragment):
    if url.hostname == "raw.githubusercontent.com":
        name = re.sub(r"^(/corintai/Codel/)", r"\1raw/", name, count=1, flags=re.I)
    elif url.hostname != "github.com":
        return True
    main = GITHUB_MAIN.fullmatch(name)
    if not main:
        return True
    kind, name = main.groups()
    name = (name or "").rstrip("/")
    if is_docs_archive(name):
        return False
    if kind.lower() == "tree" and fragment:
        name = (name + "/" if name else "") + "README.md"
    # Git's path spelling is authoritative even on case-insensitive filesystems.
    tracked = set(os.fsdecode(p) for p in subprocess.check_output(
        ["git", "ls-files", "--cached", "-z"], cwd=ROOT).split(b"\0") if p)
    target = (ROOT / name).resolve()
    if not target.is_relative_to(ROOT):
        return False
    if kind.lower() == "tree" and not fragment:
        return target.is_dir() and (not name or any(p.startswith(name + "/") for p in tracked))
    return (name in tracked and target.is_file() and
            (not fragment or target.suffix.lower() not in DOC_SUFFIXES or fragment in headings(target)))


def valid_link(path, href, boundary, *, standalone=False, offline=False):
    url = urlsplit(href)
    name, fragment = unquote(url.path), unquote(url.fragment)
    if url.scheme in ("https", "http", "mailto"):
        return not offline and repository_link(url, name, fragment)
    if url.scheme or url.netloc or name.startswith("/") or (standalone and not href.startswith("#")):
        return False
    local = path.parent / name if name else path
    # An ignored copy or symlink must not make a retired path look valid.
    if is_docs_archive(Path(os.path.relpath(local, boundary)).as_posix()):
        return False
    target = local.resolve()
    if not target.is_relative_to(boundary) or not target.exists():
        return False
    if is_docs_archive(target.relative_to(boundary).as_posix()):
        return False
    if fragment and target.is_dir():
        target = (target / "README.md").resolve()
        if not target.is_relative_to(boundary) or not target.is_file():
            return False
    return not fragment or target.suffix.lower() not in DOC_SUFFIXES or fragment in headings(target)


def links(path, boundary, *, standalone=False, offline=False):
    body = prose(path.read_text())
    for match in LINK.finditer(body):
        href = next(value for value in match.groups() if value)
        if not valid_link(path, href, boundary, standalone=standalone, offline=offline):
            line = body.count("\n", 0, match.start()) + 1
            raise ValueError(f"{path}:{line}: unresolved link {href}")


def check_document(name, bundle):
    path = ROOT / name
    if name == CLI_README:
        # The archive README can address the exported spec and toolkit.
        readme = bundle / "README.md"
        shutil.copyfile(path, readme)
        links(readme, bundle)
    else:
        links(path, ROOT, standalone=name.startswith("docs/packages/"))


def schema_refs(path, node, boundary):
    if isinstance(node, dict):
        if "$ref" in node:
            name, _, pointer = node["$ref"].partition("#")
            target = (path.parent / name).resolve() if name else path
            if not target.is_relative_to(boundary):
                raise ValueError(f"{path}: external schema reference {name}")
            value = json.loads(target.read_text())
            for key in pointer.split("/")[1:]:
                key = key.replace("~1", "/").replace("~0", "~")
                value = value[int(key) if isinstance(value, list) else key]
        for child in node.values():
            schema_refs(path, child, boundary)
    elif isinstance(node, list):
        for child in node:
            schema_refs(path, child, boundary)


def check(cli, tmp):
    def run(*args):
        return subprocess.check_output(
            [cli, *args], cwd=ROOT, text=True, timeout=30,
            env=dict(os.environ, CODEL_HOME=str(tmp / "home"), CODEL_NO_DAEMON="1"),
        )

    @lru_cache(None)
    def options(*command):
        return set(OPTIONS.findall(run(*command, "--help")))

    # Validate the Git inventory before building the offline layout.
    names = list(documents(ROOT))
    bundle = tmp / "offline"
    spec = bundle / "spec"
    toolkit = bundle / "skills/codel-toolkit"
    run("spec", "--export", spec)
    run("skill", "--export", toolkit)
    for directory in (spec, toolkit):
        original = ROOT / directory.relative_to(bundle)
        check_bundle(original, directory)
        for path in directory.rglob("*.md"):
            links(path, spec if directory == spec else bundle, offline=True)
    for path in spec.rglob("*.json"):
        schema_refs(path, json.loads(path.read_text()), spec)
    counts = dict(documents=0, commands=0, resources=0)
    for name in names:
        path = ROOT / name
        check_document(name, bundle)
        counts["documents"] += 1
        if name.startswith("spec/"):
            continue
        for block in FENCE.finditer(path.read_text()):
            language, content = block[2].strip(), block[3]
            if language == "yaml" and content.startswith("provider:\n"):
                example = tmp / "example.yaml"
                example.write_text(content)
                try:
                    run("catalog", "list", "--offline", "--resources", example)
                except subprocess.CalledProcessError as exc:
                    raise ValueError(f"{name}: invalid resource configuration example") from exc
                counts["resources"] += 1
            if language not in ("sh", "bash", "shell"):
                continue
            for command, args in COMMAND.findall(content.replace("\\\n", " ")):
                words = [command]
                if command in ("catalog", "daemon", "plugin") and args.strip():
                    words.append(args.split()[0])
                flags = set(OPTIONS.findall(args.partition("#")[0]))
                unknown = flags - options(*words)
                if unknown:
                    raise ValueError(f"{name}: unknown {command} options {sorted(unknown)}")
                counts["commands"] += 1

    resources = "examples/config/risk/resources.yaml"
    generated = tmp / "export.json"
    run("catalog", "export", "--offline", "--resources", resources, "--output", generated)
    compile_args = ("compile", "--offline", "-p", "examples/policies/risk")
    if json.loads(run(*compile_args, "--resources", resources))["catalog_revision"] != json.loads(generated.read_bytes())["revision"]:
        raise ValueError("Resource configuration and exported contracts disagree")
    print("Checked documentation, offline bundle and risk Catalog", counts)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=ROOT / "target/debug/codel")
    with TemporaryDirectory() as folder:
        check(parser.parse_args().cli.resolve(), Path(folder).resolve())
