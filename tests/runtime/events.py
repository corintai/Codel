"""Exercise the same compiled Codel queries on disposable SQL databases."""
from contextlib import ExitStack
import os
from pathlib import Path
from secrets import token_hex
import subprocess
import sys

ENGINES = {
    "postgres": ("postgres:18-alpine", 5432, "public"),
    "mysql": ("mysql:8.4", 3306, "events"),
    "clickhouse": ("clickhouse/clickhouse-server:25.8-alpine", 8123, "default"),
    "risingwave": ("ghcr.io/risingwavelabs/risingwave:v3.0.4", 4566, "public"),
}


from example_databases import container, handle_termination, wait_for_service
from scenario_databases import POSTGRES, RISINGWAVE, RISINGWAVE_ENV, client


def run(driver):
    image, port, schema = ENGINES[driver]
    password = token_hex(16)
    settings = {
        "postgres": {"POSTGRES_PASSWORD": password},
        "mysql": {"MYSQL_DATABASE": "events", "MYSQL_ROOT_PASSWORD": password},
        "clickhouse": {"CLICKHOUSE_PASSWORD": password},
        "risingwave": RISINGWAVE_ENV,
    }
    with ExitStack() as stack:
        cid, host = container(stack, image, port, settings[driver])
        client_env = dict(os.environ)
        ddl = Path(__file__).with_suffix(".sql").read_text()
        # RisingWave accepts an unconstrained DECIMAL only.
        fixed = "DECIMAL" if driver == "risingwave" else "DECIMAL(22,3)"
        ddl = ddl.replace("fixed_price REAL", f"fixed_price {fixed}")
        if driver == "clickhouse":
            ddl = ddl[ddl.index("INSERT INTO"):]
            ddl = ("CREATE TABLE attempts(region String, uid String, occurred Int64, "
                   "status Nullable(String), amount Nullable(Int64), price Nullable(Float64), fixed_price Nullable(Decimal(22,3))) ENGINE=Memory;\n") + ddl
            url = f"http://default:{password}@{host}"
            command = ["docker", "exec", "-i", cid, "clickhouse-client", "--multiquery"]
        elif driver == "mysql":
            url = f"mysql://root:{password}@{host}/events"
            command = ["docker", "exec", "-i", cid, "sh", "-c",
                       'MYSQL_PWD="$MYSQL_ROOT_PASSWORD" exec mysql --protocol=tcp -h127.0.0.1 -uroot events']
        else:
            url = (f"postgres://postgres:{password}@{host}/postgres" if driver == "postgres"
                   else f"postgres://root@{host}/dev")
            command, settings = client(POSTGRES if driver == "postgres" else RISINGWAVE, url)
            client_env = {k: v for k, v in os.environ.items() if not k.startswith("PG")}
            client_env.update(settings)
            if driver == "risingwave":
                ddl += "\nFLUSH;\n"
        wait_for_service(driver, command, 90, env=client_env, input="SELECT 1;", text=True)
        result = subprocess.run(command, env=client_env, input=ddl, text=True, capture_output=True)
        if result.returncode:
            raise RuntimeError(result.stderr.replace(password, "***"))
        print("Testing", driver, flush=True)
        subprocess.run(["cargo", "test", "--locked", "-p", "codel-runtime", "--features", driver, "--lib",
                        "external_prepared_aggregates", "--", "--ignored"],
                       env=dict(os.environ, CODEL_TEST_DRIVER=driver, CODEL_TEST_SCHEMA=schema,
                                CODEL_TEST_DATABASE=url), check=True)


if __name__ == "__main__":
    with handle_termination():
        for database in sys.argv[1:] or ENGINES:
            run(database)
