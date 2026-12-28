"""Pick triangles, cross a texture seam and bake sculpted relief without a viewport."""
import math
from pathlib import Path
import sys
import tempfile

from layers import layers
from sculpting import ADD, brush, level, sculpt
from workflow import Client


PANEL = dict(op="mesh", name="Fold", position=[3, 1, 0], mesh=dict(
    positions=[[-1, -1, 0], [0, -1, 0], [0, 1, 0], [-1, 1, 0],
               [0, -1, 0], [1, -1, 0], [1, 1, 0], [0, 1, 0]],
    indices=[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
    uv0=[[0, 0], [0.4, 0], [0.4, 1], [0, 1], [0.6, 0], [1, 0], [1, 1], [0.6, 1]]))
RED, BLUE = [1, 0, 0, 1], [0, 0, 1, 1]
BLANK = [0, 0, 0, 0]


def ray(x, y=0.5, **extra):
    return dict(origin=[3 + x, 1 + y, 3], direction=[0, 0, -7], **extra)


def stroke(*samples, rgba=RED, **options):
    return dict(op="surface_stroke", stroke=dict(
        samples=samples, radius=0.12, spacing=0.1, hardness=1, rgba=rgba, **options))


def close(a, b):
    return all(math.isclose(x, y, abs_tol=1e-5) for x, y in zip(a, b, strict=True))


def picking(client):
    def cast(*rays, **options):
        return client.send("raycast", rays=rays, **options)["hits"]

    client.send("edit", edits=[PANEL, dict(op="duplicate", id="1", name="Front",
                                            position=[3, 1, 1])])
    front, miss, short = cast(ray(-0.8), ray(2), ray(0.7, max_distance=1))
    assert front["id"] == "2" and front["distance"] == 2 and miss is short is None
    assert cast(ray(-0.8), sides="Back") == [None]
    client.send("edit", edits=[dict(op="visibility", id="2", visible=False)])
    assert cast(ray(-0.8), include_hidden=True) == [front]
    left, right = cast(ray(-0.8), ray(0.8), sides="Front")
    assert left["id"] == "1" and left["sample"]["face"] == 1
    assert right["sample"]["face"] == 2 and right["normal"] == [0, 0, 1]
    assert close(left["position"], [2.2, 1.5, 0]) and close(left["local_position"], [-0.8, 0.5, 0])
    assert close(left["uv0"], [0.08, 0.75]) and close(left["paint_uv"], [0.08, 0.25])
    client.send("raycast", rays=[dict(ray(0), direction=[0, 0, 0])], error="invalid_request")
    client.send("raycast", rays=[ray(0)], id="99", error="invalid_request")
    client.send("edit", edits=[dict(op="delete", id="2")])
    return left, right


def seam(binary, root):
    project = str(root / "seam.pentimento")
    with Client(binary) as client:
        def pixel(u, v=0.25):
            return client.send("sample_paint", id="1", uv=[u, v])

        catalog = client.send("describe")
        assert "surface_stroke" in catalog["layer_edits"]
        assert catalog["surface_stroke_defaults"]["dynamics"]["tip"] == "Round"
        left, right = picking(client)
        a, b = left["sample"], right["sample"]
        paint = layers(stroke(a, b, channels=dict(roughness=0.2, metallic=0.5, height=0.012)),
                       size=[100, 100])
        before = client.send("inspect")
        client.send("edit", edits=[paint], dry_run=True)
        assert client.send("inspect") == before
        scene = client.send("edit", edits=[paint])
        colors = [pixel(u) for u in (0.09, 0.39, 0.61, 0.9)]
        assert all(p["rgba"] == RED and p["metallic"] == [0.5, 1] and
                   p["roughness"] == [0.2, 1] and p["height"] == 0.012 for p in colors), colors
        assert pixel(0.5)["rgba"] == pixel(0.15, 0.75)["rgba"] == BLANK
        assert client.send("undo") == before and client.send("redo") == scene
        assert pixel(0.39) == colors[1]
        bad = stroke(a, dict(b, face=50))
        client.send("edit", edits=[layers(dict(op="clear"), bad)], error="rejected_edit")
        client.send("edit", edits=[layers(stroke(a, effect="Clone"))], error="rejected_edit")
        assert pixel(0.39) == colors[1]
        lower = client.send("raycast", rays=[ray(-0.8, -0.55)])["hits"][0]
        client.send("edit", edits=[layers(stroke(lower["sample"], effect="Clone", source=a))])
        assert pixel(*lower["paint_uv"])["rgba"] == RED
        fill = dict(op="fill", rgba=BLUE, region=dict(kind="island", at=a))
        client.send("edit", edits=[layers(dict(op="clear"), fill)])
        assert pixel(0.25)["rgba"] == BLUE and pixel(0.8)["rgba"] == BLANK
        assert pixel(0.25)["height"] == 0 and pixel(0.25)["roughness"] == [0, 0]
        client.send("edit", edits=[layers(dict(fill, region=dict(kind="flat_side", at=b)))])
        assert pixel(0.8)["rgba"] == BLUE
        client.send("edit", edits=[layers(dict(fill, rgba=RED, region=dict(
            kind="similar", tolerance=0.05, at=a, sample_all=True)))])
        assert pixel(0.25)["rgba"] == pixel(0.8)["rgba"] == RED
        gradient = dict(op="gradient", colors=[RED, BLUE], **{"from": [2, 1, 0], "to": [4, 1, 0]})
        client.send("edit", edits=[layers(gradient, dict(op="height", edit=dict(
            kind="from_color", height=0.1)), dict(op="height", edit=dict(kind="scale", factor=-1)),
            dict(op="height", edit=dict(kind="smooth", radius=1)))])
        red, blue = pixel(0.05), pixel(0.95)
        assert red["rgba"][0] > 0.8 and blue["rgba"][2] > 0.8
        assert red["height"] < blue["height"] < 0
        mask = dict(kind="Height", breakup=0, contrast=1)
        client.send("edit", edits=[layers(dict(op="filter", filter=dict(kind="invert")),
                                          dict(op="mask_surface", mask=mask))])
        assert pixel(0.05)["rgba"][1] == 1 and pixel(0.95, 0.75)["mask"] == 0
        assert pixel(0.05)["mask"] == 1
        client.send("edit", edits=[layers(dict(op="target", layer=0, target="Mask"),
                                          stroke(a, b, rgba=[0, 0, 0, 1]))])
        assert pixel(0.39)["mask"] == 0
        client.send("edit", edits=[layers(stroke(a, b, effect="Erase"))])
        assert pixel(0.39)["mask"] == 1
        client.send("undo")
        assert pixel(0.39)["mask"] == 0
        client.send("undo")
        client.send("edit", edits=[layers(dict(op="create", name="Chalk"),
            stroke(a, seed=324, dynamics=dict(tip="Chalk", flow_jitter=0.5),
                   symmetry=[True, False, False]))])
        chalk = [pixel(u) for u in (0.08, 0.92)]
        assert all(p["active_rgba"][3] > 0 for p in chalk), chalk
        client.send("save", path=project)
        scene = client.send("inspect")
        client.send("export", path=str(root / "first.glb"))
    with Client(binary) as client:
        assert client.send("open", path=project) == scene
        assert [pixel(u) for u in (0.08, 0.92)] == chalk
        client.send("export", path=str(root / "second.glb"))
        assert (root / "first.glb").read_bytes() == (root / "second.glb").read_bytes()
        client.send("edit", edits=[layers(dict(op="fill", rgba=BLUE,
                                                region=dict(kind="mask", mask=mask)))])
        assert pixel(0.4)["active_rgba"] == BLUE


def sculpt_relief(binary, root):
    with Client(binary) as client:
        clay = brush("Clay", [[-0.1, 0, 0.49], [0.14, 0, 0.48]])
        client.send("edit", edits=[ADD, sculpt(level("Add"), clay, level({"Go": 0}))])
        fine = client.send("sculpt_surface", id="1")
        client.send("edit", edits=[layers(dict(op="height", edit=dict(kind="from_sculpt")),
                                          size=[128, 128])])
        assert client.send("sculpt_surface", id="1") == fine
        files = client.send("export_images", id="1", folder=str(root))["files"]
        assert any(f.endswith("-height.png") for f in files)
        client.send("undo")
        assert client.send("inspect")["objects"][0]["layers"] is None


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        seam(sys.argv[1], Path(temp))
        sculpt_relief(sys.argv[1], Path(temp))
    print("Ray queries, seam strokes, connected fills, masks, gradients and relief passed")
