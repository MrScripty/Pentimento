"""Run portable black-box checks against a single installed agent executable."""

import argparse
from pathlib import Path
import subprocess
import sys

SUITES = (
    "contracts", "workflow", "animation", "modeling", "sculpting", "layers", "surface_paint", "layout", "height", "canvas",
    "materials", "lighting", "rendering", "stream", "portable", "recovery", "memory_pressure",
)


def verify(binary):
    executable = Path(binary).resolve(strict=True)
    for name in SUITES:
        script = Path(__file__).with_name(name + ".py")
        subprocess.run([sys.executable, "-B", script, executable], timeout=240, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    verify(parser.parse_args().binary)
