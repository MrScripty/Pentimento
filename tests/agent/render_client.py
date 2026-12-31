"""Integration checks for the local Python client, with optional display probes."""
import argparse
from array import array
import io
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bindings/python"))
from pentimento_renderer import RenderError, Worker


def load(worker, rgb):
    worker.request(
        "load",
        working_space="acescg",
        scene={
            "materials": [{"unlit": True, "base_texture": 0}],
            "textures": [{"width": 1, "height": 1, "acescg": [[*rgb, 1]]}],
            "meshes": [{
                "positions": [[-5, -5, 0], [5, -5, 0], [0, 5, 0]],
                "indices": [0, 1, 2],
                "uvs": [[0, 0], [1, 0], [0.5, 1]],
            }],
        },
    )


def job(space="acescg"):
    return {"settings": {"eye": [0, 0, 2], "bounces": 0}, "output_space": space}


def basic(worker):
    try:
        worker.linear(size=[1, 1])
    except RenderError as e:
        assert e.code == "no_scene"
    else:
        raise AssertionError("Missing scene accepted")
    load(worker, [4, -0.125, 0.25])
    _, pixels = worker.linear(size=[257, 257], samples=1, job=job())
    assert len(pixels) == 257 * 257 * 4
    assert pixels[:4].tolist() == [4, -0.125, 0.25, 1]
    worker.request("lightmap", size=[2, 2], samples=1, job=job())
    _, remixed = worker.linear("view")
    assert remixed[:4] == pixels[:4]
    data = worker.request("relight", format="exr_chunks")
    with worker.chunks(data) as blocks:
        assert next(blocks)[:4] == b"\x76\x2f\x31\x01"
    try:
        worker.request("release", handle=data["handle"])
    except RenderError as error:
        assert error.code == "invalid_handle"
    else:
        raise AssertionError("Leaked chunk handle")


def archive(worker, executable):
    expected = worker.linear("view")[1]
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "frame.exr"
        result = worker.request("archive", mix={"exposure_stops": -2})
        with worker.chunks(result) as blocks, path.open("xb") as output:
            for block in blocks:
                output.write(block)
        with Worker(executable, "--lightmap", path) as reader:
            assert not reader.request("describe")["loaded"]
            assert reader.linear("view")[1] == expected
            half = reader.linear("view", mix={"exposure_stops": -1})[1]
            assert half[:4].tolist() == [2, -0.0625, 0.125, 1]


def uploads(worker):
    # Force a second request for the last row of this texture.
    color = array("f", [-0.25, 4, 0.125, 1])
    buffers = [
        worker.upload("positions", array("f", [-5, -5, 0, 5, -5, 0, 0, 5, 0]), mesh=0),
        worker.upload("indices", array("I", [0, 1, 2]), mesh=0),
        worker.upload("uvs", array("f", [0, 0, 1, 0, 0.5, 1]), mesh=0),
        worker.upload("texture", color * (256 * 257), size=[256, 257],
                      source_space="acescg", format="rgba32f"),
    ]
    scene = {"materials": [{"unlit": True, "base_texture": 0}], "meshes": [{"id": 7}]}
    try:
        worker.request("load", scene=scene, buffers=buffers + buffers[:1])
    except RenderError as error:
        assert error.code == "invalid_request"
    else:
        raise AssertionError("Duplicate upload consumed")
    worker.request("load", scene=scene, working_space="acescg", buffers=buffers)
    _, rgba = worker.linear(size=[2, 2], samples=1, job=job())
    assert rgba == color * 4
    try:
        worker.request("load", scene=scene, buffers=buffers)
    except RenderError as error:
        assert error.code == "invalid_handle"
    else:
        raise AssertionError("Consumed upload reused")


def full_hd(worker):
    load(worker, [4, -0.125, 0.25])
    shot = job()
    shot["passes"] = True
    shot["denoise"] = True
    result = worker.request("render", format="exr_chunks", size=[1920, 1080], samples=1, job=shot)
    assert result["report"]["paths"] == 1920 * 1080
    with worker.chunks(result) as blocks:
        first = next(blocks)
        assert first[:4] == b"\x76\x2f\x31\x01"
        assert b"albedo.R\0" in first
        size = len(first) + sum(len(block) for block in blocks)
        assert size == result["byte_length"]
        print("1080p multichannel EXR", size, "bytes")


def views(worker):
    from PIL import Image
    import PyOpenColorIO as ocio
    from pentimento_renderer.ocio import install_srgb, processor, transform

    config = ocio.Config.CreateFromBuiltinConfig("studio-config-v5.0.0_aces-v2.1_ocio-v2.6")
    display, view = "sRGB - Display", "ACES 2.0 - SDR 100 nits (Rec.709)"
    cpu = processor(config, display, view)
    install_srgb(worker, cpu, view)
    values = [
        [0, 0, 0], [0.18] * 3, [1] * 3, [0.9, 0.3, 0.05],
        [4, -0.125, 0.25], [-0.5, 8, 0.125], [0.001, 0.25, 20],
    ]
    errors, codes = [], []
    for rgb in values:
        load(worker, rgb)
        expected = cpu.applyRGB(rgb)
        for space in ("acescg", "rec709", "aces2065-1"):
            shot = dict(size=[1, 1], samples=1, job=job(space))
            report, pixels = worker.linear(**shot)
            original = pixels[:]
            exact = transform(pixels, processor(config, display, view, report["output_space"]))
            assert pixels == original and exact[3] == 1
            errors.extend(abs(x - y) for x, y in zip(exact, expected))
            png = worker.preview(**shot)
            preview = Image.open(io.BytesIO(png)).getpixel((0, 0))
            codes.extend(abs(x - round(min(max(y, 0), 1) * 255)) for x, y in zip(preview, expected))
    print("Maximum OCIO float error", max(errors), "maximum preview code error", max(codes))
    assert max(errors) < 0.001 and max(codes) <= 5
    alpha = transform([0.045, 0.045, 0.045, 0.5, 1, 1, 1, 0], cpu, 1)
    assert alpha[3:].tolist() == [0.5, 0, 0, 0, 0]
    assert abs(alpha[0] - cpu.applyRGB([0.18] * 3)[0]) < 1e-5


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("worker")
    parser.add_argument("--ocio", action="store_true")
    parser.add_argument("--hd", action="store_true")
    args = parser.parse_args()
    with Worker(args.worker) as session:
        basic(session)
        archive(session, args.worker)
        uploads(session)
        if args.hd:
            full_hd(session)
        if args.ocio:
            views(session)
    print("Local Python worker passed")
