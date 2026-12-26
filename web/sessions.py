"""Bounded, tab-scoped Docker workers. Status checks never extend a lease."""
from contextlib import contextmanager, suppress
import json
import os
from pathlib import Path
import re
import signal
from select import select
import subprocess
import sys
from threading import Event, Lock, Thread
import time


def local_socket():
    if sys.platform == "darwin":
        home = Path(os.environ.get("COLIMA_HOME", Path.home() / ".colima"))
        return "unix://" + str(home / "default/docker.sock")
    return "unix:///var/run/docker.sock"


def live_containers():
    """Only the local daemon and the test fixture label. Never activate a context."""
    env = {k: v for k, v in os.environ.items() if k not in
           ("DOCKER_CONTEXT", "DOCKER_TLS_VERIFY", "DOCKER_CERT_PATH")}
    env["DOCKER_HOST"] = local_socket()
    command = ["docker", "ps", "--filter", "label=codel.test", "--filter", "status=running",
               "--no-trunc", "--format", "{{.ID}} {{.Ports}}"]
    ports = subprocess.check_output(command,
                                    env=env, text=True, stderr=subprocess.PIPE, timeout=5)
    return {port: line.split()[0] for line in ports.splitlines()
            for port in re.findall(r"127\.0\.0\.1:\d+(?=->)", line)}


def session_id(payload):
    value = payload.get("session", "")
    if not isinstance(value, str) or (value and not re.fullmatch(
            r"[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}", value)):
        raise ValueError("Invalid session")
    return value


class Worker:
    def __init__(self, cli):
        self.process = subprocess.Popen([sys.executable, "-m", "web.docker_run", cli],
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        start_new_session=True)
        self.cancel = Event()
        self.closed = Event()
        self.services = {}
        self.deadline = None

    def close(self):
        with self.process as job:
            if self.cancel.is_set() and self.deadline is None and job.poll() is None:
                with suppress(ProcessLookupError):
                    job.terminate()
            try:
                # Close stdin and drain progress while the worker unwinds.
                # Leave time for the request waiting in Sessions.end().
                job.communicate(timeout=75)
            except subprocess.TimeoutExpired:
                with suppress(ProcessLookupError):
                    os.killpg(job.pid, signal.SIGKILL)
                job.wait()

    def stream(self, handler, arguments):
        job = self.process
        job.stdin.write(json.dumps(arguments).encode() + b"\n")
        job.stdin.flush()
        pending = bytearray()
        while not self.cancel.is_set():
            ready, _, _ = select([job.stdout, handler.connection], [], [], 0.5)
            if handler.connection in ready:
                return False
            if job.stdout not in ready:
                continue
            data = os.read(job.stdout.fileno(), 65536)
            if not data:
                return False
            pending.extend(data)
            while b"\n" in pending:
                line, _, pending = pending.partition(b"\n")
                event = json.loads(line)
                if "service" in event:
                    if event["state"] == "ready":
                        self.services[event["service"]] = event
                    else:
                        self.services.pop(event["service"], None)
                handler.wfile.write(line + b"\n")
                if "result" in event:
                    return True
        return False


class Sessions:
    def __init__(self, cli, ttl=600):
        self.cli = cli
        self.ttl = ttl
        self.workers = {}
        self.lock = Lock()
        self.stopping = Event()
        self.reaper = Thread(target=self._expire, daemon=True)
        self.reaper.start()

    def _expire(self):
        while not self.stopping.wait(1):
            with self.lock:
                expired = [key for key, job in self.workers.items()
                           if job.deadline is not None and job.deadline <= time.monotonic()]
            for key in expired:
                self.end(key, expired_only=True)

    def status(self, key):
        with self.lock:
            job = self.workers.get(key)
            if not job or job.cancel.is_set() or job.process.poll() is not None:
                return {"services": [], "remaining": 0}
            remaining = self.ttl if job.deadline is None else max(0, job.deadline - time.monotonic())
            services = list(job.services.values())
        if services:
            try:
                ports = live_containers()
            except (OSError, subprocess.SubprocessError):
                raise OSError("Cannot refresh local Docker status.") from None
            services = [item for item in services if ports.get(item["host"]) == item["container"]]
        return {"services": services, "remaining": round(remaining)}

    def _close(self, key, job):
        try:
            job.close()
        finally:
            with self.lock:
                self.workers.pop(key)
                job.closed.set()

    def end(self, key, expired_only=False):
        with self.lock:
            job = self.workers.get(key)
            if not job or (expired_only and (job.deadline is None or job.deadline > time.monotonic())):
                return
            # The request thread owns an active worker's pipes until stream()
            # exits. Only the first caller ending an idle worker closes it.
            close_idle = job.deadline is not None and not job.cancel.is_set()
            job.cancel.set()
        if close_idle:
            self._close(key, job)
        elif not job.closed.wait(timeout=90):
            raise TimeoutError("Playground cleanup timed out.")
        if job.process.returncode:
            if expired_only or self.stopping.is_set():
                print("Playground cleanup failed. Check the local Docker engine.", file=sys.stderr)
            else:
                raise OSError("Playground cleanup failed.")

    def stop(self):
        self.stopping.set()
        self.reaper.join()
        for key in list(self.workers):
            self.end(key)

    @contextmanager
    def acquire(self, key):
        # The HTTP server serializes Docker runs. Local requests remain independent.
        retired = None
        with self.lock:
            job = self.workers.get(key)
            closing = job and job.cancel.is_set()
            if job and not closing and job.process.poll() is not None:
                retired = self.workers.pop(key)
                job = None
            if closing or self.stopping.is_set():
                job = None
            elif job is None and (not key or len(self.workers) < 2):
                job = self.workers[key] = Worker(self.cli)
            if job:
                job.deadline = None
        if retired:
            retired.close()
        if not job:
            yield None
            return
        try:
            yield job
        finally:
            with self.lock:
                retain = key and job.services and not job.cancel.is_set() and not self.stopping.is_set()
                if retain:
                    job.deadline = time.monotonic() + self.ttl

            if not retain:
                self._close(key, job)
