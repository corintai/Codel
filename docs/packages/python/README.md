# Codel Python SDK

Run Codel decision policies in Python 3.9 or later. The platform wheel
includes the native runtime and the offline language specification.

```sh
python3 -m pip install corint-codel
```

From your application directory, run `codel init --policy demo` once with the
[Codel CLI](https://github.com/corintai/Codel/blob/main/README.md#run-your-first-decision).
Run the example from the same directory so the SDK can load `demo/`.

```python
from corint_codel import Policy

with Policy("demo") as policy:
    print(policy.execute({"amount": 99}, 1767225600))
```

[Python SDK guide](https://github.com/corintai/Codel/blob/main/docs/sdk/python.md) · [Source repository](https://github.com/corintai/Codel)
