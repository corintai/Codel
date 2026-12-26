"""Export one self-contained offline example. Never include live bindings."""
from io import BytesIO
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile

from examples.test.contracts import equal
from examples.test.inventory import ROOT

TEMPLATES = Path(__file__).parent / "example"


class CatalogError(RuntimeError):
    """The offline catalog could not be built from the local bindings."""


def unique_object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("Duplicate JSON member")
    return obj


def archive(cli, data, domain, group, case, source, raw, files):
    if not isinstance(raw, str):
        raise ValueError("Missing execution")
    record = json.loads(raw, object_pairs_hook=unique_object)
    if not isinstance(record, dict) or not all(k in record for k in ("as_of", "observations", "facts", "result")):
        raise ValueError("Invalid execution")
    if not equal(json.loads(source, object_pairs_hook=unique_object), record["facts"]):
        raise ValueError("Request does not match the record")
    # The profile is an optional local diagnostic, not replay evidence.
    if "profile" in record:
        record.pop("profile")
        raw = json.dumps(record, ensure_ascii=False, separators=(",", ":"))
    config = ROOT / "config" / domain / "bindings.yaml"
    if config.is_symlink() or not config.resolve().is_relative_to((ROOT / "config").resolve()):
        raise ValueError("Expected local example bindings")
    try:
        catalog = subprocess.run([cli, "catalog", "project", "--offline"], input=config.read_bytes(),
                                 capture_output=True, check=True, timeout=10).stdout
    except subprocess.CalledProcessError as exc:
        raise CatalogError from exc
    # Replay the exact exported files, including snapshots and policy revision.
    with TemporaryDirectory(prefix="playground-replay-") as tmp:
        root = Path(tmp)
        for name, content in files.items():
            path = root / "policy" / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content, encoding="utf-8")
        (root / "catalog.json").write_bytes(catalog)
        (root / "record.json").write_text(raw, encoding="utf-8")
        result = subprocess.run([cli, "replay", "--offline", "--no-daemon", "--policy", "policy",
                                 "--catalog", "catalog.json", "--record", "record.json"],
                                cwd=root, capture_output=True, check=True, timeout=35)
        # An edited event may select another route in the same Registry.
        pipeline = next((event["path"][0] for event in record.get("trace", []) if event.get("path")), group["pipeline"])
        entry = group["source"]
        if pipeline != group["pipeline"]:
            info = subprocess.check_output([cli, "inspect", "--offline", "--no-daemon", "--policy", "policy",
                                            "pipeline." + pipeline], cwd=root, timeout=35)
            entry = json.loads(info)["node"]["source"]
            if entry not in files:
                raise ValueError("Unknown execution entry")
    buf = BytesIO()
    with ZipFile(buf, "w", compression=ZIP_DEFLATED) as bundle:
        bundle.writestr("README.md", (ROOT.parent / "docs/guides/playground-export.md").read_bytes())
        for name in ("replay.py", "replay.ts", "replay.sh"):
            bundle.writestr(name, (TEMPLATES / name).read_bytes())
        for name, content in files.items():
            bundle.writestr("policy/" + name, content)
        bundle.writestr("catalog.json", catalog)
        bundle.writestr("record.json", raw)
        bundle.writestr("expected.json", result.stdout)
        bundle.writestr("facts.json", source)
        bundle.writestr("observations.json", json.dumps(record["observations"], ensure_ascii=False, indent=2))
        bundle.writestr("as-of.txt", str(record["as_of"]))
        bundle.writestr("version.txt", data["version"])
        bundle.writestr("scenario.json", json.dumps(dict(domain=domain, pipeline=pipeline,
                                                       source_pipeline=group["pipeline"], file="policy/" + entry, case=case["id"]), indent=2))
    return buf.getvalue()
