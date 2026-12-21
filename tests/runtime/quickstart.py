"""Exercise the public entry point with the freshly built CLI."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def tour(cli, *args, keys="", alias=None):
    script = Path("quickstart.sh").resolve()
    # No user-supplied database or home should be used, even outside the checkout.
    with tempfile.TemporaryDirectory() as cwd:
        env = dict(os.environ, CODEL_HOME=cwd, CORINT_SCENARIO_MYSQL_URL="invalid")
        if alias:
            binary = Path(cwd) / "tour-cli"
            binary.symlink_to(Path(cli).resolve())
            env["PATH"] = cwd + os.pathsep + env["PATH"]
        result = subprocess.run([script, "--cli", alias or cli, *args], text=True, input=keys, cwd=cwd,
                                capture_output=True, timeout=180, env=env)
        if alias:
            binary.unlink()
        if result.returncode or list(Path(cwd).iterdir()):
            raise AssertionError(result.stdout + result.stderr)
        return result.stdout


def main(cli):
    selected = tour(cli, "-p", "agent-governance", "--group", "quota", "--case", "配额耗尽")
    if "3 passed, 0 failed, 0 skipped" not in selected or "Quota exhausted  →  HOLD" not in selected:
        raise AssertionError(selected)
    log = tour(cli, "--all")
    if log.count("Policy: examples/policies/") != 39 or log.count("(expected ") != 104:
        raise AssertionError(log)
    print(log)
    loan = tour(cli, alias="./tour-cli", keys="99\n\n\np\n\nt\ne\n4\noops\n4000\n0\n0\n0\n0\n")
    for text in ["Choose one of", "Welcome to Codel", "id: underwrite", "Trace [", "Observations [",
                 "Enter a valid JSON value", "Original → edited: APPROVE → DECLINE", "DEBT_BURDEN",
                 "7 passed, 0 failed, 0 skipped"]:
        if text not in loan:
            raise AssertionError(loan)
    # Re-evaluating the second authorization must keep the first commit only.
    quota = tour(cli, alias="tour-cli", keys='4\n2\n2\ne\n1\n"task"\ne\n1\n"other"\n0\n0\nq\n')
    for text in ["Original → edited: APPROVE → APPROVE", '"reserved": 2', '"reserved": 1',
                 "Quota exhausted  →  HOLD", "3 passed, 0 failed, 0 skipped"]:
        if text not in quota:
            raise AssertionError(quota)
    skipped = tour(cli, keys="1\n5\nq\n")
    if "0 passed, 0 failed, 3 skipped" not in skipped or "--docker" not in skipped:
        raise AssertionError(skipped)
    print("Quickstart editing, trace and State isolation passed")


if __name__ == "__main__":
    main(sys.argv[1])
