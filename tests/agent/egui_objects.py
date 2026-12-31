"""Add and edit object 257 in egui. Close, reopen, edit, save and verify every mesh.

Run on Linux with the same dependencies as desktop_roundtrip.py. The only
interaction with the desktop application is normal window, mouse and key input.
"""
import argparse
import json
from math import isclose, sqrt
from pathlib import Path
import tempfile
import time

from desktop_roundtrip import (
    Display, capture, input_event, native_editor, private_display, request_close, shortcut,
)
from workflow import Client


def meshes(agent, scene):
    return {obj["id"]: agent.send("geometry", id=obj["id"]) for obj in scene["objects"]}


def create(binary, project):
    with Client(binary) as agent:
        tiles = [dict(op="add", kind="Cube", name="Tile", position=[(x-7.5)*1.25, -1.2, (z-7.5)*1.25])
                 for x in range(16) for z in range(16)]
        colors = [dict(op="material", id=str(i+1), srgb=[0.12, 0.36+(i % 16)/48, 0.49+(i // 16)/40],
                       roughness=0.5, metallic=0.15) for i in range(len(tiles))]
        view = dict(op="camera", camera=dict(target=[0., 0., 0.], distance=27., yaw=0.5, pitch=0.72))
        agent.send("edit", edits=[*tiles, *colors, view])
        before = agent.send("inspect")
        assert len(before["objects"]) == 256
        agent.send("save", path=str(project))
        return before, meshes(agent, before)


def exercise(display, editor, window, project, folder, *, first):
    def stage(name, predicate):
        capture(display, editor, folder, name, predicate)

    def outlined(frame):
        """A text input with the focus has an outline in the accent color."""
        line = frame.crop((1636, 168, 1900, 196)).getdata()
        return sum(g > r + 12 and r > b + 10 for r, g, b in line) > 200

    def enter(name, x, y, value):
        display.click(x, y, "1")
        # A DragValue becomes a text input on the next frame. On software
        # rendering the whole chord can otherwise arrive before that frame.
        if name != "name":
            stage(f"{name}-editing", lambda f: max(f.getpixel((x-20, y-9))) < 40)
        else:
            # Keys that arrive before the click has been handled are lost.
            stage("name-editing", outlined)
        shortcut(editor, "a", True)
        input_event("type", "--delay", "55", value)
        input_event("key", "Return")
        if name != "name":
            stage(f"{name}-entered", lambda f: min(f.getpixel((x-20, y-9))) > 48)

    def tile(frame):
        # Blue-green tiles near the center, with gaps between them.
        points = [frame.getpixel((x, y)) for x in range(700, 1200, 30) for y in range(420, 650, 30)]
        return sum(b > r + 30 and g > r + 17 for r, g, b in points) > len(points) // 3

    before = project.read_bytes()
    stage("scene", tile)
    if first:
        input_event("mousemove", "855", "350", "key", "--delay", "0", "shift+a")
        stage("add", lambda f: max(f.getpixel((983, 430))) < 65)
        display.click(893, 429, "1")
        stage("added", lambda f: "id: object_257" in (folder/"app.log").read_text(errors="replace"))
    input_event("mousemove", "600", "425")
    shortcut(editor, "f", True)
    stage("objects", lambda f: max(f.getpixel((1850, 91))) < 40 and 43 < f.getpixel((1770, 251))[0] < 90)
    input_event("type", "--delay", "75", "object_257")
    input_event("key", "Return")
    stage("selected", lambda f: 77 <= f.getpixel((1788, 118))[1] <= 87
          and max(f.getpixel((1850, 182))) < 40)
    if first:
        enter("name", 1695, 181, "Aurora")
        enter("position", 1717, 211, "3.75")
        enter("rotation", 1799, 243, "90")
        enter("scale", 1865, 274, "1.5")
    else:
        enter("name", 1695, 181, "Aurora II")
        enter("position", 1717, 211, "2.25")
    input_event("mousemove", "600", "425")
    stage("changed", lambda f: 53 <= f.getpixel((1637, 304))[0] < 63)
    display.click(1703, 304, "1")
    input_event("mousemove", "600", "425")
    stage("applied", lambda f: 40 <= f.getpixel((1637, 304))[0] < 50)
    display.click(1641, 119, "1")
    input_event("mousemove", "600", "425")
    time.sleep(0.45)
    shortcut(editor, "s", True)
    stage("saved", lambda _: project.read_bytes() != before)
    request_close(window)
    assert editor.wait(timeout=30) == 0


def verify(binary, project, initial, initial_meshes, *, first):
    with Client(binary) as agent:
        scene = agent.send("open", path=str(project))
        assert len(scene["objects"]) == 257
        other = dict(scene, objects=scene["objects"][:-1])
        assert other == initial, "An unrelated part of the scene changed"
        sphere = scene["objects"][-1]
        assert sphere["id"] == "257"
        assert sphere["name"] == ("Aurora" if first else "Aurora II"), sphere["name"]
        assert sphere["hidden"] == first
        assert sphere["position"] == [3.75 if first else 2.25, 0.5, 0.0]
        assert sphere["scale"] == [1., 1., 1.5]
        rotation = [0., sqrt(0.5), 0., sqrt(0.5)]
        assert all(isclose(a, b, abs_tol=1e-6) for a, b in zip(sphere["rotation_xyzw"], rotation))
        result = meshes(agent, scene)
        added = result.pop("257")
        assert result == initial_meshes, "An existing mesh changed"
        return sphere, added


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", type=Path)
    parser.add_argument("--egui", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    display = Display(1)
    private_display(display)
    root = args.evidence.resolve()
    root.mkdir(parents=True)
    agent = args.agent.resolve()
    project = root/"Tile garden.pentimento"
    initial, tiles = create(agent, project)
    for first, stage in [(True, "create"), (False, "reopen")]:
        folder = root/stage
        folder.mkdir()
        with tempfile.TemporaryDirectory(prefix="pentimento-") as home:
            with native_editor(display, "egui", args.egui.resolve(), home, folder, project) as (editor, window):
                exercise(display, editor, window, project, folder, first=first)
        sphere, shape = verify(agent, project, initial, tiles, first=first)
        (folder/"sphere.json").write_text(json.dumps(sphere, indent=2) + "\n")
        if first:
            original = sphere
            geometry = shape
        else:
            assert sphere == dict(original, name="Aurora II", position=[2.25, 0.5, 0.], hidden=False)
            assert geometry == shape
        print(stage, sphere["name"], "and every other object verified", flush=True)


if __name__ == "__main__":
    main()
