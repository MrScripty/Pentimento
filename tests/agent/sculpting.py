"""Headless sculpting and painted topology changes across restarts."""
from pathlib import Path
import sys
import tempfile

from layers import graph, layers, stroke
from workflow import Client


ADD = dict(op="add", kind="Sphere", position=[0, 0, 0], name="Bud")


def sculpt(*actions, id="1"):
    return dict(op="sculpt_tools", id=id, edits=actions)


def brush(tool, positions, **kwargs):
    samples = [dict(position=p, normal=[0, 0, 1], pressure=0.9, timestamp_ms=i * 12)
               for i, p in enumerate(positions)]
    settings = dict(deformation_type=tool, radius=0.29, strength=0.8)
    return dict(op="stroke", stroke=dict(brush=settings, samples=samples, **kwargs))


def level(change):
    return dict(op="level", change=change)


def cover(operation):
    return dict(op="mask", operation=operation)


def protected(binary, root):
    project = str(root / "detail.pentimento")
    with Client(binary) as c:
        info = c.send("describe")
        assert "sculpt_tools" in info["edits"] and "sculpt_surface" in info["commands"]
        assert "quadrangulate" in info["sculpt_actions"]
        assert {b["deformation_type"] for b in info["sculpt_brushes"]} >= {
            "Inflate", "Mask", "Clay", "Grab", "Smooth"}
        c.send("edit", edits=[ADD, sculpt(cover("Clear"))])
        original = c.send("sculpt_surface", id="1")
        positions = original["positions"]
        assert len(positions) == len(original["mask"]) and not any(original["mask"])
        assert len(original["triangles"]) == len(original["uvs"]) == original["info"]["triangles"]
        assert all(len(f) in (3, 4) for f in original["faces"])
        c.send("edit", edits=[sculpt(cover("Fill"), dict(op="filter", filter="Inflate", amount=1))])
        blocked = c.send("sculpt_surface", id="1")
        assert blocked["positions"] == positions and min(blocked["mask"]) == 1
        stroke = brush("Mask", [[0.15, 0, 0.47], [0.21, 0, 0.45]], symmetry=[True, False, False])
        scene = c.send("edit", edits=[sculpt(cover("Clear"), stroke)])
        masked = c.send("sculpt_surface", id="1")
        assert masked["info"]["masked"] and min(masked["mask"]) == 0 < max(masked["mask"])
        assert scene["objects"][0]["sculpt"] == masked["info"]
        lift = brush("Clay", [[-0.1, 0, 0.49], [0.14, 0, 0.48]])
        fine = c.send("edit", edits=[sculpt(cover("Clear"), level("Add"), lift)])
        data = c.send("sculpt_surface", id="1")
        assert data["info"]["level"] == 1 and data["info"]["levels"] == 2
        assert data["info"]["triangles"] == 4 * original["info"]["triangles"]
        assert c.send("undo") == scene
        assert c.send("sculpt_surface", id="1") == masked
        assert c.send("redo") == fine
        c.send("edit", edits=[sculpt(cover("Fill"), dict(op="remesh", faces=350))],
               error="rejected_edit")
        assert c.send("sculpt_surface", id="1") == data
        c.send("save", path=project)
    with Client(binary) as c:
        assert c.send("open", path=project) == fine
        assert c.send("sculpt_surface", id="1") == data
        c.send("edit", edits=[sculpt(level({"Go": 0}), dict(op="filter", filter="Inflate", amount=0.5),
                                       level({"Go": 1}))])
        assert c.send("sculpt_surface", id="1")["positions"] != data["positions"]
        c.send("save", path=project)
        c.send("export", path=str(root / "fine.glb"))



def rebuilt(binary, root):
    project = str(root / "rebuilt.pentimento")
    finish = graph("ClearCoatSurface", [0.25, 0.3, 0.85])
    base = layers(stroke([[0.05, 0.5], [0.95, 0.5]], [1, 0.1, 0.01, 1], height=0.01),
                  dict(op="create", name="Glaze", live=dict(graph=finish)),
                  dict(op="add_mask", layer=1), dict(op="target", layer=1, target="Mask"),
                  stroke([[0.5, 0.5]], [0, 0, 0, 1]), size=[128, 128])
    copy = dict(op="duplicate", id="1", name="Reference", position=[2, 0, 0])
    with Client(binary) as c:
        original = c.send("edit", edits=[ADD, base, copy])
        center = c.send("sample_paint", id="2", uv=[0.5, 0.5])
        assert center["height"] == 0.01 and center["mask"] == 0
        # The original and its twin must retain separate paint ownership.
        for action in (dict(op="reduce", keep=0.65, quads=True),
                       dict(op="symmetrize", axis=0, positive=True),
                       dict(op="remesh", faces=600),
                       dict(op="quadrangulate", settings=dict(faces=200), guides=[
                           dict(points=[[0, 0, 0.5], [0.2, 0, 0.46]], radius=2.5, strength=1)])):
            scene = c.send("edit", edits=[sculpt(action)])
            data = c.send("sculpt_surface", id="1")
            assert len(data["uvs"]) == len(data["triangles"]) > 0
            if action["op"] == "quadrangulate":
                assert data["info"]["quadrangles"] > 0 and any(len(f) == 4 for f in data["faces"])
            assert scene["objects"][0]["layers"] == original["objects"][0]["layers"]
            assert scene["objects"][1] == original["objects"][1]
            assert c.send("sample_paint", id="2", uv=[0.5, 0.5]) == center
            assert c.send("undo") == original
        assert c.send("redo") == scene
        c.send("save", path=project)
        c.send("export", path=str(root / "rebuilt.glb"))
    with Client(binary) as c:
        assert c.send("open", path=project) == scene
        assert c.send("sculpt_surface", id="1") == data
        assert c.send("sample_paint", id="2", uv=[0.5, 0.5]) == center
        c.send("export", path=str(root / "reopened.glb"))
        assert (root / "rebuilt.glb").read_bytes() == (root / "reopened.glb").read_bytes()
        changed = c.send("edit", edits=[layers(dict(op="select", layer=0),
                                          stroke([[0.8, 0.4]], [1, 0.2, 0.5, 1]))])
        assert changed["objects"][0]["layers"]["active"] == 0
        assert c.send("undo") == scene


def reduced(binary):
    """Fewer faces use the same texels, so paint and patterns stay where they are."""
    def covered(data):
        return sum(abs((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])) / 2
                   for a, b, c in data["uvs"])

    with Client(binary) as c:
        paint = layers(stroke([[0.2, 0.5], [0.8, 0.5]], [1, 0.1, 0.01, 1]), size=[128, 128])
        before = c.send("edit", edits=[ADD, paint, sculpt(cover("Clear"))])
        original = c.send("sculpt_surface", id="1")
        spots = [[0.3, 0.5], [0.6, 0.5], [0.5, 0.8]]
        colors = [c.send("sample_paint", id="1", uv=uv) for uv in spots]
        for quads in (False, True):
            scene = c.send("edit", edits=[sculpt(dict(op="reduce", keep=0.6, quads=quads))])
            data = c.send("sculpt_surface", id="1")
            assert data["info"]["triangles"] < 0.8 * original["info"]["triangles"]
            assert abs(covered(data) / covered(original) - 1) < 0.02, "another texture layout"
            assert [c.send("sample_paint", id="1", uv=uv) for uv in spots] == colors
            assert scene["objects"][0]["layers"] == before["objects"][0]["layers"]
            c.send("undo")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        protected(sys.argv[1], Path(temp).resolve())
        rebuilt(sys.argv[1], Path(temp).resolve())
    reduced(sys.argv[1])
    print("Sculpting protection, levels, brush edits and reopening passed")
