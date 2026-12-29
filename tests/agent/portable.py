"""Carry one editable project across systems after its source assets disappear."""
import argparse
import json
from pathlib import Path
import struct
import tempfile
import zlib

from layers import graph, layers, metadata, stroke
from workflow import Client


SIZE = (8192, 2)
NAME = "Émail – 海"


def stripes():
    def chunk(kind, data):
        return (struct.pack(">I", len(data)) + kind + data +
                struct.pack(">I", zlib.crc32(kind + data)))
    header = struct.pack(">IIBBBBB", *SIZE, 8, 6, 0, 0, 0)
    red = bytes([255, 5, 0, 255])
    blue = bytes([0, 20, 245, 255])
    # Reducing the image by half would destroy every stripe.
    rows = b"".join(b"\0" + pair * (SIZE[0] // 2) for pair in (red + blue, blue + red))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
            chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def color_size(path, name=NAME):
    data = path.read_bytes()
    length, = struct.unpack_from("<I", data, 12)
    model = json.loads(data[20:20 + length])
    node, = [n for n in model["nodes"] if n.get("name") == name]
    primitive, = model["meshes"][node["mesh"]]["primitives"]
    pbr = model["materials"][primitive["material"]]["pbrMetallicRoughness"]
    texture = model["textures"][pbr["baseColorTexture"]["index"]]
    view = model["bufferViews"][model["images"][texture["source"]]["bufferView"]]
    offset = 28 + length + view.get("byteOffset", 0)
    assert data[offset:offset + 4] == b"\x89PNG"
    return struct.unpack_from(">II", data, offset + 16)


def textured_tile(source):
    (source / "bands.png").write_bytes(stripes())
    (source / "finish.mtl").write_text("newmtl enamel\nmap_Kd bands.png\n")
    model = source / "tile.obj"
    model.write_text("mtllib finish.mtl\no Tile\nusemtl enamel\n"
                     "v -1 -1 0\nv 1 -1 0\nv 1 1 0\nv -1 1 0\n"
                     "vt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nf 1/1 2/2 3/3 4/4\n")
    return model


def prepare(binary, root):
    with tempfile.TemporaryDirectory() as temp, Client(binary) as agent:
        model = textured_tile(Path(temp).resolve())
        edits = [dict(op="import", path=str(model)), dict(op="rename", id="1", name=NAME)]
        edits += [dict(op="add", kind="Cube", name=f"Block {i}", position=[3 + i, 0, 0])
                  for i in range(256)]
        agent.send("edit", edits=edits)
        finish = graph("ClearCoatSurface", [0.2, 0.3, 0.9])
        art = agent.send("edit", edits=[layers(
            stroke([[0.125, 0.5]], [0.9, 0.12, 0.2, 1]),
            dict(op="create", name="Glaze", live=dict(graph=finish)),
            dict(op="add_mask", layer=1), dict(op="target", layer=1, target="Mask"),
            stroke([[0.125, 0.5]], [0, 0, 0, 1]), size=SIZE)])
        assert len(art["objects"]) == 257 and art["objects"][-1]["id"] == "257"
        original = root / "portable.pentimento"
        agent.send("save", path=str(original))
        doc = metadata(original)
        assert doc["version"] == 5
        texture = doc["objects"][0]["material"]["texture"]
        assert (texture["width"], texture["height"]) == SIZE
        (root / "expected.json").write_text(json.dumps(art))
    assert not model.exists()


def revise(binary, root):
    with Client(binary) as agent:
        opened = agent.send("open", path=str(root / "portable.pentimento"))
        assert opened == json.loads((root / "expected.json").read_text())
        assert opened["objects"][0]["name"] == NAME
        sample = agent.send("sample_paint", id="1", uv=[0.125, 0.5])
        assert sample["mask"] == 0 and sample["rgba"][0] > 0.88, sample
        assert agent.send("sample_paint", id="1", uv=[0.3, 0.5])["coat"] > 0.7
        revised = agent.send("edit", edits=[
            dict(op="rename", id="257", name="Last block"),
            layers(stroke([[0.25, 0.5]], [0, 0, 0, 1]))])
        assert agent.send("undo") == opened
        assert agent.send("redo") == revised
        agent.send("save", path=str(root / "continued.pentimento"))
        (root / "revised.json").write_text(json.dumps(revised))
        agent.send("export", path=str(root / "wide.glb"))
    assert color_size(root / "wide.glb") == SIZE


def finish(binary, root):
    with Client(binary) as agent:
        art = agent.send("open", path=str(root / "continued.pentimento"))
        assert art == json.loads((root / "revised.json").read_text())
        assert art["objects"][-1]["name"] == "Last block"
        assert agent.send("sample_paint", id="1", uv=[0.25, 0.5])["mask"] == 0
        agent.send("export", path=str(root / "back.glb"))
    assert color_size(root / "back.glb") == SIZE
    print("Portable 257-object project, Unicode, original 8192-pixel map and live mask passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("--step", choices=["prepare", "revise", "finish"])
    parser.add_argument("--folder", type=Path)
    args = parser.parse_args()
    if args.step:
        if not args.folder:
            parser.error("--step requires --folder")
        args.folder.mkdir(exist_ok=True, parents=True)
        {"prepare": prepare, "revise": revise, "finish": finish}[args.step](
            args.binary, args.folder.resolve())
    else:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            prepare(args.binary, root)
            revise(args.binary, root)
            finish(args.binary, root)
