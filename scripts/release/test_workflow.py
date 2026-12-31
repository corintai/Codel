"""Check the release job boundaries offline, without running Actions."""

import json
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def jobs():
    # Keep the release test suite dependency-free. Inspect top-level jobs
    # and their step boundaries, leaving YAML syntax checks to actionlint.
    workflow = (ROOT / ".github/workflows/release.yml").read_text()
    parts = re.split(r"^  ([\w-]+):\n", workflow.split("\njobs:\n", 1)[1], flags=re.M)
    return dict(zip(parts[1::2], parts[2::2]))


class ReleaseWorkflow(unittest.TestCase):
    def test_cli_checks_do_not_depend_on_registries(self):
        workflow = jobs()
        build = workflow["build"]
        steps = build.split("\n      - ")
        archives, = [step for step in steps if "package-cli.sh" in step]
        self.assertNotIn("if:", archives)
        self.assertIn("./scripts/release/check-archives.sh", archives)
        self.assertIn("scripts/release/check_upgrade.py", archives)
        for step in steps:
            if "package-bindings.sh" in step or "cargo package" in step:
                self.assertIn("!inputs.github_only", step)
        self.assertIn("needs: draft", workflow["publish-cli"])
        self.assertNotIn("github_only", workflow["publish-cli"])
        self.assertIn("artifacts.py promote", workflow["publish-cli"])
        for job, dependency in [("publish-registries", "publish-cli"), ("check-registries", "publish-registries")]:
            self.assertIn("needs: " + dependency, workflow[job])
            self.assertIn("!inputs.github_only", workflow[job])
            self.assertNotIn("artifacts.py promote", workflow[job])

    def test_cli_only_rehearsal_checks_both_bundles_without_sdk_tools(self):
        # Only the build and CLI processes are stand-ins. The rehearsal,
        # extraction and bundle comparison run against actual local files.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            tools = root / "scripts/release"
            tools.mkdir(parents=True)
            for name in ("check-local.sh", "check-archives.sh", "check_bundle.py"):
                shutil.copy(ROOT / "scripts/release" / name, tools)
            for name in ("version.py", "check_upgrade.py", "../check_playground.py"):
                (tools / name).touch()
            (tools / "package-cli.sh").write_text(
                'test "$GITHUB_ONLY" = true || exit 1\nmkdir "$CODEL_DIST"\ncp ./*.tar.gz "$CODEL_DIST/"\n'
            )
            meta = {"version": "0.2.0", "build": 202612311200}
            (root / "version.json").write_text(json.dumps(meta))
            for name in ("spec/README.md", "skills/codel-toolkit/SKILL.md", "docs/packages/cli/README.md"):
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text("fixture")
            for edition in ("standard", "full"):
                full = edition == "full"
                folder = root / ("codel-cli-0.2.0-linux-x64" + ("-full" if full else ""))
                folder.mkdir()
                for name in ("spec", "skills"):
                    shutil.copytree(root / name, folder / name)
                shutil.copy(root / "docs/packages/cli/README.md", folder)
                shutil.copy(root / "version.json", folder)
                caps = {"enabled": ["mysql"] if full else [], "disabled": [] if full else ["mysql"]}
                (folder / "connectors.json").write_text(json.dumps(caps))
                cli = folder / "codel"
                cli.write_text(
                    "#!/bin/sh\ncase $1 in\n"
                    f"capabilities) echo '{json.dumps(dict(connectors=caps))}' ;;\n"
                    f"version) echo '{json.dumps(dict(meta, edition=edition))}' ;;\nesac\n"
                )
                cli.chmod(0o755)
                shutil.make_archive(str(folder), "gztar", root, folder.name)
            cmd = ["bash", str(tools / "check-local.sh"), "--cli-only"]
            subprocess.run(cmd, check=True, capture_output=True)
            (folder / "skills/codel-toolkit/SKILL.md").write_text("stale")
            shutil.make_archive(str(folder), "gztar", root, folder.name)
            result = subprocess.run(cmd, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("SKILL.md", result.stderr)

    def test_recovery_preserves_the_workflow_checks(self):
        workflow = jobs()
        for job, check in [("draft", "artifacts.py verify"), ("check-registries", "check-install.sh --registry")]:
            steps = workflow[job]
            self.assertNotIn("ref: ${{ inputs.commit }}", steps)
            self.assertIn("fetch-depth: 0", steps)
            switch = steps.index('git switch --detach "$EXPECTED_SHA"')
            restore = steps.index('git restore --source="$GITHUB_SHA" --worktree -- scripts/release')
            self.assertLess(switch, restore)
            self.assertLess(restore, steps.index(check))
        publication = workflow["publish-registries"]
        self.assertLess(publication.index("cp -R scripts/release"), publication.index("git switch --detach"))
        self.assertIn('"$RUNNER_TEMP/release-tools/publish.py"', publication)
