"""Original material maps, shared copies, typed controls and GLB round trips."""
import json
import math
from pathlib import Path
import struct
import sys
import tempfile
import zlib

from layers import graph, layers
from workflow import Client


COLORS = {
    "base_color": (128, 224, 32, 192),
    "metallic_roughness": (255, 32, 129, 255),
    "normal": (127, 128, 255, 255),
    "occlusion": (64, 64, 64, 255),
    "emissive": (32, 0, 128, 255),
}
ADD = dict(op="add", kind="Sphere", name="Ceramic", position=[0, 0, 0])


def image(color, width=32, height=48):
    def chunk(kind, data):
        return (struct.pack(">I", len(data)) + kind + data +
                struct.pack(">I", zlib.crc32(kind + data)))
    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    rows = (b"\0" + bytes(color) * (width // 2) +
            bytes((10, 20, 30, 255)) * (width // 2)) * height
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
            chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def map_edit(slot, path):
    return dict(op="texture", id="1", slot=slot, path=path, repeat=True)


def samples(client, object_id="1"):
    for slot, rgba in COLORS.items():
        def linear(c):
            return c / 12.92 if c < 0.04045 else ((c + 0.055) / 1.055) ** 2.4
        expected = [v / 255 for v in rgba]
        if slot in ("base_color", "emissive"):
            expected[:3] = [linear(c) for c in expected[:3]]
        value = client.send("sample_texture", id=object_id, slot=slot, uv0=[-0.75, 0.25])["rgba"]
        assert all(math.isclose(a, b, abs_tol=2e-6) for a, b in zip(value, expected, strict=True)), (slot, value, expected)


def finish(binary, root):
    project = str(root / "studio.pentimento")
    model = root / "studio.glb"
    preview = root / "preview.png"
    render = dict(width=128, height=96, eye=[1, 1, 2], target=[0, 0, 0], samples=2, seed=17)
    with Client(binary) as c:
        start = c.send("edit", edits=[ADD])
        raw = start["objects"][0]
        initial = raw["material"]
        values = dict(initial, color=[0.7, 0.6, 0.5], opacity=0.8, metallic=0.78, roughness=0.62,
                      reflectance=0.38, double_sided=True, clearcoat=0.2, clearcoat_roughness=0.12,
                      emissive=[1, 0.75, 0.25], emissive_strength=2.4)
        finish = dict(op="finish", id="1", settings=values)
        prepared = c.send("edit", edits=[finish])["objects"][0]
        assert prepared["material_display"]["alpha"] == "Blend"
        assert prepared["material_display"]["cull"] == "none"
        assert prepared["material"]["clearcoat"] == 0.2
        assert c.send("undo") == start
        display = dict(prepared["material_display"], alpha={"Mask": 0.3}, fog=False)
        show = dict(op="material_display", id="1", settings=display)
        c.send("edit", edits=[finish, dict(show, settings=dict(display, alpha={"Mask": -1}))], error="rejected_edit")
        c.send("edit", edits=[dict(finish, settings=dict(values, roughness=1.01))], error="rejected_edit")
        c.send("edit", edits=[map_edit("base_color", "invalid.png")], error="rejected_edit")
        assert c.send("inspect") == start
        changes = [finish, show]
        with tempfile.TemporaryDirectory() as folder:
            for slot, rgba in COLORS.items():
                path = Path(folder) / f"{slot}.png"
                path.write_bytes(image(rgba))
                changes.append(map_edit(slot, str(path)))
            textured = c.send("edit", edits=changes)
            assert c.last_response["changes"]["objects"]["updated"] == ["1"]
            assert c.send("undo") == start and c.send("redo") == textured
        original = textured["objects"][0]
        assert original["material_display"] == display
        assert [t["slot"] for t in original["textures"]] == list(COLORS)
        assert all(t["size"] == [32, 48] and t["repeat"] for t in original["textures"])
        samples(c)
        c.send("save", path=project)
        c.send("export", path=str(model))
        c.send("render", path=str(preview), settings=render)
    data = model.read_bytes()
    n = struct.unpack_from("<I", data, 12)[0]
    doc = json.loads(data[20:20+n])
    m = doc["materials"][0]
    assert m["doubleSided"] and m["alphaMode"] == "MASK" and math.isclose(m["alphaCutoff"], 0.3, abs_tol=1e-6), m
    assert {"normalTexture", "occlusionTexture", "emissiveTexture"} <= m.keys()
    assert {"baseColorTexture", "metallicRoughnessTexture"} <= m["pbrMetallicRoughness"].keys()
    assert {"KHR_materials_clearcoat", "KHR_materials_emissive_strength"} <= m["extensions"].keys()
    with Client(binary) as c:
        assert c.send("open", path=project) == textured
        samples(c)
        c.send("render", path=str(root / "again.png"), settings=render)
        assert (root / "again.png").read_bytes() == preview.read_bytes()
        c.send("export", path=str(root / "after.glb"))
        assert (root / "after.glb").read_bytes() == model.read_bytes()
        c.send("edit", edits=[dict(op="duplicate", id="1", name="Other", position=[4, 0, 0])])
        removed = c.send("edit", edits=[map_edit(slot, None) for slot in COLORS])
        assert not removed["objects"][0]["textures"]
        samples(c, "2")
        c.send("sample_texture", id="1", slot="normal", uv0=[0.5, 0.5], error="invalid_request")
        c.send("undo")
        c.send("edit", edits=[dict(op="surface", id="1", graph=graph("ClearCoatSurface", [1, 0, 0]))])
        c.send("edit", edits=[finish], error="rejected_edit")
        c.send("undo")
        c.send("edit", edits=[layers(dict(op="create", name="Glaze"), size=[32, 48])])
        wrong = root / "small.png"
        wrong.write_bytes(image(COLORS["base_color"], 8, 8))
        c.send("edit", edits=[map_edit("base_color", str(wrong))], error="rejected_edit")
        samples(c)
    with Client(binary) as c:
        imported = c.send("edit", edits=[dict(op="import_at_source", path=str(model))])
        assert len(imported["objects"][0]["textures"]) == len(COLORS)
        samples(c)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        finish(sys.argv[1], Path(temp))
    print("Material controls, five embedded maps, source samples, rendering and GLB reimport passed")
