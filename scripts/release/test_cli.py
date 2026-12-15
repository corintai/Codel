"""Exercise CLI installation without a live release, registry or global prefix."""

import hashlib
import io
import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import cli_npm
import publish
from bindings import PLATFORMS

ROOT = Path(__file__).resolve().parents[2]
INSTALL = (ROOT / "scripts/install.sh").read_text()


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
                name = f"codel-cli-1.2.3-{platform}"
                file = self.base / (name + ".tar.gz")
                data = f"#!/bin/sh\n# {platform}\necho codel-cli 1.2.3\n".encode()
                with tarfile.open(file, "w:gz") as archive:
                    entry = tarfile.TarInfo(name + "/codel")
                    entry.size = len(data)
                    archive.addfile(entry, io.BytesIO(data))
                print(hashlib.sha256(file.read_bytes()).hexdigest(), file.name, file=checksums)

    def install(self, *args, system="Darwin", cpu="arm64"):
        return subprocess.run(
            ["bash", "-s", "--", *args],
            env={
                **os.environ,
                "PATH": f"{self.base}:{os.environ['PATH']}",
                "FIXTURE": str(self.base),
                "CODEL_INSTALL_DIR": str(self.target.parent),
                "OS_NAME": system,
                "CPU": cpu,
            },
            check=False,
            input=INSTALL,
            capture_output=True,
            text=True,
        )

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

    def test_cli_npm_metadata_and_checksums(self):
        out = self.base / "dist"
        with patch.object(cli_npm, "pack_node_packages") as pack:
            cli_npm.build(self.base, out, "1.2.3", PLATFORMS, self.sums)
            self.assertEqual(len(pack.call_args_list), 4)
            for call, platform in zip(pack.call_args_list, PLATFORMS):
                self.assertEqual(call.args[2]["name"], "@corint/codel-cli")
                self.assertEqual(call.args[2]["bin"], {"codel": "codel.cjs"})
                self.assertEqual(call.args[4], platform)
            self.sums.write_text(self.sums.read_text() * 2)
            with self.assertRaises(SystemExit):
                cli_npm.build(self.base, out, "1.2.3", PLATFORMS, self.sums)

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
