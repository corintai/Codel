"""Refresh the reviewed synthetic recordings. Requires local example dependencies."""
import argparse
import json
import subprocess
from pathlib import Path

from web.docker_run import Runtime
from web.server import ROOT, catalog, evaluate, project, sources


def capture(cli, docker):
    data = catalog(cli)
    runtime = Runtime()
    runtime.values = {}
    try:
        for item in data["domains"]:
            domain = item["id"]
            config = ROOT / "config" / domain
            public = subprocess.check_output([cli, "catalog", "project", "--offline"],
                                             input=(config / "bindings.yaml").read_bytes())
            if not (config / "catalog.json").exists() or json.loads((config / "catalog.json").read_bytes()) != json.loads(public):
                (config / "catalog.json").write_bytes(public)
            folder = ROOT / "test" / domain / "records"
            folder.mkdir(exist_ok=True)
            for group in item["groups"]:
                if group["containers"] and not docker:
                    continue
                print(domain, group["pipeline"], flush=True)
                for i, case in enumerate(group["examples"]):
                    steps = group["examples"][:i+1] if group["stateful"] else [case]
                    source = json.dumps(case["request"], ensure_ascii=False)
                    # Preview never invokes Action delivery, even for broker examples.
                    run = evaluate(cli, domain, group, steps, source,
                                   runtime=runtime if group["containers"] else None, preview=True)
                    if "record" not in run or not all(r["passed"] for r in run["checks"]):
                        raise RuntimeError((case["id"], run.get("error"), run["checks"]))
                    record = run["record"]
                    record.pop("profile", None)
                    raw = json.dumps(record, ensure_ascii=False, separators=(",", ":"))
                    project.archive(cli, data, domain, group, case, source, raw, sources(domain))
                    (folder / (case["id"] + ".json")).write_text(raw+"\n", encoding="utf-8")
    finally:
        runtime.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=Path("target/debug/codel"))
    parser.add_argument("--docker", action="store_true")
    args = parser.parse_args()
    capture(args.cli.resolve(), args.docker)
