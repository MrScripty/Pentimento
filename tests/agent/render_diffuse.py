"""Check two Lambertian reference scenes and time repeated worker requests."""

import argparse
from math import isfinite, pi
from pathlib import Path
from statistics import median
import sys
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bindings/python"))
from pentimento_renderer import Worker


ALBEDO = (0.5, 0.25, 0.75)
DEVICES = {"cpu": "render", "gpu": "render_diffuse_gpu"}


def scene(worker, shadow):
    # The camera is between the receiver at z=0 and a second panel at z=2.
    # The latter either blocks half a directional lamp or reflects its light.
    def panel(key, z):
        extent = 5 if shadow else 50000
        half = shadow and key == 2
        return {
            "id": key,
            "positions": [
                [0 if half else -extent, -extent, z], [extent, -extent, z], [0, extent, z],
            ],
            "indices": [0, 1, 2],
        }

    worker.request(
        "load",
        working_space="rec709",
        scene={
            "materials": [{
                "base_color": [*ALBEDO, 1], "dielectric_f0": [0, 0, 0], "roughness": 1,
            }],
            "meshes": [panel(1, 0), panel(2, 2)],
        },
        lights={
            "environment": [0, 0, 0],
            "sources": [{
                "kind": "directional", "color": [1, 1, 1], "intensity": pi,
                "direction": [0, 0, 1 if shadow else -1], "shadows": shadow,
            }],
        },
    )


def job(device, shadow, denoise):
    return {
        "device": device,
        "denoise": denoise,
        "settings": {"eye": [0, 0, 1], "vertical_fov": 15, "bounces": 0 if shadow else 3},
    }


def reference(shadow):
    # Incident irradiance pi cancels Lambertian 1/pi at normal incidence.
    # Only the opposite panel receives light at odd depths in the second shot.
    return ALBEDO if shadow else tuple(x**2 + x**4 for x in ALBEDO)


def check(pixels, shadow, device):
    expected = reference(shadow)
    error = 0
    for i in range(0, len(pixels), 4):
        rgba = pixels[i:i+4]
        if rgba[3] != 1 or not all(map(isfinite, rgba)):
            raise ValueError(f"Invalid RGBA at pixel {i // 4}: {rgba}")
        dark = shadow and i // 4 % 64 >= 32
        for value, color in zip(rgba, expected):
            error += abs(value - (0 if dark else color))
    mae = error / (3 * len(pixels) // 4)
    # The general integrator retains grazing dielectric response at F0=0.
    # Its result converges near the Lambertian reference with this roughness.
    if mae > (0.02 if device == "cpu" else 0.0001):
        raise ValueError(f"{device} mean RGB error {mae} exceeds reference tolerance")
    return mae


def measure(worker, args, shadow):
    scene(worker, shadow)
    jobs = {key: job(key, shadow, args.denoise) for key in DEVICES}
    print("Half-shadowed receiver" if shadow else "Three bounces between parallel walls")
    for key, operation in DEVICES.items():
        # Untimed full pixel check also initializes the device and pipelines.
        report, pixels = worker.linear(operation, size=[64, 36], samples=32, job=jobs[key])
        label = report["device"]
        if (key == "cpu" and label != "CPU") or (
            key == "gpu" and not label.startswith("GPU (resident Lambertian) ")
        ):
            raise ValueError(f"Unexpected device for {key}: {label}")
        print(f"  {label} mean absolute linear RGB error {check(pixels, shadow, key):.7f}")

    timings = {key: [] for key in DEVICES}
    count = args.width * args.height * args.samples
    for run in range(args.runs):
        for key in (reversed(DEVICES) if run % 2 else DEVICES):
            start = perf_counter()
            result = worker.request(
                DEVICES[key], size=[args.width, args.height], samples=args.samples,
                job=jobs[key], format="stats",
            )
            timings[key].append(perf_counter() - start)
            expected = [v * (0.5 if shadow else 1) for v in reference(shadow)] + [1]
            error = max(abs(x - y) for x, y in zip(result["mean_rgba"], expected))
            if result["report"]["paths"] != count or error > (0.02 if key == "cpu" else 0.001):
                raise ValueError(f"Invalid {key} result: {result}")
    for key, seconds in timings.items():
        elapsed = median(seconds)
        print(f"  {key} median {elapsed:.4f} s, {count / elapsed / 1e6:.3f} M camera paths/s")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--width", type=int, default=384)
    parser.add_argument("--height", type=int, default=224)
    parser.add_argument("--samples", type=int, default=16)
    parser.add_argument("--denoise", action="store_true")
    args = parser.parse_args()
    if min(args.runs, args.width, args.height, args.samples) < 1 or args.width % 2:
        parser.error("Use positive counts and an even width for exact half-image shadows")
    if args.width > 4 * args.height:
        parser.error("Choose an aspect ratio at most 4:1 to stay near normal incidence")
    print(f"{args.runs} runs at {args.width} x {args.height}, "
          f"{args.samples} paths/pixel, denoise={args.denoise}")
    with Worker(args.worker) as worker:
        for shadow in [True, False]:
            measure(worker, args, shadow)
