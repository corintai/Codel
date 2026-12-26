"""Exercise the public entry point with the freshly built CLI."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from examples.test.inventory import inventory


def tour(cli, *args, keys="", alias=None):
    script = Path("quickstart.sh").resolve()
    # No user-supplied database or home should be used, even outside the checkout.
    with tempfile.TemporaryDirectory() as cwd:
        env = dict(os.environ, CODEL_HOME=cwd, CORINT_SCENARIO_MYSQL_URL="invalid")
        if args == ("--all",):
            # Only the wrapper prerequisites. Even a machine with Docker installed exercises a local run.
            for tool in ("bash", "dirname", "python3"):
                (Path(cwd) / tool).symlink_to(shutil.which(tool))
            env["PATH"] = cwd
        if alias:
            binary = Path(cwd) / "tour-cli"
            binary.symlink_to(Path(cli).resolve())
            env["PATH"] = cwd + os.pathsep + env["PATH"]
        result = subprocess.run([script, "--cli", alias or cli, *args], text=True, input=keys, cwd=cwd,
                                capture_output=True, timeout=180, env=env)
        if args == ("--all",):
            for tool in ("bash", "dirname", "python3"):
                (Path(cwd) / tool).unlink()
        if alias:
            binary.unlink()
        if result.returncode or list(Path(cwd).iterdir()):
            raise AssertionError(result.stdout + result.stderr)
        return result.stdout


def main(cli):
    selected = tour(cli, "-p", "agent-governance", "--group", "quota", "--case", "quota-exhausted")
    exhausted = "→  HOLD  (expected HOLD)  ·  Next: REQUEST_MORE_QUOTA"
    if "3 passed, 0 failed, 0 skipped" not in selected or exhausted not in selected:
        raise AssertionError(selected)
    log = tour(cli, "--all")
    groups, local, skipped = inventory()
    if (log.count("Policy: examples/policies/") != groups or log.count("(expected ") != local
            or f"{local} passed, 0 failed, {skipped} skipped" not in log):
        raise AssertionError(log)
    for text in ("Operation: credit.apply", "installment=2001", "TRANSFER_VERIFIED", "Offline comparison (expected)",
                 "report returned without a credit score", "Next: MASK_IDENTIFIERS, AUDIT_EXPORT", "Reserved: 2"):
        if text not in log:
            raise AssertionError(f"Missing {text} in {log}")
    print(log)
    loan = tour(cli, alias="./tour-cli", keys="99\n\n\np\n\nt\ne\n4\noops\n4000\n0\n0\n0\n0\n")
    for text in ["Choose one of", "Welcome to Codel", "[Recommended]", "Resources used:", "id: underwrite", "Trace [", "Observations [",
                 "Enter a valid JSON value", "Original → edited: APPROVE → DECLINE", "DEBT_BURDEN",
                 "7 passed, 0 failed, 0 skipped"]:
        if text not in loan:
            raise AssertionError(loan)
    # Re-evaluating the second authorization must keep the first commit only.
    quota = tour(cli, alias="tour-cli", keys='4\n2\n2\ne\n1\n"TASK-20260318-042"\ne\n1\n"other"\n0\n0\nq\n')
    for text in ["Original → edited: APPROVE → APPROVE", '"reserved": 2', '"reserved": 1',
                 exhausted, "3 passed, 0 failed, 0 skipped"]:
        if text not in quota:
            raise AssertionError(quota)
    skipped = tour(cli, keys="1\n5\nq\n")
    if "0 passed, 0 failed, 3 skipped" not in skipped or "--docker" not in skipped:
        raise AssertionError(skipped)
    print("Quickstart editing, trace and State isolation passed")


if __name__ == "__main__":
    main(sys.argv[1])
