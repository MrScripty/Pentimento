"""Layer authoring, live recipes and exact material reconstruction after a restart."""
import json
from pathlib import Path
import struct
import sys
import tempfile

from workflow import Client


def graph(kind, color):
    return dict(nodes=[dict(id=1, kind="Material"), dict(id=2, kind=kind,
                values=dict(amount=0.8, color=color, roughness=0.3))],
                links=[dict(output="surface", input="surface", **{"from": 2, "to": 1})])


def layers(*changes, **args):
    return dict(op="layers", id="1", edits=changes, **args)


def stroke(uv, color, **args):
    return dict(op="stroke", stroke=dict(samples=[dict(uv=p) for p in uv],
                                         radius=9, rgba=color, **args))


def metadata(project):
    data = project.read_bytes()
    version = struct.unpack_from("<I", data, 8)[0]
    length = struct.unpack_from("<Q", data, 24)[0]
    doc = json.loads(data[-length:])
    assert version == doc["version"]
    return doc


def image_set(client, root):
    files = client.send("export_images", id="1", folder=str(root))["files"]
    images = {Path(p).stem: Path(p).read_bytes() for p in files}
    assert set(images) == {"pottery-" + channel for channel in (
        "color", "metalness", "roughness", "normal", "height")}, sorted(images)
    for name, data in images.items():
        assert data.startswith(b"\x89PNG")
        assert struct.unpack_from(">II", data, 16) == (128, 128)
        assert data[24] == (16 if name.endswith(("height", "normal")) else 8)
    assert b"middle gray" in images["pottery-height"]
    # The list must include every conflict, even when some are approved.
    Path(files[1]).write_bytes(b"Keep this texture")
    failure = client.send("export_images", id="1", folder=str(root),
                          replace=files[:1], error="file_error")
    assert set(failure["conflicts"]) == set(files)
    assert failure["recovery"] == "review_destinations"
    assert Path(files[1]).read_bytes() == b"Keep this texture"
    assert client.send("export_images", id="1", folder=str(root), replace=files)["files"] == files
    assert {Path(p).stem: Path(p).read_bytes() for p in files} == images
    # Changing the color encoding must leave the four numeric maps untouched.
    with tempfile.TemporaryDirectory() as folder:
        linear = client.send("export_images", id="1", folder=folder, output_space="acescg")["files"]
        assert len(linear) == len(files)
        assert Path(linear[0]).name == "pottery-color.exr"
        assert Path(linear[0]).read_bytes().startswith(b"\x76\x2f\x31\x01")
        for path in map(Path, linear[1:]):
            assert path.suffix == ".png" and path.read_bytes() == images[path.stem]
    return images


def art(binary, root):
    project = root / "layers.pentimento"
    blue = graph("ClearCoatSurface", [0.1, 0.2, 0.9])
    red = graph("ClearCoatSurface", [1, 0.1, 0.01])
    base = stroke([[0.2, 0.5], [0.8, 0.5]], [1, 0.25, 0.1, 1],
                  metallic=0.3, roughness=0.1, height=0.012)
    mask = stroke([[0.5, 0.5]], [0, 0, 0, 1])
    edits = [
        dict(op="add", kind="Sphere", name="Pottery", position=[0, 0, 0]),
        layers(base, dict(op="create", name="Glaze", live=dict(graph=blue)),
               dict(op="add_mask", layer=1), dict(op="target", layer=1, target="Mask"),
               mask, size=[128, 128]),
    ]
    settings = dict(width=72, height=64, samples=2, seed=91,
                    eye=[0, 0, 2], target=[0, 0, 0], bounces=1)

    def render(name):
        path = root / (name + ".png")
        client.send("render", path=str(path), settings=settings)
        return path.read_bytes()

    def sample(u):
        return client.send("sample_paint", id="1", uv=[u, 0.5])

    with Client(binary) as client:
        info = client.send("describe")
        assert "layers" in info["edits"] and "stroke" in info["layer_edits"]
        assert "sample_paint" in info["commands"]
        planned = client.send("edit", edits=edits, dry_run=True)
        assert client.send("inspect")["objects"] == []
        scene = client.send("edit", edits=edits)
        stack = scene["objects"][0]["layers"]
        assert planned["objects"] == scene["objects"] and stack["active"] == 1
        assert len(stack["stack"]) == 2 and stack["stack"][1]["mask"]
        center, glaze = sample(0.5), sample(0.3)
        assert center["mask"] == 0 and center["rgba"] == [1, 0.25, 0.1, 1], center
        assert center["roughness"] == [0.1, 1] and center["metallic"] == [0.3, 1], center
        assert center["height"] == 0.012 and glaze["rgba"][2] > glaze["rgba"][0], glaze
        assert client.send("undo")["objects"] == []
        assert client.send("redo") == scene
        client.send("edit", edits=[layers(dict(op="rename", layer=0, name="Mistake"),
                                             dict(op="select", layer=8000))], error="rejected_edit")
        assert client.send("inspect") == scene
        client.send("save", path=str(project))
        doc = metadata(project)
        assert doc["version"] == 5
        saved = doc["objects"][0]["uv_layers"]["layers"][1]
        assert "live" in saved and "mask" in saved and "pixels" not in saved
        before = render("before")
        pictures = image_set(client,root)
        assert not client.unsaved
        resize = dict(op="resize_paint", id="1", size=239)
        for size in [0, 2**32 - 1]:
            client.send("edit", edits=[dict(resize, size=size)], error="rejected_edit")
        changed = client.send("edit", edits=[resize])
        assert changed["objects"][0]["paint_size"] == [239, 239]
        assert sample(0.5)["height"] > 0.011 and sample(0.3)["rgba"][2] > 0.5
        assert client.send("undo") == scene and not client.unsaved
        assert sample(0.5) == center
        assert client.send("redo") == changed
        client.send("save", path=str(root / "resized.pentimento"))
        with Client(binary) as other:
            assert other.send("open", path=str(root / "resized.pentimento")) == changed
            assert other.send("sample_paint", id="1", uv=[0.5, 0.5]) == sample(0.5)
        assert client.send("undo") == scene
        client.send("export", path=str(root / "glaze.glb"))
        glb = (root / "glaze.glb").read_bytes()
        container = json.loads(glb[20:20 + struct.unpack_from("<I", glb, 12)[0]])
        coat = container["materials"][0]["extensions"]["KHR_materials_clearcoat"]
        assert coat["clearcoatFactor"] == 1
        assert coat["clearcoatTexture"]["index"] < len(container["textures"])
    with Client(binary) as client:
        assert client.send("open", path=str(project)) == scene
        assert (sample(0.5), sample(0.3)) == (center, glaze)
        assert render("reopened") == before
        folder = root / "pictures"
        folder.mkdir()
        assert image_set(client,folder) == pictures
        client.send("export", path=str(root / "reopened.glb"))
        assert (root / "glaze.glb").read_bytes() == (root / "reopened.glb").read_bytes()
        client.send("edit", edits=[layers(dict(op="recipe", layer=1, live=dict(graph=red)))])
        assert sample(0.3)["rgba"][0] > 0.9 and render("changed") != before
        assert client.send("undo") == scene
        baked = client.send("edit", edits=[layers(dict(op="bake", layer=1))])
        assert not baked["objects"][0]["layers"]["stack"][1]["live"]
        assert sample(0.3)["rgba"] == glaze["rgba"]
        client.send("save", path=str(root / "baked.pentimento"))
        assert metadata(root / "baked.pentimento")["version"] == 4
    with Client(binary) as client:
        imported = client.send("edit", edits=[dict(op="import", path=str(root / "glaze.glb"))])
        assert imported["objects"][0]["layers"]["stack"][0]["name"] == "Imported finish"
        assert sample(0.5)["coat"] == 0 and abs(sample(0.3)["coat"] - 0.8) < 0.005
        assert client.send("undo")["objects"] == []
        assert client.send("redo") == imported
        client.send("save", path=str(root / "imported.pentimento"))
    with Client(binary) as client:
        assert client.send("open", path=str(root / "imported.pentimento")) == imported
        assert sample(0.5)["coat"] == 0 and abs(sample(0.3)["coat"] - 0.8) < 0.005
        client.send("edit", edits=[layers(dict(op="opacity", layer=0, opacity=0.5))])
        assert abs(sample(0.3)["coat"] - 0.4) < 0.005
        client.send("export", path=str(root / "revision.glb"))
    return project, scene


def mixed_finishes(binary, root):
    """One asset with independent channels, both uniform and masked."""
    graph = dict(
        nodes=[dict(id=1, kind="Material"),
               dict(id=2, kind="StandardSurface", values=dict(
                   color=[0.65, 0.11, 0.98], roughness=0.33, transmission=0.7,
                   coat=0.6, sheen=0.4, emission=0.8))],
        links=[dict(output="surface", input="surface", **{"from": 2, "to": 1})])
    for painted in [True, False]:
        name = "masked" if painted else "uniform"
        glb = root / (name + ".glb")
        saved = root / (name + ".pentimento")
        second = root / (name + "-next.glb")
        with Client(binary) as client:
            edit = layers(dict(op="create", name="Mixed", live=dict(graph=graph)),
                          dict(op="add_mask", layer=1), dict(op="target", layer=1, target="Mask"),
                          stroke([[0.5, 0.5]], [0, 0, 0, 1]), size=[96, 64]) if painted else dict(
                              op="surface", id="1", graph=graph)
            client.send("edit", edits=[dict(op="add", kind="Sphere", name=name,
                                              position=[0, 0, 0]), edit])
            client.send("export", path=str(glb))
        with Client(binary) as client:
            imported = client.send("edit", edits=[dict(op="import", path=str(glb))])
            client.send("save", path=str(saved))
        with Client(binary) as client:
            assert client.send("open", path=str(saved)) == imported
            if painted:
                outside = client.send("sample_paint", id="1", uv=[0.3, 0.5])
                inside = client.send("sample_paint", id="1", uv=[0.5, 0.5])
                for prop, amount in (("coat", 0.6), ("transmission", 0.7), ("sheen", 0.4)):
                    assert abs(outside[prop] - amount) < 0.012, (prop, outside)
                    assert inside[prop] == 0, (prop, inside)
            else:
                values = imported["objects"][0]["material_graph"]["nodes"][1]["values"]
                assert abs(values["transmission"] - 0.7) < 1e-6, values
                assert abs(values["sheen"] - 0.4) < 1e-6, values
            client.send("export", path=str(second))
        for path in [glb, second]:
            data = path.read_bytes()
            material = json.loads(data[20:20 + struct.unpack_from("<I", data, 12)[0]])["materials"][0]
            extensions = material["extensions"]
            for key in ("clearcoat", "transmission", "emissive_strength", "sheen"):
                assert "KHR_materials_" + key in extensions, extensions
            assert ("emissiveTexture" in material) == painted


def many_layers(binary, root):
    path = str(root / "many.pentimento")
    edits = [dict(op="create", name=f"Leaf {i}") for i in range(1, 257)]
    edits.append(stroke([[0.3, 0.7]], [0.7, 0.05, 0.3, 1]))
    with Client(binary) as client:
        scene = client.send("edit", edits=[
            dict(op="add", kind="Cube", name="Garden", position=[0, 0, 0]),
            layers(*edits, size=[16, 16])])
        stack = scene["objects"][0]["layers"]
        assert len(stack["stack"]) == 257 and stack["active"] == 256
        sample = client.send("sample_paint", id="1", uv=[0.3, 0.7])
        assert sample["rgba"][0] > 0.6
        client.send("save", path=path)
    with Client(binary) as client:
        assert client.send("open", path=path) == scene
        assert client.send("sample_paint", id="1", uv=[0.3, 0.7]) == sample
        more = client.send("edit", edits=[layers(dict(op="duplicate", layer=256))])
        assert more["objects"][0]["layers"]["active"] == 257
        assert client.send("undo") == scene and client.send("redo") == more
        client.send("save", path=path)
    with Client(binary) as client:
        assert client.send("open", path=path) == more


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        art(sys.argv[1], Path(temp).resolve())
        mixed_finishes(sys.argv[1], Path(temp).resolve())
        many_layers(sys.argv[1], Path(temp).resolve())
    print("Layer strokes, masks, recipe regeneration, rendering and baking passed")
