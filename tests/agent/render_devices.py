"""Measure whole-process CPU and GPU render time and compare studio pixels."""

import argparse
from pathlib import Path
from statistics import median
import subprocess
import tempfile
from time import perf_counter

from PIL import Image, ImageChops


SCENE = Path(__file__).resolve().parents[2] / "examples" / "rendering"


def measure(args, folder):
    timings = {"cpu": [], "gpu": []}
    last = {}
    for index in range(args.runs):
        # Alternate order to reduce systematic effects from warming the cache.
        for device in (("cpu", "gpu") if index % 2 == 0 else ("gpu", "cpu")):
            output = folder / f"{device}-{index}.png"
            command = [args.binary, SCENE / "studio.pentimento", output, "--device", device,
                       "--material", "1", SCENE / "ceramic.mtlx", "--size", str(args.width),
                       str(args.height), "--samples", str(args.samples)]
            start = perf_counter()
            subprocess.run(command, check=True)
            timings[device].append(perf_counter() - start)
            last[device] = output
    for device, seconds in timings.items():
        print(f"{device} median wall time {median(seconds):.3f} s over {args.runs} jobs")

    with Image.open(last["cpu"]) as cpu, Image.open(last["gpu"]) as gpu:
        assert cpu.size == gpu.size == (args.width, args.height)
        diff = ImageChops.difference(cpu.convert("RGB"), gpu.convert("RGB"))
        bins = diff.histogram()
        histogram = [sum(bins[i::256]) for i in range(256)]
        mean = sum(i * n for i, n in enumerate(histogram)) / sum(histogram)
        print(f"Mean absolute RGB error {mean:.4f} levels out of 255")
        print(f"Maximum absolute RGB error {max(v for _, v in diff.getextrema())}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--width", type=int, default=384)
    parser.add_argument("--height", type=int, default=224)
    parser.add_argument("--samples", type=int, default=16)
    args = parser.parse_args()
    if min(args.runs, args.width, args.height, args.samples) < 1:
        parser.error("Run count, dimensions and sample count must be positive")
    with tempfile.TemporaryDirectory() as temp:
        measure(args, Path(temp))
