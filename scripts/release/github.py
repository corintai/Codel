"""Common checks for local preparation and the workflow's publication gate."""

import json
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


def latest():
    releases = json.loads(
        output(
            "gh",
            "release",
            "list",
            "-R",
            REPO,
            "--exclude-drafts",
            "--exclude-pre-releases",
            "--limit",
            "1",
            "--json",
            "tagName",
        )
    )
    if not releases:
        return None
    tag = releases[0]["tagName"]
    require(tag.startswith("v"), f"Unexpected previous tag {tag}")
    parse(tag[1:])
    return tag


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
