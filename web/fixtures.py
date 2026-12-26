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
define("mysql", "inquiries_3m", 1000, **{"1": 2, "6": 5})
define("redis", "device_risk", 100, known=12, flagged=80)
define("clickhouse", "refunds_1h", 100, occasional=1, frequent=3, inactive=0)
define("postgres", "declines_10m", 100, **{"card-regular": 1, "card-burst": 3})
define("risingwave", "successful_payments_7d", 10000, sim_pay_000001=4, sim_pay_000067=0)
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
        return db.redis_fixture(stack, known=rows["known"], flagged=rows["flagged"])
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
