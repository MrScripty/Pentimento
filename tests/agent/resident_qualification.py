"""Compare glossy transport through the same agent on CPU and physical GPUs."""

import argparse
from math import cos, isfinite, pi, sin, sqrt
import os
from pathlib import Path
from statistics import median
import sys
from time import perf_counter

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bindings/python"))
from pentimento_renderer import Worker


def sphere(material, center, radius):
    """An outward-wound sphere with shared poles and smooth shading normals."""
    rings, sides = 24, 48
    normals = [[0, 1, 0]]
    for i in range(1, rings):
        theta = pi * i / rings
        for j in range(sides):
            phi = 2 * pi * j / sides
            normals.append([sin(theta) * cos(phi), cos(theta), sin(theta) * sin(phi)])
    normals.append([0, -1, 0])

    def vertex(i, j):
        if i == 0:
            return 0
        if i == rings:
            return len(normals) - 1
        return 1 + (i - 1) * sides + j % sides

    indices = []
    for i in range(rings):
        for j in range(sides):
            a, b = vertex(i, j), vertex(i, j + 1)
            c, d = vertex(i + 1, j), vertex(i + 1, j + 1)
            if i > 0:
                indices.extend([a, b, c])
            if i < rings - 1:
                indices.extend([b, d, c])
    return {
        "id": material + 1, "material": material,
        "positions": [[x + radius * n for x, n in zip(center, normal)] for normal in normals],
        "normals": normals, "indices": indices,
    }


def studio():
    return {
        "working_space": "rec709",
        "scene": {
            "materials": [
                {"base_color": [0.91, 0.49, 0.18, 1], "metallic": 1, "roughness": 0.26},
                {"base_color": [0.08, 0.34, 0.47, 1], "roughness": 0.33},
                {"base_color": [0.39, 0.36, 0.33, 1], "roughness": 0.48},
            ],
            "meshes": [
                sphere(0, [-0.85, 0.86, 0], 0.86),
                sphere(1, [0.88, 0.68, 0.3], 0.68),
                {
                    "id": 3, "material": 2,
                    "positions": [[-8, 0, -3], [-8, 0, 8], [8, 0, 8], [8, 0, -3],
                                  [-8, 8, -3], [8, 8, -3]],
                    "indices": [0, 1, 2, 0, 2, 3, 0, 3, 4, 4, 3, 5],
                },
            ],
        },
        "lights": {
            "environment": [0.09, 0.10, 0.13],
            "sources": [
                {"kind": "rectangle", "center": [-1.6, 3.7, 1.4], "axis_u": [2.5, 0, 0],
                 "axis_v": [0, -0.6, 1.8], "color": [1, 0.91, 0.78], "intensity": 6},
                {"kind": "disk", "center": [2.4, 2.6, -0.9], "axis_u": [1.6, -0.8, 0],
                 "axis_v": [0, 0.8, 1.5], "color": [0.64, 0.8, 1], "intensity": 5},
            ],
        },
    }


def parameters(args, mode, reference=False):
    return {
        "size": [args.width, args.height],
        "samples": args.reference if reference else args.samples,
        "seed": 1024 if reference else 73,
        "job": {
            "device": "cpu" if mode == "cpu" else "gpu",
            "settings": {"eye": [0, 1.6, 4.8], "target": [0, 0.76, 0], "vertical_fov": 30,
                         "bounces": 2, "denoise": False},
            "denoise": False, "output_space": "rec709",
        },
    }


def validate(report, params, mode, adapter):
    label = report["device"]
    prefix = {"cpu": "CPU", "hybrid": "GPU (hybrid) ", "resident": "GPU (resident GGX) "}[mode]
    if not label.startswith(prefix) or adapter.lower() not in label[len(prefix):].lower():
        raise ValueError(f"Unexpected device for {mode} {adapter}: {label}")
    w, h = params["size"]
    if report["size"] != [w, h] or report["paths"] != w * h * params["samples"]:
        raise ValueError(f"Unexpected camera sample count or resolution: {report}")


def mean_rgb(image):
    if not all(isfinite(x) for x in image) or any(a != 1 for a in image[3::4]):
        raise ValueError("Expected a finite, opaque linear frame")
    return [sum(image[c::4]) / (len(image) // 4) for c in range(3)]


def errors(image, reference):
    absolute = squared = 0.0
    for i in range(3):
        for x, y in zip(image[i::4], reference[i::4]):
            delta = x - y
            absolute += abs(delta)
            squared += delta * delta
    count = 3 * (len(reference) // 4)
    return absolute / count, sqrt(squared / count)


def measure(worker, args, mode, adapter):
    op = "render_ggx_gpu" if mode == "resident" else "render"
    params = parameters(args, mode)
    seconds = []
    for _ in range(args.runs + 1):
        start = perf_counter()
        result = worker.request(op, format="stats", **params)
        seconds.append(perf_counter() - start)
        validate(result["report"], params, mode, adapter)
    report, image = worker.linear(op, **params)
    validate(report, params, mode, adapter)
    means = mean_rgb(image)
    if max(abs(x - y) for x, y in zip(means, result["mean_rgba"])) > 1e-5:
        raise ValueError("Timed and raw image means differ")
    warm = median(seconds[1:])
    print(f"{report['device']} first={seconds[0]:.5f}s median={warm:.5f}s "
          f"warm={[round(s, 5) for s in seconds[1:]]} "
          f"{report['paths'] / warm / 1e6:.3f} M camera paths/s", flush=True)
    return image


def qualify(args):
    fixture = studio()
    print(f"{args.width} x {args.height}, {args.samples} spp, {args.runs} warm frames, "
          f"{args.reference} spp CPU reference", flush=True)
    with Worker(args.worker) as worker:
        worker.request("load", **fixture)
        cpu = measure(worker, args, "cpu", "")
        params = parameters(args, "cpu", reference=True)
        report, reference = worker.linear(**params)
        validate(report, params, "cpu", "")
    means = mean_rgb(reference)
    if min(means) <= 0:
        raise ValueError("Black reference")
    print(f"Reference mean RGB {means}", flush=True)
    cpu_mae, cpu_rms = errors(cpu, reference)
    cpu_bias = max(abs(x / y - 1) for x, y in zip(mean_rgb(cpu), means))
    print(f"CPU MAE={cpu_mae:.7f} RMSE={cpu_rms:.7f} max channel mean error={cpu_bias:.4%}",
          flush=True)
    if cpu_bias > 0.03:
        raise ValueError("CPU channel means differ from the reference")
    for adapter in args.adapter or [os.getenv("WGPU_ADAPTER_NAME", "")]:
        if adapter:
            os.environ["WGPU_ADAPTER_NAME"] = adapter
        for mode in ["hybrid", "resident"]:
            with Worker(args.worker) as worker:
                worker.request("load", **fixture)
                image = measure(worker, args, mode, adapter)
            mae, rms = errors(image, reference)
            paired, _ = errors(image, cpu)
            bias = max(abs(x / y - 1) for x, y in zip(mean_rgb(image), means))
            print(f"  MAE={mae:.7f} RMSE={rms:.7f} matched CPU MAE={paired:.7f} "
                  f"max channel mean error={bias:.4%}", flush=True)
            if bias > 0.03 or mae > cpu_mae * 1.5 or rms > cpu_rms * 1.5:
                raise ValueError(f"{mode} exceeds CPU reference tolerance")
            if mode == "hybrid" and paired > 0.1 * cpu_mae:
                raise ValueError("Hybrid differs from same-seed CPU frame")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker")
    parser.add_argument("--adapter", action="append", help="Repeat for each GPU name substring")
    parser.add_argument("--width", type=int, default=512)
    parser.add_argument("--height", type=int, default=288)
    parser.add_argument("--samples", type=int, default=8)
    parser.add_argument("--reference", type=int, default=32)
    parser.add_argument("--runs", type=int, default=3)
    options = parser.parse_args()
    if min(options.width, options.height, options.samples, options.runs) < 1:
        parser.error("Dimensions, samples and warm runs must be positive")
    if options.reference <= options.samples:
        parser.error("Use more samples for the independent CPU reference")
    qualify(options)
