"""Run selected business cases with disposable databases and local providers."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "examples/test"))
from resources import container, handle_termination, wait_for_service
from run import main


if __name__ == "__main__":
    raise SystemExit(main(docker=True))
