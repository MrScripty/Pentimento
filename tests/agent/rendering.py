"""Use the project camera for a repeatable offline output in a separate process."""

from pathlib import Path
import struct
import sys
import tempfile

from layers import graph, stroke
from workflow import Client

PROFILE = dict(renderer="PathTracer", width=160, height=112, transparent=True,
               samples=4, bounces=3, seed=142, denoise=True)


def compose(binary, root):
    project = str(root / "studio.pentimento")
    camera = dict(target=[0, 0, 0], distance=2.6, yaw=0.48, pitch=0.28)
    with Client(binary) as client:
        initial = client.send("inspect")
        view = dict(initial["lighting"]["view"], field_of_view=39, exposure=12, tone="Neutral")
        daylight = dict(initial["sky"], time_of_day=14.5)
        edits = [
            dict(op="add", kind="Sphere", name="Jade", position=[0, 0, 0]),
            dict(op="material", id="1", srgb=[0.03, 0.62, 0.47], roughness=0.35, metallic=0.14),
            dict(op="camera", camera=camera),
            dict(op="view", settings=view),
            dict(op="sky", settings=daylight),
            dict(op="render_profile", settings=PROFILE),
        ]
        client.send("edit", edits=edits + [dict(op="render_profile", settings=dict(samples=0))],
                    error="rejected_edit")
        assert client.send("inspect") == initial
        scene = client.send("edit", edits=edits)
        assert scene["render"] == PROFILE and scene["camera"] == camera
        assert scene["sky"] == daylight
        assert client.send("undo") == initial
        assert client.send("redo") == scene
        client.send("save", path=project)
        client.send("render_project", path=str(root / "camera.png"))
        return project, scene


def verify(binary, root):
    project, scene = compose(binary, root)
    before = (root / "camera.png").read_bytes()
    assert struct.unpack(">II", before[16:24]) == (PROFILE["width"], PROFILE["height"])
    with Client(binary) as client:
        assert client.send("open", path=project) == scene
        png = root / "reopened.png"
        client.send("render_project", path=str(png))
        assert png.read_bytes() == before
        collision = client.send("render_project", path=str(png), error="file_error")
        assert collision["conflicts"] == [str(png)] and png.read_bytes() == before
        assert collision["recovery"] == "review_destinations"
        revision = client.revision
        for op in ("render", "render_project", "render_viewport"):
            wrong = client.send(op, path=str(png), replace=[str(root / "camera.png")],
                                error="file_error")
            assert wrong["conflicts"] == [str(png)] and png.read_bytes() == before
            client.send(op, path="relative.png", error="invalid_request")
        tiny = dict(width=13, height=7, samples=1)
        saved = client.send("render", path=str(png), settings=tiny, replace=collision["conflicts"])
        assert saved["files"] == [str(png)]
        assert struct.unpack(">II", png.read_bytes()[16:24]) == (13, 7)
        client.send("render_project", path=str(png), replace=[str(png)])
        assert png.read_bytes() == before and client.revision == revision
        assert client.send("inspect") == scene and not client.unsaved
        client.send("render_project", path=str(root / "linear.exr"))
        assert (root / "linear.exr").read_bytes().startswith(b"\x76\x2f\x31\x01")
        for label, edit in [
            ("seed", dict(op="render_profile", settings=dict(PROFILE, seed=99))),
            ("noise", dict(op="render_profile", settings=dict(PROFILE, denoise=False))),
            ("transparent", dict(op="render_profile", settings=dict(PROFILE, transparent=False))),
            ("camera", dict(op="camera", camera=dict(scene["camera"], distance=4))),
            ("time", dict(op="sky", settings=dict(scene["sky"], time_of_day=22))),
            ("focus", dict(op="view", settings=dict(scene["lighting"]["view"],
                                                       depth_of_field=True, focus=0.4))),
        ]:
            client.send("edit", edits=[edit])
            path = root / ("changed-" + label + ".png")
            client.send("render_project", path=str(path))
            assert path.read_bytes() != before, label
            assert client.send("undo") == scene and not client.unsaved


def surfaces(binary, root):
    """What light does below, behind and on a surface shows, from a graph or from a layer."""
    def picture(client, name):
        path = root / (name + ".exr")
        client.send("render_project", path=str(path))
        return path.read_bytes()

    with Client(binary) as client:
        scene = client.send("inspect")
        look = scene["lighting"]
        client.send("edit", edits=[
            dict(op="add", kind="Sphere", name="Subject", position=[0, 0, 0]),
            dict(op="camera", camera=dict(target=[0, 0, 0], distance=2.6, yaw=0.48, pitch=0.28)),
            dict(op="surroundings", settings=dict(look["surroundings"], kind="Rim", brightness=1)),
            dict(op="render_profile", settings=dict(PROFILE, width=48, height=40, samples=2)),
        ])
        for kind in ["SkinSurface", "LeafSurface", "GlowSurface", "ClearCoatSurface"]:
            surface = graph(kind, [0.5, 0.3, 0.2])
            values = surface["nodes"][1]["values"]
            client.send("edit", edits=[dict(op="surface", id="1", graph=surface)])
            whole = picture(client, kind)
            values["amount"] = 0
            client.send("edit", edits=[dict(op="surface", id="1", graph=surface)])
            plain = picture(client, kind + "-plain")
            assert whole != plain, kind
            values["amount"] = 1
            client.send("edit", edits=[dict(
                op="layers", id="1", size=[64, 64],
                edits=[dict(op="create", name=kind, live=dict(graph=surface)),
                       dict(op="add_mask", layer=1),
                       dict(op="target", layer=1, target="Mask"),
                       stroke([[0, 0.5], [1, 0.5]], [0, 0, 0, 1])])])
            painted = picture(client, kind + "-painted")
            assert painted not in (whole, plain), kind
            client.send("undo")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        verify(sys.argv[1], Path(temp).resolve())
        surfaces(sys.argv[1], Path(temp).resolve())
    print("Saved camera, rendering, surfaces, alpha, focus and linear output passed")
