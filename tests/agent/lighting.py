"""Light and relight an object using the public API, after removing source images."""

from pathlib import Path
import struct
import sys
import tempfile
import zlib

from workflow import Client


def pictures(root):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    slide = root / "red.png"
    slide.write_bytes(b"\x89PNG\r\n\x1a\n"
                      + chunk(b"IHDR", struct.pack(">2I5B", 2, 2, 8, 2, 0, 0, 0))
                      + chunk(b"IDAT", zlib.compress((b"\0" + b"\xff\0\0" * 2) * 2))
                      + chunk(b"IEND", b""))
    room = root / "studio.hdr"
    room.write_bytes(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 4 +X 8\n"
                     + b"\x08\x08\x20\x7e" * 16 + b"\x20\x10\x10\x7e" * 16)
    return slide, room


def bounced_light(binary, root):
    """The camera-independent six-direction sample must survive a restart."""
    project = str(root / "bounce.pentimento")
    position = [0, 0, 0.6]
    with Client(binary) as client:
        initial = client.send("inspect")
        assert not initial["bounce"]["enabled"]
        settings = dict(initial["bounce"], enabled=True, rays=512, seed=12)
        dark = dict(initial["lighting"]["surroundings"], kind="SoftBox", brightness=0)
        changes = [
            dict(op="add", kind="Sphere", name="Raspberry", position=[0, 0, 0]),
            dict(op="material", id="1", srgb=[1, 0.1, 0.02], roughness=1, metallic=0),
            dict(op="point_light", lumens=1000, position=[0, 0, 1], srgb=[1, 1, 1]),
            dict(op="surroundings", settings=dark),
            dict(op="bounce", settings=settings),
        ]
        scene = client.send("edit", edits=changes)
        assert scene["bounce"] == settings
        assert client.send("probe", position=[0, 0, 0])["inside"]
        sample = client.send("probe", position=position)
        assert not sample["inside"]
        assert sample["radiance"][4] == [0, 0, 0]
        red, green, blue = sample["radiance"][5]
        assert red > 10 and red > 50 * green > blue > 0
        client.send("edit", edits=[dict(op="bounce", settings=dict(settings, rays=5))],
                    error="rejected_edit")
        assert client.send("inspect") == scene
        assert client.send("undo") == initial
        assert client.send("redo") == scene
        client.send("save", path=project)
    with Client(binary) as client:
        assert client.send("open", path=project) == scene
        assert client.send("probe", position=position) == sample
        client.send("edit", edits=[dict(op="bounce", settings=dict(settings, strength=0))])
        assert client.send("probe", position=position)["radiance"][5] == [0, 0, 0]
        assert client.send("undo") == scene
        assert not client.unsaved


def light_study(binary, root):
    bounced_light(binary, root)
    slide, room = pictures(root)
    project = str(root / "portrait.pentimento")
    settings = dict(width=48, height=48, samples=2, bounces=1, seed=7,
                    eye=[0, 0, 2.3], target=[0, 0, 0])

    def render(name):
        path = root / (name + ".png")
        client.send("render", path=str(path), settings=settings)
        return path.read_bytes()

    with Client(binary) as client:
        defaults = {s["kind"]: s for s in client.send("describe")["light_defaults"]}
        assert set(defaults) == {"Area", "Directional", "Point", "Spot"}
        current = client.send("inspect")["lighting"]
        surround = dict(current["surroundings"], kind="Image", brightness=0.3)
        view = dict(current["view"], tone="Neutral", field_of_view=33, exposure=10)
        edits = [
            dict(op="add", kind="Sphere", name="Stone", position=[0, 0, 0]),
            dict(op="surroundings", settings=surround, panorama=str(room)),
            dict(op="view", settings=view),
        ]
        for kind in defaults:
            options = dict(defaults[kind], intensity=1 if kind == "Directional" else 32)
            if kind == "Spot":
                options["pattern"] = dict(kind="Picture", size=1, strength=1, sharpness=0.6,
                                          turn=0, drift=0, repeat=False)
            edit = dict(op="light", light=dict(name=kind, position=[0, 0, 2], settings=options))
            if kind == "Spot":
                edit["picture"] = str(slide)
            edits.append(edit)
        scene = client.send("edit", edits=edits)
        lights = scene["lighting"]
        assert scene["lights"] == 4 and lights["view"] == view
        assert lights["panorama"] == room.name
        assert [l["picture"] for l in lights["sources"] if l.get("picture")] == [slide.name]
        client.send("save", path=project)
        slide.unlink()
        room.unlink()
        original = render("lit")

    with Client(binary) as client:
        assert client.send("open", path=project) == scene
        assert render("reopened") == original
        for source in lights["sources"]:
            key = source["id"]
            light = source["light"]
            off = dict(light, settings=dict(light["settings"], enabled=False))
            changed = client.send("edit", edits=[dict(op="light", id=key, light=off)])
            assert render(light["name"]) != original, light
            assert client.send("undo") == scene
            assert client.send("redo") == changed
            assert client.send("undo") == scene
            client.send("edit", edits=[dict(op="delete_light", id=key),
                                       dict(op="light", id=key, light=light)], error="rejected_edit")
            assert client.send("inspect") == scene
        replacement = dict(op="light", light=light)
        previous = client.send("edit", edits=[replacement])["lighting"]["sources"][-1]["id"]
        client.send("undo")
        branch = client.send("edit", edits=[replacement])["lighting"]["sources"][-1]["id"]
        assert branch > previous
        client.send("edit", edits=[dict(op="delete_light", id=previous)], error="rejected_edit")
        client.send("undo")
        client.send("edit", edits=[dict(op="surroundings", settings=dict(surround, kind="Rim"))])
        assert render("rim") != original
        assert client.send("undo") == scene
        assert not client.unsaved


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        light_study(sys.argv[1], Path(tmp).resolve())
    print("Lighting, embedded assets and undo passed")
