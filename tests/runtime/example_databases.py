"""Check all four domain policies against disposable databases and local providers."""
from contextlib import ExitStack
import json
import os
from pathlib import Path
import runpy
import secrets
import subprocess
import sys
import tempfile
import time


def container(stack, image, port, env):
    args = ["docker", "run", "--rm", "-d", "-p", f"127.0.0.1::{port}"]
    for name in env:
        args.extend(["-e", name])
    cid = subprocess.check_output([*args, image], text=True, env={**os.environ, **env}).strip()
    stack.callback(subprocess.run, ["docker", "rm", "-fv", cid], check=True, stdout=subprocess.DEVNULL)
    host = subprocess.check_output(["docker", "port", cid, str(port)], text=True).strip()
    return cid, host


def initialize(command, ddl):
    for _ in range(90):
        if subprocess.run(command, input="SELECT 1;", text=True, capture_output=True, timeout=10).returncode == 0:
            break
        time.sleep(1)
    else:
        raise TimeoutError("Database startup")
    subprocess.run(command, input=ddl, text=True, check=True)


def main():
    with ExitStack() as stack:
        secret = secrets.token_hex(16)
        _, pg = container(stack, "postgres:18-alpine", 5432, {"POSTGRES_PASSWORD": secret})
        mysql, my = container(stack, "mysql:8.4", 3306, {"MYSQL_DATABASE": "bureau", "MYSQL_ROOT_PASSWORD": secret})
        _, rw = container(stack, "ghcr.io/risingwavelabs/risingwave:v3.0.4", 4566, {"ENABLE_TELEMETRY": "false"})
        pg_url = f"postgres://postgres:{secret}@{pg}/postgres"
        rw_url = f"postgres://root@{rw}/dev"
        initialize(["psql", "-Xq", "-v", "ON_ERROR_STOP=1", pg_url],
                   Path("examples/test/fraud/postgres.sql").read_text())
        initialize(["docker", "exec", "-i", mysql, "mysql", "--protocol=tcp", "-h127.0.0.1",
                    "-uroot", "-p" + secret, "bureau"], """
            CREATE TABLE credit_bureau_reports(application_id BIGINT PRIMARY KEY, inquiries_3m BIGINT);
            INSERT INTO credit_bureau_reports VALUES (1, 2), (6, 5);
        """)
        initialize(["psql", "-Xq", "-v", "ON_ERROR_STOP=1", rw_url], """
            CREATE SCHEMA corint_features;
            CREATE TABLE payments(payment_id VARCHAR PRIMARY KEY, n BIGINT);
            CREATE MATERIALIZED VIEW corint_features."feature_fc_0RkMgAJ0yEy" AS
              SELECT payment_id, n AS user_city_successful_payment_count_7d FROM payments;
            INSERT INTO payments VALUES ('sim_pay_000001', 4), ('sim_pay_000067', 0);
            FLUSH;
        """)
        env = dict(os.environ, CORINT_SCENARIO_POSTGRES_URL=pg_url,
                   CORINT_SCENARIO_MYSQL_URL=f"mysql://root:{secret}@{my}/bureau",
                   CORINT_SCENARIO_RISINGWAVE_URL=rw_url)
        # Exercise the live schema command separately from normal application startup.
        local = Path("target/debug/codel").resolve()
        cli = os.environ.get("CODEL_BIN") or (str(local) if local.is_file() else "codel")
        with tempfile.TemporaryDirectory() as tmp:
            runpy.run_path("examples/test/mock.py")["seed"](Path(tmp))
            for domain, expected in (("risk", ["bureau_mysql", "scenario_sqlite"]),
                                     ("fraud", ["card_postgres", "payments_risingwave", "scenario_sqlite"]),
                                     ("security", ["scenario_sqlite"]),
                                     ("agent-governance", ["scenario_sqlite"])):
                report = json.loads(subprocess.check_output(
                    [cli, "catalog", "check", "--bindings", f"examples/config/{domain}/bindings.yaml"],
                    env=dict(env, CORINT_SCENARIO_DB=f"sqlite://{tmp}/scenario.sqlite")))
                assert report["checked"] == expected, report
        subprocess.run([sys.executable, "-B", "examples/test/run.py", "test", "--external"],
                       check=True, env=env)


if __name__ == "__main__":
    main()
