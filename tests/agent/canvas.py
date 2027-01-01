"""Project editable flat artwork, test occlusion and reopen without a display."""

from pathlib import Path
import sys
import tempfile

from layers import stroke
from workflow import Client


def paint(*changes, key="3"):
    return dict(op="paint_canvas", id=key, edits=changes)


def panel(z):
    mesh = dict(positions=[[-1, -1, 0], [1, -1, 0], [1, 1, 0], [-1, 1, 0]],
                indices=[0, 1, 2, 2, 3, 0], uv0=[[0, 0], [1, 0], [1, 1], [0, 1]])
    return dict(op="mesh", name="Panel", position=[0, 0, z], mesh=mesh)


def artwork():
    camera = dict(target=[0, 0, 0], distance=5, yaw=0, pitch=0)
    return [
        dict(op="camera", camera=camera), panel(0), panel(1),
        dict(op="canvas", name="Poster", size=[96, 64]),
        paint(dict(op="gradient", **{"from": [0, 0], "to": [0, 1]},
                   colors=[[0, 0, 1, 1], [0, 1, 0, 1]]),
              dict(op="create", name="Stripe"),
              stroke([[0.1, 0.5], [0.9, 0.5]], [1, 0, 0, 1])),
    ]


def linear_canvas(binary, root):
    """Export AP0, then recover the painted red using the file's chromaticities."""
    with Client(binary) as client:
        client.send("edit", edits=artwork())
        files = client.send("export_images", id="3", folder=str(root),
                            output_space="aces2065-1")["files"]
        assert len(files) == 1 and Path(files[0]).suffix == ".exr"
        client.send("edit", edits=[dict(op="texture", id="1", slot="base_color",
                                        path=files[0])])
        color = client.send("sample_texture", id="1", slot="base_color",
                            uv0=[0.5, 0.5], output_space="acescg")["rgba"]
        expected = [0.6130974, 0.0701937, 0.0206156, 1.0]
        assert all(abs(v - e) < 0.0005 for v, e in zip(color, expected, strict=True)), color


def canvas(binary, root):
    project = str(root / "poster.pentimento")
    center = [0.5, 0.5]
    rear = dict(id="1", size=[80, 64])
    front = dict(rear, id="2")
    project_back = dict(op="project_canvas", id="3", receivers=[rear])
    hide = dict(op="visibility", id="2", visible=False)
    settings = dict(width=64, height=72, samples=2, seed=11, eye=[0, 0, 3], target=[0, 0, 0])

    def sample(uv=center, **args):
        return c.send("sample_canvas", id="3", uv=uv, **args)["rgba"]

    def output(name):
        image, mesh = root / (name + ".png"), root / (name + ".glb")
        c.send("render", path=str(image), settings=settings)
        c.send("export", path=str(mesh))
        return image.read_bytes(), mesh.read_bytes()

    with Client(binary) as c:
        edits = artwork()
        c.send("edit", edits=[dict(edits[3], size=[2**32 - 1, 2**32 - 1])],
               error="rejected_edit")
        planned = c.send("edit", edits=edits, dry_run=True)
        assert not c.send("inspect")["objects"]
        scene = c.send("edit", edits=edits)
        assert scene["objects"] == planned["objects"]
        poster = scene["objects"][2]["canvas"]
        assert poster["active"] and poster["active_layer"] == 1 and poster["next_layer"] == 2
        assert poster["size"] == [96, 64] and poster["eye"] == [0, 0, 5]
        assert abs(poster["width_m"] / poster["height_m"] - 1.5) < 1e-5
        assert sample() == [1, 0, 0, 1] and sample(layer=0)[0] == 0
        assert sample([0, 0])[2] > 0.98 and sample([1, 1])[1] > 0.98
        c.send("sample_canvas", id="3", uv=center, layer=9, error="invalid_request")
        c.send("sample_canvas", id="3", uv=[1.01, 0], error="invalid_request")
        lock = dict(op="lock", layer=1, locked=True)
        invert = dict(op="filter", filter=dict(kind="invert"))
        c.send("edit", edits=[paint(lock, invert)], error="rejected_edit")
        assert c.send("inspect") == scene
        c.send("edit", edits=[paint(dict(op="duplicate", layer=1), invert)])
        assert sample()[1] > 0.99 and sample(layer=1) == [1, 0, 0, 1]
        assert c.send("undo") == scene
        failure = c.send("edit", edits=[dict(project_back, receivers=[front, rear])],
                         error="rejected_edit")
        assert "occlusion" in failure["message"], failure
        assert c.send("inspect") == scene
        c.send("edit", edits=[dict(project_back, receivers=[front, front])], error="rejected_edit")
        before = c.send("edit", edits=[hide])
        blank = output("blank")
        projected = c.send("edit", edits=[project_back])
        assert projected["objects"][0]["paint_size"] == rear["size"]
        pixel = c.send("sample_paint", id="1", uv=center)["rgba"]
        assert pixel[0] > 0.95 and pixel[1] < 0.01, pixel
        assert c.send("undo") == before and c.send("redo") == projected
        for size, expected in [(243, [243, 194]), (110, [110, 88])]:
            sized = c.send("edit", edits=[dict(op="resize_paint", id="1", size=size)])
            assert sized["objects"][0]["paint_size"] == expected
            assert c.send("sample_paint", id="1", uv=center)["rgba"][0] > 0.9
            assert c.send("undo") == projected
        visible = output("painted")
        file, = c.send("export_images", id="3", folder=str(root))["files"]
        png = Path(file).read_bytes()
        assert png.startswith(b"\x89PNG") and b"sRGB" in png
        assert all(a != b for a, b in zip(blank, visible))
        c.send("save", path=project)
    with Client(binary) as c:
        assert c.send("open", path=project) == projected
        assert sample() == [1, 0, 0, 1]
        assert c.send("sample_paint", id="1", uv=center)["rgba"] == pixel
        assert output("restored") == visible
        assert c.send("export_images", id="3", folder=str(root),
                      error="file_error")["conflicts"] == [file]
        c.send("export_images", id="3", folder=str(root), replace=[file])
        assert Path(file).read_bytes() == png
        fill = dict(op="fill", uv=center, rgba=[0, 0, 1, 1])
        edit = paint(fill, dict(op="rename", layer=1, name="Ocean"))
        c.send("edit", edits=[edit, dict(project_back, receivers=[dict(id="1", layer=0)])])
        assert sample() == [0, 0, 1, 1]
        assert c.send("sample_paint", id="1", uv=center)["rgba"][2] > 0.95
        assert c.send("undo") == projected and sample() == [1, 0, 0, 1]
        assert not c.unsaved
        c.send("edit", edits=[dict(op="delete", id="3")])
        assert c.send("sample_paint", id="1", uv=center)["rgba"] == pixel


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        linear_canvas(sys.argv[1], Path(folder))
        canvas(sys.argv[1], Path(folder))
    print("Canvas EXR exchange, layers, projection, occlusion, rollback, render and reopen passed")
