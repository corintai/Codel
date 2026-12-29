"""Install the Full CLI and manage only this checkout’s Vite development server."""

import argparse
import fcntl
import os
from pathlib import Path
import re
import signal
import socket
import subprocess
import sys
import time


STATE = Path("target/playground")
PID = STATE / "dev.pid"
LOG = STATE / "dev.log"
URL = re.compile(r"^http://127\.0\.0\.1:3200/#token=[0-9a-f]+$", re.M)


def build(args):
    installed = Path("web/node_modules/.package-lock.json")
    if (not installed.is_file() or not Path("web/node_modules/.bin/vite").exists()
            or installed.stat().st_mtime < Path("web/package-lock.json").stat().st_mtime):
        subprocess.run(["npm", "--prefix", "web", "ci", "--no-audit", "--no-fund"], check=True)
    subprocess.run(["npm", "--prefix", "web", "run", "build"], check=True)
    subprocess.run([sys.executable, "-B", "scripts/bundle_playground.py"], check=True)

    prefix = args.prefix.expanduser().resolve()
    cli = prefix / "bin/codel"
    command = ["cargo", "install", "--locked", "--force", "--path", "packages/codel-cli",
               "--features", "all-connectors", "--root", prefix]
    if args.debug:
        command.append("--debug")
    subprocess.run(command, check=True)
    subprocess.run([cli, "--version"], check=True)


def running():
    if not PID.exists() or not LOG.exists():
        return None
    pid = int(PID.read_text())
    if pid <= 1:
        return None
    # A PID can be recycled. Require both the dev command and this checkout's log.
    result = subprocess.run(["ps", "-ww", "-p", str(pid), "-o", "command="],
                            capture_output=True, text=True)
    if result.stdout.split()[:2] != ["node", "scripts/dev.mjs"]:
        return None
    if sys.platform == "darwin":
        check = subprocess.run(["lsof", "-nP", "-t", "-a", "-p", str(pid), "-d", "1", "--", LOG],
                               capture_output=True, text=True)
        if check.stdout.strip() != str(pid):
            return None
    else:
        try:
            if not LOG.samefile(f"/proc/{pid}/fd/1"):
                return None
        except FileNotFoundError:
            return None
    match = URL.search(LOG.read_text())
    return (pid, match[0]) if match else None


def stop(session):
    if running() != session:
        return
    os.kill(session[0], signal.SIGTERM)
    for _ in range(300):
        if running() != session:
            PID.unlink(missing_ok=True)
            return
        time.sleep(0.1)
    sys.exit("Development server is still shutting down. Retry after it exits.")


def launch(no_open):
    command = ["node", "scripts/dev.mjs", "--strict-port"]
    if no_open:
        command.append("--no-open")
    # The launch URL includes a private session token.
    with LOG.open("w", encoding="utf-8") as log:
        child = subprocess.Popen(command, cwd="web", stdin=subprocess.DEVNULL, stdout=log,
                                 stderr=subprocess.STDOUT, start_new_session=True)
    try:
        # A fresh debug build of the Rust backend can take several minutes.
        deadline = time.monotonic() + 900
        with LOG.open() as output:
            while time.monotonic() < deadline:
                if child.poll() is not None:
                    sys.exit(f"Development server failed to start. See {LOG.resolve()}")
                match = URL.search(output.read())
                if match:
                    PID.write_text(f"{child.pid}\n")
                    return child.pid, match[0]
                time.sleep(0.1)
        sys.exit(f"Timed out starting the development server. See {LOG.resolve()}")
    except BaseException:
        child.terminate()
        raise


def main():
    action = sys.argv[1]
    parser = argparse.ArgumentParser(prog=f"scripts/{action}.sh",
        description=f"Build the web app, install the current Full CLI and {action} development on 127.0.0.1:3200.")
    parser.add_argument("--port", type=int, choices=[3200], help="development port (fixed at 3200)")
    parser.add_argument("--no-open", action="store_true", help="print the URL without opening a browser")
    parser.add_argument("--debug", action="store_true", help="use a faster debug build")
    parser.add_argument("--prefix", type=Path, default=os.getenv("CORINT_INSTALL_PREFIX") or "~/.corint",
                        help="install into PREFIX/bin (default ~/.corint/bin)")
    parser.add_argument("--stop", action="store_true", help="stop this checkout's development server and exit")
    args = parser.parse_args(sys.argv[2:])
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (STATE / "dev.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            sys.exit("Another development script is running.")
        current = running()
        if args.stop:
            if current:
                stop(current)
            return
        if current and action == "start":
            print("Development server is already running. Use scripts/restart.sh to rebuild.")
            print(current[1])
            return
        if not current:
            with socket.socket() as probe:
                probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                try:
                    probe.bind(("127.0.0.1", 3200))
                except OSError as error:
                    sys.exit(f"Cannot start development server on 127.0.0.1:3200: {error}")
        build(args)
        if current:
            stop(current)
        pid, url = launch(args.no_open)
        print(f"Development server running (PID {pid})")
        print(url)


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
