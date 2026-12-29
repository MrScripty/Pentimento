"""Displacement in detached previews, saved projects, exported meshes and editable bakes."""
import json
import math
from pathlib import Path
import struct
import sys
import tempfile

from layers import layers
from sculpting import ADD, level, sculpt
from workflow import Client

PANEL = dict(op="mesh", name="Flag", position=[0, 0, 0], mesh=dict(
    positions=[[-1, -1, 0], [1, -1, 0], [1, 1, 0],
               [-1, -1, 0], [1, 1, 0], [-1, 1, 0]],
    uv0=[[0, 0], [1, 0], [1, 1], [0, 0], [1, 1], [0, 1]],
    uv1=[[0, 0], [0.4, 0], [0.4, 1], [0.6, 0], [1, 1], [0.6, 1]],
    colors=[[1, 0, 0, 1]] * 3 + [[0, 0, 1, 1]] * 3))
LIFT = layers(dict(op="fill", rgba=[1, 1, 1, 1], channels=dict(color=False, height=0.125)),
              size=[64, 64])
SHOW = dict(op="painted_height", id="1", settings=dict(view="Displaced", amount=2, finer=False))
BAKE = dict(op="bake_height", id="1", splits=1, keep_height=True)


def check_geometry(geometry, faces, expected_z=0.25):
    positions = geometry["positions"]
    assert len(geometry["indices"]) == faces * 3
    assert len(positions) == len(geometry["colors"]) == len(geometry["uv1"])
    assert all(math.isclose(z, expected_z, abs_tol=1e-5) for x, y, z in positions), positions[:6]
    colors = set()
    for (u, _), color in zip(geometry["uv1"], geometry["colors"], strict=True):
        assert color == ([1, 0, 0, 1] if u < 0.5 else [0, 0, 1, 1])
        colors.add(tuple(color))
    assert len(colors) == 2


def exported(binary, path, faces):
    data = path.read_bytes()
    size = struct.unpack_from("<I", data, 12)[0]
    doc = json.loads(data[20:20 + size])
    attrs = doc["meshes"][0]["primitives"][0]["attributes"]
    assert {"TEXCOORD_0", "TEXCOORD_1", "COLOR_0"} <= set(attrs), attrs
    bounds = doc["accessors"][attrs["POSITION"]]
    assert (bounds["min"][2], bounds["max"][2]) == (0.25, 0.25), bounds
    with Client(binary) as client:
        result = client.send("edit", edits=[dict(op="import", path=str(path))])
        geometry = client.send("geometry", id=result["objects"][0]["id"])
        # The standard import centers static meshes. Source placement must
        # retain the exact origin even if another part occupies this space.
        check_geometry(geometry, faces, expected_z=0)
        add = dict(op="import_at_source", path=str(path))
        imported = client.send("edit", edits=[add, add])
        assert client.last_response["changes"]["objects"] == dict(
            added=["2", "3"], updated=[], removed=[])
        assert imported["camera"] == result["camera"]
        assert len(imported["objects"]) == 3
        for part in imported["objects"][1:]:
            assert part["position"] == [0, 0, 0]
            check_geometry(client.send("geometry", id=part["id"]), faces)


def panel(binary, root):
    path = str(root / "relief.pentimento")
    moved = root / "moved.glb"
    baked = root / "baked.glb"
    settings = dict(width=112, height=96, eye=[2, 1, 3], target=[0, 0, 0],
                    samples=2, seed=7, transparent=True)
    with Client(binary) as client:
        client.send("edit", edits=[PANEL, LIFT])
        original = client.send("geometry", id="1")
        client.send("render", path=str(root / "rest.png"), settings=settings)
        client.send("edit", edits=[dict(SHOW, settings=dict(amount=11))], error="rejected_edit")
        displaced = client.send("edit", edits=[SHOW])
        assert displaced["objects"][0]["painted_height"] == SHOW["settings"]
        assert client.send("geometry", id="1") == original
        client.send("export", path=str(moved))
        base = str(root / "base.glb")
        for ids in ([], ["1", "1"], ["4"]):
            client.send("export_objects", path=base, ids=ids, error="invalid_request")
            assert not Path(base).exists()
        client.send("export_images", id="1", folder=".", error="invalid_request")
        client.send("edit", edits=[dict(op="duplicate", id="1", name="Second", position=[3, 0, 0]),
                                   dict(op="visibility", id="1", visible=False)])
        client.send("export_objects", path=base, ids=["1"], own_geometry=True)
        with Client(binary) as reader:
            one = reader.send("edit", edits=[dict(op="import_at_source", path=base)])
            assert len(one["objects"]) == 1 and one["objects"][0]["name"] == "Flag"
            check_geometry(reader.send("geometry", id="1"), 2, expected_z=0)
        assert client.send("undo") == displaced
        client.send("render", path=str(root / "moved.png"), settings=settings)
        assert (root / "rest.png").read_bytes() != (root / "moved.png").read_bytes()
        client.send("save", path=path)
    exported(binary, moved, 2)
    with Client(binary) as client:
        assert client.send("open", path=path) == displaced
        client.send("export", path=str(root / "moved-again.glb"))
        assert moved.read_bytes() == (root / "moved-again.glb").read_bytes()
        client.send("edit", edits=[dict(BAKE, splits=4294967295)], error="rejected_edit")
        assert client.send("geometry", id="1") == original and not client.unsaved
        after = client.send("edit", edits=[BAKE])
        assert after["objects"][0]["painted_height"]["view"] == "Hidden"
        assert client.send("sample_paint", id="1", uv=[0.5, 0.5])["height"] == 0.125
        check_geometry(client.send("geometry", id="1"), 8)
        client.send("edit", edits=[BAKE], error="rejected_edit")
        client.send("export", path=str(baked))
        assert client.send("undo") == displaced and client.send("geometry", id="1") == original
        assert client.send("redo") == after
        client.send("save", path=path)
    exported(binary, baked, 8)
    with Client(binary) as client:
        assert client.send("open", path=path) == after
        check_geometry(client.send("geometry", id="1"), 8)
        client.send("edit", edits=[layers(dict(op="clear"))])


def multilevel(binary):
    with Client(binary) as client:
        client.send("edit", edits=[ADD, sculpt(level("Add")), LIFT])
        fine = client.send("sculpt_surface", id="1")
        client.send("edit", edits=[dict(BAKE, keep_height=False)])
        baked = client.send("sculpt_surface", id="1")
        assert baked["info"]["levels"] == fine["info"]["levels"] + 1
        assert client.send("sample_paint", id="1", uv=[0.5, 0.5])["height"] == 0
        client.send("undo")
        assert client.send("sculpt_surface", id="1") == fine


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        panel(sys.argv[1], Path(temp))
        multilevel(sys.argv[1])
    print("Displaced render, shared color and UV seams, both bake modes and GLB reimport passed")
