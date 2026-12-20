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
from urllib.parse import unquote

from release.check_bundle import check as check_bundle

ROOT = Path(__file__).resolve().parents[1]
FENCE = re.compile(r"^ *(```|~~~)([^\n]*)\n(.*?)^ *\1 *$", re.M | re.S)
LINK = re.compile(r'\]\(([^)\s]+)\)|<img [^>]*src="([^"]+)"')
COMMAND = re.compile(
    r"^ *(?:\(cd \S+ && )?(?:\.\./)*(?:target/(?:debug|release)/)?"
    r"codel (?:--home \S+ )?([a-z][\w-]*)(.*)", re.M
)
OPTIONS = re.compile(r"(?<!\S)--?[a-zA-Z][\w-]*\b")


def prose(text):
    return FENCE.sub(lambda m: "\n" * m[0].count("\n"), text)


@lru_cache(None)
def headings(path):
    body = prose(path.read_text())
    result = set(re.findall(r'<a (?:id|name)="([^"]+)"', body))
    for title in re.findall(r"^#+ (.+)$", body, re.M):
        title = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", title)
        result.add(re.sub(r"[^\w -]", "", title.strip().lower()).replace(" ", "-"))
    return result


def links(path, boundary):
    body = prose(path.read_text())
    for match in LINK.finditer(body):
        href = match[1] or match[2]
        if re.match(r"^(https?://|mailto:)", href):
            continue
        name, _, fragment = unquote(href).partition("#")
        target = (path.parent / name).resolve() if name else path.resolve()
        if not target.is_relative_to(boundary) or not target.exists() or (
            fragment and target.suffix == ".md" and fragment not in headings(target)
        ):
            line = body.count("\n", 0, match.start()) + 1
            raise ValueError(f"{path}:{line}: unresolved link {href}")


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

    # In an archive the CLI README sits beside the executable. Exported
    # skills must work with just the matching spec, outside the source tree.
    bundle = tmp / "offline"
    spec = bundle / "spec"
    toolkit = bundle / "skills/codel-toolkit"
    run("spec", "--export", spec)
    run("skill", "--export", toolkit)
    for directory in (spec, toolkit):
        original = ROOT / directory.relative_to(bundle)
        check_bundle(original, directory)
        for path in directory.rglob("*.md"):
            links(path, spec if directory == spec else bundle)
    for path in spec.rglob("*.json"):
        schema_refs(path, json.loads(path.read_text()), spec)
    readme = bundle / "README.md"
    shutil.copyfile(ROOT / "packages/codel-cli/README.md", readme)
    links(readme, bundle)

    counts = dict(documents=0, commands=0, bindings=0)
    files = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "*.md"], cwd=ROOT)
    for name in files.decode().strip("\0").split("\0"):
        path = ROOT / name
        links(path, ROOT)
        counts["documents"] += 1
        if name.startswith(("docs/archive/", "spec/")):
            continue
        for block in FENCE.finditer(path.read_text()):
            language, content = block[2].strip(), block[3]
            if language == "yaml" and content.startswith("provider:\n"):
                example = tmp / "example.yaml"
                example.write_text(content)
                try:
                    run("catalog", "refresh", "--bindings", example)
                except subprocess.CalledProcessError as exc:
                    raise ValueError(f"{name}: invalid binding example") from exc
                counts["bindings"] += 1
            if language not in ("sh", "bash", "shell"):
                continue
            for command, args in COMMAND.findall(content.replace("\\\n", " ")):
                words = [command]
                if command in ("catalog", "daemon") and args.strip():
                    words.append(args.split()[0])
                flags = set(OPTIONS.findall(args.partition("#")[0]))
                unknown = flags - options(*words)
                if unknown:
                    raise ValueError(f"{name}: unknown {command} options {sorted(unknown)}")
                counts["commands"] += 1

    run("catalog", "refresh", "--bindings", "examples/config/risk/bindings.yaml")
    generated = tmp / "home/catalog.json"
    snapshot = ROOT / "examples/config/risk/catalog.json"
    if json.loads(generated.read_text()) != json.loads(snapshot.read_text()):
        raise ValueError("Regenerate the risk Catalog from its bindings")
    run("compile", "-p", "examples/policies/risk", "--catalog", generated)
    print("Checked documentation, offline bundle and risk Catalog", counts)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=ROOT / "target/debug/codel")
    with TemporaryDirectory() as folder:
        check(parser.parse_args().cli.resolve(), Path(folder).resolve())
