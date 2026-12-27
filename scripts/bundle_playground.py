"""Build reproducible CLI assets from the production UI and offline example files."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import sys
import zipfile

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "packages/codel-cli/assets"


def bundle(name, root, patterns, check):
    files = sorted({p for pattern in patterns for p in root.glob(pattern) if p.is_file()})
    if not files:
        raise SystemExit(f"missing files in {root}")
    manifest = {}
    revisions = {}
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as archive:
        for path in files:
            if path.is_symlink() or not path.resolve().is_relative_to(root.resolve()) or (name != "simulator" and path.name == "bindings.yaml"):
                raise SystemExit(f"link in bundle: {path}")
            entry = zipfile.ZipInfo(path.relative_to(root).as_posix())
            entry.create_system = 3
            content = path.read_bytes()
            manifest[entry.filename] = hashlib.sha256(content).hexdigest()
            if path.parent.name == "records":
                record = json.loads(content)
                policy = path.parent.parent.name
                revision = {"policy": record["revision"], "catalog": record.get("catalog_revision")}
                if revisions.setdefault(policy, revision) != revision:
                    raise SystemExit(f"inconsistent record revisions: {policy}")
            archive.writestr(entry, content, zipfile.ZIP_DEFLATED, compresslevel=9)
    target = ASSETS / (name + ".zip")
    if check:
        with zipfile.ZipFile(target) as old, zipfile.ZipFile(data) as new:
            if old.namelist() != new.namelist() or any(old.read(f) != new.read(f) for f in new.namelist()):
                raise SystemExit(f"stale CLI bundle: {name}. Run python3 scripts/bundle_playground.py")
    else:
        ASSETS.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data.getvalue())
    return {"files": manifest, "revisions": revisions}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    web = bundle("web", ROOT / "web/dist", [
        "index.html", "assets/*.js", "assets/*.css", "assets/*.png", "assets/*.woff2",
    ], args.check)
    examples = bundle("examples", ROOT / "examples", [
        "policies/**/*.yaml", "policies/**/*.yml", "policies/**/*.cdl",
        "config/*/catalog.json", "test/*/cases.json", "test/*/records/*.json",
    ], args.check)
    # Simulator data files are never served as web assets or exported.
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(ROOT))
    from examples.test import scenario_databases as db
    fields = json.loads((ROOT / "examples/test/playground/fields.json").read_text())
    helpers = bundle("simulator", ROOT, [
        "examples/test/scenario.sql",
        "examples/test/*/neo4j/*.cypher", "examples/config/*/bindings.yaml",
    ], args.check)
    meta = ASSETS / "simulator.json"
    config = json.dumps({
        "fields": fields, "drivers": db.DRIVERS,
        "reports": db.BUREAU_REPORTS, "cities": db.CITY_HISTORY,
        "sql": {db.DRIVERS[key]: db.fixture(key)
                for key in [db.MYSQL, db.POSTGRES, db.RISINGWAVE, db.CLICKHOUSE]},
    }, sort_keys=True, indent=2) + "\n"
    if args.check:
        if meta.read_text() != config:
            raise SystemExit("stale simulator metadata")
    else:
        meta.write_text(config)
    manifest = ASSETS / "manifest.json"
    content = json.dumps({"api": 1, "web": web["files"], "simulator": helpers["files"], "examples": examples["files"],
                          "revisions": examples["revisions"]}, indent=2, sort_keys=True) + "\n"
    if args.check:
        if manifest.read_text() != content:
            raise SystemExit("stale Playground manifest")
    else:
        manifest.write_text(content)
