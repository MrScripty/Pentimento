"""Measure linear light and render two in-memory PNGs with a single worker."""

import base64
import json
import subprocess
import sys


def send(worker, request_id, **command):
    request = {"version": 1, "request_id": request_id, "command": command}
    worker.stdin.write(json.dumps(request, allow_nan=False) + "\n")
    worker.stdin.flush()
    line = worker.stdout.readline()
    if not line:
        raise RuntimeError("Worker closed before replying")
    reply = json.loads(line)
    if reply["version"] != 1 or reply["request_id"] != request_id:
        raise RuntimeError("Unexpected response envelope")
    if "error" in reply:
        raise RuntimeError(reply["error"])
    return reply["result"]


def main():
    # Supply a complete command to preview an existing project with --serve.
    command = sys.argv[1:] or ["target/release/pentimento-render-agent"]
    with subprocess.Popen(
        command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8"
    ) as worker:
        info = send(worker, "hello", op="describe")
        if not info["loaded"]:
            scene = {
                "materials": [{"base_color": [0.8, 0.2, 0.04, 1]}],
                "meshes": [
                    {
                        "id": 7,
                        "positions": [[-1, -1, 0], [1, -1, 0], [0, 1, 0]],
                        "indices": [0, 1, 2],
                    }
                ],
            }
            send(worker, "scene", op="load", scene=scene, working_space="acescg")

        # Preserve the camera from --serve. Measure ACEScg light without
        # sending pixels, even when the worker defaults to EXR passes.
        job = info["default_job"]
        job.update(passes=False, output_space="acescg")
        measure = send(
            worker, "meter", op="render", job=job, format="stats", size=[64, 48], samples=2
        )
        print("Mean ACEScg RGBA", measure["mean_rgba"])

        job["output_space"] = "rec709"
        for samples in (1, 8):
            frame = send(
                worker, f"preview-{samples}", op="render", job=job, size=[160, 120], samples=samples
            )
            png = base64.b64decode(frame["data_base64"], validate=True)
            if not png.startswith(b"\x89PNG\r\n\x1a\n"):
                raise RuntimeError("Expected a PNG")
            print(frame["report"], len(png), "PNG bytes")

        send(worker, "release", op="clear")
    if worker.returncode:
        raise SystemExit(worker.returncode)


if __name__ == "__main__":
    main()
