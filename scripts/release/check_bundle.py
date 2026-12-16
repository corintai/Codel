"""Compare installed documents with the release checkout, including nested schemas."""

import argparse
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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", action="store_true")
    parser.add_argument("roots", nargs="+", type=Path)
    args = parser.parse_args()
    for root in args.roots:
        check(Path("spec"), root / "spec")
        if args.cli:
            check(Path("skills/codel-toolkit"), root / "skills/codel-toolkit")
