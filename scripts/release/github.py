"""Common checks for local preparation and the workflow's publication gate."""

import json
import re
import subprocess
import time

from version import REPO, parse, require, validate


def output(*command):
    return subprocess.check_output(command, text=True).strip()


def git(*args):
    return output("git", *args)


def api(endpoint=""):
    path = f"repos/{REPO}"
    return json.loads(output("gh", "api", f"{path}/{endpoint}" if endpoint else path))


def releases():
    # By-tag lookups can miss drafts. Include all pages and their asset metadata.
    rows = []
    while True:
        page = api(f"releases?per_page=100&page={len(rows) // 100 + 1}")
        rows.extend(page)
        if len(page) < 100:
            return rows


def release_for(rows, tag):
    matches = [row for row in rows if row["tag_name"] == tag]
    require(len(matches) <= 1, f"Multiple GitHub releases for {tag}. Resolve duplicate drafts first.")
    return matches[0] if matches else None


def registry_assets(names):
    return any(name.endswith((".crate", ".whl", ".tgz")) for name in names)


def check_mode(names, cli_only):
    combined = registry_assets(names)
    retry = "--resume" if combined else "--resume --cli-only"
    require(cli_only != combined, f"Release mode differs from frozen assets. Use ./scripts/release.sh {retry}.")


def latest(rows=None, *, combined=False):
    # Publication order and the mutable Latest marker are not version order.
    stable = (
        row["tag_name"] for row in (releases() if rows is None else rows)
        if not row["draft"] and not row["prerelease"]
        and re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", row["tag_name"])
        and (not combined or registry_assets(a["name"] for a in row["assets"]))
    )
    return max(stable, key=lambda tag: parse(tag[1:]), default=None)


def baseline(tag, sha):
    if not tag:
        return None
    git("merge-base", "--is-ancestor", f"refs/tags/{tag}", sha)
    data = json.loads(git("show", f"refs/tags/{tag}:version.json"))
    validate(data)
    require(tag == "v" + data["version"], "Tag and released metadata disagree")
    return data


def green(sha, wait=False):
    deadline = time.monotonic() + (3600 if wait else 0)
    endpoint = f"actions/workflows/codel.yml/runs?branch=main&event=push&head_sha={sha}&per_page=1"
    while True:
        runs = api(endpoint)["workflow_runs"]
        if runs and runs[0]["status"] == "completed":
            require(
                runs[0]["conclusion"] == "success" and runs[0]["head_sha"] == sha,
                f"Main CI failed for {sha}. Check {runs[0]['html_url']}",
            )
            return
        require(time.monotonic() < deadline, f"No completed main CI for {sha}. Retry after CI.")
        time.sleep(15)
