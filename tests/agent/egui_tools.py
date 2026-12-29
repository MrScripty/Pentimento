"""Sculpt, undo, redo, paint and save in the real egui editor on Linux.

A separate headless client opens the result, exports the texture, renders
the scene and edits the layer. A third process verifies the new project.
"""

import argparse
import json
import os
from pathlib import Path
import signal
import tempfile

from PIL import Image, ImageChops, ImageStat

from desktop_roundtrip import (
    Display, capture, input_event, native_editor, private_display, shortcut,
)
from workflow import Client

# All samples lie on integral physical pixels at each supported display scale.
GESTURES = {
    "select": [[1216, 612]],
    "sculpt": [[1196, 604], [1204, 604], [1212, 608], [1220, 608], [1228, 612], [1236, 612]],
    "paint": [[1188, 592], [1196, 592], [1204, 596], [1212, 596],
              [1220, 596], [1228, 596], [1236, 596], [1244, 596]],
}
REGION = (1152, 556, 1276, 664)
STAGES = ("start", "sculpt", "shaped", "undone", "redone", "paint", "painted", "clean", "again", "object")


def gesture(display, editor, points):
    """Queue a complete gesture and later motion between two redraws."""
    commands = []
    for index, (x, y) in enumerate(points):
        commands.extend(["mousemove", str(display.physical(x)), str(display.physical(y))])
        if index == 0:
            commands.extend(["mousedown", "1"])
    commands.extend(["mouseup", "1", "mousemove", str(display.physical(500)), str(display.physical(440))])
    os.kill(editor.pid, signal.SIGSTOP)
    try:
        input_event(*commands)
    finally:
        os.kill(editor.pid, signal.SIGCONT)


def difference(before, after):
    return max(ImageStat.Stat(ImageChops.difference(before, after)).mean)


def region(folder, name):
    with Image.open(folder / (name + ".png")) as image:
        return image.convert("RGB").crop(REGION)


def native(display, editor, folder):
    def stage(name, predicate):
        # Tool changes can take several render passes. Wait for a stable
        # local picture after the command was accepted.
        previous = None

        def ready(frame):
            nonlocal previous
            if not predicate(frame):
                previous = None
                return False
            current = frame.crop(REGION)
            settled = previous is not None and difference(previous, current) < 0.5
            previous = current
            return settled

        capture(display, editor, folder, name, ready)

    def selected(frame, x):
        r, g, b = frame.getpixel((x, 15))
        return g > 135 and g > r + 10 and g > b + 20

    def recorded(text):
        return text in (folder / "app.log").read_text(errors="replace")

    stage("start", lambda f: selected(f, 844) and f.getpixel((1216, 612))[2] > 145
          and f.getpixel((500, 120))[0] > 170 and f.getpixel((960, 500))[1] < 110)
    gesture(display, editor, GESTURES["select"])
    capture(display, editor, folder, "chosen", lambda _: recorded("Added entity"))
    gesture(display, editor, [(984, 24)])
    stage("sculpt", lambda f: selected(f, 981) and recorded("Sculpt session opened: faces=1088"))
    original = region(folder, "sculpt")
    gesture(display, editor, GESTURES["sculpt"])
    stage("shaped", lambda f: recorded("outcome=accepted") and difference(f.crop(REGION), original) > 4)
    shape = region(folder, "shaped")
    shortcut(editor, "z", True)
    stage("undone", lambda f: difference(f.crop(REGION), original) < 2)
    shortcut(editor, "shift+z", True)
    stage("redone", lambda f: difference(f.crop(REGION), shape) < 2)
    gesture(display, editor, [(916, 24)])
    stage("paint", lambda f: selected(f, 912) and difference(f.crop(REGION), shape) < 2)
    gesture(display, editor, GESTURES["paint"])
    stage("painted", lambda f: max(f.getpixel((1216, 596))) < 40)
    color = region(folder, "painted")
    shortcut(editor, "z", True)
    stage("clean", lambda f: difference(f.crop(REGION), shape) < 2)
    shortcut(editor, "shift+z", True)
    stage("again", lambda f: difference(f.crop(REGION), color) < 2)
    gesture(display, editor, [(852, 24)])
    stage("object", lambda f: selected(f, 844) and max(f.getpixel((1216, 596))) < 40)
    shortcut(editor, "shift+s", True)
    capture(display, editor, folder, "save-dialog", lambda f: max(f.getpixel((960, 500))) < 90)
    assert not recorded("Gizmo: Scale mode activated"), "Save As started a scale transform"
    destination = folder / "saved.pentimento"
    input_event("type", "--delay", "45", str(destination))
    input_event("key", "Return")
    capture(display, editor, folder, "saved", lambda _: destination.is_file())


def inspect(binary, folder):
    images = {stage: region(folder, stage) for stage in STAGES}
    for a, b in (("sculpt", "undone"), ("shaped", "redone"), ("paint", "clean"), ("painted", "again")):
        delta = difference(images[a], images[b])
        assert delta < 2, (folder, a, b, delta)
    assert difference(images["sculpt"], images["shaped"]) > 4
    assert difference(images["paint"], images["painted"]) > 30
    with Client(binary) as client:
        scene = client.send("open", path=str(folder / "saved.pentimento"))
        sphere, = [o for o in scene["objects"] if o["name"] == "Sphere"]
        assert sphere["sculpted"] and sphere["sculpt"]["triangles"] > 1088
        assert sphere["paint_size"] == [1024, 1024]
        assert sphere["layers"]["active"] == 0
        assert all(not obj["sculpted"] for obj in scene["objects"] if obj != sphere)
        key = sphere["id"]
        geometry = client.send("geometry", id=key)
        files = client.send("export_images", id=key, folder=str(folder))["files"]
        color, = [Path(p) for p in files if p.endswith("-color.png")]
        with Image.open(color) as texture:
            assert texture.size == (1024, 1024)
            black = texture.getchannel("B").histogram()[0]
            assert 1000 < black < 512 * 1024, black
        client.send("render", path=str(folder / "render.png"),
                    settings={"width": 320, "height": 180, "samples": 4, "seed": 142})
        client.send("edit", edits=[dict(op="layers", id=key,
                                        edits=[dict(op="rename", layer=0, name="Ink")])])
        assert client.send("undo") == scene
        edited = client.send("redo")
        client.send("save", path=str(folder / "continued.pentimento"))
    with Client(binary) as client:
        reopened = client.send("open", path=str(folder / "continued.pentimento"))
        assert reopened == edited
        painted, = [o for o in reopened["objects"] if o["id"] == key]
        assert painted["layers"]["stack"][0]["name"] == "Ink"
        assert client.send("geometry", id=key) == geometry
    return dict(triangles=sphere["sculpt"]["triangles"], black_texels=black)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", type=Path)
    parser.add_argument("--egui", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--scale", type=float, default=1.0, choices=(1, 1.25, 1.5, 2))
    args = parser.parse_args()
    display = Display(args.scale)
    private_display(display)
    folder = args.evidence.resolve()
    folder.mkdir(parents=True)
    with tempfile.TemporaryDirectory(prefix="pentimento-") as home:
        with native_editor(display, "egui", args.egui.resolve(), home, folder) as (editor, _):
            native(display, editor, folder)
    result = inspect(args.agent.resolve(), folder)
    print(result, flush=True)
    (folder / "result.json").write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
