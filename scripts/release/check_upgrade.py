"""Exercise a same-build edition switch using only the two packaged archives."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
from tempfile import TemporaryDirectory
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from scripts.check_playground import serve


def wait_for_full(api, snapshot):
    # HTTP 202 acknowledges installation. The old listener may still serve
    # Standard until the replacement process takes over, just as in the UI.
    for _ in range(60):
        time.sleep(0.25)
        try:
            current = api("project")
        except ConnectionError:
            continue
        assert current["snapshot"] == snapshot, "Playground session changed during upgrade"
        if current["edition"] == "full":
            return current
        assert current["edition"] == "standard", current["edition"]
    raise AssertionError("Playground did not reconnect to Full after 60 attempts")


def check_edition(cli, expected):
    assert json.loads(subprocess.check_output([cli, "capabilities"]))["edition"] == expected
    metadata = json.loads(subprocess.check_output([cli, "version", "--json"]))
    assert metadata["edition"] == expected
    short = subprocess.check_output([cli, "--version"], text=True)
    assert short == f"codel-cli {metadata['version']} ({expected.title()})\n"


def check(work):
    release = Path(os.getenv("CODEL_DIST", "dist")).resolve()
    archives = list(release.glob("codel-cli-*.tar.gz.sha256"))
    assert len(archives) == 2
    (work / "SHA256SUMS").write_text("".join(p.read_text() for p in archives))
    curl = work / "curl"
    curl.write_text("""#!/bin/sh
set -eu
for arg do
  case "$arg" in
    https://api.github.com/repos/corintai/Codel/releases*) cat "$FIXTURE/releases.json"; exit 0 ;;
  esac
done
while [ "$1" != -o ]; do shift; done
case "$3" in
 https://github.com/corintai/Codel/releases/download/v"$VERSION"/*) ;;
 *) exit 1 ;;
esac
file=${3##*/}
if [ "$file" = SHA256SUMS ]; then cp "$FIXTURE/$file" "$2"
else
  cp "$ARCHIVES/$file" "$2"
  if [ -e "$FIXTURE/corrupt" ]; then echo corrupted >> "$2"; fi
fi
""")
    curl.chmod(0o755)
    cli = work / "bin/codel"
    version = json.loads(Path("version.json").read_text())["version"]
    full_archive, = release.glob("codel-cli-*-full.tar.gz")
    (work / "releases.json").write_text(json.dumps([{
        "tag_name": f"v{version}", "draft": False, "prerelease": False,
        "assets": [{"name": name} for name in ["version.json", "SHA256SUMS", full_archive.name]],
    }]))
    with patch.dict(os.environ, HOME=str(work), PATH=f"{work}:{os.environ['PATH']}", FIXTURE=str(work),
                    ARCHIVES=str(release), VERSION=version):
        subprocess.run(["bash", "scripts/install.sh", "--prefix", work, "--version", version], check=True)
        check_edition(cli, "standard")
        original = cli.read_bytes()
        with serve(cli, work, "--examples", simulator=True) as (project, api):
            assert project["edition"] == "standard" and project["upgrade"]["available"]
            assert project["upgrade"]["bytes"] == full_archive.stat().st_size
            request = dict(confirm="install-full", version=version)
            api("upgrade", request, 401, Authorization="invalid")
            api("upgrade", request, 403, Origin="https://untrusted.invalid")
            api("upgrade", {}, 403)
            api("upgrade", dict(request, url="untrusted"), 403)
            api("upgrade", request, 409, **{"X-Codel-Snapshot": "stale"})
            domain = project["domains"][0]
            group = next(g for g in domain["groups"] if not g["containers"])
            case = group["examples"][0]
            run = dict(domain=domain["id"], pipeline=group["pipeline"], case=case["id"], source=case["source"])
            saved = api("run", run)
            (work / "corrupt").touch()
            api("upgrade", request, 502)
            assert cli.read_bytes() == original
            (work / "corrupt").unlink()
            assert api("upgrade", request, 202)["restarting"]
            full = wait_for_full(api, project["snapshot"])
            assert not full["upgrade"]
            check_edition(cli, "full")
            assert all(not g["missingConnectors"] for d in full["domains"] for g in d["groups"])
            assert api("run", dict(run, mode="history", runId=saved["runId"]))["evidence"] == "history"
            api("upgrade", request, 403)
        for flag, expected in [("--rollback", "standard"), ("--full", "full"), ("--standard", "standard")]:
            subprocess.run([cli, "upgrade", flag, "--yes"], check=True)
            check_edition(cli, expected)
            if expected == "standard":
                assert cli.read_bytes() == original
        with serve(cli, work, "--examples", "--offline") as (_, api):
            api("upgrade", request, 404)

        # A source build or package manager keeps its Standard executable.
        separate = work / ".codel-full/bin/codel"
        for method, location in [
            ("source", "target/debug/codel"), ("npm", "node_modules/@corint/codel-cli/bin/codel"),
            ("homebrew", "Cellar/codel/test/bin/codel"), ("cargo", "cargo/bin/codel"),
        ]:
            source = work / location
            source.parent.mkdir(parents=True)
            shutil.copy2(cli, source)
            if method == "cargo":
                (source.parent.parent / ".crates2.json").write_text(json.dumps({
                    "installs": {f"codel-cli {version} (path+file:///checkout)": {"bins": ["codel"]}},
                }))
            with serve(source, work, "--examples", simulator=True) as (project, api):
                offer = project["upgrade"]
                assert offer["available"] and offer["method"] == method
                assert Path(offer["path"]) == separate
                if method == "source":
                    separate.parent.mkdir(parents=True)
                    separate.write_text("unmanaged")
                    api("upgrade", request, 502)
                    assert separate.read_text() == "unmanaged"
                    separate.unlink()
                assert api("upgrade", request, 202)["restarting"]
                wait_for_full(api, project["snapshot"])
                assert source.read_bytes() == original
                check_edition(separate, "full")


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        check(Path(directory).resolve())
