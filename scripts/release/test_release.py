"""Release rehearsals use a disposable local remote and stub only external services."""

import base64
import contextlib
import hashlib
import io
import json
import os
import shutil
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

import artifacts
import check_bundle
import github
import prepare
import publish
import version
from bindings import PLATFORMS, pack_npm

ROOT = Path(__file__).resolve().parents[2]
NOTES = "## Changes\n\n- Example\n- 包含中文"
PUBLISHER = {"permissions": {"push": True}}
INITIAL = {"version": "0.2.0", "build": 0, "date": None, "changelog": []}


def release(tag, *, draft=False, prerelease=False, combined=True, frozen=True):
    names = ["SHA256SUMS"] if frozen else []
    if combined:
        names.append(f"codel-{tag[1:]}.crate")
    return dict(tag_name=tag, draft=draft, prerelease=prerelease,
                assets=[{"name": n} for n in names])


class Metadata(unittest.TestCase):
    def test_build(self):
        data = version.metadata("0.3.0", NOTES, 0)
        self.assertIs(type(data["build"]), int)
        self.assertEqual(str(data["build"])[:8], data["date"].replace("-", ""))
        self.assertEqual("\n".join(data["changelog"]), NOTES)
        for bad in [0, str(data["build"]), True, 20261215123]:
            with self.assertRaises(SystemExit):
                version.validate({**data, "build": bad})

    def test_bump_updates_all_workspace_versions_in_lockfile(self):
        with contextlib.chdir(ROOT):
            workspace = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]
            target = version.bump(workspace["package"]["version"], "patch")
            edits = version.replacements({"version": target})
            packages = tomllib.loads(edits[Path("Cargo.lock")])["package"]
            local = {p["name"]: p["version"] for p in packages if "source" not in p}
            for member in workspace["members"]:
                package = tomllib.loads((Path(member) / "Cargo.toml").read_text())["package"]
                if package.get("version") == {"workspace": True}:
                    self.assertEqual(local[package["name"]], target, member)
            self.assertEqual(local["codel-tests"], "0.0.0")

    def test_recommendation(self):
        for old, first, expected in [
            ("0.2.0", True, "0.2.0"),
            ("0.2.0", False, "0.3.0"),
            ("1.2.0", False, "2.0.0"),
        ]:
            with patch.object(prepare, "codex", return_value='{"bump":"major","reason":"changed"}') as ai:
                self.assertEqual(prepare.recommend("diff", NOTES, old, first), expected)
                self.assertIn(NOTES, ai.call_args.args[0])
        for v in ["1.0", "01.1.0", "0.1.2-rc", "../main", "1.1.1\n"]:
            with self.assertRaises(SystemExit):
                version.parse(v)

    def test_ci_requires_exact_green_sha(self):
        for sha, status in [("other", "success"), ("sha", "failure"), ("sha", "cancelled")]:
            run = {"status": "completed", "conclusion": status, "head_sha": sha, "html_url": "test"}
            with (
                patch.object(github, "api", return_value={"workflow_runs": [run]}),
                self.assertRaises(SystemExit),
            ):
                github.green("sha")

    def test_main_hint_reads_the_advertised_commit_without_fetch(self):
        remote = {"version": "0.3.0", "build": 17}
        blob = {"encoding": "base64", "content": base64.b64encode(json.dumps(remote).encode()).decode()}
        with patch.object(prepare, "git", return_value="abc refs/heads/main") as git, \
                patch.object(prepare, "api", return_value=blob) as api, \
                contextlib.redirect_stdout(io.StringIO()) as output:
            prepare.show_main("def", INITIAL)
            git.assert_called_once_with("ls-remote", "--refs", "origin", "refs/heads/main")
            api.assert_called_once_with("contents/version.json?ref=abc")
            self.assertIn("v0.3.0 (build 17)", output.getvalue())
            self.assertIn("HEAD differs", output.getvalue())

    def test_release_slot_requires_confirmed_push_access_before_listing_drafts(self):
        for repo in ({}, {"permissions": None}, {"permissions": {}},
                     {"permissions": {"push": False}}, {"permissions": {"push": "false"}}):
            with self.subTest(repo=repo), patch.object(github, "output", return_value=json.dumps(repo)) as call:
                with self.assertRaisesRegex(SystemExit, "push access"):
                    prepare.check_release_slot("v0.3.1")
                call.assert_called_once_with("gh", "api", f"repos/{version.REPO}")

    def test_release_slot_checks_later_pages_and_propagates_failure(self):
        page = [{"tag_name": "v0.3.10", "draft": True}] * 100
        with patch.object(prepare, "api", side_effect=[PUBLISHER, page, [{"tag_name": "v0.3.1", "draft": True}]]) as api:
            with self.assertRaisesRegex(SystemExit, "GitHub draft"):
                prepare.check_release_slot("v0.3.1")
            api.assert_called_with("releases?per_page=100&page=2")
        with patch.object(prepare, "api", side_effect=[PUBLISHER, subprocess.CalledProcessError(1, "gh")]):
            with self.assertRaises(subprocess.CalledProcessError):
                prepare.check_release_slot("v0.3.1")

    def test_registry_collision(self):
        p = Path("file.tgz")
        self.assertFalse(publish.matching(p, None, "sha"))
        self.assertTrue(publish.matching(p, "sha", "sha"))
        with self.assertRaises(SystemExit):
            publish.matching(p, "other", "sha")


class Sandbox(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.enterContext(contextlib.chdir(directory.name))
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.enterContext(
            patch.dict(
                os.environ,
                {
                    "GIT_AUTHOR_NAME": "Fixture",
                    "GIT_AUTHOR_EMAIL": "test@example.invalid",
                    "GIT_COMMITTER_NAME": "Fixture",
                    "GIT_COMMITTER_EMAIL": "test@example.invalid",
                    "GIT_CONFIG_GLOBAL": os.devnull,
                    "EDITOR": "true",
                    "VISUAL": "true",
                },
            )
        )

    def test_npm_package_names(self):
        sdk = version.NODE
        sdk.mkdir(parents=True)
        shutil.copytree(ROOT / "spec", "spec")
        readme = Path("docs/packages/typescript/README.md")
        readme.parent.mkdir(parents=True)
        shutil.copy(ROOT / readme, readme)
        for filename in ("package.json", "package-lock.json", "index.js", "index.d.ts"):
            shutil.copy(ROOT / sdk / filename, sdk)
        for filename in ("version.json", "LICENSE"):
            shutil.copy(ROOT / filename, filename)
        lock = json.loads((sdk / "package-lock.json").read_text())
        self.assertEqual(lock["name"], "@corint/codel")
        self.assertEqual(lock["packages"][""]["name"], "@corint/codel")
        v = json.loads(version.VERSION.read_text())["version"]
        expected = {f"@corint/codel-{platform}": v for platform in PLATFORMS}
        for target in PLATFORMS:
            work = Path(target)
            work.mkdir()
            lib = work / ("libcodel_ffi.so" if target.startswith("linux") else "libcodel_ffi.dylib")
            lib.touch()
            with patch("bindings.run"):
                pack_npm(work, artifacts.DIST, v, target, lib)
            main = json.loads((work / "codel/package.json").read_text())
            runtime = json.loads((work / f"codel-{target}/package.json").read_text())
            self.assertEqual(main["name"], "@corint/codel")
            self.assertNotIn("scripts", main)
            self.assertIn("spec", main["files"])
            self.assertEqual((work / "codel/README.md").read_bytes(), readme.read_bytes())
            self.assertEqual((work / "codel/spec/versions.json").read_bytes(),
                             Path("spec/versions.json").read_bytes())
            self.assertEqual(main["optionalDependencies"], expected)
            self.assertEqual(runtime["name"], f"@corint/codel-{target}")

    def test_installed_python_description_matches_markdown(self):
        readme = Path("docs/packages/python/README.md")
        readme.parent.mkdir(parents=True)
        shutil.copy(ROOT / readme, readme)
        data = {"Description-Content-Type": "text/markdown", "Description": readme.read_text()}
        check_bundle.check_python(data)
        for key in data:
            with self.assertRaises(SystemExit):
                check_bundle.check_python({**data, key: "incorrect"})
        with self.assertRaises(SystemExit):
            check_bundle.check_python({})

    def test_highest_stable_version_is_independent_of_release_order(self):
        rows = [release("v0.1.9"), release("v0.1.10", combined=False), release("v0.2.0-rc.1"),
                release("v0.3.0", draft=True), release("v1.0.0", prerelease=True), release("v0.1.8")]
        self.assertEqual(github.latest(rows), "v0.1.10")
        self.assertEqual(github.latest(rows, combined=True), "v0.1.9")
        with patch.object(prepare, "context", return_value="commits") as context:
            prompt = prepare.notes_context("v0.1.10", "v0.1.9", "head")
            context.assert_called_once_with("v0.1.9", "head")
            self.assertIn("CLI changes since v0.1.10", prompt)
            self.assertIn("commits", prompt)

    def test_resume_protects_latest_and_checks_mode(self):
        tag = "v0.1.9"
        with self.assertRaisesRegex(SystemExit, "Cannot resume"):
            prepare.check_resume([], "v0.1.8", tag, False)
        with self.assertRaisesRegex(SystemExit, "already public"):
            prepare.check_resume([release(tag, combined=False)], tag, tag, True)
        with self.assertRaisesRegex(SystemExit, "--resume --cli-only"):
            prepare.check_resume([release(tag, combined=False)], tag, tag, False)
        with patch.object(prepare, "api", return_value={"tag_name": "v0.1.8"}):
            with self.assertRaisesRegex(SystemExit, "not Latest"):
                prepare.check_resume([release(tag)], tag, tag, False)
        with patch.object(prepare, "api", return_value={"tag_name": tag}):
            prepare.check_resume([release(tag)], tag, tag, False)

    def test_dispatch_cli_only(self):
        with (
            patch.object(prepare, "green"),
            patch.object(prepare, "published_tag", return_value="abc"),
            patch.object(subprocess, "run") as run,
        ):
            for cli_only in (True, False):
                prepare.dispatch("v0.2.0", "abc", {"version": "0.2.0", "build": 1}, cli_only=cli_only)
                self.assertIn(f"github_only={str(cli_only).lower()}", run.call_args.args[0])

    @patch.dict(os.environ, EXPECTED_SHA="abc")
    def test_promote_checks_latest_and_preserves_public_release_on_registry_retry(self):
        old, new = {"tag_name": "v0.1.9"}, {"tag_name": "v0.2.0"}
        with (
            patch.object(artifacts, "guard", return_value=False) as guard,
            patch.object(artifacts, "verify") as verify,
            patch.object(artifacts, "api", side_effect=[subprocess.CalledProcessError(1, "gh"), old, new, new]) as api,
            patch.object(artifacts.time, "sleep"),
            patch.object(subprocess, "run") as run,
        ):
            data = {"version": "0.2.0"}
            artifacts.promote(data, "abc")
            verify.assert_called_once_with(data, "abc")
            run.assert_called_once_with(["gh", "release", "edit", "v0.2.0", "-R", version.REPO,
                                         "--verify-tag", "--draft=false", "--latest"], check=True)
            self.assertEqual(api.call_count, 3)
            guard.return_value = True
            artifacts.promote(data, "abc")
            run.assert_called_once()
            api.side_effect = None
            api.return_value = old
            with self.assertRaisesRegex(SystemExit, "Expected GitHub Latest"):
                artifacts.promote(data, "abc")
            run.assert_called_once()
            api.side_effect = subprocess.CalledProcessError(1, "gh")
            with self.assertRaises(subprocess.CalledProcessError):
                artifacts.promote(data, "abc")
            run.assert_called_once()

    @patch.dict(os.environ, GITHUB_ONLY="true")
    def test_github_only_release(self):
        data = version.metadata("0.2.0", NOTES, 0)
        version.VERSION.write_text(json.dumps(data))
        d = artifacts.DIST
        d.mkdir()
        for platform in PLATFORMS:
            for suffix in ("", "-full"):
                (d / f"codel-cli-0.2.0-{platform}{suffix}.tar.gz").touch()
        with patch.object(artifacts, "releases", return_value=[]), patch.object(subprocess, "run"):
            artifacts.draft(data, "abc")
        artifacts.verify(data, "abc")
        notes = (d / "RELEASE_NOTES.md").read_text()
        self.assertIn("--version 0.2.0 --full", notes)
        self.assertNotIn("npm install", notes)
        self.assertIn("brew install", notes)
        with patch.dict(os.environ, GITHUB_ONLY="false"), self.assertRaisesRegex(SystemExit, "--resume --cli-only"):
            artifacts.verify(data, "abc")
        (d / "unwanted.crate").touch()
        with (
            patch.dict(os.environ, EXPECTED_SHA="abc"),
            patch.object(artifacts, "guard", return_value=False),
            patch.object(subprocess, "run") as run,
        ):
            with self.assertRaises(SystemExit):
                artifacts.promote(data, "abc")
            run.assert_not_called()

    def test_release_assets(self):
        data = version.metadata("0.2.0", NOTES, 0)
        version.VERSION.write_text(json.dumps(data))
        d = artifacts.DIST
        d.mkdir()
        for name in version.CRATES:
            (d / f"{name}-0.2.0.crate").touch()
        (d / "corint-codel-0.2.0.tgz").touch()
        (d / "corint-codel-cli-0.2.0.tgz").touch()
        for p in PLATFORMS:
            (d / f"codel-cli-0.2.0-{p}.tar.gz").touch()
            (d / f"codel-cli-0.2.0-{p}-full.tar.gz").touch()
            (d / f"corint-codel-{p}-0.2.0.tgz").touch()
            (d / f"corint-codel-cli-{p}-0.2.0.tgz").touch()
        for platform in (
            "manylinux_2_35_x86_64",
            "manylinux_2_35_aarch64",
            "macosx_11_0_x86_64",
            "macosx_11_0_arm64",
        ):
            (d / f"corint_codel-0.2.0-py3-none-{platform}.whl").touch()
        with patch.object(artifacts, "releases", return_value=[]), patch.object(subprocess, "run") as gh:
            artifacts.draft(data, "abc")
            self.assertEqual(gh.call_args.args[0][-1], artifacts.SUMS)
        artifacts.verify(data, "abc")
        with patch.dict(os.environ, GITHUB_ONLY="true"), self.assertRaisesRegex(SystemExit, "Release mode"):
            artifacts.verify(data, "abc")
        names = artifacts.payload("0.2.0")
        self.assertEqual([n for n in names if "-full" in n],
                         sorted(f"codel-cli-0.2.0-{p}-full.tar.gz" for p in PLATFORMS))
        self.assertIn("npm install @corint/codel@0.2.0", (d / "RELEASE_NOTES.md").read_text())
        with self.assertRaises(SystemExit):
            artifacts.verify(data, "different")
        (d / "codel-0.2.0.crate").write_text("tampered")
        with self.assertRaises(SystemExit):
            artifacts.verify(data, "abc")

    def test_skip_registry_files_only_on_digest_match(self):
        d = artifacts.DIST
        d.mkdir()
        wheels = [d / "first.whl", d / "second.whl"]
        for wheel in wheels:
            wheel.write_bytes(b"platform wheel")
        known = {"filename": wheels[0].name, "digests": {"sha256": artifacts.digest(wheels[0])}}
        with patch.object(publish, "fetch", return_value={"urls": [known]}):
            self.assertEqual(publish.missing_wheels("0.2.0"), wheels[1:])
            wheels[0].write_bytes(b"different build")
            with self.assertRaises(SystemExit):
                publish.missing_wheels("0.2.0")

    def test_delayed_npm_index(self):
        artifacts.DIST.mkdir()
        for suffix in ["-" + p for p in PLATFORMS] + [""]:
            (artifacts.DIST / f"corint-codel{suffix}-0.1.0.tgz").touch()
        integrity = "sha512-" + base64.b64encode(hashlib.sha512(b"").digest()).decode()
        record = {"versions": {"0.1.0": {"dist": {"integrity": integrity}}}}
        ticks = []

        def index(url):
            if url.endswith("codel"):
                return record if len(ticks) > 12 else None
            if url.endswith(PLATFORMS[0]):
                return record  # The first runtime was verified before resuming.
            return record if len(ticks) >= 12 else None

        with (
            patch.object(publish, "fetch", side_effect=index),
            patch.object(publish.time, "sleep", side_effect=ticks.append),
            patch.object(subprocess, "run") as command,
        ):
            submitted = []
            command.side_effect = lambda args, **kw: submitted.append((args[2].name, len(ticks)))
            publish.npm("0.1.0")
            self.assertEqual(submitted, [
                *[(f"corint-codel-{p}-0.1.0.tgz", 0) for p in PLATFORMS[1:]],
                ("corint-codel-0.1.0.tgz", 12),
            ])

    def test_dependency_order_and_retry(self):
        d = artifacts.DIST
        d.mkdir()
        names = [f"corint-codel-{p}-0.2.0.tgz" for p in PLATFORMS] + ["corint-codel-0.2.0.tgz"]
        for name in names:
            (d / name).touch()
        with (
            patch.object(publish, "fetch", return_value=None) as fetch,
            patch.object(publish, "wait_for"),
            patch.object(subprocess, "run") as command,
        ):
            publish.npm("0.2.0")
            registry = "https://registry.npmjs.org/@corint%2fcodel"
            self.assertEqual(
                [call.args[0] for call in fetch.call_args_list],
                [f"{registry}-{platform}" for platform in PLATFORMS] + [registry],
            )
            self.assertEqual(
                [c.args[0][2] for c in command.call_args_list],
                [(d / name).resolve() for name in names],
            )
            command.reset_mock()
            output = Path("target/package")
            output.mkdir(parents=True)
            for name in version.CRATES:
                filename = name + "-0.2.0.crate"
                (d / filename).touch()
                (output / filename).touch()
            publish.rust("0.2.0")
            published = [c.args[0][-1] for c in command.call_args_list if "publish" in c.args[0]]
            self.assertEqual(published, list(version.CRATES))
            command.reset_mock()
            with patch.object(
                publish, "fetch", return_value={"version": {"checksum": artifacts.digest(d / filename)}}
            ):
                publish.rust("0.2.0")
                command.assert_not_called()

    def test_main_recovery_requires_frozen_draft(self):
        git = github.git
        git("init", "-q", "-b", "main")
        data = version.metadata("0.1.0", NOTES, 0)
        version.VERSION.write_text(json.dumps(data))
        git("add", "version.json")
        git("commit", "-qm", "release")
        git("tag", "v0.1.0")
        sha = git("rev-parse", "HEAD")
        Path("scripts/release").mkdir(parents=True)
        Path("scripts/release/publish.py").touch()
        git("add", ".")
        git("commit", "-qm", "repair")
        head = git("rev-parse", "HEAD")
        git("update-ref", "refs/remotes/origin/main", head)
        env = {
            "GITHUB_REF": "refs/heads/main",
            "EXPECTED_SHA": sha,
            "EXPECTED_VERSION": "0.1.0",
            "EXPECTED_BUILD": str(data["build"]),
            "GITHUB_OUTPUT": "outputs",
        }
        draft = release("v0.1.0", draft=True)
        with (
            patch.dict(os.environ, env),
            patch.object(artifacts, "green") as ci,
            patch.object(artifacts, "releases", side_effect=[[], [draft]]),
        ):
            with self.assertRaisesRegex(SystemExit, "draft"):
                artifacts.guard(data, head)
            artifacts.guard(data, head)
            self.assertEqual(Path("outputs").read_text(), "reuse=true\n")
            self.assertEqual([c.args[0] for c in ci.call_args_list], [head, sha, head, sha])
            Path("product.rs").touch()
            git("add", "product.rs")
            git("commit", "-qm", "unrelated")
            git("update-ref", "refs/remotes/origin/main", "HEAD")
            with self.assertRaisesRegex(SystemExit, "publication tooling"):
                artifacts.guard(data, git("rev-parse", "HEAD"))

    def test_retry_only_reuses_a_frozen_stable_release(self):
        data = version.metadata("0.2.0", NOTES, 0)
        env = dict(GITHUB_REF="refs/tags/v0.2.0", EXPECTED_SHA="abc", EXPECTED_VERSION="0.2.0",
                   EXPECTED_BUILD=str(data["build"]), GITHUB_OUTPUT="outputs")
        def git(command, *args):
            return json.dumps(data) if command == "show" else "abc"

        tag = "v0.2.0"
        page = [release(f"v0.1.{n}") for n in range(100)]
        with (
            patch.dict(os.environ, env),
            patch.object(artifacts, "git", side_effect=git),
            patch.object(artifacts, "green"),
            patch.object(artifacts, "baseline", return_value=data) as baseline,
            patch.object(github, "api") as api,
        ):
            api.side_effect = [page, [release(tag)]]
            self.assertTrue(artifacts.guard(data, "abc"))
            self.assertEqual(Path("outputs").read_text(), "reuse=true\n")
            api.assert_called_with("releases?per_page=100&page=2")
            api.side_effect = [[release(tag, frozen=False)]]
            with self.assertRaisesRegex(SystemExit, "frozen assets"):
                artifacts.guard(data, "abc")
            baseline.return_value = None
            api.side_effect = [[release(tag, draft=True, frozen=False)]]
            with self.assertRaisesRegex(SystemExit, "Promotion requires"):
                artifacts.promote(data, "abc")
            api.side_effect = [page, [release(tag, prerelease=True)]]
            with self.assertRaisesRegex(SystemExit, "prerelease"):
                artifacts.guard(data, "abc")
            api.side_effect = [[release(tag, draft=True)] + page[1:], [release(tag, draft=True)]]
            with self.assertRaisesRegex(SystemExit, "duplicate drafts"):
                artifacts.guard(data, "abc")
            api.side_effect = [[release("v0.3.0")]]
            baseline.return_value = {**data, "version": "0.3.0"}
            with self.assertRaisesRegex(SystemExit, "Release must advance"):
                artifacts.guard(data, "abc")

    def test_draft_refuses_a_duplicate_on_another_page(self):
        data = version.metadata("0.2.0", NOTES, 0)
        version.VERSION.write_text(json.dumps(data))
        artifacts.DIST.mkdir()
        for platform in PLATFORMS:
            for suffix in ("", "-full"):
                (artifacts.DIST / f"codel-cli-0.2.0-{platform}{suffix}.tar.gz").touch()
        draft = release("v0.2.0", draft=True, combined=False, frozen=False)
        page = [release(f"v0.1.{n}") for n in range(100)]
        with (
            patch.dict(os.environ, GITHUB_ONLY="true"),
            patch.object(github, "api", side_effect=[page, [draft], [draft, *page[:-1]], [draft]]),
            patch.object(subprocess, "run") as run,
        ):
            artifacts.draft(data, "abc")
            self.assertTrue(all(call.args[0][2] == "upload" for call in run.call_args_list))
            run.reset_mock()
            with self.assertRaisesRegex(SystemExit, "duplicate drafts"):
                artifacts.draft(data, "abc")
            run.assert_not_called()

    def test_recover_tagged_cli_with_main_checks_and_real_manifest(self):
        git = github.git
        git("init", "-q", "-b", "main")
        data = version.metadata("0.2.0", NOTES, 0)
        version.VERSION.write_text(json.dumps(data))
        script = Path("scripts/release/check-install.sh")
        script.parent.mkdir(parents=True)
        script.write_text("old")
        git("add", ".")
        git("commit", "-qm", "release")
        git("tag", "v0.2.0")
        sha = git("rev-parse", "HEAD")
        script.write_text("fixed")
        git("commit", "-qam", "fix checks")
        head = git("rev-parse", "HEAD")
        git("update-ref", "refs/remotes/origin/main", head)
        env = dict(GITHUB_REF="refs/heads/main", EXPECTED_SHA=sha, EXPECTED_VERSION="0.2.0",
                   EXPECTED_BUILD=str(data["build"]), GITHUB_OUTPUT="outputs", GITHUB_ONLY="true",
                   PATH=str(Path.cwd()) + os.pathsep + os.environ["PATH"])
        # All gh writes are captured locally. Real git checks still run.
        stub = Path("gh")
        stub.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> commands\n')
        stub.chmod(0o755)
        artifacts.DIST.mkdir()
        for platform in PLATFORMS:
            for suffix in ("", "-full"):
                archive = artifacts.DIST / f"codel-cli-0.2.0-{platform}{suffix}.tar.gz"
                archive.write_bytes(b"fixture")
        draft = release("v0.2.0", draft=True, combined=False)
        public = release("v0.2.0", combined=False)
        with (
            patch.dict(os.environ, env),
            patch.object(artifacts, "green"),
            patch.object(artifacts, "releases", side_effect=[[], [draft], [public], [draft]]),
            patch.object(artifacts, "api", return_value={"tag_name": "v0.2.0"}) as marker,
            patch.object(artifacts.time, "sleep"),
        ):
            artifacts.draft(data, sha)
            artifacts.promote(data, head)
            log = Path("commands").read_text()
            self.assertEqual(log.count("release edit"), 1)
            self.assertIn("--verify-tag --draft=false --latest", log)
            # An already-public tag that is deliberately not Latest must stay that way.
            marker.return_value = {"tag_name": "v0.1.9"}
            with self.assertRaisesRegex(SystemExit, "Expected GitHub Latest"):
                artifacts.promote(data, head)
            self.assertEqual(Path("commands").read_text(), log)
            archive.write_bytes(b"changed")
            with self.assertRaisesRegex(SystemExit, "checksum"):
                artifacts.promote(data, head)
            self.assertEqual(Path("commands").read_text(), log)

        # Rehearse the exact source/tool selection used by both verification jobs.
        git("switch", "--detach", sha)
        self.assertEqual(script.read_text(), "old")
        git("restore", "--source=" + head, "--worktree", "--", "scripts/release")
        self.assertEqual(script.read_text(), "fixed")
        self.assertEqual(git("rev-parse", "HEAD"), sha)

    def test_local_release_cycle(self):
        git = github.git
        remote = Path.cwd() / "corintai/Codel"
        git("init", "--bare", "-q", "-b", "main", remote)
        Path("repo").mkdir()
        self.enterContext(contextlib.chdir("repo"))
        git("init", "-q", "-b", "main")
        git("remote", "add", "origin", remote)
        Path(".gitignore").write_text("/dist/\n")
        for p in [
            "Cargo.toml",
            "Cargo.lock",
            version.PYTHON,
            version.NODE / "package.json",
            version.NODE / "package-lock.json",
            "version.json",
        ]:
            Path(p).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / p, p)
        # Make the fixture independent of the checkout's current product version.
        for p, text in version.replacements(INITIAL).items():
            p.write_text(text)
        git("add", ".")
        git("commit", "-qm", "initial")
        git("push", "-q", "origin", "main")
        start = git("rev-parse", "HEAD")
        rows = self.enterContext(patch.object(prepare, "releases", return_value=[]))
        latest = self.enterContext(patch.object(prepare, "latest", return_value=None))
        self.enterContext(patch.object(prepare, "green"))
        dispatch = self.enterContext(patch.object(prepare, "dispatch"))
        self.enterContext(patch.object(prepare, "api", side_effect=lambda endpoint="": [] if endpoint else PUBLISHER))
        self.enterContext(
            patch.object(prepare, "check", side_effect=lambda: json.loads(version.VERSION.read_text()))
        )
        self.enterContext(
            patch.object(
                prepare,
                "codex",
                side_effect=lambda _, structured=False: (
                    '{"bump":"minor","reason":"feature"}' if structured else NOTES
                ),
            )
        )
        # A local Cargo stub avoids rebuilding the workspace in this Git fixture.
        cargo = Path("../cargo").resolve()
        cargo.write_text("#!/bin/sh\nexit 0\n")
        cargo.chmod(0o755)
        self.enterContext(
            patch.dict(os.environ, {"PATH": str(cargo.parent) + os.pathsep + os.environ["PATH"]})
        )

        def invoke(*args, answers=()):
            with patch("sys.argv", ["release.sh", *args]), patch("builtins.input", side_effect=answers):
                prepare.main()

        invoke("--preview")
        invoke("--dry-run", answers=["", ""])
        invoke(answers=["", "", "no"])
        dispatch.assert_not_called()
        self.assertEqual(git("rev-parse", "HEAD"), start)
        self.assertEqual(git("tag", "--list"), "")
        invoke("--cli-only", answers=["", "", "v0.2.0"])
        self.assertTrue(dispatch.call_args.kwargs["cli_only"])
        tag, sha, data = dispatch.call_args.args
        self.assertEqual(tag, "v0.2.0")
        self.assertEqual(git("rev-parse", "origin/main"), sha)
        self.assertEqual(git("rev-parse", f"{tag}^{{commit}}"), sha)
        self.assertEqual("\n".join(data["changelog"]), NOTES)
        self.assertEqual(git("status", "--porcelain"), "")
        with self.assertRaises(SystemExit):
            invoke()
        invoke("--resume", answers=["y"])
        self.assertEqual(dispatch.call_args.args, (tag, sha, data))
        self.assertEqual(dispatch.call_args.kwargs["workflow_ref"], tag)
        invoke("--resume", "--use-main-workflow", answers=["y"])
        self.assertEqual(dispatch.call_args.kwargs["workflow_ref"], "main")
        latest.return_value = tag
        invoke()
        self.assertEqual(dispatch.call_count, 3)
        rows.return_value = [release(tag, combined=False)]
        with self.assertRaisesRegex(SystemExit, "already public"):
            invoke("--resume", "--cli-only", answers=["y"])
        self.assertEqual(dispatch.call_count, 3)
        git("commit", "-qm", "feat: second release", "--allow-empty")
        Path("feature").touch()
        git("add", "feature")
        git("commit", "-qm", "feat: shipping")
        git("push", "-q", "origin", "main")
        with patch.object(
            prepare,
            "metadata",
            return_value={**data, "version": "0.3.0", "build": 209912010830, "date": "2099-12-01"},
        ):
            invoke(answers=["", "", "v0.3.0"])
        self.assertEqual(dispatch.call_args.args[0], "v0.3.0")
        self.assertIn('version = "=0.3.0"', Path("Cargo.toml").read_text())
        self.assertEqual(json.loads((version.NODE / "package.json").read_text())["version"], "0.3.0")

        # An untagged metadata bump must never silently skip a version or
        # overwrite any already published artifact.
        latest.return_value = "v0.3.0"
        prepared = {**data, "version": "0.3.1", "build": 209912010831, "date": "2099-12-01"}
        for path, text in version.replacements(prepared).items():
            path.write_text(text)
        git("commit", "-qam", "prepare release")
        git("push", "-q", "origin", "main")
        head = git("rev-parse", "HEAD")
        dispatch.reset_mock()
        with patch.object(publish, "fetch", return_value=None) as fetch:
            draft = {"tag_name": "v0.3.1", "draft": True}
            for mode in ("--preflight", "--tag-prepared"):
                with patch.object(prepare, "api", return_value={"permissions": {"push": False}}):
                    with self.assertRaisesRegex(SystemExit, "push access"):
                        invoke(mode)
                with patch.object(prepare, "api", side_effect=[PUBLISHER, [draft]]):
                    with self.assertRaisesRegex(SystemExit, "GitHub draft"):
                        invoke(mode)
            invoke("--preflight", "--cli-only")
            fetch.assert_not_called()
            with patch.object(prepare, "api", side_effect=[PUBLISHER, [], PUBLISHER, [draft]]):
                with self.assertRaisesRegex(SystemExit, "GitHub draft"):
                    invoke("--tag-prepared", answers=["v0.3.1"])
            with patch.object(prepare, "api", side_effect=[PUBLISHER, [], {}]):
                with self.assertRaisesRegex(SystemExit, "push access"):
                    invoke("--tag-prepared", answers=["v0.3.1"])

            # Main advances while reading the second page after confirmation.
            with patch.object(prepare, "remote_main", return_value=head) as remote_main:
                pages = iter([[], [{"tag_name": "v0.2.0", "draft": False}] * 100, []])

                def scan(endpoint=""):
                    if not endpoint:
                        return PUBLISHER
                    if endpoint.endswith("page=2"):
                        remote_main.return_value = "new-head"
                    return next(pages)

                with patch.object(prepare, "api", side_effect=scan):
                    with self.assertRaisesRegex(SystemExit, "Main changed"):
                        invoke("--tag-prepared", answers=["v0.3.1"])
            self.assertEqual(git("tag", "--list", "v0.3.1"), "")
            with contextlib.redirect_stdout(io.StringIO()) as output:
                invoke("--preflight")
            self.assertIn(f"origin/main at {head} has v0.3.1", output.getvalue())
            self.assertNotIn("HEAD differs", output.getvalue())
            invoke("--tag-prepared", answers=["no"])
            fetch.side_effect = lambda url: {"versions":{"0.3.1":{}}} if "npmjs" in url else None
            with self.assertRaisesRegex(SystemExit, "existing uploads"):
                invoke("--tag-prepared")
            self.assertEqual(git("tag", "--list", "v0.3.1"), "")
            dispatch.assert_not_called()
            fetch.side_effect = None
            tag = "v0.3.1"
            for args in [(tag, head), ("-a", tag, "-m", "wrong commit", start)]:
                git("tag", *args)
                with self.assertRaisesRegex(SystemExit, "annotated tag at the prepared commit"):
                    invoke("--preflight")
                git("tag", "-d", tag)

            def interrupt(*args):
                if args[0] == "push":
                    raise subprocess.CalledProcessError(1, args)
                return git(*args)

            with patch.object(prepare, "git", side_effect=interrupt):
                with self.assertRaises(subprocess.CalledProcessError):
                    invoke("--tag-prepared", answers=["v0.3.1"])
            local = git("rev-parse", f"refs/tags/{tag}")
            with self.assertRaisesRegex(SystemExit, "missing on origin"):
                invoke("--resume", answers=["y"])
            dispatch.assert_not_called()
            invoke("--preflight")
            invoke("--tag-prepared", "--cli-only", answers=["v0.3.1"])
            self.assertEqual(prepare.tag_objects(tag), (local, local))
            dispatch.assert_called_once_with(tag, head, prepared, cli_only=True)
            git("tag", "-d", tag)
            invoke("--resume", answers=["y"])
            self.assertEqual(prepare.tag_objects(tag), (local, local))
            git("tag", "-f", "-a", tag, "-m", "conflict", head)
            with self.assertRaisesRegex(SystemExit, "conflicts"):
                invoke("--preflight")
            git("tag", "-d", tag)
            git("fetch", "origin", "--tags")
            with self.assertRaisesRegex(SystemExit, "exists"):
                invoke("--tag-prepared")

            # A concurrent update during push leaves a recoverable tag but must
            # not trigger the release workflow automatically.
            dispatch.reset_mock()
            next_build = {**prepared, "version": "0.3.2", "build": 209912010832}
            for path, text in version.replacements(next_build).items():
                path.write_text(text)
            git("commit", "-qam", "prepare next build")
            git("push", "-q", "origin", "main")
            head = git("rev-parse", "HEAD")
            with patch.object(prepare, "remote_main", side_effect=[head, "new-head"]):
                with self.assertRaisesRegex(SystemExit, "Main changed while pushing"):
                    invoke("--tag-prepared", answers=["v0.3.2"])
            self.assertEqual(prepare.published_tag("v0.3.2"), head)
            dispatch.assert_not_called()
