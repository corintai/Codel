"""Run the native SDK against disposable SQL and Redis containers."""
import json
import os
from pathlib import Path
from secrets import token_hex
import subprocess
from tempfile import TemporaryDirectory
import time

from corint_codel import CodelError, Policy


def docker(*args, **kwargs):
    return subprocess.check_output(["docker", *args], text=True, **kwargs).strip()


def run(driver):
    mysql = driver == "mysql"
    password = token_hex(16)
    port = 3306 if mysql else 8123
    schema = "velocity" if mysql else "default"
    image = "mysql:8.4" if mysql else "clickhouse/clickhouse-server:25.8-alpine"
    env = (["-e", "MYSQL_DATABASE=velocity", "-e", "MYSQL_ROOT_PASSWORD=" + password]
           if mysql else ["-e", "CLICKHOUSE_PASSWORD=" + password])
    cid = docker("run", "--rm", "-d", "-p", f"127.0.0.1::{port}", *env, image)
    try:
        host = docker("port", cid, str(port)).splitlines()[0]
        user = "mysql://root" if mysql else "http://default"
        os.environ["VELOCITY_DB"] = f"{user}:{password}@{host}/" + (schema if mysql else "")
        client = (["mysql", "-uroot", "-p" + password, schema] if mysql else
                  ["clickhouse-client", "--password", password, "--multiquery"])

        def sql(statement):
            return docker("exec", "-i", cid, *client, input=statement, stderr=subprocess.DEVNULL)

        for _ in range(90):
            try:
                sql("SELECT 1;")
                if not mysql or "3306" in sql("SELECT @@port;"):
                    break
            except subprocess.CalledProcessError:
                pass
            time.sleep(1)
        else:
            raise TimeoutError(driver)
        columns = ("user_id VARCHAR(80), transaction_count_5m DECIMAL(20,2), "
                   "published_at BIGINT UNSIGNED, complete_through INT UNSIGNED, source_rev MEDIUMTEXT"
                   if mysql else "user_id String, transaction_count_5m UInt64, published_at Int64, "
                   "complete_through Int64, source_rev String")
        engine = "" if mysql else " ENGINE=Memory"
        sql(f"CREATE TABLE user_counts({columns}, present Bool){engine};")
        sql(r"""INSERT INTO user_counts VALUES
            ('alice',12,118,115,'v1',1),('alice',1,121,121,'v1',1),
            ('bob',13,118,114,'v1',1),('empty',0,118,115,'v1',0),
            ('a\\b\tc\nd',15,118,115,'v1',1);""")
        config = json.loads(Path("tests/bindings/velocity.json").read_text())
        source = config["provider"][0]
        source.update(id="velocity_" + driver, driver=driver, default_schema=schema)
        source["feature_sources"]["user_transaction_counts"]["found"] = "present"
        with TemporaryDirectory() as folder:
            path = Path(folder) / "bindings.json"
            path.write_text(json.dumps(config))
            with Policy("tests/bindings/runtime", bindings=path) as p:
                for key, count in [("alice", 12), ("a\\b\tc\nd", 15)]:
                    result = p.execute({"user_id": key}, 120)
                    assert result == {"outcome": "DECLINE", "set": {"count": count}}, result
                    assert type(result["set"]["count"]) is int
                assert p.execute({"user_id": "empty"}, 120)["outcome"] == "PASS"
                for key, code in [("bob", "E_FEATURE_FRESHNESS"), ("other", "E_AS_OF_UNAVAILABLE")]:
                    try:
                        p.execute({"user_id": key}, 120)
                        raise AssertionError("unverified lookup fell back")
                    except CodelError as e:
                        assert e.diagnostic["code"] == code, e
        print(driver, "direct lookup, typed parameters, history and freshness passed")
    finally:
        docker("stop", "-t", "3", cid)


def redis_lookup():
    cid = docker("run", "--rm", "-d", "-p", "127.0.0.1::6379", "redis:7-alpine")
    try:
        host = docker("port", cid, "6379").splitlines()[0]
        os.environ["CODEL_REDIS_URL"] = "redis://" + host

        def redis(*args):
            return docker("exec", cid, "redis-cli", "-e", *args)

        for _ in range(30):
            try:
                if redis("PING") == "PONG":
                    break
            except subprocess.CalledProcessError:
                pass
            time.sleep(0.2)
        else:
            raise TimeoutError("redis")
        root = Path("examples/policies/redis-lookup")
        facts = json.loads((root / "request.json").read_text())
        with Policy(root, bindings=Path("examples/config/redis-lookup/bindings.yaml")) as policy:
            def current(request):
                # Redis reads live data. Retry only if the second changed before execution.
                now = int(time.time())
                try:
                    return policy.execute(request, now)
                except CodelError as error:
                    if error.diagnostic["code"] != "E_AS_OF_UNAVAILABLE" or now == int(time.time()):
                        raise
                    return policy.execute(request, int(time.time()))

            assert current(facts)["outcome"] == "REVIEW"
            redis("HSET", "balance:shop42:A1001", "outstanding", "600")
            redis("SET", "limit:shop42:A1001", "800")
            key = "account:shop42:A1001"
            for raw in ('{}', '{"active":null}', '{"active":false}'):
                redis("SET", key, raw)
                assert current(facts)["outcome"] == "REVIEW"
            for raw in ('{', '[]', '{"active":"true"}'):
                redis("SET", key, raw)
                try:
                    current(facts)
                    raise AssertionError("invalid JSON lookup result")
                except CodelError as error:
                    assert error.diagnostic["code"] == "E_BINDING", error
            redis("SET", key, '{"active":true,"unused":123}')
            assert current(facts)["outcome"] == "PASS"
            redis("SET", "account:shop43:A1001", '{"active":true}')
            redis("HSET", "balance:shop43:A1001", "outstanding", "900")
            redis("SET", "limit:shop43:A1001", "800")
            assert current(dict(facts, tenant_id="shop43"))["outcome"] == "DECLINE"
            for invalid in ("", "other:account"):
                try:
                    current(dict(facts, account_id=invalid))
                    raise AssertionError("invalid composite key")
                except CodelError as error:
                    assert error.diagnostic["code"] == "E_BINDING", error
        print("Redis scalar, Hash, JSON, missing values and invalid components passed")
    finally:
        docker("stop", "-t", "3", cid)


if __name__ == "__main__":
    redis_lookup()
    for database in ("mysql", "clickhouse"):
        run(database)
