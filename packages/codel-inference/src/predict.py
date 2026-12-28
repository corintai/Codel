"""One private JSON-lines worker per bound model. Read the verified bytes once."""
import hashlib
import json
import sys

import numpy as np

path, checksum, width = sys.argv[1:]
with open(path, "rb") as stream:
    data = stream.read()
if hashlib.sha256(data).hexdigest() != checksum:
    raise ValueError("model digest changed")

count, predict = load_model(data)
if count != int(width):
    raise ValueError("model width mismatch")
del data
if predict(np.zeros((1, count), dtype=np.float64)).size != 1:
    raise ValueError("expected a single model output")
print("ready", flush=True)
for line in sys.stdin:
    inputs = np.asarray([json.loads(line)], dtype=np.float64)
    value = float(predict(inputs).item())
    print(json.dumps(value, allow_nan=False), flush=True)
