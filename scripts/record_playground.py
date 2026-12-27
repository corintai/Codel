"""Refresh synthetic recordings from a CLI rebuilt with the current examples."""
import argparse
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

if __package__:
    from .check_playground import serve
else:
    from check_playground import serve


def capture(cli, docker):
    root = Path(__file__).resolve().parents[1] / "examples"
    session = str(uuid4())
    with TemporaryDirectory() as tmp, serve(cli, Path(tmp), "--live", "--examples", simulator=True) as (data, api):
        try:
            for item in data["domains"]:
                domain = item["id"]
                config = root / "config" / domain
                public = subprocess.check_output([cli, "catalog", "project", "--offline"],
                                                 input=(config / "bindings.yaml").read_bytes())
                remote = api("sets/" + domain)
                folder = root / "test" / domain
                if json.loads(public) != remote["catalog"] or any(
                    (root / "policies" / domain / name).read_text() != text
                    for name, text in remote["files"].items() if name != "bindings.yaml"
                ):
                    raise RuntimeError("Rebundle current examples and rebuild the CLI first")
                if not (config / "catalog.json").exists() or json.loads((config / "catalog.json").read_bytes()) != json.loads(public):
                    (config / "catalog.json").write_bytes(public)
                (folder / "records").mkdir(exist_ok=True)
                for group in item["groups"]:
                    if group["containers"] and not docker:
                        continue
                    print(domain, group["pipeline"], flush=True)
                    for case in group["examples"]:
                        # Previews never deliver. Validate the snapshot against the SDK replay command.
                        result = api("run", dict(domain=domain, pipeline=group["pipeline"], case=case["id"],
                                                source=case["source"], session=session, preview=True,
                                                mode="docker" if group["containers"] else "local"))
                        run = result[-1]["result"] if isinstance(result, list) else result
                        if "record" not in run or not run["checks"] or not all(r["passed"] for r in run["checks"]):
                            raise RuntimeError((case["id"], run.get("error"), run.get("checks")))
                        record = run["record"]
                        record.pop("profile", None)
                        raw = json.dumps(record, ensure_ascii=False, separators=(",", ":")) + "\n"
                        path = Path(tmp) / "record.json"
                        path.write_text(raw)
                        subprocess.run([cli, "replay", "--offline", "--no-daemon", "-p", root / "policies" / domain,
                                        "--catalog", config / "catalog.json", "--record", path],
                                       stdout=subprocess.DEVNULL, check=True)
                        (folder / "records" / (case["id"] + ".json")).write_text(raw, encoding="utf-8")
        finally:
            api("session", dict(session=session, action="end"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=Path("target/debug/codel"))
    parser.add_argument("--docker", action="store_true")
    args = parser.parse_args()
    capture(args.cli.resolve(), args.docker)
