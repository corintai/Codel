# Codel Python SDK

Run Codel decision policies in Python 3.9 or later. The platform wheel
includes the native runtime and the offline language specification.

```sh
python3 -m pip install corint-codel
```

Create a demo policy with `codel init --policy demo` using the
[Codel CLI](https://github.com/corintai/Codel/blob/main/docs/cli/README.md).
From the directory containing `demo/`, run the following example.

```python
from corint_codel import Policy

with Policy("demo") as policy:
    print(policy.execute({"amount": 99}, 1767225600))
```

[Python SDK guide](https://github.com/corintai/Codel/blob/main/docs/sdk/python.md) · [Source repository](https://github.com/corintai/Codel)
