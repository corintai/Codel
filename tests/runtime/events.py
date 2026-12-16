"""Exercise the same compiled Codel queries on disposable SQL databases."""
import os
from pathlib import Path
from secrets import token_hex
import subprocess
import sys
import time

ENGINES = {
    "postgres": ("postgres:18-alpine", 5432, "public"),
    "mysql": ("mysql:8.4", 3306, "events"),
    "clickhouse": ("clickhouse/clickhouse-server:25.8-alpine", 8123, "default"),
    "risingwave": ("ghcr.io/risingwavelabs/risingwave:v3.0.4", 4566, "public"),
}


def docker(*args):
    return subprocess.check_output(["docker", *args], text=True).strip()


def run(driver):
    image, port, schema = ENGINES[driver]
    password = token_hex(16)
    settings = {
        "postgres": ["-e", "POSTGRES_PASSWORD=" + password],
        "mysql": ["-e", "MYSQL_DATABASE=events", "-e", "MYSQL_ROOT_PASSWORD=" + password],
        "clickhouse": ["-e", "CLICKHOUSE_PASSWORD=" + password],
        "risingwave": ["-e", "ENABLE_TELEMETRY=false"],
    }
    cid = docker("run", "--rm", "-d", "-p", f"127.0.0.1::{port}", *settings[driver], image)
    try:
        host = docker("port", cid, str(port)).splitlines()[0]
        ddl = Path(__file__).with_suffix(".sql").read_text()
        if driver == "clickhouse":
            ddl = ddl[ddl.index("INSERT INTO"):]
            ddl = ("CREATE TABLE attempts(region String, uid String, occurred Int64, "
                   "status Nullable(String), amount Nullable(Int64)) ENGINE=Memory;\n") + ddl
            url = f"http://default:{password}@{host}"
            command = ["docker", "exec", "-i", cid, "clickhouse-client",
                       "--password", password, "--multiquery"]
        elif driver == "mysql":
            url = f"mysql://root:{password}@{host}/events"
            command = ["docker", "exec", "-i", cid, "mysql", "--protocol=tcp",
                       "-h127.0.0.1", "-uroot", "-p" + password, "events"]
        else:
            url = (f"postgres://postgres:{password}@{host}/postgres" if driver == "postgres"
                   else f"postgres://root@{host}/dev")
            command = ["psql", "-Xq", "-v", "ON_ERROR_STOP=1", url]
            if driver == "risingwave":
                ddl += "\nFLUSH;\n"
        for _ in range(90):
            if not subprocess.run(command, input="SELECT 1;", text=True,
                                  capture_output=True, timeout=10).returncode:
                break
            time.sleep(1)
        else:
            raise TimeoutError(driver)
        result = subprocess.run(command, input=ddl, text=True, capture_output=True)
        if result.returncode:
            raise RuntimeError(result.stderr.replace(password, "***"))
        print("Testing", driver, flush=True)
        subprocess.run(["cargo", "test", "--locked", "-p", "codel-runtime", "--lib",
                        "external_prepared_aggregates", "--", "--ignored"],
                       env=dict(os.environ, CODEL_TEST_DRIVER=driver, CODEL_TEST_SCHEMA=schema,
                                CODEL_TEST_DATABASE=url), check=True)
    finally:
        docker("stop", "-t", "3", cid)


if __name__ == "__main__":
    for database in sys.argv[1:] or ENGINES:
        run(database)
