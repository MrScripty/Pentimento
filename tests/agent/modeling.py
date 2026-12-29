"""Author indexed meshes and continue editing a sculpt without losing the original."""

from pathlib import Path
import sys
import tempfile

from workflow import Client, create_artwork


def modeling(binary, root):
    path = str(root / "panel.pentimento")
    model = str(root / "panel.glb")
    camera = dict(target=[1, 2, 3], distance=4, yaw=0.5, pitch=-0.25)
    mesh = dict(positions=[[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]],
                indices=[0, 1, 2, 2, 3, 0], uv0=[[0, 0], [1, 0], [1, 1], [0, 1]])
    colors = [[1, 0, 0, 1], [0, 1, 0, 1], [0, 0, 1, 1], [1, 1, 0, 1]]
    panel = dict(op="mesh", name="Panel", position=[0, 0, 0], mesh=mesh)
    paint = dict(op="vertex_colors", id="1", colors=colors)
    duplicate = dict(op="duplicate", id="1", name="Copy", position=[2, 0, 0])
    with Client(binary) as c:
        for invalid in [dict(mesh, indices=[0, 1, 99]), dict(mesh, uv0=[[0, 0]]),
                        dict(mesh, colors=colors[1:]), dict(mesh, indices=[])]:
            c.send("edit", edits=[dict(panel, mesh=invalid)], error="rejected_edit")
        assert not c.send("inspect")["objects"]
        scene = c.send("edit", edits=[panel, paint, dict(op="camera", camera=camera)])
        assert scene["camera"] == camera
        data = c.send("geometry", id="1")
        assert all(data[k] == v for k, v in mesh.items()) and data["colors"] == colors
        assert data["normals"] == [[0, 0, 1]] * 4
        c.send("edit", edits=[dict(paint, colors=[[1, 0, 0, 5]] * 4)], error="rejected_edit")
        c.send("edit", edits=[dict(op="transform", id="1", position=[0, 0, 1],
                                   rotation_xyzw=[0, 0, 0, 0], scale=[1, 1, 1])],
               error="rejected_edit")
        assert c.send("inspect") == scene
        c.send("edit", edits=[duplicate])
        assert c.send("undo") == scene
        branch = c.send("edit", edits=[duplicate])
        assert [o["id"] for o in branch["objects"]] == ["1", "3"]
        c.send("geometry", id="2", error="invalid_request")
        name = "Detailed surface " * 30
        ops = [dict(op="rename", id="3", name=name),
               dict(op="transform", id="3", position=[1, -2, 3],
                    rotation_xyzw=[0, 1, 0, 0], scale=[-1, 2, 3]),
               dict(op="visibility", id="3", visible=False),
               dict(paint, id="3", colors=None)]
        updated = c.send("edit", edits=ops)
        assert updated["objects"][1]["hidden"] and updated["objects"][1]["name"] == name
        assert c.send("geometry", id="3")["colors"] is None
        assert c.send("geometry", id="1") == data
        c.send("save", path=path)
        c.send("export", path=model)
    with Client(binary) as c:
        assert c.send("open", path=path) == updated
        assert c.send("geometry", id="1") == data
        assert c.send("edit", edits=[dict(op="delete", id="3")]) == scene
        assert c.send("undo") == updated
    with Client(binary) as c:
        imported = c.send("edit", edits=[dict(op="import", path=model)])
        assert len(imported["objects"]) == 1
        other = c.send("geometry", id=imported["objects"][0]["id"])
        assert sorted(other["colors"]) == sorted(colors)


def sculpt_copy(binary, root):
    path, scene, _ = create_artwork(binary, root)
    saved = str(root / "rigged.pentimento")
    with Client(binary) as c:
        assert c.send("open", path=path) == scene
        data = c.send("geometry", id="1")
        copy = dict(op="duplicate", id="1", name="Rigged", position=[2, 0, 0], triangles=True)
        c.send("edit", edits=[copy])
        assert c.send("geometry", id="2") == data
        joint = dict(op="animate", id="2", edit=dict(op="joint", name="Root",
                                                     position=[0, 0, 0], radius=1))
        result = c.send("edit", edits=[joint])
        assert result["objects"][0]["sculpted"] and not result["objects"][1]["sculpted"]
        assert result["objects"][1]["paint_size"] == [128, 128]
        assert c.send("geometry", id="1") == data
        c.send("save", path=saved)
    with Client(binary) as c:
        assert c.send("open", path=saved) == result
        assert c.send("geometry", id="2")["rig"]["bones"][0]["name"] == "Root"
        c.send("edit", edits=[dict(op="sculpt", id="1", center=[0, 0, 0.5],
                                   normal=[0, 0, 1], radius=0.4, strength=0.2)])
        assert c.send("geometry", id="2")["bind"] == data["positions"]
        c.send("export", path=str(root / "rigged.glb"))



def polygons(binary, root):
    project = str(root / "faceted.pentimento")
    cube = dict(op="add", kind="Cube", name="Plinth", position=[0, 0, 0])
    paint = dict(op="paint", id="1", uv=[0.5, 0.5], radius=14,
                 rgba=[0.2, 0.8, 0.45, 1], size=96)

    def operation(kind, indices, tool):
        return dict(op="model", id="1", element=kind, indices=indices, tool=tool)

    def topology():
        return c.send("polygons", id="1")

    with Client(binary) as c:
        info = c.send("describe")
        assert "model" in info["edits"] and "polygons" in info["commands"]
        assert "Extrude" in info["model_operations"] and "ShadeFlat" in info["model_actions"]
        plain = c.send("edit", edits=[cube, paint])
        mesh = topology()
        assert [len(mesh[k]) for k in ["positions", "edges", "faces"]] == [8, 12, 6]
        assert all(len(face["vertices"]) == 4 for face in mesh["faces"])
        top = max(range(6), key=lambda i: sum(mesh["positions"][v][1]
                                               for v in mesh["faces"][i]["vertices"]))
        inset = operation("Face", [top], dict(Inset=dict(width=0.1, depth=0.02, each=False)))
        bad = operation("Edge", [4294967295], "MarkHard")
        failure = c.send("edit", edits=[inset, bad], error="rejected_edit")
        assert failure["edit_index"] == 1 and c.send("inspect") == plain
        assert topology() == mesh
        c.send("edit", edits=[inset])
        smaller = topology()
        assert len(smaller["faces"]) == 10
        middle = max(range(10), key=lambda i: min(smaller["positions"][v][1]
                                                    for v in smaller["faces"][i]["vertices"]))
        raised = c.send("edit", edits=[
            operation("Face", [middle], dict(Extrude=dict(distance=0.24, along="Together")))])
        detailed = topology()
        assert raised["objects"][0]["modeled"]
        assert len(detailed["faces"]) == 14
        assert abs(max(v[1] for v in detailed["positions"]) - max(v[1] for v in mesh["positions"]) - 0.26) < 1e-5
        assert c.send("undo")["objects"][0]["modeled"] and topology() == smaller
        assert c.send("redo") == raised and topology() == detailed
        assert c.send("sample_paint", id="1", uv=[0.5, 0.5])["rgba"][1] > 0.7
        c.send("save", path=project)
        c.send("export", path=str(root / "faceted.glb"))
    with Client(binary) as c:
        assert c.send("open", path=project) == raised and topology() == detailed
        c.send("export", path=str(root / "faceted-reopened.glb"))
        assert (root / "faceted.glb").read_bytes() == (root / "faceted-reopened.glb").read_bytes()
        c.send("edit", edits=[operation("Face", None, "ShadeSmooth")])
        assert all(face["smooth"] for face in topology()["faces"])
        assert c.send("undo") == raised
        c.send("edit", edits=[operation("Vertex", [0], dict(Move=dict(offset=[0.01, 0, 0], soft=0)))])
        assert abs(topology()["positions"][0][0] - detailed["positions"][0][0] - 0.01) < 1e-6
        assert c.send("undo") == raised
        c.send("edit", edits=[operation("Edge", [0], dict(Bevel=dict(width=0.015, segments=2)))])
        assert len(topology()["faces"]) > 14
        c.send("save", path=project)


def concave_faces(binary, root):
    """Check actual corners, orientation and coverage across a project restart."""
    teeth = 1024
    width = 3 * teeth
    outline = [(0, 0), (width, 0), (width, 3)]
    for x in reversed(range(0, width, 3)):
        outline.extend([(x + 2, 3), (x + 2, 1), (x + 1, 1), (x + 1, 3)])
    outline.append((0, 3))
    count = len(outline)
    obj = root / "outline.obj"
    ply = root / "outline.ply"
    obj.write_text("".join(f"v {x} {y} 0\n" for x, y in outline)
                   + "f " + " ".join(str(i + 1) for i in range(count)) + "\n")
    ply.write_text(f"ply\nformat ascii 1.0\nelement vertex {count}\n"
                   "property float x\nproperty float y\nproperty float z\n"
                   "element face 1\nproperty list uint int vertex_indices\nend_header\n"
                   + "".join(f"{x} {y} 0\n" for x, y in outline)
                   + f"{count} " + " ".join(map(str, reversed(range(count)))) + "\n")
    project = str(root / "outlines.pentimento")
    with Client(binary) as client:
        initial = client.send("edit", edits=[dict(op="import_at_source", path=str(path)) for path in (obj, ply)])
        data = [client.send("geometry", id=obj["id"]) for obj in initial["objects"]]
        assert len(data) == 2
        for mesh, direction in zip(data, [1, -1]):
            vertices, indices = mesh["positions"], mesh["indices"]
            assert {tuple(vertex[:2]) for vertex in vertices} == set(outline)
            assert len(indices) == (count - 2) * 3
            area = 0
            for i in range(0, len(indices), 3):
                a, b, c = (vertices[j] for j in indices[i:i + 3])
                signed = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]))
                assert signed * direction > 0, (a, b, c)
                area += signed * direction
            assert area == 14 * teeth
        client.send("save", path=project)
    obj.unlink()
    ply.unlink()
    with Client(binary) as client:
        assert client.send("open", path=project) == initial
        for item, mesh in zip(initial["objects"], data):
            assert client.send("geometry", id=item["id"]) == mesh
        client.send("edit", edits=[dict(op="move", id="2", position=[0, 0, 1])])
        assert client.send("undo") == initial
        client.send("export", path=str(root / "outlines.glb"))


def capacity(binary, root):
    path = str(root / "crowd.pentimento")
    with Client(binary) as c:
        add = dict(op="add", kind="Cube", name="Seed", position=[0, 0, 0])
        edits = [add] + [dict(op="duplicate", id="1", name=f"Copy {i}", position=[i, 0, 0])
                         for i in range(1, 1025)]
        scene = c.send("edit", edits=edits)
        assert len(scene["objects"]) == 1025 and scene["objects"][-1]["id"] == "1025"
        c.send("save", path=path)
    with Client(binary) as c:
        assert c.send("open", path=path) == scene
        edited = c.send("edit", edits=[dict(op="move", id="1025", position=[1, 2, 3])])
        assert edited["objects"][-1]["position"] == [1, 2, 3]
        assert c.send("undo") == scene


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        for example in (modeling, polygons, sculpt_copy, concave_faces, capacity):
            example(sys.argv[1], root)
    print("Mesh, camera, branch identities, rigged sculpt copy, concave OBJ/PLY and 1,025 objects passed")
