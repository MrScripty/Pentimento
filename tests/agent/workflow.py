"""Exercise the public JSON protocol across a process restart, without a GUI."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile


class Client:
    def __init__(self, binary):
        self.child = subprocess.Popen(
            [binary], text=True, encoding="utf-8", stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        self.revision = "0"
        self.sequence = 0

    def send(self, op, *, error=None, revision=None, version=1, **args):
        self.sequence += 1
        key = str(self.sequence)
        request = dict(version=version, request_id=key, command=dict(op=op, **args),
                       expected_revision=revision or self.revision)
        print(json.dumps(request), file=self.child.stdin, flush=True)
        response = json.loads(self.child.stdout.readline())
        self.last_request = request
        self.last_response = response
        assert response["version"] == 1 and response["request_id"] == key, response
        if error:
            assert "changes" not in response, response
            assert response["result"]["Err"]["code"] == error, response
            assert response["revision"] == self.revision, response
            return response["result"]["Err"]
        assert "Ok" in response["result"], response
        self.revision = response["revision"]
        self.unsaved = response["unsaved"]
        return response["result"]["Ok"]

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.child.stdin.close()
        self.child.wait(timeout=20)
        self.child.stdout.close()
        assert self.child.returncode == 0


def create_artwork(binary, root):
    project = str(root / "first.pentimento")
    edits = [
        dict(op="add", kind="Sphere", name="Apple", position=[0, 0, 0]),
        dict(op="sculpt", id="1", center=[0, 0, 0.5], normal=[0, 0, 1],
             radius=0.3, strength=0.35),
        dict(op="material", id="1", srgb=[0.15, 0.55, 0.9], roughness=0.38, metallic=0.1),
        dict(op="paint", id="1", uv=[0.5, 0.5], size=128, radius=18, rgba=[1, 0.1, 0.04, 1]),
        dict(op="point_light", position=[1, 2, 3], srgb=[1, 0.95, 0.85], lumens=450),
    ]
    settings = dict(width=96, height=96, samples=4, seed=42)
    with Client(binary) as c:
        assert "render" in c.send("describe")["commands"]
        c.send("inspect", version=2, error="unsupported_version")
        c.send("future_command", version=2, error="unsupported_version")
        c.send("future_command", error="invalid_request")
        c.send("edit", edits=[{"op": "add"}], error="invalid_request")
        assert c.send("edit", edits=edits, dry_run=True)["kind"] == "planned"
        assert c.send("inspect")["objects"] == []
        scene = c.send("edit", edits=edits)
        assert scene["objects"][0]["sculpted"] and scene["objects"][0]["paint_size"] == [128, 128]
        assert c.unsaved and scene["lights"] == 1
        c.send("new", error="unsaved_changes")
        c.send("render", path=str(root / "before.png"), settings=settings)
        c.send("save", path=project)
        assert not c.unsaved
    return project, scene, settings


def workflow(binary, root):
    project, scene, settings = create_artwork(binary, root)
    with Client(binary) as c:
        assert c.send("open", path=project) == scene
        move = dict(op="move", id="1", position=[0.1, 0, 0])
        c.send("edit", edits=[move], revision="0", error="stale_revision")
        failure = c.send("edit", edits=[move, dict(move, id="2")], error="rejected_edit")
        assert failure["edit_index"] == 1 and c.send("inspect") == scene
        changed = c.send("edit", edits=[move])
        assert changed != scene and c.unsaved
        assert c.send("undo") == scene and not c.unsaved
        c.send("render", path=str(root / "after.png"), settings=settings)
        before = (root / "before.png").read_bytes()
        assert before.startswith(b"\x89PNG") and before == (root / "after.png").read_bytes()
        assert c.send("redo") == changed and c.unsaved
        c.send("export", path=str(root / "out.glb"))
        files = c.send("export", path=str(root / "out.obj"))["files"]
        assert len(files) > 2 and all(Path(p).is_file() for p in files)
        assert str(root / "out.mtl") in files and str(root / "out.obj") in files
        assert (root / "out.glb").read_bytes().startswith(b"glTF")
        assert (root / "out.mtl").exists() and (root / "out.obj").stat().st_size > 0
        contents = {p: Path(p).read_bytes() for p in files}
        for replacements in ([], files[1:], files[:-1]):
            conflict = c.send("export", path=str(root / "out.obj"),
                              replace=replacements, error="file_error")
            assert conflict["conflicts"] == files
            assert all(Path(p).read_bytes() == data for p, data in contents.items())
        assert c.send("export", path=str(root / "out.obj"), replace=files)["files"] == files
        c.send("save", path=project)
        Path(project).write_bytes(b"external edit")
        c.send("save", path=project, error="file_error")
        assert Path(project).read_bytes() == b"external edit"


def surface_workflow(binary, root):
    extensions = {
        "GlassSurface": "KHR_materials_transmission",
        "ClearCoatSurface": "KHR_materials_clearcoat",
        "GlowSurface": "KHR_materials_emissive_strength",
        "VelvetSurface": "KHR_materials_sheen",
    }
    renders = set()
    with Client(binary) as client:
        assert "surface" in client.send("describe")["edits"]
        kinds = {node["kind"] for node in client.send("material_nodes")["nodes"]}
        assert set(extensions) <= kinds
        plain = client.send("edit", edits=[
            dict(op="add", kind="Sphere", name="Sample", position=[0, 0, 0]),
            dict(op="point_light", position=[1, 2, 3], srgb=[1, 1, 1], lumens=450),
        ])
        for kind, extension in extensions.items():
            graph = dict(
                nodes=[dict(id=1, kind="Material"), dict(id=2, kind=kind,
                       values=dict(amount=0.8, color=[0.7, 0.4, 0.1], roughness=0.3))],
                links=[dict(output="surface", input="surface", **{"from": 2, "to": 1})],
            )
            result = client.send("edit", edits=[dict(op="surface", id="1", graph=graph)])
            assert result["objects"][0]["material_graph"]["nodes"][1]["kind"] == kind
            assert client.send("undo") == plain
            assert client.send("redo") == result
            path = str(root / (kind + ".pentimento"))
            client.send("save", path=path)
            settings = dict(width=48, height=48, samples=4, bounces=4, seed=14)
            expected = root / (kind + "-before.png")
            client.send("render", path=str(expected), settings=settings)
            with Client(binary) as restart:
                assert restart.send("open", path=path) == result
                model = root / (kind + ".glb")
                restart.send("export", path=str(model))
                data = model.read_bytes()
                length = int.from_bytes(data[12:16], "little")
                material = json.loads(data[20:20 + length])["materials"][0]
                assert extension in material["extensions"], material
                actual = root / (kind + "-after.png")
                restart.send("render", path=str(actual), settings=settings)
                assert actual.read_bytes() == expected.read_bytes()
                renders.add(actual.read_bytes())
            assert client.send("undo") == plain
    assert len(renders) == len(extensions)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        workflow(sys.argv[1], Path(directory).resolve())
        surface_workflow(sys.argv[1], Path(directory).resolve())
    print("Agent restart, transactions, render and export passed")
