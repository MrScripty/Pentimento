"""Save a 1080p light map, close its worker and remix it in another process."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bindings/python"))
from pentimento_renderer import Worker
from relight import check_header


def main(binary, output):
    meshes = [
        {
            "id": uid, "name": name,
            "positions": [[x, -1, 0], [x+2, -1, 0], [x+2, 1, 0], [x, 1, 0]],
            "indices": [0, 1, 2, 0, 2, 3],
        }
        for uid, name, x in [(7, "Left", -2), (8, "Right", 0)]
    ]
    scene = {"meshes": meshes, "materials": [{"dielectric_f0": [0, 0, 0]}]}
    lamp = {"kind": "directional", "direction": [0, 0, 1], "color": [1, 1, 1], "intensity": 3}
    job = {"settings": {"eye": [0, 0, 2], "bounces": 0}, "output_space": "acescg"}
    mix = {"objects": {"7": {"lamp_0": [0, 0, 0]}}}
    with Worker(binary) as worker:
        worker.request("load", working_space="acescg", scene=scene,
                       lights={"sources": [lamp], "environment": [0, 0, 0]})
        raw = worker.request("lightmap", size=[1920, 1080], samples=1, job=job)
        expected = worker.request("relight", mix=mix)
        result = worker.request("archive")
        with worker.chunks(result) as blocks, output.open("xb") as target:
            for block in blocks:
                target.write(block)
    with output.open("rb") as saved:
        check_header(saved.read(1024 * 1024))
    with Worker(binary, "--lightmap", output) as reader:
        restored = reader.request("relight")
        adjusted = reader.request("relight", mix=mix)
        assert restored["mean_rgba"] == raw["mean_rgba"]
        assert adjusted["mean_rgba"] == expected["mean_rgba"]
        ratio = adjusted["mean_rgba"][0] / restored["mean_rgba"][0]
        assert abs(ratio - 0.5) < 0.001
        print(restored["report"], output.stat().st_size, "bytes")
        print("Red mean with left panel off", ratio)


if __name__ == "__main__":
    main(sys.argv[1], Path(sys.argv[2]))
