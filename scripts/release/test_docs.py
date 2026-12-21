"""Exercise documentation boundaries in a disposable checkout."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import check_docs as docs


class Documentation(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.enterContext(patch.object(docs, "ROOT", self.root))
        self.enterContext(patch.dict(os.environ, {"GIT_CONFIG_GLOBAL": os.devnull}))
        self.git("init", "-q")
        for name in docs.PACKAGE_DOCS:
            self.write(name, "# Package")
        self.git("add", "docs")

    def git(self, *args):
        subprocess.run(["git", *args], cwd=self.root, check=True)

    def write(self, name, content=""):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
        return path

    def test_allowlist_tracked_untracked_and_ignored(self):
        allowed = {"AGENTS.md", "README.md", "docs/guide.md", "spec/index.md", "skills/tool/SKILL.md"}
        for name in allowed:
            self.write(name)
        self.write(".gitignore", "dist/\n")
        self.write("dist/README.md")
        self.assertEqual(set(docs.documents(self.root)), docs.PACKAGE_DOCS | allowed)
        for name in ["scripts/notes.MD", "examples/test.markdown", "tests/x.mdx", "packages/a/README.md",
                     "guide.md", "demo/intro.rst", ".github/notes.adoc"]:
            with self.subTest(name=name):
                file = self.write(name)
                for tracked in (False, True):
                    if tracked:
                        self.git("add", name)
                    with self.assertRaisesRegex(ValueError, "under docs/"):
                        list(docs.documents(self.root))
                file.unlink()
                with self.assertRaisesRegex(ValueError, "stage the removal"):
                    list(docs.documents(self.root))
                self.git("add", "-u")
                list(docs.documents(self.root))

    def test_retired_directory_rejected_before_filtering_by_extension(self):
        for name in ("docs/archive/backtesting/old.md", "docs/Archive/notes.txt",
                     "docs/archive/.gitkeep", "docs/archive/assets/diagram.svg"):
            with self.subTest(name=name):
                file = self.write(name)
                for state in ("untracked", "tracked", "unstaged removal"):
                    if state == "tracked":
                        self.git("add", name)
                    elif state == "unstaged removal":
                        file.unlink()
                    with self.assertRaisesRegex(ValueError, "Git history"):
                        list(docs.documents(self.root))
                self.git("add", "-u")
                list(docs.documents(self.root))

    def test_retired_directory_cannot_be_reintroduced_as_a_symlink(self):
        (self.root / "docs/archive").symlink_to("packages", target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "Git history"):
            list(docs.documents(self.root))
        self.write(".gitignore", "/docs/archive\n")
        with self.assertRaisesRegex(ValueError, "unresolved link"):
            docs.links(self.write("docs/index.md", "[Old](archive/README.md)"), self.root)

    def test_retired_links_fail_even_with_ignored_local_copy(self):
        self.write(".gitignore", "/docs/archive/\n")
        self.write("docs/archive/backtesting/old.md", "# Old")
        guide = "docs/domains/backtesting/design.md"
        for link in ("../../archive/backtesting/old.md#old", "../../%61rchive/",
                     "https://github.com/corintai/Codel/tree/main/docs/archive"):
            with self.subTest(link=link), self.assertRaisesRegex(ValueError, "unresolved link"):
                docs.links(self.write(guide, f"[Old]({link})"), self.root)
        self.write("docs/archive-format.md", "# Archive format")
        docs.links(self.write(guide, "[Format](../../archive-format.md)"), self.root)
        self.assertIn("docs/archive-format.md", set(docs.documents(self.root)))

    def test_missing_untracked_and_symlinked_package_docs(self):
        name = "docs/packages/README.md"
        self.git("rm", "-q", "--cached", name)
        with self.assertRaisesRegex(ValueError, "Git index"):
            list(docs.documents(self.root))
        self.git("add", name)
        file = self.root / name
        file.unlink()
        with self.assertRaisesRegex(ValueError, "missing documentation"):
            list(docs.documents(self.root))
        file.symlink_to("missing")
        with self.assertRaisesRegex(ValueError, "regular file"):
            list(docs.documents(self.root))

    def test_package_readmes_cannot_rely_on_neighboring_packages(self):
        for name in docs.PACKAGE_DOCS - {docs.CLI_README}:
            for href in ("cli/README.md", "../README.md", "#bad"):
                with self.subTest(name=name, href=href):
                    self.write(name, f"[link]({href})")
                    with self.assertRaisesRegex(ValueError, "unresolved link"):
                        docs.check_document(name, self.root / "bundle")
            self.write(name, "# Usage\n[Top](#usage)")
            docs.check_document(name, self.root / "bundle")

    def test_cli_uses_archive_layout_once(self):
        self.write("archive/spec/README.md", "# Policy")
        self.write(docs.CLI_README, "[Spec](spec/README.md#policy)")
        docs.check_document(docs.CLI_README, self.root / "archive")
        self.write(docs.CLI_README, "[Neighbor](../docs/packages/README.md)")
        with self.assertRaisesRegex(ValueError, "unresolved link"):
            docs.check_document(docs.CLI_README, self.root / "archive")

    def test_repository_links_are_resolved_offline(self):
        self.write("docs/README.md", "# SDK usage")
        self.write("README.md", "# Main")
        self.git("add", "docs", "README.md")
        self.write("docs/untracked.md")
        base = "https://github.com/corintai/Codel/"
        for url in ["blob/main/docs/README.md?plain=1#sdk-usage", "tree/main/docs#sdk-usage",
                    "tree/main#main", "raw/main/docs/README.md", "blob/refs/heads/main/docs/README.md",
                    "blob/HEAD/docs/README.md"]:
            doc = self.write("guide.md", f"[guide]({base}{url})")
            docs.links(doc, self.root, standalone=True)
            with self.assertRaisesRegex(ValueError, "unresolved link"):
                docs.links(doc, self.root, offline=True)
        for ref in [f"[link]({base}blob/main/docs/README.md#bad)",
                    f"[wrong]({base}blob/main/docs/readme.md)", f"[file]({base}blob/main)",
                    f"[tree]({base}tree/main#bad)", f"[link]({base}blob/main/docs/untracked.md)",
                    "[raw](https://raw.githubusercontent.com/corintai/Codel/main/missing.md)",
                    f"[id]: {base}tree/main/docs/absent", f"<{base}blob/main/docs/MISSING.md>",
                    f'<a href="{base}blob/main/docs">link</a>', "[bad](../outside.md)",
                    '[link](missing.md "title")']:
            with self.subTest(ref=ref), self.assertRaisesRegex(ValueError, "unresolved link"):
                docs.links(self.write("guide.md", ref), self.root)

    def test_offline_exports_reject_online_urls_and_cross_boundary_references(self):
        self.write("docs/README.md")
        for href in ["../docs/README.md", "https://example.org", "mailto:test@example.org",
                     "https://github.com/corintai/Codel/blob/v0.1.0/docs/README.md"]:
            with self.subTest(href=href), self.assertRaisesRegex(ValueError, "unresolved link"):
                docs.links(self.write("spec/README.md", f"[link]({href})"), self.root / "spec", offline=True)
