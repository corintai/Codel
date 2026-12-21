"""Compare installed documents with the release checkout, including nested schemas."""

import argparse
from importlib.metadata import metadata
from pathlib import Path


def documents(root):
    return {
        path.relative_to(root): path.read_bytes()
        for path in root.rglob("*")
        if path.is_file() and not any(part.startswith(".") for part in path.relative_to(root).parts)
    }


def check(source, installed):
    expected, actual = documents(source), documents(installed)
    changed = sorted(p for p in expected.keys() | actual.keys() if expected.get(p) != actual.get(p))
    if not expected or changed:
        raise SystemExit(f"Incorrect bundle in {installed}: {', '.join(map(str, changed))}")


def check_python(info):
    expected = Path("docs/packages/python/README.md").read_text(encoding="utf-8")
    if (info.get("Description-Content-Type") != "text/markdown"
            or info.get("Description", "").rstrip() != expected.rstrip()):
        raise SystemExit("Installed Python project description differs from the release README")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--python", action="store_true")
    parser.add_argument("--source", type=Path, default=Path("."))
    parser.add_argument("--cli", action="store_true")
    parser.add_argument("roots", nargs="+", type=Path)
    args = parser.parse_args()
    if args.python:
        check_python(metadata("corint-codel"))
    for root in args.roots:
        check(args.source / "spec", root / "spec")
        if args.cli:
            check(args.source / "skills/codel-toolkit", root / "skills/codel-toolkit")
