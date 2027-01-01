"""Exercise the Light Mixer on a real or virtual X display and a local worker."""
import json
import sys
import tempfile
import time
import tkinter as tk
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bindings/python"))
from pentimento_renderer.mixer import Worker, Mixer, export


def settle(mixer):
    end = time.monotonic() + 20
    while mixer.dirty or mixer.task or mixer.pending_export:
        mixer.root.update()
        if time.monotonic() > end:
            raise TimeoutError(mixer.status.get())
        time.sleep(0.005)
    assert mixer.frame, mixer.status.get()
    return mixer.frame.get(16, 8)


def capture(worker):
    panel = {"id": 7, "name": "Wall", "indices": [0, 1, 2],
             "positions": [[-100, -100, 0], [100, -100, 0], [0, 100, 0]]}
    lamp = {"kind": "directional", "direction": [0, 0, 1], "color": [1]*3, "intensity": 2}
    worker.request("load", working_space="acescg",
                   lights={"sources": [lamp], "environment": [0]*3},
                   scene={"meshes": [panel], "materials": [{"dielectric_f0": [0]*3}]})
    worker.request("lightmap", size=[32, 16], samples=1,
                   job={"settings": {"eye": [0, 0, 2], "bounces": 0}, "output_space": "acescg"})


def test(binary, directory):
    original, edited = directory / "original.exr", directory / "edited.exr"
    with Worker(binary) as worker:
        capture(worker)
        export(worker, {}, original)
    root = tk.Tk()
    try:
        with Worker(binary, "--lightmap", original) as worker, ThreadPoolExecutor(1) as pool:
            mixer = Mixer(root, worker, pool)
            before = settle(mixer)
            assert min(before) > 100, before
            mixer.source.set("lamp_0")
            mixer.receiver.current(1)
            mixer.select()
            for i in range(11):
                mixer.local["intensity"].set(1 - i / 10)
            assert settle(mixer) == (0, 0, 0)
            mixer.copy()
            state = json.loads(root.clipboard_get())
            assert state["objects"]["7"]["lamp_0"] == [0]*3
            mixer.original.set(True)
            mixer.refresh()
            assert settle(mixer) == before
            mixer.pending_export = (state, edited)
            settle(mixer)
            assert edited.exists(), mixer.status.get()
            mixer.reset()
            mixer.global_controls["exposure_stops"].set(-1)
            assert 0 < settle(mixer)[0] < before[0]
            mixer.reset()
            assert settle(mixer) == before
            try:
                export(worker, {}, edited)
            except FileExistsError:
                pass
            else:
                raise AssertionError("Existing archive overwritten")
        with Worker(binary, "--lightmap", edited) as worker:
            assert worker.request("relight", mix=state)["mean_rgba"][0] == 0
            assert worker.request("relight")["mean_rgba"][0] > 0
    finally:
        root.destroy()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        test(sys.argv[1], Path(tmp))
    print("Interactive mixer passed")
