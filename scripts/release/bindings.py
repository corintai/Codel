"""Stage the native library in platform-specific Python and npm packages."""

import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

PLATFORMS = ("linux-x64", "linux-arm64", "darwin-x64", "darwin-arm64")


def run(*args):
    subprocess.run(args, check=True)


def build(work, dest):
    os_name = sys.platform
    arch = {"x86_64": "x64", "arm64": "arm64", "aarch64": "arm64"}[platform.machine()]
    target = f"{os_name}-{arch}"
    if target not in PLATFORMS:
        raise SystemExit(f"Unsupported platform {target}")
    ext = "dylib" if os_name == "darwin" else "so"
    lib = Path(os.getenv("CARGO_TARGET_DIR", "target")) / "release" / f"libcodel_ffi.{ext}"
    version = json.loads(Path("version.json").read_text())["version"]
    py = work / "python"
    shutil.copytree(
        "packages/codel-sdk-python",
        py,
        ignore=shutil.ignore_patterns("*.egg-info", "build", "__pycache__"),
    )
    for source in (lib, Path("version.json")):
        shutil.copy(source, py / "corint_codel")
    shutil.copytree("spec", py / "corint_codel/spec", ignore=shutil.ignore_patterns(".*"))
    shutil.copy("LICENSE", py)
    shutil.copy("docs/packages/python/README.md", py)
    wheels = work / "wheels" if os_name == "linux" else dest
    cmd = [sys.executable, "-m", "pip", "wheel", "--no-deps", "-w", wheels, py]
    if os_name == "darwin":
        # Match the library target, not the host Python's deployment target.
        deployment = (
            subprocess.check_output(["rustc", "--print", "deployment-target"], text=True)
            .strip()
            .split("=")[1]
        )
        plat = f"macosx_{deployment.replace('.', '_')}_{platform.machine()}"
        cmd += ["-C", "--build-option=--plat-name=" + plat]
    run(*cmd)
    if os_name == "linux":
        machine = "aarch64" if arch == "arm64" else "x86_64"
        run(
            "auditwheel",
            "repair",
            "--plat",
            f"manylinux_2_35_{machine}",
            "-w",
            dest,
            *wheels.glob("*.whl"),
        )

    pack_npm(work, dest, version, target, lib)


def pack_npm(work, dest, version, target, lib):
    ts = Path("packages/codel-sdk-typescript")
    meta = json.loads((ts / "package.json").read_text())
    if meta["version"] != version:
        raise SystemExit("npm and product versions differ")
    # The official tarball is staged here and has no checkout-only npm hooks.
    meta.pop("scripts", None)
    meta["files"].extend(["version.json", "spec"])
    sources = [
        ts / "index.js", ts / "index.d.ts", Path("docs/packages/typescript/README.md"),
        Path("version.json"), Path("spec"),
    ]
    pack_node_packages(work, dest, meta, sources, target, lib)


def pack_node_packages(work, dest, meta, entry_files, target, binary):
    os_name, arch = target.split("-")
    name = meta["name"]
    version = meta["version"]
    meta["optionalDependencies"] = {f"{name}-{p}": version for p in PLATFORMS}
    runtime = {
        "name": f"{name}-{target}",
        "version": version,
        "main": binary.name,
        "os": [os_name],
        "cpu": [arch],
        "files": [binary.name],
    }
    if os_name == "linux":
        runtime["libc"] = ["glibc"]
    for manifest, sources in [
        (runtime, [binary]),
        (meta, entry_files),
    ]:
        folder = work / manifest["name"].split("/")[1]
        folder.mkdir()
        for source in [*sources, Path("LICENSE")]:
            if source.is_dir():
                shutil.copytree(source, folder / source.name, ignore=shutil.ignore_patterns(".*"))
            else:
                shutil.copy(source, folder)
        manifest.update(license="Apache-2.0", repository="git+https://github.com/corintai/Codel.git")
        (folder / "package.json").write_text(json.dumps(manifest, indent=2) + "\n")
        run("npm", "pack", "--ignore-scripts", "--pack-destination", dest, folder)


if __name__ == "__main__":
    out = Path(os.environ.get("CODEL_DIST", "dist")).resolve()
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        build(Path(temp), out)
