import json
from pathlib import Path
import corint_codel as codel

calls = []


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
    assert calls == ["state", "state", "commit"] * 2
    assert result == {"outcome": "APPROVE", "actions": ["QUEUE_REVIEW"]}
    assert record["trace"]
    import asyncio
    assert policy.execute_batch([facts, facts], 0) == [result, result]
    calls.clear()
    try:
        policy.execute_batch([facts, {}, facts], 0)
        raise AssertionError("invalid batch passed")
    except codel.CodelError as e:
        assert e.diagnostic["code"] == "E_INPUT_SCHEMA"
        assert e.diagnostic["message"].startswith("batch[1] ")
        assert calls == ["state", "state", "commit"]
    assert asyncio.run(policy.execute_async(facts,0)) == result
    print(policy.revision)

import os
if folder := os.getenv("CODEL_TAPES"):
    with codel.Policy("tests/bindings/numeric") as p:
        if os.getenv("CODEL_VERIFY_TAPES"):
            for name in ("python","java","go","node"):
                data=json.loads((Path(folder)/f"{name}.json").read_text())
                assert p.replay(data)["set"]==dict(half=325.0,label="审批",limit=9007199254740991)
        else:
            tape=p.record({"amount":650,"label":"审批"},0)
            (Path(folder)/"python.json").write_text(json.dumps(tape))
