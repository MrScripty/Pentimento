"""Capture two objects at 1080p, adjust one, and check the resulting EXR."""

import base64
import io
import struct
import subprocess
import sys

from agent import send


def check_header(data):
    # Read just the first OpenEXR header without a Python SDK.
    stream = io.BytesIO(data)
    if stream.read(4) != b"\x76\x2f\x31\x01":
        raise ValueError("Expected OpenEXR")
    stream.read(4)

    def string():
        value = bytearray()
        while True:
            byte = stream.read(1)
            if not byte:
                raise EOFError("Missing EXR header terminator")
            if byte == b"\x00":
                return bytes(value)
            value.extend(byte)

    attributes = {}
    while name := string():
        string()
        size, = struct.unpack("<I", stream.read(4))
        attributes[name] = stream.read(size)
    assert struct.unpack("<4i", attributes[b"dataWindow"]) == (0, 0, 1919, 1079)
    assert b"CryptoObject00.R\0" in attributes[b"channels"]
    assert b"lamp_0.direct.R\0" in attributes[b"channels"]
    for label in (b"Left#7", b"Right#8"):
        assert label in attributes[b"cryptomatte/3ae39a5/manifest"]


def main():
    command = sys.argv[1:] or ["target/release/pentimento-render-agent"]
    meshes = [
        {
            "id": index,
            "name": name,
            "positions": [[x, -1, 0], [x+2, -1, 0], [x+2, 1, 0], [x, 1, 0]],
            "indices": [0, 1, 2, 0, 2, 3],
        }
        for index, name, x in [(7, "Left", -2), (8, "Right", 0)]
    ]
    lamp = {"kind": "directional", "direction": [0, 0, 1], "color": [1, 1, 1], "intensity": 3}
    with subprocess.Popen(
        command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8"
    ) as worker:
        send(worker, "setup", op="load", working_space="acescg",
             scene={"meshes": meshes, "materials": [{"dielectric_f0": [0, 0, 0]}]},
             lights={"sources": [lamp], "environment": [0, 0, 0]})
        settings = {"eye": [0, 0, 2], "bounces": 0}
        capture = send(worker, "capture", op="lightmap", size=[1920, 1080], samples=1,
                       job={"settings": settings, "output_space": "acescg"})
        print(capture["report"], capture["sources"], flush=True)
        mix = {"objects": {"7": {"lamp_0": [0, 0, 0]}}}
        adjusted = send(worker, "half", op="relight", mix=mix)
        ratio = adjusted["mean_rgba"][0] / capture["mean_rgba"][0]
        assert abs(ratio - 0.5) < 0.001
        frame = send(worker, "delivery", op="relight", mix=mix, format="exr")
        data = base64.b64decode(frame["data_base64"], validate=True)
        check_header(data)
        print(f"Left panel off, red mean ratio {ratio:.5f}, {len(data)} EXR bytes")


if __name__ == "__main__":
    main()
