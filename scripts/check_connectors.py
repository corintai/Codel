"""Check public Cargo forwarding, packaging arguments and base dependency isolation."""
import json
from pathlib import Path
import subprocess


def output(*args):
    return subprocess.check_output(args, text=True)


def main():
    cli = "./scripts/package.sh"
    bindings = "./scripts/package-bindings.sh"
    names = output(cli, "--list-connectors").splitlines()
    assert len(set(names)) == len(names) == 15
    assert output(bindings, "--list-connectors").splitlines() == names
    for script in (cli, bindings):
        for invalid in ("", "postgre", "redis,redis", "none,postgres", "all,redis", "redis,"):
            result = subprocess.run([script, "--connectors", invalid], capture_output=True)
            assert result.returncode == 2, (script, invalid)
    metadata = json.loads(output("cargo", "metadata", "--format-version=1", "--no-deps", "--locked"))
    manifests = {package["name"]: package["features"] for package in metadata["packages"]}
    for package in ("codel-cli", "codel-ffi", "codel", "codel-runtime"):
        features = manifests[package]
        assert not features.get("default"), package
        group = set(features["all-connectors"])
        assert group - {"remote-files"} | set(features["remote-files"]) == set(names)
        assert set(features["remote-files"]) == {n for n in names if n.startswith("file-")}
        assert set(names) <= features.keys()
    excluded = {"sqlx-postgres", "sqlx-mysql", "neo4rs", "redis", "rskafka", "opendal", "bigdecimal"}
    for package in ("codel-cli", "codel-ffi", "codel-plugin-host"):
        tree = output("cargo", "tree", "--locked", "-p", package,
                      "--edges", "normal", "--prefix", "none")
        present = {line.split()[0] for line in tree.splitlines()}
        assert not present & excluded, (package, present & excluded)
        assert {"sqlx-sqlite", "reqwest", "rusqlite"} <= present
    release = json.loads(Path("version.json").read_text())
    for choice in ("", "risingwave", "postgres,redis,kafka", "all-connectors"):
        args = ["cargo", "run", "--locked", "-q", "-p", "codel-cli"]
        if choice:
            args += ["--features", choice]
        args += ["--"]
        report = json.loads(output(*args, "capabilities"))
        info = report["connectors"]
        edition = {"": "standard", "all-connectors": "full"}.get(choice, "custom")
        assert report["edition"] == edition
        assert json.loads(output(*args, "version", "--json")) == dict(release, edition=edition)
        version, label = release["version"], edition.title()
        assert output(*args, "--version") == f"codel-cli {version} ({label})\n"
        assert output(*args, "version") == f"Codel CLI {version} ({label}, build {release['build']})\n"
        if edition == "custom":
            change = subprocess.run([*args, "upgrade", "--full", "--yes"], capture_output=True)
            assert change.returncode != 0 and b"Custom connector build" in change.stderr
        expected = set(names) if choice == "all-connectors" else set(filter(None, choice.split(",")))
        assert set(info["enabled"]) == expected
        assert set(info["disabled"]) == set(names) - expected
        assert set(info["builtin"]) == {"sqlite", "http", "file-https", "model-http", "action-http"}


if __name__ == "__main__":
    main()
