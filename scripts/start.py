"""Start the local Codel Playground web app."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

from examples.quickstart.engine import build
from examples.quickstart.main import resolve_cli
from web.server import compatible_cli, serve


def build_web():
    web = Path("web")
    modules = web / "node_modules"
    installed = modules / ".package-lock.json"
    lock = web / "package-lock.json"
    if (not installed.is_file() or installed.stat().st_mtime_ns < lock.stat().st_mtime_ns
            or not all((modules / ".bin" / tool).exists() for tool in ("tsc", "vite"))):
        subprocess.run(["npm", "--prefix", "web", "ci"], check=True)
    subprocess.run(["npm", "--prefix", "web", "run", "build"], check=True)


def select_cli(requested):
    if requested is not None:
        cli = resolve_cli(requested)
        if not cli or not cli.is_file() or not os.access(cli, os.X_OK):
            raise ValueError(f"Not an executable: {requested}")
        if not compatible_cli(cli):
            raise ValueError(f"{cli} is incompatible with Playground. Omit --cli to select a compatible CLI.")
        return cli

    installed = shutil.which("codel")
    if installed:
        cli = Path(installed).absolute()
        if compatible_cli(cli):
            return cli
        print(f"{cli} is incompatible with Playground. Building from source.", flush=True)
    if not shutil.which("cargo"):
        raise RuntimeError("Install a compatible Codel CLI or stable Rust with Cargo to build it from source.")
    return build()


def main():
    parser = argparse.ArgumentParser(prog="./scripts/start.sh", description=__doc__, allow_abbrev=False)
    parser.add_argument("--port", type=int, default=3200, help="Playground port (default: 3200, 0 picks a free port)")
    parser.add_argument("--cli", help="use this executable instead of looking for codel on PATH or building it")
    args = parser.parse_args()
    if not 0 <= args.port <= 65535:
        parser.error("--port must be between 0 and 65535")
    if sys.version_info < (3, 11):
        parser.error("Python 3.11 or newer is required.")

    try:
        cli = select_cli(args.cli)
        print(f"Using Codel CLI: {cli}", flush=True)
        build_web()
        serve(args.port, cli)
    except KeyboardInterrupt:
        return 130
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"Could not start Codel Playground: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
