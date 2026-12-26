"""Only named, bounded synthetic values can cross the simulator boundary."""
from contextlib import closing
import sqlite3
import subprocess

from examples.test import scenario_databases as db

# Provider, table / metric, row key, default and inclusive maximum.
FIELDS = {}


def define(driver, metric, maximum, **rows):
    for key, value in rows.items():
        FIELDS[f"{driver}.{metric}.{key}"] = dict(driver=driver, metric=metric, key=key,
                                                 value=value, max=maximum)


define("sqlite", "profiles.credit_points", 1000, gold=780, silver=705, basic=590, overdue=705)
define("sqlite", "balances.outstanding", 100000000, acct_4=800000)
define("sqlite", "customer_scores.customer_trust_score", 100, **{"customer/001": 90, "trusted/001": 90})
define("mysql", "inquiries_3m", 1000, **{str(k): n for k, (_, n) in db.BUREAU_REPORTS.items()})
define("http", "fault", 4, mode=0)
define("http", "credit", 1000, score=700)
define("http", "income", 100000000, monthly=600000)
define("redis", "empty", 1, enabled=0)
define("redis", "device_risk", 100, **{"DEV-92B7F1": 79, "DEV-3A65C8": 80})
define("clickhouse", "refunds_1h", 100, **{"CUST-70431": 2, "CUST-92816": 3, "CUST-65297": 0})
define("postgres", "declines_10m", 100, **{"CARD-6F412A": 2, "CARD-9B507D": 3})
define("risingwave", "successful_payments_7d", 10000, **{k: n for k, (_, n) in db.CITY_HISTORY.items()})
define("neo4j", "links_enabled", 1, author_network=1, fraud_account_links=1,
       restricted_account_links=1, guarantor_links=1, session_links=1)


def validated(payload):
    values = payload.get("fixtures", {})
    if not isinstance(values, dict) or any(k not in FIELDS or type(v) is not int or
                                          not 0 <= v <= FIELDS[k]["max"] for k, v in values.items()):
        raise ValueError("Invalid fixture override")
    return {k: v for k, v in values.items() if v != FIELDS[k]["value"]}


# Match the binding actually read and the exact row selected by that call.
# Filters on the remaining dimensions of aggregates are fixed by the policy.
BINDINGS = {
    "borrower_profiles": "sqlite.profiles.credit_points",
    "account_balances": "sqlite.balances.outstanding",
    "customer_scores": "sqlite.customer_scores.customer_trust_score",
    "credit_bureau_reports": "mysql.inquiries_3m",
    "device_scores": "redis.device_risk",
    "refund_requests": "clickhouse.refunds_1h",
    "card_attempts": "postgres.declines_10m",
    "city_payment_counts": "risingwave.successful_payments_7d",
}


def consumed(record, values, group):
    used = set()
    for observation in record["observations"]:
        call = observation["call"]
        if call.get("binding") == "device_scores":
            used.add("redis.empty.enabled")
        if call["kind"] == "graph":
            graph = group.get("fixtures", {}).get("neo4j")
            if graph:
                used.add("neo4j.links_enabled." + graph)
            continue
        metric = BINDINGS.get(call.get("binding"))
        if not metric:
            continue
        args = call.get("args") or {}
        dimensions = args.get("key") or {}
        if call.get("binding") == "city_payment_counts":
            payment = dimensions.get("payment_id")
            history = db.CITY_HISTORY.get(payment)
            if history and history[0] == dimensions.get("city_code"):
                used.add(f"{metric}.{payment}")
            continue
        if call.get("binding") == "credit_bureau_reports":
            application = dimensions.get("application_id")
            report = db.BUREAU_REPORTS.get(application)
            if report and report[0] == dimensions.get("applicant_id"):
                used.add(f"{metric}.{application}")
            continue
        key = next(iter(dimensions.values())) if len(dimensions) == 1 else args.get("dimension")
        if key is None:
            used.update(k for k in values if k.startswith(metric + "."))
        else:
            used.add(f"{metric}.{key}")
    return used.intersection(values)


def local_data(path, values):
    with closing(sqlite3.connect(path)) as connection, connection:
        for name, value in values.items():
            field = FIELDS[name]
            if field["driver"] == "sqlite":
                table, column = field["metric"].split(".")
                pk = {"profiles": "subject", "balances": "account_id", "customer_scores": "customer_id"}[table]
                connection.execute(f"UPDATE {table} SET {column} = ? WHERE {pk} = ?", (value, field["key"]))


def seed_database(stack, key, changes):
    """All SQL identifiers and row keys are constants. Only integers vary."""
    rows = {f["key"]: changes.get(name, f["value"]) for name, f in FIELDS.items()
            if f["driver"] == db.DRIVERS[key]}
    if key == db.REDIS:
        if changes.get("redis.empty.enabled"):
            cid, host = db.container(stack, "redis:7-alpine", 6379, {}, "")
            db.wait_for_service("Redis startup timed out", ["docker", "exec", cid, "redis-cli", "-e", "PING"], 60)
            return "redis://" + host
        return db.redis_fixture(stack, known=rows["DEV-92B7F1"], flagged=rows["DEV-3A65C8"])
    url, session = db.disposable(stack, key)
    statements = [db.fixture(key)]
    if changes:
        if key == db.MYSQL:
            statements.extend(f"UPDATE credit_bureau_reports SET inquiries_3m={n} WHERE application_id={k};"
                              for k, n in rows.items())
        elif key == db.RISINGWAVE:
            statements.extend(f"UPDATE payments SET n={n} WHERE payment_id='{k}';" for k, n in rows.items())
            statements.append("FLUSH;")
        elif key == db.CLICKHOUSE:
            statements.append("TRUNCATE TABLE refund_requests;")
            statements.extend(f"INSERT INTO refund_requests SELECT '{k}', toInt64(toUnixTimestamp(now())) "
                              f"- 60 - number FROM numbers({n});" for k, n in rows.items() if n)
        elif key == db.POSTGRES:
            union = " UNION ALL ".join(
                f"SELECT '{k}'::text AS subject, 'declined'::text AS status, "
                f"floor(extract(epoch FROM now()))::bigint - i AS occurred_at FROM generate_series(1,{n}) AS i"
                for k, n in rows.items())
            statements.append("CREATE OR REPLACE VIEW corint_scenarios.card_attempts AS " + union + ";")
    if not db.sql(session, "\n".join(statements)):
        raise RuntimeError("Cannot seed the disposable database.")
    return url


def seed_graph(graph, domain, name, values):
    graph.seed(domain, name)
    if values.get("neo4j.links_enabled." + name) == 0:
        subprocess.run(graph.command, input="MATCH ()-[r]->() DELETE r;", text=True,
                       env=graph.shell_env, check=True, capture_output=True, timeout=45)
