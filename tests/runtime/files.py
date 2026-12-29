"""Exercise file resources and verify omitted drivers fail before contacting storage."""
import hashlib
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from corint_codel import Policy, CodelError, capabilities
from object_store import object_store


with TemporaryDirectory() as temp:
    root = Path(temp)
    (root / "input-schema.yaml").write_text("name: query\nfields: {n: {type: NUMBER, required: true}}\n")
    (root / "registry.yaml").write_text("""codel: "0.1"
registry: [{pipeline: classify, when: "true"}]
pipeline:
  id: classify
  name: Numeric membership
  decision:
    - when: facts.n in list.nums
      results: {outcome: DECLINE}
    - default: true
      results: {outcome: PASS}
""")
    path = root / "bucket" / "data.json"
    path.parent.mkdir()
    resources = root / "runtime.json"
    source = b"[1]"
    pin = hashlib.sha256(source).hexdigest()

    contracts = {"nums": {"description": "Blocked numbers",
                          "key": {"type": "NUMBER", "description": "Number"}, "match_type": "EXACT"}}

    def load(uri, **settings):
        provider = dict(id="local", type="file", driver="json", path=uri, **settings)
        resources.write_text(json.dumps({"provider": [dict(provider, lists={"nums": dict(contracts["nums"], reload_interval=60)})]}))
        return Policy(root, resources=resources)

    disabled = capabilities()["connectors"]["disabled"]
    auth = {"file-s3": "AWS4-HMAC-SHA256", "file-gcs": "Bearer", "file-oss": "OSS"}
    with object_store(path.parent) as requests:
        for uri in [path.as_uri(), "bucket/data.json", "s3://bucket/data.json",
                    "gs://bucket/data.json", "oss://bucket/data.json"]:
            backend = {"s3":"file-s3","gs":"file-gcs","oss":"file-oss"}.get(uri.split(":")[0])
            if backend in disabled:
                try:
                    with load(uri, sha256=pin):
                        raise AssertionError("disabled driver accepted")
                except CodelError as error:
                    assert error.diagnostic["code"] == "E_BINDING" and backend in str(error)
                continue
            path.write_bytes(source)
            with load(uri, sha256=pin) as policy:
                assert policy.execute({"n": 1}, 0)["outcome"] == "DECLINE"
                path.write_text("[2]")
                assert policy.execute({"n": 2}, 0)["outcome"] == "PASS"
            for content, settings in [(b"[2]", {"sha256": pin}), (b"{", {})]:
                path.write_bytes(content)
                try:
                    with load(uri, **settings) as policy:
                        policy.execute({"n": 2}, 0)
                    raise AssertionError("invalid snapshot accepted")
                except CodelError as error:
                    assert error.diagnostic["code"] in ("E_BINDING", "E_LIST_UNAVAILABLE"), error
        expected = {v for k, v in auth.items() if k not in disabled}
        assert {scheme for _, scheme in requests} == expected, requests
        assert len(requests) == 3 * len(expected), requests
        try:
            with load("s3://bucket/missing.json") as policy:
                policy.execute({"n": 1}, 0)
            raise AssertionError("missing object accepted")
        except CodelError as error:
            assert "missing.json" not in str(error)
    for invalid in ["http://objects.invalid", "https://credentials@objects.invalid",
                    "https://objects.invalid/?token=secret"]:
        with patch.dict(os.environ, CODEL_FILE_S3_ENDPOINT=invalid):
            try:
                with load("s3://bucket/data.json"):
                    raise AssertionError("unsafe endpoint accepted")
            except CodelError as error:
                assert error.diagnostic["code"] == "E_BINDING" and invalid not in str(error)
    print("File snapshot, integrity and connector availability checks passed")
    for backend in ("SFTP", "HDFS"):
        uri = os.getenv(f"CODEL_TEST_{backend}_URI")
        if uri:
            assert uri.startswith(backend.lower() + "://")
            with load(uri, sha256=pin) as policy:
                assert policy.execute({"n": 1}, 0)["outcome"] == "DECLINE"
                assert policy.execute({"n": 2}, 0)["outcome"] == "PASS"
            print(backend, "snapshot and membership passed")
