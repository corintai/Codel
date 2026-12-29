import json
import time
import os
import asyncio
from pathlib import Path
import corint_codel as codel

with codel.Policy("examples/policies/fraud") as windows:
    assert windows.inspect("feature.declines_10m")["node"]["window_seconds"] == 600
    assert windows.inspect("feature.payment_amount_previous_month")["node"]["definition"]["window"] == {
        "calendar": "1mo", "include_current": False
    }

assert codel.capabilities()["catalog_version"] == 12
with codel.Policy("packages/codel-sdk-python/examples/runtime-home/policy") as inspected:
    assert "registry.0" in inspected.inspect("pipeline.screen")["impact"]

with codel.Policy("packages/codel-sdk-python/examples/runtime-home/policy",
                  resources=json.loads(Path("tests/bindings/devices.json").read_text())) as managed:
    catalog = managed.catalog()
    assert catalog["lists"]["flagged_devices"]["match_type"] == "EXACT"
    assert managed.check_catalog(catalog) == catalog["revision"]
    detailed = managed.record_detailed({"device": "device-7"}, 0)
    assert detailed["details"]["pipeline"]["id"] == "screen"
    record = detailed["record"]
    assert record["observations"] == managed.record({"device": "device-7"}, 0)["observations"]
    record["catalog_revision"] = catalog["revision"]
    assert managed.replay(record, catalog=catalog)["outcome"] == "REVIEW"
    assert managed.simulate(record, catalog=catalog) == record["result"]["Ok"]
    observation, = record["observations"]
    conflicting = dict(observation, response={"Ok": False})
    for tape, supplied, reason in [
        (record, None, "original Catalog"),
        (dict(record, observations=[observation, conflicting]), catalog, "ambiguous_observation"),
    ]:
        try:
            managed.simulate(tape, catalog=supplied)
            raise AssertionError("accepted incomplete or ambiguous evidence")
        except codel.CodelError as error:
            assert error.diagnostic["code"] == "E_INCOMPARABLE" and reason in str(error)
    for supplied in [None, dict(catalog, revision="0" * 64)]:
        try:
            managed.replay(record, catalog=supplied)
            raise AssertionError("expected a matching Catalog")
        except codel.CodelError:
            pass

if root := os.getenv("CODEL_RELOAD"):
    source = Path(root, "registry.cdl")
    original = source.read_text()
    with codel.Engine(root) as engine:
        pinned = engine.snapshot()
        assert engine.reload() == pinned.revision
        source.write_text("invalid: [")
        try:
            engine.reload()
            raise AssertionError("invalid reload succeeded")
        except codel.CodelError:
            assert engine.revision == pinned.revision
            assert engine.execute({}, 0)["outcome"] == "PASS"
        source.write_text(original.replace("PASS", "DECLINE"))
        assert engine.reload() == engine.revision != pinned.revision
        assert asyncio.run(engine.execute_async({}, 0))["outcome"] == "DECLINE"
    with pinned:
        assert pinned.execute({}, 0)["outcome"] == "PASS"
    source.write_text(original)
    for mode in ("watch", "poll"):
        with codel.Engine(root, reload=mode, debounce_ms=30, poll_interval_ms=50) as live:
            assert live.reload_status()["mode"] == mode
            for text, success in [("invalid: [", False), (original.replace("PASS", "DECLINE"), True)]:
                source.write_text(text)
                deadline = time.monotonic() + 6
                while live.reload_status()["last_reload_success"] is not success:
                    assert time.monotonic() < deadline, live.reload_status()
                    time.sleep(0.02)
                assert live.execute({}, 0)["outcome"] == ("DECLINE" if success else "PASS")
        source.write_text(original)

expected = json.loads(Path("tests/bindings/expected.json").read_text())
calls = []

if os.getenv("CODEL_TEST_RESOURCES"):
    path = Path(os.environ["CODEL_TEST_RESOURCES"])
    provider, = codel.check_sql_schema(path)["checked"]
    assert provider in ("velocity_sqlite", "velocity_risingwave")
    assert codel.check_sql_schema(path, provider)["checked"] == [provider]
    with codel.Engine("tests/bindings/runtime", resources=os.environ["CODEL_TEST_RESOURCES"]) as native:
        assert native.reload() == native.revision
        info = native.inspect("feature.transaction_count_5m")
        assert info["catalog_revision"] == native.catalog()["revision"]
        assert native.check_catalog(native.catalog()) == info["catalog_revision"]
        broken = dict(native.catalog(), revision="invalid")
        try:
            native.check_catalog(broken)
            raise AssertionError("accepted a modified Catalog")
        except codel.CodelError:
            pass
        assert info["node"]["input_type"] == info["node"]["type"] == "INTEGER"
        valid = {"user_id": "alice"}
        declined = {"outcome": "DECLINE", "set": {"count": 12}}
        assert native.execute(valid, 120) == declined
        assert native.execute({"user_id": "new"}, 120) == {"outcome": "PASS"}
        if provider == "velocity_sqlite":
            assert native.execute({"user_id": "null"}, 120) == {"outcome": "HOLD"}
            try:
                native.execute({"user_id": "wrong"}, 120)
                raise AssertionError("invalid Lookup type produced a decision")
            except codel.CodelError as exc:
                assert exc.diagnostic["code"] == "E_BINDING"
        assert asyncio.run(native.execute_async(valid, 120)) == declined
        if os.getenv("CODEL_TAPES"):
            journal = Path(os.environ["CODEL_TAPES"]) / "actions.sqlite"
            report = native.dispatch(valid, 120, request_id="rq_shared", journal=journal)
            assert report["request_id"] == "rq_shared" and report["decision"] == declined
            assert native.recover_actions("rq_shared", journal) == report
            assert native.action_status(journal, "rq_shared") == report
        tape = native.record(valid, 120)
        assert native.replay(tape) == declined
        assert tape["feature_freshness"]["transaction_count_5m"]["watermark"] == 115
        detailed = native.record_detailed(valid, 120)["record"]
        proof, = detailed["evidence"]
        assert proof["kind"] == "lookup" and proof["id"] == "transaction_count_5m"
        assert proof["revision"] == detailed["revision"]
        assert detailed["evidence"] == tape["evidence"]
        assert detailed["feature_freshness"] == tape["feature_freshness"]
        assert native.replay(detailed) == declined
        for user, at, code in [("alice", 117, "E_AS_OF_UNAVAILABLE"),
                               ("unknown", 120, "E_AS_OF_UNAVAILABLE"),
                               ("bob", 120, "E_FEATURE_FRESHNESS")]:
            try:
                native.execute({"user_id":user}, at)
                raise AssertionError("unverified data produced a decision")
            except codel.CodelError as exc:
                assert exc.diagnostic["code"] == code


def provider(call):
    calls.append(call["kind"])
    return {"committed": True} if call["kind"] == "commit" else {"found": False}


facts = json.loads(Path("tests/bindings/request.json").read_text())
with codel.Policy("tests/policies/case-review", provider) as policy:
    try:
        policy.execute({}, 0)
        raise AssertionError("invalid facts passed")
    except codel.CodelError as e:
        assert e.diagnostic["code"] == "E_INPUT_SCHEMA"
    result = policy.execute(facts, 0)
    record = policy.record(facts, 0)
    assert result == policy.replay(record)
    assert policy.simulate(record) == result
    assert calls == ["state", "state", "commit"] * 2
    assert result == {"outcome": "APPROVE", "actions": [{"action":"QUEUE_REVIEW"}]}
    assert record["trace_enabled"] and record["trace"]
    import asyncio
    assert policy.execute_batch([facts, facts], 0) == [result, result]
    calls.clear()
    try:
        policy.execute_batch([facts, {}, facts], 0)
        raise AssertionError("invalid batch passed")
    except codel.CodelError as e:
        assert e.diagnostic["code"] == expected["batchError"]
        assert e.diagnostic["message"].startswith("batch[1] ")
        assert calls == ["state", "state", "commit"]
    assert asyncio.run(policy.execute_async(facts,0)) == result
    async def verify_async():
        async def provide(call):
            await asyncio.sleep(0)
            return provider(call)
        policy.provider = provide
        assert await asyncio.gather(*(policy.execute_async(facts, 0) for _ in range(2))) == [result, result]

        pending = asyncio.Event()
        async def pause(call):
            pending.set()
            await asyncio.Event().wait()
        policy.provider = pause
        task = asyncio.create_task(policy.execute_async(facts, 0))
        await asyncio.wait_for(pending.wait(), 5)
        task.cancel()
        try:
            await task
        except asyncio.CancelledError:
            return
        raise AssertionError("missing cancellation")
    asyncio.run(verify_async())
    print(policy.revision)

import os
if folder := os.getenv("CODEL_TAPES"):
    with codel.Policy("tests/bindings/calendar") as calendar:
        tape = json.loads((Path(folder) / "calendar.json").read_text())
        assert calendar.replay(tape) == calendar.simulate(tape) == tape["result"]["Ok"]
    with codel.Policy("tests/bindings/numeric") as p:
        detailed = p.record_detailed({"amount": 650, "label": "审批"}, 0)
        assert detailed["details"]["pipeline"] and not detailed["details"]["truncated"]
        assert p.replay(detailed["record"]) == expected["numeric"]
        if os.getenv("CODEL_VERIFY_TAPES"):
            for name in ("python","java","go","node"):
                data=json.loads((Path(folder)/f"{name}.json").read_text())
                assert p.replay(data) == p.simulate(data) == expected["numeric"], name
        else:
            tape=p.record({"amount":650,"label":"审批"},0)
            (Path(folder)/"python.json").write_text(json.dumps(tape))

async def verify_parallel():
    started = []
    ready = asyncio.Event()

    async def respond(call):
        op = call["args"]["operation"]
        started.append(op)
        if len(started) == 2:
            ready.set()
        await asyncio.wait_for(ready.wait(), timeout=3)
        body = {"score": 750} if op == "credit" else {"monthly": 20000}
        return {"status": 200, "body": body}

    with codel.Policy("tests/policies/parallel-table", respond) as p:
        decision = await p.execute_async({"amount": 10}, 0)
        assert decision == expected["parallel"]

asyncio.run(verify_parallel())


history_calls = []


def unavailable(call):
    history_calls.append(call["id"])
    raise codel.AsOfUnavailable()


with codel.Policy("tests/bindings/history", unavailable) as history:
    for run in (history.execute, lambda data, at: asyncio.run(history.execute_async(data, at))):
        try:
            run({}, 0)
            raise AssertionError("historical failure produced a decision")
        except codel.CodelError as e:
            assert e.diagnostic["code"] == "E_AS_OF_UNAVAILABLE"

assert history_calls == ["score", "score"]

with codel.Policy("tests/bindings/numeric") as numbers:
    for token in ("100000", "100000.0", "1e5"):
        n = json.loads(token)
        assert numbers.execute({"amount": n, "label": "x"}, 0)["set"]["half"] == 50000

def lost_ack(call):
    calls.append(call["kind"])
    if call["kind"] == "commit":
        raise TimeoutError()
    return {"found": False}


calls.clear()
with codel.Policy("tests/policies/case-review", lost_ack) as p:
    failed = p.record(facts, 0)
    try:
        p.replay(failed)
        raise AssertionError("uncertain commit released decision")
    except codel.CodelError as e:
        assert e.diagnostic["code"] == expected["unknownCommit"]
        assert "commit outcome unknown" in e.diagnostic["message"]
    assert calls == ["state", "state", "commit"]
