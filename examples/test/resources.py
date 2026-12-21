"""Shared lifecycle for test processes and disposable Docker resources."""
from contextlib import contextmanager, suppress
import os
import re
import secrets
import signal
import subprocess
import time


@contextmanager
def handle_termination():
    """Unwind once, including when a second signal arrives during cleanup."""
    previous = {}
    interrupted = False

    def interrupt(signum, frame):
        nonlocal interrupted
        if not interrupted:
            interrupted = True
            raise KeyboardInterrupt

    for sig in (signal.SIGINT, signal.SIGTERM):
        previous[sig] = signal.signal(sig, interrupt)
    try:
        yield
    finally:
        for sig, handler in previous.items():
            signal.signal(sig, handler)


@contextmanager
def defer_interrupts():
    """Protect a bounded acquisition/registration or teardown, never an image pull."""
    pending = []
    previous = {sig: signal.signal(sig, lambda *args: pending.append(args))
                for sig in (signal.SIGINT, signal.SIGTERM)}
    try:
        yield
    finally:
        for sig, handler in previous.items():
            signal.signal(sig, handler)
    if pending:
        signal.raise_signal(pending[0][0])


def run_job(command, **options):
    """Forward cancellation and let the child finish unwinding its own stack."""
    proc = None
    with handle_termination():
        try:
            with defer_interrupts():
                proc = subprocess.Popen(command, stdin=subprocess.DEVNULL, start_new_session=True, **options)
            proc.wait()
        except KeyboardInterrupt:
            if proc is not None:
                # The session belongs to this job. Wake shells waiting for foreground
                # commands, then let fixture owners run their own cleanup callbacks.
                with suppress(ProcessLookupError):
                    os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=120)
                except subprocess.TimeoutExpired:
                    raise RuntimeError("Shutdown timed out. Check test resources.") from None
                finally:
                    with suppress(ProcessLookupError):
                        os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()
            raise
        return proc


def wait_for_service(name, command, seconds, **options):
    """Retry failed probes within a single monotonic startup budget."""
    deadline = time.monotonic() + seconds
    while (remaining := deadline - time.monotonic()) > 0:
        try:
            if subprocess.run(command, capture_output=True, timeout=min(10, remaining), **options).returncode == 0:
                return
        except subprocess.TimeoutExpired:
            pass
        time.sleep(max(0, min(1, deadline - time.monotonic())))
    raise TimeoutError(name)


def _remove(cid):
    with defer_interrupts():
        for delay in (0, 0.25, 1):
            time.sleep(delay)
            try:
                result = subprocess.run(["docker", "rm", "-fv", cid], capture_output=True,
                                        text=True, timeout=30, start_new_session=True)
                if result.returncode == 0:
                    return
            except subprocess.TimeoutExpired:
                pass
            # Removal can finish after the client timed out. Verify absence by
            # immutable ID without depending on Docker's localized error text.
            try:
                listed = subprocess.run(["docker", "ps", "-aq", "--no-trunc", "--filter", "id=" + cid],
                                        capture_output=True, text=True, timeout=10, start_new_session=True)
                if listed.returncode == 0 and not listed.stdout.strip():
                    return
            except subprocess.TimeoutExpired:
                pass
        raise RuntimeError(f"Cleanup failed for test container {cid}.")


def container(stack, image, port, env, host_port=""):
    """Own by immutable ID. Recover an ambiguous start only with our unique label."""
    if subprocess.run(["docker", "image", "inspect", image], capture_output=True, timeout=15).returncode:
        subprocess.run(["docker", "pull", image], stdout=subprocess.DEVNULL, check=True, timeout=300)
    owner = secrets.token_hex(16)
    name = "codel_test_" + owner
    args = ["docker", "run", "--pull=never", "--rm", "-d", "--name", name, "--label",
            f"codel.test={owner}", "-p", f"127.0.0.1:{host_port}:{port}"]
    for key in env:
        args.extend(["-e", key])
    with defer_interrupts():
        try:
            cid = subprocess.check_output([*args, image], text=True, env={**os.environ, **env},
                                          start_new_session=True, timeout=30).strip()
            if not re.fullmatch("[0-9a-f]{64}", cid):
                raise RuntimeError("Missing container ID")
        except (OSError, RuntimeError, subprocess.SubprocessError) as error:
            try:
                found = subprocess.run(["docker", "container", "inspect", "--format",
                                        '{{.Id}} {{index .Config.Labels "codel.test"}}', name],
                                       capture_output=True, timeout=10, start_new_session=True, text=True)
                if found.returncode == 0 and re.fullmatch("[0-9a-f]{64} " + owner, found.stdout.strip()):
                    stack.callback(_remove, found.stdout.split()[0])
            except (OSError, subprocess.SubprocessError):
                pass
            raise RuntimeError(f"Docker startup failed. Check ownership of {name}.") from error
        stack.callback(_remove, cid)
    host = subprocess.check_output(["docker", "port", cid, str(port)], text=True, timeout=10).strip()
    return cid, host
