"""Exercise the installed CLI, HTTP session and downloaded artifacts offline."""
import argparse
import io
import json
import os
import signal
import socket
import subprocess
import tempfile
import zipfile
from contextlib import contextmanager
from http.client import HTTPConnection
from pathlib import Path
from urllib.parse import urlsplit


@contextmanager
def serve(cli, cwd, *args, simulator=False):
    process = subprocess.Popen(
        [cli, "playground", "--port", "0", "--no-open", *args], cwd=cwd,
        env=dict(os.environ, PATH=os.environ["PATH"] if simulator else "", CODEL_HOME=str(cwd / "unused")),
        stdout=subprocess.PIPE, text=True)
    try:
        banner = process.stdout.readline()
        url = urlsplit(process.stdout.readline().strip())
        assert url.hostname == "127.0.0.1" and url.fragment.startswith("token=")
        headers = {"Authorization": "Bearer " + url.fragment[6:],
                   "Content-Type": "application/json", "Origin": "http://" + url.netloc}


        def request(path, body=None, status=200, **extra):
            conn = HTTPConnection(url.hostname, url.port, timeout=650 if simulator else 40)
            raw = json.dumps(body).encode() if body is not None else None
            conn.request("POST" if raw else "GET", "/api/v1/" + path if path else "/",
                         raw, {**headers, **extra})
            response = conn.getresponse()
            data = response.read()
            conn.close()
            assert response.status == status, (path, response.status, data[:200])
            assert response.getheader("Cache-Control") == "no-store"
            if response.getheader("Content-Type") == "application/json":
                return json.loads(data)
            if response.getheader("Content-Type") == "application/x-ndjson":
                return [json.loads(line) for line in data.splitlines()]
            return data

        assert b"<html" in request("")
        request("project", status=401, Authorization="invalid")
        request("project", status=403, Host="untrusted.invalid")
        request("project", status=403, Origin="https://untrusted.invalid")
        project = request("project")
        expected_live = "--live" in args or (project["origin"] == "examples" and "--offline" not in args)
        assert ("live" if expected_live else "offline") in banner
        assert bool(project["capabilities"].get("simulator")) == (expected_live and project["origin"] == "examples")
        headers["X-Codel-Snapshot"] = project["snapshot"]
        request("run", {}, status=409, **{"X-Codel-Snapshot": "stale"})
        request("run", {"source": "x" * 262144}, status=413)
        yield project, request
    finally:
        if process.poll() is None:
            process.send_signal(signal.SIGINT)
        try:
            process.wait(timeout=90 if simulator else 10)
        except subprocess.TimeoutExpired:
            process.kill()
            raise
        process.stdout.close()
        assert process.returncode == 0, process.returncode


def check(cli, root):
    def command(*args, cwd=root, status=0):
        p = subprocess.run([cli, *args], cwd=cwd, capture_output=True, timeout=30)
        assert p.returncode == status, (args, p.stderr[:300])
        return p.stdout

    def replay(data, name):
        folder = root / name
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            assert not any(f.endswith("resources.yaml") for f in archive.namelist())
            archive.extractall(folder)
        args = ["replay", "--offline", "-p", "policy", "--record", "record.json"]
        assert not (folder / "catalog.json").exists()
        assert json.loads(command(*args, cwd=folder)) == json.loads((folder / "expected.json").read_bytes())
        return folder

    with serve(cli, root) as (project, api):
        assert project["origin"] == "examples"
        domain = project["domains"][0]
        group = domain["groups"][0]
        case = group["examples"][0]
        body = dict(domain=domain["id"], pipeline=group["pipeline"], case=case["id"], source=case["source"])
        live = api("run", body)
        assert live["evidence"] == "live" and live["checks"][0]["passed"]
        replayed = api("run", dict(body, mode="history", runId=live["runId"], source="{}", deliver=True))
        assert replayed["evidence"] == "history" and "receipts" not in replayed
        assert replayed["record"]["result"] == live["record"]["result"]
        run = api("run", dict(body, mode="replay"))
        for d in project["domains"]:
            for g in d["groups"]:
                if not g["containers"]:
                    continue
                for c in g["examples"]:
                    saved = api("run", dict(domain=d["id"], pipeline=g["pipeline"], case=c["id"],
                                             source=c["source"], mode="replay", preview=True))
                    assert saved["evidence"] == "replay" and saved["checks"][0]["passed"]
        assert run["checks"][0]["passed"] and run["evidence"] == "replay"
        folder = replay(api("export", {"runId": run["runId"], "kind": "strict"}), "example")
        manifest = folder / "scenario.json"
        metadata = json.loads(manifest.read_bytes())
        contracts = metadata["resource_contracts"]
        assert contracts["revision"] == domain["catalogRevision"]
        assert "provider" not in contracts
        report = json.loads(command("verify", "--offline", "-p", "policy", "--suite", "suite.json",
                                    "--fixture", "fixture.json", cwd=folder))
        assert report["passed"] and report["catalog_revision"] == contracts["revision"]
        explained = json.loads(command("explain", "--offline", "-p", "policy", "--evidence",
                                        "--as-of", (folder / "as-of.txt").read_text(),
                                        "--facts", folder / "facts.json", "--fixture", "observations.json", cwd=folder))
        assert explained["catalog_revision"] == contracts["revision"]
        contracts["revision"] = "0" * 64
        manifest.write_text(json.dumps(metadata))
        command("replay", "--offline", "-p", "policy", "--record", "record.json", cwd=folder, status=1)
    with serve(cli, root, "--offline", "--examples") as (project, api):
        assert not project["capabilities"]["canSimulate"]
        api("project", status=403, **{"X-Codel-Simulator": "1"})
    command("playground", "--live", "--offline", status=2)
    # Exercise the same synthetic cases from disk, without a hardcoded domain ID.
    command("playground", "--export-examples", "workspace")
    repo = root / "workspace"
    assert not list(repo.rglob("catalog.json"))
    assert not list(repo.rglob("resources.yaml"))
    command("repo", "validate", "workspace")
    cases = repo / "test" / domain["id"] / "cases.json"
    original = cases.read_bytes()
    suite = json.loads(original)
    suite["resource_contracts"]["revision"] = "0" * 64
    cases.write_text(json.dumps(suite))
    command("repo", "validate", "workspace", status=1)
    cases.write_bytes(original)
    for section in ("policies", "test", "config"):
        (repo / section / domain["id"]).rename(repo / section / "new_team")
    with serve(cli, repo) as (project, api):
        assert project["origin"] == "repository"
        assert project["domains"][0]["id"] == "new_team"
        args = dict(domain="new_team", pipeline=group["pipeline"], case=case["id"], source=case["source"])
        assert api("run", args)["checks"][0]["passed"]
        assert api("run", dict(args, source='{"x":1,"x":2}'))["error"]
    # A tampered recording cannot certify a run. Deleting it never falls back
    # to a matching embedded record or to a live provider.
    recording = repo / "test/new_team/records" / (case["id"] + ".json")
    record = json.loads(recording.read_bytes())
    record["revision"] = "0" * 64
    recording.write_text(json.dumps(record))
    with serve(cli, repo) as (_, api):
        assert api("run", args)["error"]
    recording.unlink()
    with serve(cli, repo) as (_, api):
        result = api("run", args)
        assert "E_INCOMPARABLE" in result["error"], result
    command("playground", "--examples", "--repo", ".", status=2)
    command("playground", "--export-examples", ".", status=1)
    command("init", "-p", "loan")
    loan = root / "loan"
    registry = loan / "registry.yaml"
    original = registry.read_text()
    (loan / "secret.txt").write_text("private")
    with serve(cli, loan) as (project, api):
        assert project["origin"] == "policy"
        assert "secret.txt" not in api("sets/policy")["files"]
        group = project["domains"][0]["groups"][0]
        body = dict(domain="policy", pipeline=group["pipeline"], case=group["examples"][0]["id"])
        draft = {"registry.yaml": original.replace(">= 100", "> 100")}
        for amount in (99, 101, 100):
            body["source"] = json.dumps(dict(amount=amount))
            base = api("run", body)
            result = api("compare", dict(body, runId=base["runId"], draft=draft))
            assert result["comparison"]["changed"] == (["outcome"] if amount == 100 else [])
        assert result["record"]["result"]["Ok"]["outcome"] == "APPROVE"
        assert registry.read_text() == original
        key = result["runId"]
        folder = replay(api("export", dict(runId=key, kind="strict")), "edited")
        report = command("verify", "--offline", "-p", "policy", "--suite", "suite.json",
                         "--fixture", "fixture.json", cwd=folder)
        assert json.loads(report)["passed"]
        (root / "patch.json").write_text(json.dumps(api("export", dict(runId=key, kind="patch"))))
        command("patch", "--offline", "-p", "loan", "--dry-run", "patch.json")
        assert api("run", dict(body, draft={"../x.yaml": ""}))["error"]
        registry.write_text("invalid")
        api("reload", {}, status=400)
        assert api("run", body)["record"]["result"]["Ok"]["outcome"] == "REVIEW"
        registry.write_text(original)
        (loan / "expected.json").unlink()
        assert api("reload", {})["snapshot"] != project["snapshot"]
        api("run", body, status=409)
    for n in (42, 9007199254740992, 9007199254740993):
        raw = json.dumps(dict(amount=n))
        (loan / "request.json").write_text(raw)
        with serve(cli, loan) as (project, api):
            case = project["domains"][0]["groups"][0]["examples"][0]
            assert case["source"] == raw
            result = api("run", dict(body, source=raw))
            if "record" in result:
                assert result["checks"][0]["passed"] is None
                assert json.loads(result["recordJson"])["facts"]["amount"] == n
            else:
                assert n > 42 and "E_INPUT_SCHEMA" in result["error"], result
    # A request array expands once per entry, even without named cases.
    request = loan / "request.json"
    request.write_text('[{"amount":99},{"amount":100}]')
    expected = loan / "expected.json"
    expected.write_text('[{"outcome":"APPROVE"},{"outcome":"REVIEW"}]')
    with serve(cli, loan) as (project, api):
        cases = project["domains"][0]["groups"][0]["examples"]
        assert len(cases) == 2
        for case in cases:
            result = api("run", dict(body, case=case["id"], source=case["source"]))
            assert result["checks"][0]["passed"]
    request.write_text('{"amount":100}')
    expected.write_text('{"outcome":"REVIEW"}')
    fixture = dict(as_of=1700000000, calls=[], responses={}, cases=[
        dict(name="small", calls=[], facts={"amount": 99}, expected={"outcome": "APPROVE"})])
    (loan / "fixtures.json").write_text(json.dumps(fixture))
    with serve(cli, loan) as (project, api):
        cases = project["domains"][0]["groups"][0]["examples"]
        assert len(cases) == 2
        for case in cases:
            result = api("run", dict(body, case=case["id"], source=case["source"]))
            assert result["evidence"] == "fixture" and result["checks"][0]["passed"]
            assert result["record"]["as_of"] == fixture["as_of"]
    # Explicit cases and their fallback fixture share a directory.
    suite = loan / "cases.json"
    suite.write_text(json.dumps({"groups": [{"pipeline": body["pipeline"], "examples": [
        {"id": "explicit", "request": {"amount": 100}, "expected": {"outcome": "REVIEW"}}
    ]}]}))
    with serve(cli, loan) as (project, api):
        assert project["domains"][0]["hasFixture"]
        case = project["domains"][0]["groups"][0]["examples"][0]
        result = api("run", dict(body, case="explicit", source=case["source"]))
        assert result["evidence"] == "fixture" and result["checks"][0]["passed"], result
        api("project", status=403, **{"X-Codel-Simulator": "1"})
    suite.unlink()
    (loan / "fixtures.json").unlink()
    request.unlink()
    expected.unlink()
    with serve(cli, loan) as (project, api):
        case = project["domains"][0]["groups"][0]["examples"][0]
        assert case["blank"] and case["source"] == "{}"
        assert api("run", body)["checks"][0]["passed"] is None
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        command("playground", "--no-open", "--port", str(listener.getsockname()[1]), cwd=loan, status=1)
    (loan / "registry.yml").symlink_to(registry)
    command("playground", "--no-open", cwd=loan, status=1)
    (loan / "registry.yml").unlink()
    (loan / "config").mkdir()
    (loan / "policies").mkdir()
    command("playground", "--no-open", cwd=loan, status=1)
    command("playground", "--repo", "loan", "--no-open", status=1)
    command("playground", "-p", "loan", "--entry", "../registry.yaml", "--no-open", status=1)
    print("Playground offline startup, replay, drafts and exports passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=Path("target/debug/codel"))
    with tempfile.TemporaryDirectory() as temp:
        check(parser.parse_args().cli.resolve(), Path(temp))
