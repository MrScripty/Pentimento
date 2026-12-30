"""Run from the repo root against a built web app and native agent."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from zipfile import ZipFile

from PIL import Image, ImageChops

from canvas import artwork, panel
from layers import layers, stroke
from workflow import Client, create_artwork
from animation import sample
from rendering import compose
from portable import SIZE, color_size, textured_tile


def round_trip(binary, root):
    source, scene, settings = create_artwork(binary, root)
    returned = str(root / "returned.pentimento")
    subprocess.run(
        ["node", "tests/browser/workflow.mjs"],
        env=dict(os.environ, INPUT_PROJECT=source, OUTPUT_PROJECT=returned, TEST_DEPTH="1", TEST_EFFECTS="1"),
        check=True,
    )
    with Client(binary) as client:
        assert client.send("open", path=returned) == scene
        client.send("render", path=str(root / "returned.png"), settings=settings)
        assert (root / "returned.png").read_bytes() == (root / "before.png").read_bytes()
        changed = client.send("edit", edits=[dict(op="move", id="1", position=[1, 0, 0])])
        assert changed["objects"][0]["position"] == [1, 0, 0]
        client.send("save", path=str(root / "continued.pentimento"))


def selected_files_round_trip(binary, root):
    """Choose a model alongside external assets and remove them before reopening."""
    root.mkdir()
    returned = root / "tile.pentimento"
    model = root / "browser.glb"
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp).resolve()
        obj = textured_tile(folder)
        files = [folder / "finish.mtl", obj, folder / "bands.png"]
        subprocess.run(
            ["node", "tests/browser/workflow.mjs"],
            env=dict(os.environ, COMPANIONS=json.dumps(list(map(str, files))),
                     OUTPUT_MODEL=str(model), OUTPUT_PROJECT=str(returned)),
            check=True,
        )
    assert not obj.exists()
    assert color_size(model, "Tile") == SIZE
    with Client(binary) as client:
        scene = client.send("open", path=str(returned))
        tile, = [o for o in scene["objects"] if o["name"] == "Tile"]
        pin, = [o for o in scene["objects"] if o["name"] == "Pin"]
        assert [20, 3, 2] in client.send("geometry", id=pin["id"])["positions"]
        changed = client.send("edit", edits=[dict(op="rename", id=tile["id"], name="Enamel")])
        assert client.send("undo") == scene
        assert client.send("redo") == changed
        client.send("export", path=str(root / "native.glb"))
    assert color_size(root / "native.glb", "Enamel") == SIZE


def assert_same_picture(first, second):
    """Allow for rounding: exp, sin and the like differ in their last bit between platforms."""
    with Image.open(first) as a, Image.open(second) as b:
        assert (a.size, a.mode) == (b.size, b.mode)
        steps = ImageChops.difference(a, b).tobytes()
    changed = len(steps) - steps.count(0)
    print("Values that differ from the native picture:", changed, "of", len(steps), flush=True)
    assert max(steps) <= 1 and changed * 1000 <= len(steps), (max(steps), changed)


def render_round_trip(binary, root):
    root.mkdir()
    source, scene = compose(binary, root)
    returned = str(root / "returned.pentimento")
    image = root / "web.png"
    subprocess.run(
        ["node", "tests/browser/workflow.mjs"],
        env=dict(os.environ, INPUT_PROJECT=source, OUTPUT_PROJECT=returned, OUTPUT_RENDER=str(image)),
        check=True,
    )
    with Client(binary) as client:
        assert client.send("open", path=returned) == scene
    assert_same_picture(image, root / "camera.png")


def animated_round_trip(binary, root):
    root.mkdir()
    sample(binary, root, reimport=False)
    source = str(root / "animated.pentimento")
    returned = str(root / "returned.pentimento")
    subprocess.run(
        ["node", "tests/browser/workflow.mjs"],
        env=dict(os.environ, INPUT_PROJECT=source, OUTPUT_PROJECT=returned, ANIMATION_PROJECT="1"),
        check=True,
    )
    with Client(binary) as client:
        client.send("open", path=source)
        at = dict(clip="Lift", seconds=0.25)
        expected = client.send("edit", edits=[dict(op="pose", id="1", cursor=at)])
        geometry = client.send("geometry", id="1")
    with Client(binary) as client:
        assert client.send("open", path=returned) == expected
        assert client.send("geometry", id="1") == geometry
        client.send("edit", edits=[dict(op="pose", id="1", cursor=dict(clip="Lift", seconds=1))])
        assert client.send("geometry", id="1")["positions"] != geometry["positions"]


def paint_round_trip(binary, root):
    """Check both download paths and source layers against the native exporter."""
    edits = artwork()
    texture = layers(stroke([[0.2, 0.35], [0.8, 0.65]], [1, 0.25, 0.1, 1],
                            metallic=0.3, roughness=0.1, height=0.012), size=[64, 64])
    for kind, key, source_edits in [("png", "3", edits), ("zip", "1", [edits[0], panel(0), texture])]:
        folder = root / kind
        folder.mkdir(parents=True)
        source = str(folder / "paint.pentimento")
        target = str(folder / "browser.pentimento")
        images = folder / ("paint." + kind)
        with Client(binary) as client:
            scene = client.send("edit", edits=source_edits)
            files = client.send("export_images", id=key, folder=str(folder))["files"]
            native = {Path(name).name: Path(name).read_bytes() for name in files}
            client.send("save", path=source)
        subprocess.run(["node", "tests/browser/workflow.mjs"], check=True,
                       env=dict(os.environ, INPUT_PROJECT=source, OUTPUT_PROJECT=target, PAINT_IMAGES=str(images)))
        if kind == "png":
            assert [images.read_bytes()] == list(native.values())
        else:
            with ZipFile(images) as archive:
                assert len(native) == 5 and archive.testzip() is None
                assert {name: archive.read(name) for name in archive.namelist()} == native
        with Client(binary) as client:
            # Browser writes must compress repetitive planes as native v5 files do.
            assert Path(target).stat().st_size < 64 * 1024
            opened = client.send("open", path=target)
            expected = next(o for o in scene["objects"] if o["id"] == key)
            item = next(o for o in opened["objects"] if o["id"] == key)
            assert item["layers"] == expected["layers"]
            if kind == "png":
                assert item["canvas"]["stack"] == expected["canvas"]["stack"]
                assert client.send("sample_canvas", id=key, uv=[0.5, 0.5])["rgba"] == [1, 0, 0, 1]
            else:
                assert client.send("sample_paint", id=key, uv=[0.5, 0.5])["height"] == 0.012
        print("Matched native paint and browser", kind, flush=True)


def creative_round_trip(binary, root):
    """Exercise the browser's own sculpt, remeshing and paint tools."""
    root.mkdir()
    returned = str(root / "sculpt.pentimento")
    subprocess.run(
        ["node", "tests/browser/workflow.mjs"],
        env=dict(os.environ, CREATIVE_PROJECT="1", OUTPUT_PROJECT=returned),
        check=True,
    )
    edited = str(root / "continued.pentimento")
    settings = dict(width=96, height=96, samples=4, seed=42)
    with Client(binary) as client:
        scene = client.send("open", path=returned)
        cube = next(o for o in scene["objects"] if o["name"] == "Cube")
        assert cube["sculpted"] and cube["paint_size"] == [1024, 1024]
        key = cube["id"]
        mesh = client.send("geometry", id=key)
        assert len(mesh["positions"]) > 100 and mesh["uv0"]
        client.send("render", path=str(root / "before.png"), settings=settings)
        updated = client.send("edit", edits=[dict(op="rename", id=key, name="Gold")])
        client.send("save", path=edited)
    with Client(binary) as client:
        assert client.send("open", path=edited) == updated
        assert client.send("geometry", id=key) == mesh
        client.send("render", path=str(root / "after.png"), settings=settings)
        assert (root / "before.png").read_bytes() == (root / "after.png").read_bytes()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        round_trip(sys.argv[1], Path(folder).resolve())
        if not os.environ.get("PENTIMENTO_ELECTRON_BIN"):
            subprocess.run(["node", "tests/browser/workflow.mjs"],
                           env=dict(os.environ, TEST_STORAGE="1"), check=True)
        selected_files_round_trip(sys.argv[1], Path(folder).resolve() / "companions")
        render_round_trip(sys.argv[1], Path(folder).resolve() / "render")
        animated_round_trip(sys.argv[1], Path(folder).resolve() / "animation")
        paint_round_trip(sys.argv[1], Path(folder).resolve() / "images")
        creative_round_trip(sys.argv[1], Path(folder).resolve() / "creative")
    print("Native to browser to native artwork and render checks passed")
