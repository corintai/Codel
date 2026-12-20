"""Run the shared State contract against fresh loopback-only stores."""
from contextlib import ExitStack
import os
from pathlib import Path
import secrets
import subprocess
import sys

from example_databases import container, handle_termination, wait_for_service


def main():
    with ExitStack() as stack:
        password = secrets.token_hex(16)
        pg, address = container(stack, "postgres:18-alpine", 5432, {"POSTGRES_PASSWORD": password})
        redis, cache = container(stack, "redis:7-alpine", 6379, {})
        for cid, probe in ((pg, ["pg_isready", "-U", "postgres", "-h", "127.0.0.1"]),
                           (redis, ["redis-cli", "ping"])):
            wait_for_service(probe[0], ["docker", "exec", cid, *probe], 60)
        env = dict(os.environ, TEST_POSTGRES=f"postgres://postgres:{password}@{address}/postgres",
                   TEST_REDIS=f"redis://{cache}/0")
        subprocess.run([sys.executable, Path(__file__).with_name("state.py")], env=env, check=True)


if __name__ == "__main__":
    with handle_termination():
        main()
