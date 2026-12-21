"""Business contracts checked against a live explain record, before counting a pass."""


def equal(actual, expected):
    if isinstance(expected, dict):
        return (isinstance(actual, dict) and actual.keys() == expected.keys()
                and all(equal(actual[k], v) for k, v in expected.items()))
    if isinstance(expected, list):
        return isinstance(actual, list) and len(actual) == len(expected) and all(
            equal(x, y) for x, y in zip(actual, expected))
    return isinstance(actual, bool) == isinstance(expected, bool) and actual == expected


def matches(result, expected):
    if not expected.get("outcome"):
        raise ValueError("expected.outcome is required")
    for key, value in {"actions": [], "reasons": [], **expected}.items():
        if key == "set":
            fields = result.get("set", {})
            if not isinstance(fields, dict) or any(k not in fields or not equal(fields[k], v) for k, v in value.items()):
                return False
        elif key in ("actions", "reasons"):
            if not equal(result.get(key, []), value):
                return False
        elif key not in result or not equal(result[key], value):
            return False
    return True


def writes(record):
    result = []
    for obs in record.get("observations", []):
        if obs["call"]["kind"] == "commit":
            if obs["response"].get("Ok", {}).get("committed") is not True or not obs["call"]["args"]:
                raise ValueError("Unconfirmed or empty commit")
            for item in obs["call"]["args"]:
                result.append({key: item[key] for key in ("id", "key", "value")})
    return result


def verify(record, case):
    result = record["result"].get("Ok", {})
    if not matches(result, case["expected"]):
        raise ValueError(f"Expected {case['expected']}, received {record['result']}")
    commits = writes(record)
    if not equal(commits, case.get("writes", [])):
        raise ValueError(f"Unexpected State writes: {commits}")
    models = [{"id": o["call"]["id"], "args": o["call"]["args"], "output": o["response"].get("Ok")}
              for o in record.get("observations", []) if o["call"]["kind"] == "model"]
    if not equal(models, case.get("models", [])):
        raise ValueError(f"Unexpected model calls: {models}")


# Additional requests per sequence, kept separate from the numbered case inventory.
SEQUENCES = {"quota": 5, "renewal": 5, "download": 5, "ingest_document": 6}


def verify_sequence(pipeline, cases, evaluate):
    """Probe persistence separately from the numbered stories, starting with an empty State."""
    first = cases[0]["request"]
    probes = []

    def step(request, outcome, counter, value, fields=None, reason=None):
        record = evaluate(request)
        result = record["result"]["Ok"]
        key = request.get("author_id", request.get("subject"))
        expected = [] if value is None else [{"id": counter, "key": key, "value": value}]
        if (result["outcome"] != outcome or not equal(writes(record), expected)
                or any(not equal(result.get("set", {}).get(k), v) for k, v in (fields or {}).items())
                or (reason and not any(r["code"] == reason for r in result.get("reasons", [])))):
            raise ValueError(f"{pipeline} sequence: expected {outcome}, {expected}, {fields}, {reason}")
        asserted = ["outcome", "writes", *("set." + k for k in fields or {})]
        if reason:
            asserted.append("reasons.code")
        probes.append((record, asserted))
        return result.get("actions", [])

    if pipeline == "quota":
        for n in (1, 2):
            step(first, "APPROVE", "calls", n, {"reserved": n})
        step(dict(first, subject="other-task"), "APPROVE", "calls", 1, {"reserved": 1})
        for _ in range(2):
            if not equal(step(first, "HOLD", "calls", None), cases[2]["expected"]["actions"]):
                raise ValueError("Quota exhausted but authorization changed")
            probes[-1][1].append("actions")
    elif pipeline == "renewal":
        review = cases[1]["request"]
        step(review, "REVIEW", "renewal_flags", 1)
        step(cases[2]["request"], "REVIEW", "renewal_flags", 1)
        step(review, "REVIEW", "renewal_flags", 2, {"escalate_review": True})
        step(first, "APPROVE", "renewal_flags", 0)
        step(review, "REVIEW", "renewal_flags", 1, {"escalate_review": False})
    elif pipeline == "download":
        step(first, "REVIEW", "download_flags", 1)
        step(dict(first, subject="second-staff"), "REVIEW", "download_flags", 1, {"consecutive_flags": 1})
        actions = step(first, "REVIEW", "download_flags", 2, {"consecutive_flags": 2})
        if actions[0]["params"]["escalate"] is not True:
            raise ValueError("Repeated download alert did not escalate")
        probes[-1][1].append("actions.0.params.escalate")
        step(cases[1]["request"], "APPROVE", "download_flags", 0)
        step(first, "REVIEW", "download_flags", 1, {"consecutive_flags": 1})
    elif pipeline == "ingest_document":
        step(first, "REVIEW", "strikes", 1)
        step(first, "REVIEW", "strikes", 2)
        step(dict(first, author_id="other-author"), "REVIEW", "strikes", 1)
        step(first, "DECLINE", "strikes", 3, reason="REPEATED_FLAGS")
        step(dict(first, text="Official client release notes with two reference links."), "APPROVE", "strikes", 0)
        step(first, "REVIEW", "strikes", 1, reason="FLAGGED_DOCUMENT")
    if len(probes) != SEQUENCES[pipeline]:
        raise ValueError(f"{pipeline}: incomplete State sequence")
    return probes
