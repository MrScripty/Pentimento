"""Edit two takes in a native egui session and verify them with the headless API."""
import argparse
from pathlib import Path
import tempfile
import time

from PIL import Image
from animation import sample
from desktop_roundtrip import (
    Display, capture, input_event, native_editor, private_display, request_close, shortcut,
)
from rendering import PROFILE
from workflow import Client


def expected(agent, project):
    """The same skin and curve edits from a headless client, without writing the project."""
    def edit(op, clip="Lift", **fields):
        return dict(op="animate", id="1", edit=dict(op=op, clip=clip, **fields))

    joint = dict(property="translation", bone=1)
    with Client(agent) as c:
        c.send("open", path=str(project))
        frame = c.send("edit", edits=[
            dict(op="animate", id="1", edit=dict(
                op="transfer_weights", source=1, destination=0, amount=0.5,
                region=dict(kind="sphere", center=[0, 0, 0], radius=1))),
            edit("key", seconds=0.5, target=joint, values=[0, 1.625, 0]),
            edit("copy_key", seconds=0.5, to_seconds=1.25, target=joint),
            edit("copy_clip", name="Take B"),
            edit("retime_clip", "Take B", duration=2.5),
        ])
        mesh = c.send("geometry", id="1")
        original, slow = mesh["rig"]["clips"]
        assert [t["times"] for t in original["tracks"]] == [[0, 0.5, 1, 1.25], [0.25, 1]]
        assert [t["times"] for t in slow["tracks"]] == [[0, 1, 2, 2.5], [0.5, 2]]
        return frame, mesh


def exercise(display, editor, window, project, folder):
    def stage(name, ready):
        capture(display, editor, folder, name, ready)

    def click(x, y):
        display.click(x, y, "1")
        input_event("mousemove", "680", "434")

    def replace(value):
        shortcut(editor, "a", True)
        input_event("type", "--delay", "65", value)
        input_event("key", "Return")

    def accent(f, x, y):
        r, g, b = f.getpixel((x, y))
        return g > r + 12 and r > b + 10

    def end_label(f):
        return f.crop((1840, 88, 1900, 106)).tobytes()

    def label(stage):
        with Image.open(folder / f"{stage}.png") as f:
            return end_label(f)

    old = project.read_bytes()
    stage("scene", lambda f: 90 < f.getpixel((960, 500))[0] < 190
          and f.getpixel((752, 545))[0] > 170)
    click(960, 500)
    stage("selected", lambda f: "Added entity" in (folder/"app.log").read_text(errors="replace"))
    shortcut(editor, "k", True)
    stage("animation", lambda f: min(f.getpixel((1768, 117))) > 180 and max(f.getpixel((1768, 67))) < 42)
    # Record a full second at 24 fps. The last frame includes the last key.
    # The saved cursor must stay at 0.5 for the editing operation that follows.
    click(1749, 474)
    stage("frames", lambda f: f.getpixel((1023, 397))[0] < 40
          and 54 < f.getpixel((1080, 504))[0] < 64)
    click(771, 462)
    stage("actors", lambda f: f.getpixel((1060, 359))[0] < 40
          and f.getpixel((1080, 504))[0] < 40 and 42 < f.getpixel((1190, 457))[0] < 49)
    click(819, 456)
    stage("playing", lambda f: 54 < f.getpixel((1190, 457))[0] < 64)
    click(1023, 359)
    input_event("type", "--delay", "12", str(folder / "native.png"))
    input_event("key", "Return")
    stage("rendered", lambda f: (folder / "native-000025.png").is_file()
          and min(f.getpixel((1768, 117))) > 180)
    assert not (folder / "native.png").exists()
    native = sorted(folder.glob("native-*.png"))
    reference = sorted(folder.glob("reference-*.png"))
    assert len(native) == len(reference) == 25
    for shot, expected_shot in zip(native, reference, strict=True):
        assert shot.read_bytes() == expected_shot.read_bytes(), shot
    # The two joints coincide inside the mesh. The guide must still be
    # visible and must disappear when the section is folded.
    def marker(f):
        return any(b - r > 80 and g - r > 36
                   for r, g, b in f.crop((943, 527, 977, 554)).getdata())

    def coverage(f):
        return f.crop((1636, 829, 1816, 845)).tobytes()

    click(1766, 543)
    stage("weights", lambda f: marker(f) and accent(f, 1655, 866))
    with Image.open(folder / "weights.png") as f:
        prior = coverage(f)
    click(1750, 866)
    stage("transferred", lambda f: marker(f) and coverage(f) != prior)
    shortcut(editor, "z", True)
    stage("original-weights", lambda f: coverage(f) == prior)
    shortcut(editor, "shift+z", True)
    stage("restored-weights", lambda f: coverage(f) != prior)
    click(1766, 543)
    stage("folded", lambda f: not marker(f))
    click(1816, 217)
    stage("joints", lambda f: accent(f, 1854, 247))
    click(1699, 272)
    stage("tip", lambda f: accent(f, 1637, 117))
    click(1788, 278)
    stage("editing", lambda f: max(f.getpixel((1814, 269))) < 40)
    replace("1.625")
    stage("value", lambda f: min(f.getpixel((1814, 269))) > 48)
    click(1717, 330)
    stage("keyed", lambda f: accent(f, 1766, 117))
    click(1667, 395)
    stage("timing", lambda f: 54 <= f.getpixel((1840, 456))[0] < 64)
    click(1763, 486)
    stage("copied", lambda f: accent(f, 1742, 117))
    click(1667, 530)
    stage("settings", lambda f: max(f.getpixel((1884, 644))) < 40)
    click(1734, 644)
    time.sleep(0.4)
    replace("Take B")
    stage("named", lambda f: f.getpixel((1875, 675))[0] > 53)
    click(1836, 674)
    stage("second", lambda f: 41 <= f.getpixel((1875, 675))[0] < 49)
    click(1790, 581)
    stage("length", lambda f: max(f.getpixel((1836, 582))) < 40)
    replace("2.5")
    stage("requested", lambda f: f.getpixel((1661, 613))[0] > 53)
    first = label("second")
    click(1772, 613)
    stage("stretched", lambda f: end_label(f) != first and f.getpixel((1661, 613))[0] < 49)
    second = label("stretched")
    shortcut(editor, "z", True)
    stage("undo", lambda f: end_label(f) == first)
    shortcut(editor, "shift+z", True)
    stage("redo", lambda f: end_label(f) == second)
    shortcut(editor, "s", True)
    stage("saved", lambda _: project.read_bytes() != old)
    request_close(window)
    assert editor.wait(timeout=30) == 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", type=Path)
    parser.add_argument("--egui", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    display = Display(1)
    private_display(display)
    folder = args.evidence.resolve()
    folder.mkdir(parents=True)
    agent = args.agent.resolve()
    sample(agent, folder, reimport=False)
    project = folder / "animated.pentimento"
    with Client(agent) as c:
        c.send("open", path=str(project))
        take = dict(name="Slide", tracks=[
            dict(target=dict(property="translation", bone=0),
                 times=[0, 1], values=[0, 0, 0, 0, 0.75, 0])])
        c.send("edit", edits=[
            dict(op="add", kind="Cube", name="Friend", position=[1.3, 0, 0]),
            dict(op="rig", id="2", rig=dict(bones=[dict(name="Friend")], clips=[take])),
            dict(op="pose", id="2", cursor=dict(clip="Slide", seconds=0.25)),
            dict(op="render_profile", settings=PROFILE),
        ])
        c.send("save", path=str(project))
        targets = [dict(id="1", clip="Lift"), dict(id="2", clip="Slide")]
        c.send("render_animation", path=str(folder / "reference.png"),
               targets=targets, range=dict(fps=24, frames=25))
        c.send("render_animation", path=str(folder / "held.png"),
               targets=targets[:1], range=dict(fps=24, frames=1))
        assert (folder / "reference-000001.png").read_bytes() != (folder / "held-000001.png").read_bytes()
    scene, mesh = expected(agent, project)
    with tempfile.TemporaryDirectory(prefix="pentimento-") as home:
        with native_editor(display, "egui", args.egui.resolve(), home, folder, project) as (editor, window):
            exercise(display, editor, window, project, folder)
    with Client(agent) as c:
        assert c.send("open", path=str(project)) == scene
        assert c.send("geometry", id="1") == mesh
        c.send("export", path=str(folder / "two takes.glb"))
    with Client(agent) as c:
        imported = c.send("edit", edits=[dict(op="import", path=str(folder / "two takes.glb"))])
        obj, = [o for o in imported["objects"] if "Lift" in o["clips"]]
        assert any(o["clips"] == ["Slide"] for o in imported["objects"])
        imported = c.send("geometry", id=obj["id"])["rig"]
        for field in ("clips", "weights", "joints"):
            assert imported[field] == mesh["rig"][field], field
    print("25 frames with two actors, edited skin weights, both takes, every channel and the displayed mesh verified after egui save and GLB exchange")


if __name__ == "__main__":
    main()
