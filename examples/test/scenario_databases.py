"""Provision just the database fixtures used by the selected business scenarios."""
from contextlib import contextmanager, ExitStack
import getpass
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import time
from urllib.parse import unquote, urlsplit
import warnings

if __package__:
    from .scenario_graph import URL as NEO4J
    from .resources import container, defer_interrupts, handle_termination, wait_for_service
else:
    from scenario_graph import URL as NEO4J
    from resources import container, defer_interrupts, handle_termination, wait_for_service

MYSQL = "CORINT_SCENARIO_MYSQL_URL"
# Synthetic application ID -> (applicant ID, inquiries in the last three months).
# The third application has no matching report.
BUREAU_REPORTS = {
    2603180427: ("CUST-814206", 4),
    2603180513: ("CUST-327519", 5),
}
CITY_HISTORY = {
    "PAY-392810": ("CN-SHA", 4),
    "PAY-394125": ("CN-HGH", 0),
}
POSTGRES = "CORINT_SCENARIO_POSTGRES_URL"
RISINGWAVE = "CORINT_SCENARIO_RISINGWAVE_URL"
REDIS = "CORINT_SCENARIO_REDIS_URL"
CLICKHOUSE = "CORINT_SCENARIO_CLICKHOUSE_URL"
DOCKER_ONLY = {NEO4J, REDIS, CLICKHOUSE}
# Ephemeral tests need no disk compactor, which can fail to start on small Docker VMs.
RISINGWAVE_ENV = {"ENABLE_TELEMETRY": "false", "RW_SINGLE_NODE_IN_MEMORY": "true"}
DRIVERS = {NEO4J: "neo4j", MYSQL: "mysql", POSTGRES: "postgres", RISINGWAVE: "risingwave",
           REDIS: "redis", CLICKHOUSE: "clickhouse"}
PROVIDERS = {NEO4J: "scenario_neo4j", MYSQL: "bureau_mysql", POSTGRES: "card_postgres",
             RISINGWAVE: "payments_risingwave", REDIS: "devices_redis", CLICKHOUSE: "refunds_clickhouse"}


def required(groups):
    keys = []
    for group in groups:
        names = group.get("requires_env", [])
        if isinstance(names, str):
            names = [names]
        if not isinstance(names, list) or any(not isinstance(k, str) or k not in PROVIDERS for k in names):
            raise ValueError(f"Unsupported test binding in {group['pipeline']}.")
        keys.extend(names)
    return list(dict.fromkeys(keys))


def fixture_label(group):
    keys = required([group])
    if NEO4J in keys:
        return "Neo4j"
    if DOCKER_ONLY.intersection(keys):
        return "Docker"
    return "SQL" if keys else ""


def prerequisites(keys, configured):
    tools = set()
    if DOCKER_ONLY.intersection(keys) or (keys and not configured):
        tools.add("docker")
    if configured and MYSQL in keys:
        tools.add("mysql")
    if POSTGRES in keys or RISINGWAVE in keys:
        tools.add("psql")
    return tools


def check_tools(keys, configured):
    missing = sorted(t for t in prerequisites(keys, configured) if not shutil.which(t))
    if missing:
        raise RuntimeError("Missing database tools: " + ", ".join(missing))
    if configured:
        tls = ("PGSSLMODE", "PGSSLROOTCERT", "PGSSLCERT", "PGSSLKEY", "PGSSLCRL", "PGSSLCRLDIR")
        if any(k in (POSTGRES, RISINGWAVE) for k in keys) and any(os.environ.get(k) for k in tls):
            raise ValueError("Custom PostgreSQL TLS settings are unsupported for test fixtures. Use Docker.")


def configuration(keys, interactive):
    """Never read a secret from a redirected stream or fall back to echoed input."""
    # These fixtures may write only to containers owned by this run.
    keys = tuple(key for key in keys if key not in DOCKER_ONLY)
    if any(key not in PROVIDERS for key in keys):
        raise ValueError("Unsupported scenario binding. Check the case definition.")
    urls = {key: os.environ.get(key, "").strip() for key in keys}
    missing = [key for key in keys if not urls[key]]
    ci = os.getenv("CI", "").strip().lower() not in ("", "0", "no", "false", "off")
    if missing and not (interactive and sys.stdin.isatty() and not ci):
        raise ValueError("Missing test database bindings. Set " + ", ".join(missing) + " or use Docker.")
    for key in missing:
        print(f"{key} is unset. Use a test server with CREATE and DROP DATABASE privileges.")
        with warnings.catch_warnings():
            warnings.simplefilter("error", getpass.GetPassWarning)
            try:
                urls[key] = getpass.getpass(f"{key} (hidden URL, Enter cancels) > ").strip()
            except getpass.GetPassWarning:
                raise ValueError(f"Cannot hide input. Set {key} in the environment.") from None
        if not urls[key]:
            raise ValueError(f"Cancelled. No value supplied for {key}.")
    for key, url in urls.items():
        connection(key, url)
    return urls


def connection(key, url):
    # Do not pass arbitrary libpq options or let an option override the generated database.
    try:
        spec = urlsplit(url)
        schemes = ("mysql",) if key == MYSQL else ("postgres", "postgresql")
        if (spec.scheme not in schemes or not spec.hostname or not spec.username
                or spec.query or spec.fragment or spec.port == 0
                or not re.fullmatch(r"[a-zA-Z0-9.:-]+", spec.hostname)
                or not re.fullmatch(r"/[a-zA-Z0-9_-]+", spec.path)
                or any(ord(c) < 32 for c in unquote(url))):
            raise ValueError
        return spec
    except ValueError:
        scheme = "mysql" if key == MYSQL else "postgres"
        raise ValueError(f"Invalid {key}. Use {scheme}://user:password@host:port/database.") from None


def fixture(key):
    if key == CLICKHOUSE:
        return (Path(__file__).parent / "fraud/clickhouse.sql").read_text()
    if key == MYSQL:
        rows = ", ".join(f"({application}, '{applicant}', {count})"
                         for application, (applicant, count) in BUREAU_REPORTS.items())
        return f"""
            CREATE TABLE credit_bureau_reports(
                application_id BIGINT PRIMARY KEY,
                applicant_id VARCHAR(32) CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_as_cs NOT NULL,
                inquiries_3m BIGINT NOT NULL
            );
            INSERT INTO credit_bureau_reports VALUES {rows};
        """
    if key == POSTGRES:
        return (Path(__file__).parent / "fraud/postgres.sql").read_text()
    rows = ", ".join(f"('{payment}', '{city}', {count})"
                     for payment, (city, count) in CITY_HISTORY.items())
    return f"""
        CREATE SCHEMA corint_features;
        CREATE TABLE payments(payment_id VARCHAR PRIMARY KEY, city_code VARCHAR, n BIGINT);
        CREATE MATERIALIZED VIEW corint_features."feature_fc_0RkMgAJ0yEy" AS
          SELECT payment_id, city_code, n AS user_city_successful_payment_count_7d FROM payments;
        INSERT INTO payments VALUES {rows};
        FLUSH;
    """


def client(key, url):
    spec = connection(key, url)
    user, password = unquote(spec.username), unquote(spec.password or "")
    # Credentials stay out of process arguments, errors and test reports.
    if key == MYSQL:
        return (["mysql", "--no-defaults", "--protocol=tcp", "--connect-timeout=8",
                 f"--host={spec.hostname}", f"--port={spec.port or 3306}", f"--user={user}",
                 f"--database={spec.path[1:]}"], {"MYSQL_PWD": password})
    return (["psql", "-Xqw", "-v", "ON_ERROR_STOP=1", "-v", "VERBOSITY=verbose"],
            dict(PGHOST=spec.hostname, PGPORT=str(spec.port or 5432), PGUSER=user,
                 PGPASSWORD=password, PGDATABASE=spec.path[1:], PGCONNECT_TIMEOUT="8"))


class DatabaseBusy(RuntimeError):
    """PostgreSQL rejected DROP before making any change (SQLSTATE 55006)."""


def sql(session, statement, timeout=30):
    command, settings = session
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PG", "MYSQL_", "CORINT_SCENARIO_"))}
    result = subprocess.run(command, input=statement, text=True, capture_output=True,
                            env={**env, **settings}, timeout=timeout, start_new_session=True)
    if result.returncode and statement.startswith("DROP DATABASE ") and "55006:" in result.stderr:
        raise DatabaseBusy
    return result.returncode == 0


def disposable(stack, key, *, host_port="", password=None):
    password = password or secrets.token_hex(16)
    if key == CLICKHOUSE:
        cid, host = container(stack, "clickhouse/clickhouse-server:25.8-alpine", 8123,
                              {"CLICKHOUSE_PASSWORD": password}, host_port)
        url = f"http://default:{password}@{host}"
        session = (["docker", "exec", "-i", cid, "clickhouse-client", "--multiquery"], {})
    elif key == MYSQL:
        cid, host = container(stack, "mysql:8.4", 3306, {"MYSQL_DATABASE": "bureau", "MYSQL_ROOT_PASSWORD": password}, host_port)
        url = f"mysql://root:{password}@{host}/bureau"
        session = (["docker", "exec", "-i", cid, "sh", "-c",
                    'MYSQL_PWD="$MYSQL_ROOT_PASSWORD" exec mysql --protocol=tcp -h127.0.0.1 -uroot bureau'], {})
    else:
        if key == POSTGRES:
            _, host = container(stack, "postgres:18-alpine", 5432, {"POSTGRES_PASSWORD": password}, host_port)
            url = f"postgres://postgres:{password}@{host}/postgres"
        else:
            _, host = container(stack, "ghcr.io/risingwavelabs/risingwave:v3.0.4", 4566, RISINGWAVE_ENV, host_port)
            url = f"postgres://root@{host}/dev"
        session = client(key, url)
    deadline = time.monotonic() + 90
    while (remaining := deadline - time.monotonic()) > 0:
        try:
            if sql(session, "SELECT 1;", timeout=min(5, remaining)):
                return url, session
        except subprocess.TimeoutExpired:
            pass
        time.sleep(max(0, min(1, deadline - time.monotonic())))
    raise TimeoutError(f"Database startup timed out for {key}.")


def isolated(stack, key, url):
    admin = client(key, url)
    name = "codel_test_" + secrets.token_hex(12)

    def cleanup():
        with defer_interrupts():
            for delay in (0, 0.25, 1):
                time.sleep(delay)
                try:
                    if sql(admin, f"DROP DATABASE {name};", timeout=8):
                        return
                    break
                except DatabaseBusy:
                    continue
                except (OSError, subprocess.SubprocessError):
                    break
            raise RuntimeError(f"Cleanup failed for {key}. Check temporary database {name}.")

    with defer_interrupts():
        # An unacknowledged CREATE may have succeeded. Never drop by guessed ownership.
        try:
            created = sql(admin, f"CREATE DATABASE {name};")
        except subprocess.SubprocessError:
            raise RuntimeError(f"Creation uncertain for {key}. Check {name} before retrying.") from None
        if not created:
            raise RuntimeError(f"Cannot create a temporary database for {key}. Check privileges and {name}.")
        stack.callback(cleanup)
    temporary = connection(key, url)._replace(path="/" + name).geturl()
    return temporary, client(key, temporary)


@contextmanager
def fixture_stack():
    """Report each teardown failure alongside the original error, even on cancellation."""
    stack = ExitStack()
    primary = None
    try:
        yield stack
    except BaseException as error:
        primary = error
        raise
    finally:
        try:
            stack.close()
        except (Exception, KeyboardInterrupt) as error:
            failures = []
            while error is not None and error is not primary:
                if not isinstance(error, KeyboardInterrupt):
                    failures.append(str(error) if isinstance(error, RuntimeError) else type(error).__name__)
                error = error.__context__
            if not failures and primary is None:
                raise
            if primary is not None:
                failures.insert(0, str(primary) if isinstance(primary, (SystemExit, RuntimeError, ValueError))
                                else type(primary).__name__)
            raise RuntimeError("\n".join(failures)) from None


def redis_fixture(stack, *, known=79, flagged=80, host_port=""):
    cid, host = container(stack, "redis:7-alpine", 6379, {}, host_port)
    command = ["docker", "exec", cid, "redis-cli", "-e"]
    wait_for_service("Redis startup timed out", [*command, "PING"], 60)
    subprocess.run([*command, "MSET", "device_risk:DEV-92B7F1", str(known), "device_risk:DEV-3A65C8", str(flagged)],
                   capture_output=True, check=True, timeout=10)
    return "redis://" + host


@contextmanager
def databases(keys, configured=None, *, disposable_options=None):
    """Use disposable containers, or isolated databases for configurable SQL providers."""
    with fixture_stack() as stack:
        env = {}
        for key in dict.fromkeys(keys):
            if key not in PROVIDERS or key == NEO4J:
                raise ValueError(f"Unknown SQL test binding {key}.")
            if key == REDIS:
                env[key] = redis_fixture(stack, host_port=(disposable_options or {}).get(key, {}).get("host_port", ""))
                continue
            if configured is None or key in DOCKER_ONLY:
                url, session = disposable(stack, key, **(disposable_options or {}).get(key, {}))
            else:
                url, session = isolated(stack, key, configured[key])
            try:
                if not sql(session, fixture(key)):
                    raise RuntimeError(f"Cannot generate test data for {key}.")
            except subprocess.TimeoutExpired:
                raise RuntimeError(f"Generating test data timed out for {key}.") from None
            env[key] = url
        yield env
