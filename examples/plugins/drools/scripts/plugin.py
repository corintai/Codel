"""Package the local Drools example for this machine using the Python standard library."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import platform
import sys
import tarfile


def encode(value):
    return json.dumps(value, indent=2).encode()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=["package"])
    root = Path(__file__).resolve().parents[1]
    parser.add_argument("--output", type=Path, default=root / "dist")
    parser.add_argument("--customer", choices=["demo"])
    parser.add_argument("--type")
    parser.add_argument("--component")
    parser.add_argument("--no-build", action="store_true", help="Python requires no compilation")
    parser.add_argument("--binary", type=Path)
    args = parser.parse_args()
    target = {"os": sys.platform,
              "arch": {"arm64": "aarch64"}.get(platform.machine(), platform.machine())}
    descriptor = json.loads((root / "plugin.json").read_bytes())
    descriptor.update(version="1.2.0", platform=target)
    binary = descriptor["runtime"]["binary"]
    if args.type not in (None, descriptor["type"]) or args.component not in (None, binary):
        parser.error("No matching Drools component")
    if args.binary:
        if not args.binary.is_file():
            parser.error("Expected a prebuilt Drools executable")
        program = args.binary.read_bytes()
    else:
        # Codel clears the environment and runs a private copy of the executable.
        if any(c.isspace() for c in sys.executable):
            parser.error("Use a Python interpreter path without spaces")
        program = f"#!{sys.executable} -I\n".encode() + (root / "drools.py").read_bytes()
    component = {
        "plugin": "demo/policy/plugin.json", "plugin_id": descriptor["id"],
        "type": descriptor["type"], "id": descriptor["protocol"]["adapter_id"],
        "binary": binary, "protocol": descriptor["protocol"]["version"],
        "version": descriptor["version"], **descriptor["capabilities"],
        "template": "demo/policy/template.yaml", "assets": []
    }
    payload = {
        "bin/" + binary: program,
        component["plugin"]: encode(descriptor),
        component["template"]: (root / "template.yaml").read_bytes(),
    }
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in payload.items()}
    payload["manifest.json"] = encode({
        "schema": 2, "customer": "demo", "components": [component],
        "platform": target["os"] + "-" + target["arch"], "files": hashes
    })
    hashes["manifest.json"] = hashlib.sha256(payload["manifest.json"]).hexdigest()
    payload["SHA256SUMS"] = "".join(
        f"{hashes[name]}  {name}\n" for name in sorted(hashes)
    ).encode()

    args.output.mkdir(parents=True, exist_ok=True)
    archive = args.output / "drools.tar.gz"
    try:
        output = archive.open("xb")
    except FileExistsError:
        parser.error(f"{archive} already exists. Choose a new --output-dir.")
    with output, tarfile.open(fileobj=output, mode="w:gz", format=tarfile.USTAR_FORMAT) as bundle:
        for name, data in payload.items():
            info = tarfile.TarInfo("drools/" + name)
            info.size = len(data)
            info.mode = 0o755 if name.startswith("bin/") else 0o644
            bundle.addfile(info, io.BytesIO(data))
    print(archive)


if __name__ == "__main__":
    main()
