"""Exercise CLI installation without a live release, registry or global prefix."""

import hashlib
import io
import json
import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import check_upgrade
import cli_npm
import publish
from bindings import PLATFORMS

ROOT = Path(__file__).resolve().parents[2]
INSTALL = (ROOT / "scripts/install.sh").read_text()


@patch.object(check_upgrade.time, "sleep")
class PlaygroundHandoff(unittest.TestCase):
    def test_reconnects_after_old_response_and_reset(self, sleep):
        full = {"edition": "full", "snapshot": "saved"}
        api = Mock(side_effect=[
            {"edition": "standard", "snapshot": "saved"}, ConnectionResetError(), full,
        ])
        self.assertEqual(check_upgrade.wait_for_full(api, "saved"), full)
        self.assertEqual(api.call_count, 3)

    def test_standard_must_eventually_switch(self, sleep):
        api = Mock(return_value={"edition": "standard", "snapshot": "saved"})
        with self.assertRaisesRegex(AssertionError, "did not reconnect"):
            check_upgrade.wait_for_full(api, "saved")
        self.assertEqual(api.call_count, 60)

    def test_rejects_changed_session_immediately(self, sleep):
        api = Mock(return_value={"edition": "full", "snapshot": "other"})
        with self.assertRaisesRegex(AssertionError, "session changed"):
            check_upgrade.wait_for_full(api, "saved")
        api.assert_called_once_with("project")


class CliInstallation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.sums = self.base / "SHA256SUMS"
        self.target = self.base / "user bin" / "codel"
        self.target.parent.mkdir()
        self.target.write_text("previous")
        for name, body in {
            "uname": 'if [ "$1" = -s ]; then echo "$OS_NAME"; else echo "$CPU"; fi',
            "getconf": "echo glibc",
            "curl": """
while [ "$1" != -o ]; do shift; done
echo "$3" >> "$FIXTURE/requests"
cp "$FIXTURE/${3##*/}" "$2"
""",
        }.items():
            tool = self.base / name
            tool.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
            tool.chmod(0o755)
        with self.sums.open("w") as checksums:
            for platform in PLATFORMS:
                self.archive(checksums, platform, "codel-cli 1.2.3")

    def archive(self, checksums, platform, printed):
        name = f"codel-cli-1.2.3-{platform}"
        file = self.base / (name + ".tar.gz")
        data = f"#!/bin/sh\n# {platform}\necho '{printed}'\n".encode()
        with tarfile.open(file, "w:gz") as archive:
            entry = tarfile.TarInfo(name + "/codel")
            entry.size = len(data)
            archive.addfile(entry, io.BytesIO(data))
        print(hashlib.sha256(file.read_bytes()).hexdigest(), file.name, file=checksums)

    def install(self, *args, system="Darwin", cpu="arm64", **overrides):
        return subprocess.run(
            ["bash", "-s", "--", *args],
            env={
                **os.environ,
                "PATH": f"{self.base}:{os.environ['PATH']}",
                "FIXTURE": str(self.base),
                "HOME": str(self.base),
                "CORINT_INSTALL_PREFIX": "",
                "CODEL_INSTALL_DIR": str(self.target.parent),
                "OS_NAME": system,
                "CPU": cpu,
                **overrides,
            },
            check=False,
            input=INSTALL,
            capture_output=True,
            text=True,
        )

    def test_default_prefix_and_custom_paths(self):
        default = self.base / ".corint/bin"
        custom = self.base / "custom prefix"
        explicit = self.base / "explicit prefix"
        for args, env, directory in [
            ([], {"CODEL_INSTALL_DIR": ""}, default),
            ([], {"CODEL_INSTALL_DIR": "", "CORINT_INSTALL_PREFIX": str(custom)}, custom / "bin"),
            ([], {"CORINT_INSTALL_PREFIX": str(custom)}, self.target.parent),
            (["--prefix", str(explicit)], {"CORINT_INSTALL_PREFIX": str(custom)}, explicit / "bin"),
        ]:
            result = self.install(*args, **env)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(os.access(directory / "codel", os.X_OK))
            self.assertEqual((directory / ".codel-standalone.sha256").read_text().strip(),
                             hashlib.sha256((directory / "codel").read_bytes()).hexdigest())
            self.assertIn(str(directory / "codel"), result.stdout)
        self.assertFalse((self.base / ".local").exists())

    def test_explicit_prefix_does_not_require_home(self):
        prefix = self.base / "standalone"
        result = self.install("--prefix", str(prefix), HOME="", CODEL_INSTALL_DIR="")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotEqual(self.install(HOME="", CODEL_INSTALL_DIR="").returncode, 0)
        self.assertNotEqual(self.install(CODEL_INSTALL_DIR="/").returncode, 0)
        env = {"PATH": f"{self.base}:{os.environ['PATH']}", "FIXTURE": str(self.base),
               "OS_NAME": "Darwin", "CPU": "arm64"}
        subprocess.run(["bash", "-s", "--", "--prefix", str(prefix)], env=env,
                       check=True, input=INSTALL, text=True, capture_output=True)

    def test_invalid_prefix_stops_before_download(self):
        self.assertNotEqual(self.install("--prefix").returncode, 0)
        self.assertNotEqual(self.install("--prefix", "relative").returncode, 0)
        self.assertNotEqual(self.install(CODEL_INSTALL_DIR="relative").returncode, 0)
        self.assertNotEqual(self.install(CODEL_INSTALL_DIR="", CORINT_INSTALL_PREFIX="relative").returncode, 0)
        self.assertFalse((self.base / "requests").exists())

    def test_platforms_and_version(self):
        for platform in PLATFORMS:
            system, cpu = platform.split("-")
            arch = "x86_64" if cpu == "x64" else "aarch64" if system == "linux" else "arm64"
            result = self.install(system=system.title(), cpu=arch)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(platform, self.target.read_text())
            self.assertTrue(os.access(self.target, os.X_OK))
        self.assertEqual(self.install("--version", "v1.2.3").returncode, 0)
        requests = (self.base / "requests").read_text().splitlines()
        self.assertTrue(requests[0].endswith("/latest/download/SHA256SUMS"))
        self.assertTrue(requests[-2].endswith("/download/v1.2.3/SHA256SUMS"))
        self.assertIn("/download/v1.2.3/codel-cli-1.2.3-darwin-arm64", requests[-1])

    def test_only_explicit_full_uses_the_second_github_archive(self):
        with self.sums.open("w") as sums:
            for platform in PLATFORMS:
                self.archive(sums, platform, "codel-cli 1.2.3 (Standard)")
                self.archive(sums, platform + "-full", "codel-cli 1.2.3 (Full)")
        for platform in PLATFORMS:
            system, cpu = platform.split("-")
            machine = dict(system=system.title(), cpu="x86_64" if cpu == "x64" else cpu)
            for args, expected in [([], platform), (["--full"], platform + "-full")]:
                result = self.install(*args, **machine)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"# {expected}\n", self.target.read_text())
        with patch.object(cli_npm, "pack") as pack:
            cli_npm.build(self.base, self.base / "out", "1.2.3", PLATFORMS, self.sums)
            self.assertEqual([call.args[0].name for call in pack.call_args_list],
                             [f"codel-cli-1.2.3-{p}.tar.gz" for p in PLATFORMS])

    def test_version_and_edition_must_match_before_replacement(self):
        for args, suffix, printed in [
            ([], "", "codel-cli 1.2.3 (Full)"),
            (["--full"], "-full", "codel-cli 1.2.3 (Standard)"),
            ([], "", "codel-cli 1.2.3 (Custom)"),
            ([], "", "codel-cli 1.2.30 (Standard)"),
            ([], "", "codel-cli 1.2.3 (Standard) extra"),
        ]:
            with self.subTest(printed=printed):
                with self.sums.open("w") as sums:
                    self.archive(sums, "darwin-arm64" + suffix, printed)
                result = self.install(*args)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("version or edition check failed", result.stderr)
                self.assertEqual(self.target.read_text(), "previous")
                self.assertEqual(list(self.target.parent.iterdir()), [self.target])

    def test_failures_preserve_existing_binary(self):
        self.assertNotEqual(self.install("--version", "../latest").returncode, 0)
        self.assertNotEqual(self.install(cpu="riscv64").returncode, 0)
        self.assertFalse((self.base / "requests").exists())
        self.assertNotEqual(self.install("--version", "2.0.0").returncode, 0)
        original = self.sums.read_text()
        for bad in ("", original * 2, original.replace(original.splitlines()[-1][:64], "0" * 64)):
            self.sums.write_text(bad)
            self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual(self.target.read_text(), "previous")
        self.assertEqual(list(self.target.parent.iterdir()), [self.target])

    def staged_cli(self, *args):
        folder = args[-1]
        if folder.name == "codel-cli":
            self.packages.append({str(p.relative_to(folder)): p.read_bytes()
                                  for p in folder.rglob("*") if p.is_file()})

    def test_cli_npm_metadata_and_checksums(self):
        self.packages = []
        out = self.base / "dist"
        with patch("bindings.run", side_effect=self.staged_cli):
            cli_npm.build(self.base, out, "1.2.3", PLATFORMS, self.sums)
            self.assertEqual(len(self.packages), 4)
            for files in self.packages:
                meta = json.loads(files["package.json"])
                self.assertEqual(meta["name"], "@corint/codel-cli")
                self.assertEqual(meta["bin"], {"codel": "codel.cjs"})
                self.assertEqual(meta["files"], ["codel.cjs", "README.md"])
                self.assertIn(b"@corint/codel-cli@1.2.3", files["README.md"])
                self.assertNotIn(b"codel spec", files["README.md"])
                self.assertNotIn(b"codel skill", files["README.md"])
            self.sums.write_text(self.sums.read_text() * 2)
            with self.assertRaises(SystemExit):
                cli_npm.build(self.base, out, "1.2.3", PLATFORMS, self.sums)

    def test_cli_npm_stages_verified_archive_assets_and_readme(self):
        self.packages = []
        name = "codel-cli-1.2.3-linux-x64"
        archive = self.base / (name + ".tar.gz")
        assets = ["spec/versions.json", "spec/README.md", "skills/codel-toolkit/SKILL.md"]
        for count in (1, 2, 3):
            with tarfile.open(archive, "w:gz") as tar:
                for filename in ["codel", *assets[:count]]:
                    entry = tarfile.TarInfo(name + "/" + filename)
                    entry.size = 3
                    tar.addfile(entry, io.BytesIO(b"old"))
            with patch("bindings.run", side_effect=self.staged_cli):
                cli_npm.pack(archive, self.base, "1.2.3", "linux-x64")
            files = self.packages[-1]
            for filename in assets[:count]:
                self.assertEqual(files[filename], b"old")
            if count == 3:
                self.assertEqual(files["README.md"], (ROOT / "docs/packages/cli-npm/README.md").read_bytes())
            else:
                self.assertNotIn(b"codel skill", files["README.md"])
                self.assertNotIn(assets[-1], files)
        with patch.object(cli_npm, "DOCS", self.base / "missing"), patch("bindings.run"), self.assertRaises(FileNotFoundError):
            cli_npm.pack(archive, self.base, "1.2.3", "linux-x64")

    def test_legacy_verification_in_both_install_modes(self):
        # Simulate only npm installation. Execute the actual verifier against a
        # launcher that understands --root and has no spec or skill commands.
        npm = self.base / "npm"
        npm.write_text("""#!/bin/sh
set -eu
while [ "$1" != --prefix ]; do shift; done
prefix=$2
pkg=$prefix/lib/node_modules/@corint/codel-cli
mkdir -p "$prefix/bin" "$pkg"
cp "$FIXTURE/readme" "$pkg/README.md"
cp "$FIXTURE/cli" "$prefix/bin/codel"
""")
        cli = self.base / "cli"
        cli.write_text("""#!/bin/sh
set -eu
case "$1" in
  --version) echo "codel-cli 0.0.1" ;;
  init) test "$2" = --root; mkdir "$3" ;;
  test|execute) echo "$1" >> "$FIXTURE/calls" ;;
  *) exit 1 ;;
esac
""")
        node = self.base / "node"
        node.write_text("""#!/bin/sh
case "$2" in
  *version*) echo 0.1.2 ;;
  *) echo linux-x64 ;;
esac
""")
        for tool in (cli, npm, node):
            tool.chmod(0o755)
        readme = self.base / "readme"
        readme.write_text(cli_npm.legacy_readme("0.0.1"))
        env = dict(os.environ, PATH=f"{self.base}:{os.environ['PATH']}",
                   CODEL_DIST=str(self.base), FIXTURE=str(self.base))
        command = ["bash", ROOT / "scripts/release/check-cli.sh", "--version", "0.0.1"]
        for extra in ([], ["--registry"]):
            subprocess.run([*command, *extra], env=env, check=True, capture_output=True)
        self.assertEqual((self.base / "calls").read_text().splitlines(), ["test", "execute"] * 2)
        readme.write_text("wrong")
        self.assertNotEqual(subprocess.run(command, env=env, capture_output=True).returncode, 0)

    def test_modern_package_must_not_fall_back_to_legacy(self):
        (self.base / "README.md").write_text(cli_npm.legacy_readme("0.1.2"))
        with self.assertRaisesRegex(SystemExit, "Missing CLI offline bundle"):
            cli_npm.verify_installed(self.base, "0.1.2", "0.1.2")

    def test_npm_cli_upload_order(self):
        names = [f"corint-codel-cli-{p}-1.2.3.tgz" for p in PLATFORMS]
        names.append("corint-codel-cli-1.2.3.tgz")
        for name in names:
            (self.base / name).touch()
        with (
            patch.object(publish, "fetch", return_value=None) as fetch,
            patch.object(publish, "wait_for") as wait,
            patch.object(subprocess, "run") as command,
        ):
            publish.npm("1.2.3", "codel-cli", self.base)
            self.assertEqual([c.args[0][2].name for c in command.call_args_list], names)
            self.assertEqual(wait.call_count, 2)
            self.assertEqual(
                fetch.call_args.args[0], "https://registry.npmjs.org/@corint%2fcodel-cli"
            )
