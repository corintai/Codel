"""Build, install and manage one local Playground per checkout on macOS or Linux."""

import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time


STATE = Path("target/playground")
SESSION = STATE / "session.json"
LOG = STATE / "server.log"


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
    return cli


def identity(pid):
    # A stale PID may now belong to an unrelated process.
    result = subprocess.run(["ps", "-ww", "-p", str(pid), "-o", "lstart=,command="],
                            capture_output=True, text=True, env={**os.environ, "LC_ALL": "C"})
    return result.stdout.strip() if result.returncode == 0 else None


def running():
    if SESSION.exists():
        session = json.loads(SESSION.read_text())
        pid = session["pid"]
        if pid > 1 and session["identity"] and identity(pid) == session["identity"]:
            return session
        SESSION.unlink()
    return None


def stop(session):
    if not running():
        return
    os.kill(session["pid"], signal.SIGTERM)
    for _ in range(300):
        if not running():
            return
        time.sleep(0.1)
    sys.exit("Playground is still shutting down. Retry after it exits.")


def launch(cli, port, no_open):
    command = [cli, "playground", "--examples"]
    if port is not None:
        command.extend(["--port", str(port)])
    if no_open:
        command.append("--no-open")
    # The launch URL includes a private session token.
    with LOG.open("w", encoding="utf-8") as log:
        child = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=log,
                                 stderr=subprocess.STDOUT, start_new_session=True)
    try:
        for _ in range(300):
            if child.poll() is not None:
                sys.exit(f"Playground failed to start. See {LOG.resolve()}")
            match = re.search(r"^http://127\.0\.0\.1:(\d+)/#token=[0-9a-f]+$", LOG.read_text(), re.M)
            if match:
                session = dict(pid=child.pid, identity=identity(child.pid),
                               port=int(match[1]), url=match[0])
                if not session["identity"]:
                    sys.exit("Cannot identify the new Playground process.")
                SESSION.write_text(json.dumps(session))
                return session
            time.sleep(0.1)
        sys.exit(f"Timed out starting Playground. See {LOG.resolve()}")
    except BaseException:
        child.terminate()
        raise


def main():
    action = sys.argv[1]
    parser = argparse.ArgumentParser(prog=f"scripts/{action}.sh",
        description=f"Build the web app, install the current Full CLI and {action} Playground.")
    parser.add_argument("--port", type=int, help="local port, 0 for an available port")
    parser.add_argument("--no-open", action="store_true", help="print the URL without opening a browser")
    parser.add_argument("--debug", action="store_true", help="use a faster debug build")
    parser.add_argument("--prefix", type=Path, default=os.getenv("CORINT_INSTALL_PREFIX") or "~/.corint",
                        help="install into PREFIX/bin (default ~/.corint/bin)")
    parser.add_argument("--stop", action="store_true", help="stop this checkout's Playground and exit")
    args = parser.parse_args(sys.argv[2:])
    if args.port is not None and not 0 <= args.port <= 65535:
        parser.error("port must be between 0 and 65535")
    STATE.mkdir(mode=0o700, parents=True, exist_ok=True)
    with (STATE / "lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            sys.exit("Another Playground script is running.")
        current = running()
        if args.stop:
            if current:
                stop(current)
            return
        if current and action == "start":
            print("Playground is already running. Use scripts/restart.sh to rebuild.")
            print(current["url"])
            return
        cli = build(args)
        if current:
            stop(current)
            if args.port is None:
                args.port = current["port"]
        session = launch(cli, args.port, args.no_open)
        print(f"Playground running (PID {session['pid']})")
        print(session["url"])


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
