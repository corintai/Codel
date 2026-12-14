# Codel Python SDK

Use the [shared native library](../codel-ffi/README.md) for your platform.
Install the local wheel with `python3 -m pip install dist/*.whl`.
Use a context manager to release the policy handle.

```python
from codel import Policy

with Policy("examples/risk/risk-pricing") as policy:
    facts = {"operation": "credit.quote", "grade": "B", "term_months": 24}
    print(policy.execute(facts, 1767225600)["set"])
```

Pass a synchronous callable as `provider=`. Raise `StateConflict` for a
definitive conflict. See the [contract test](../../tests/bindings/contract.py).

Use `policy.execute_batch(requests, as_of)` for ordered requests. Use
`await policy.execute_async(facts, as_of)` on Python 3.9+ with a thread-safe
provider. Wait for completion before leaving the context manager.
