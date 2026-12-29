"""Create UV charts without losing topology, animated attributes or shared textures."""
from pathlib import Path
import sys
import tempfile

from layers import layers
from sculpting import sculpt, level
from workflow import Client

CORNERS = [[-1, -1, -1], [1, -1, -1], [0, 1, -1], [0, 0, 1]]
MESH = dict(op="mesh", name="Stone", position=[0, 0, 0],
            mesh=dict(positions=CORNERS, indices=[0, 2, 1, 0, 1, 3, 1, 2, 3, 2, 0, 3]))
LAYOUT = dict(op="prepare_paint", id="1", size=[96, 128])
BLUE = [0.1, 0.3, 1, 1]
FILL = dict(op="fill", rgba=BLUE, region=dict(kind="object"))
RAY = dict(origin=[-0.2, -0.25, 4], direction=[0, 0, -1])


def hit(client):
    return client.send("raycast", id="1", rays=[RAY])["hits"][0]


def check(client):
    uv = hit(client)["paint_uv"]
    assert uv and client.send("sample_paint", id="1", uv=uv)["rgba"] == BLUE


def rigged(binary, root):
    project = str(root / "seams.pentimento")
    colors = [[1, 0, 0, 1], [0, 1, 0, 1], [0, 0, 1, 1], [1, 1, 1, 1]]
    mesh = dict(MESH, mesh=dict(MESH["mesh"], colors=colors))
    rig = dict(
        bones=[dict(name="base"), dict(name="crown", parent=0)],
        joints=[[0, 0, 0, 0], [1, 0, 0, 0]] * 4,
        weights=[v for i in range(4) for v in ([i / 4, 0, 0, 0], [1 - i / 4, 0, 0, 0])],
        shapes=[dict(name="Roll", deltas=[[0.1 * i, 0, 0] for i in range(4)])],
        clips=[dict(name="Arc", tracks=[
            dict(target=dict(property="translation", bone=1), times=[0, 1], values=[0, 0, 0, 0, 1, 0]),
            dict(target=dict(property="weights"), times=[0, 1], values=[0, 1]),
        ])])
    pose = dict(op="pose", id="1", cursor=dict(clip="Arc", seconds=0.5))
    with Client(binary) as c:
        base = c.send("edit", edits=[mesh, dict(op="rig", id="1", rig=rig)])
        assert not base["objects"][0]["has_uv0"] and hit(c)["uv0"] is None
        c.send("edit", edits=[dict(LAYOUT, size=[0, 256])], error="rejected_edit")
        before = c.send("geometry", id="1")
        c.send("edit", edits=[LAYOUT, layers(FILL)])
        mapped = c.send("geometry", id="1")
        n = len(mapped["positions"])
        assert n > 4 and len(mapped["uv0"]) == n
        assert len(mapped["rig"]["weights"]) == n * 2
        check(c)
        assert c.send("undo") == base and c.send("geometry", id="1") == before
        c.send("redo")
        posed = c.send("edit", edits=[pose])
        view = c.send("geometry", id="1")
        assert view["positions"] != mapped["positions"]
        for v, (original, moved, color) in enumerate(zip(view["bind"], view["positions"],
                                                        view["colors"], strict=True)):
            i = CORNERS.index(original)
            assert color == colors[i]
            assert view["rig"]["weights"][v * 2:v * 2 + 2] == rig["weights"][i * 2:i * 2 + 2]
            assert abs(moved[0] - original[0] - i * 0.05) < 1e-6
            assert abs(moved[1] - original[1] - (1 - i / 4) * 0.5) < 1e-6
        c.send("save", path=project)
    with Client(binary) as c:
        assert c.send("open", path=project) == posed
        assert c.send("geometry", id="1") == view
        c.send("edit", edits=[dict(pose, cursor=None)])
        check(c)
        c.send("export", path=str(root / "art.glb"))


def shared(binary, root):
    from portable import color_size, textured_tile

    project = str(root / "shared.pentimento")
    model = textured_tile(root)
    mesh = model.read_text().split("f 1/")[0]
    # Stack two triangles on the same island. Both objects sample one image.
    faces = "f 1/1 2/2 3/3\nf 1/1 3/2 4/3\n"
    model.write_text(mesh + faces + "o Other\nusemtl enamel\n" + faces)
    at_source = dict(op="import_at_source", path=str(model))
    output = root / "shared.glb"
    with Client(binary) as client:
        initial = client.send("edit", edits=[at_source])
        assert len(initial["objects"]) == 2
        prior = client.send("geometry", id="2")
        result = client.send("edit", edits=[LAYOUT, at_source, dict(op="rename", id="3", name="Twin"),
                                           dict(op="rename", id="4", name="Other twin")])
        assert client.last_response["changes"]["objects"] == dict(
            added=["3", "4"], updated=["1"], removed=[])
        assert result["objects"][1] == initial["objects"][1]
        assert prior == client.send("geometry", id="2") == client.send("geometry", id="4")
        assert client.send("geometry", id="1")["uv0"] != prior["uv0"]
        client.send("export", path=str(output))
        assert color_size(output, "Tile") == tuple(LAYOUT["size"])
        assert color_size(output, "Other") == (8192, 2)
        client.send("save", path=project)
        assert client.send("undo") == initial
        assert client.send("redo") == result
    for path in [model, root / "finish.mtl", root / "bands.png"]:
        path.unlink()
    with Client(binary) as client:
        assert client.send("open", path=project) == result
        client.send("export", path=str(root / "shared-again.glb"))
        assert output.read_bytes() == (root / "shared-again.glb").read_bytes()


def editable(binary, root):
    from height import PANEL
    from portable import color_size

    model = dict(op="model", id="1", element="Face", tool="ShadeFlat")
    copy = dict(op="editable_copy", id="1", position=[3, 0, 0], name="Working", size=[80, 64])
    path = str(root / "color-copy.pentimento")
    with Client(binary) as c:
        base = c.send("edit", edits=[PANEL])
        info = base["objects"][0]
        assert info["has_uv1"] and info["has_vertex_colors"]
        geometry = c.send("geometry", id="1")
        for operation in (model, sculpt(level("Add")), dict(copy, size=[0, 64])):
            c.send("edit", edits=[operation], error="rejected_edit")
        copied = c.send("edit", edits=[copy])
        assert not copied["objects"][1]["has_uv1"] and not copied["objects"][1]["has_vertex_colors"]
        assert c.send("geometry", id="1") == geometry
        assert c.send("geometry", id="2")["colors"] is None
        for uv0, expected in [([0.75, 0.25], [1, 0, 0, 1]), ([0.25, 0.75], [0, 0, 1, 1])]:
            value = c.send("sample_texture", id="2", slot="base_color", uv0=uv0)["rgba"]
            assert value == expected, value
        assert c.send("undo") == base and c.send("redo") == copied
        art = root / "working.glb"
        c.send("export_objects", path=str(art), ids=["2"])
        assert color_size(art, "Working") == (80, 64)
        c.send("save", path=path)
    with Client(binary) as c:
        assert c.send("open", path=path) == copied
        c.send("edit", edits=[sculpt(level("Add"), id="2")])
        assert c.send("undo") == copied
        c.send("edit", edits=[dict(model, id="2", tool="ShadeSmooth")])
        assert c.send("geometry", id="1") == geometry
    with Client(binary) as c:
        mesh = dict(MESH, mesh=dict(MESH["mesh"], colors=[[0.5, 0.25, 1, 0.3]] * 4))
        colored = c.send("edit", edits=[mesh, copy])
        assert not colored["objects"][0]["has_uv0"] and colored["objects"][1]["has_uv0"]
        c.send("edit", edits=[dict(layers(FILL, size=copy["size"]), id="2")])


def topology(binary):
    with Client(binary) as c:
        c.send("edit", edits=[MESH, layers(FILL, size=LAYOUT["size"])])
        check(c)
    for operation in (sculpt(level("Add")), dict(op="model", id="1", element="Face", tool="ShadeFlat")):
        with Client(binary) as c:
            initial = c.send("edit", edits=[MESH, operation])
            assert not initial["objects"][0]["has_uv0"]
            c.send("edit", edits=[layers(FILL, size=LAYOUT["size"])])
            check(c)
    with Client(binary) as c:
        c.send("edit", edits=[MESH, dict(op="model", id="1", element="Face", tool="ShadeFlat")])
        original = c.send("polygons", id="1")
        c.send("edit", edits=[LAYOUT, layers(FILL)])
        mapped = c.send("polygons", id="1")
        assert [f["vertices"] for f in original["faces"]] == [f["vertices"] for f in mapped["faces"]]
        assert all(len(f["uvs"]) == 3 for f in mapped["faces"])
        check(c)
        c.send("edit", edits=[dict(op="bake_height", id="1")], error="rejected_edit")
        c.send("edit", edits=[layers(dict(FILL, channels=dict(height=0.015))),
                              dict(op="bake_height", id="1", splits=1)])
        assert len(c.send("polygons", id="1")["faces"]) == 12
        c.send("undo")
        assert c.send("polygons", id="1") == mapped
    with Client(binary) as c:
        c.send("edit", edits=[MESH, sculpt(level("Add"))])
        original = c.send("sculpt_surface", id="1")
        c.send("edit", edits=[LAYOUT, layers(FILL)])
        mapped = c.send("sculpt_surface", id="1")
        assert mapped["info"]["levels"] == 2 and mapped["positions"] == original["positions"]
        assert len(mapped["uvs"]) == len(mapped["triangles"])
        c.send("edit", edits=[sculpt(level({"Go": 0}))])
        check(c)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        rigged(sys.argv[1], Path(temp))
        topology(sys.argv[1])
        shared(sys.argv[1], Path(temp))
        editable(sys.argv[1], Path(temp))
    print("Automatic UVs, split vertices, skin weights, shape keys and editable topology passed")
