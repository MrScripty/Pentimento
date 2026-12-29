"""Render the same row of spheres with and without each surface property."""

import argparse
import os
from pathlib import Path
import subprocess
from PIL import Image, ImageChops, ImageStat

from workflow import Client
from layers import graph, stroke

KINDS = (
    "GlassSurface",
    "ClearCoatSurface",
    "GlowSurface",
    "VelvetSurface",
    "LeafSurface",
    "SkinSurface",
)
WIDTH, HEIGHT = 900, 200
COLOR = [0.18, 0.055, 0.24]


def study(binary, root, render):
    with Client(binary) as client:
        scene = client.send("inspect")
        look = scene["lighting"]
        view = dict(look["view"], field_of_view=18.924644, tone="Aces", exposure=12)
        sky = dict(look["surroundings"], kind="SoftBox", brightness=1)
        settings = dict(scene["render"], width=WIDTH, height=HEIGHT, transparent=True)
        camera = dict(target=[0, 1, 0], distance=5, yaw=0, pitch=0)
        client.send(
            "edit",
            edits=[
                dict(op="camera", camera=camera),
                dict(op="view", settings=view),
                dict(op="surroundings", settings=sky),
                dict(op="render_profile", settings=settings),
                *(
                    dict(
                        op="add",
                        kind="Sphere",
                        position=[(i - 2.5) * 1.25, 1, 0],
                        name=kind,
                    )
                    for i, kind in enumerate(KINDS)
                ),
                # Sphere UVs wrap about local Z. Rotate their equators into view.
                *(
                    dict(
                        op="transform",
                        id=str(i + 1),
                        position=[(i - 2.5) * 1.25, 1, 0],
                        rotation_xyzw=[-(0.5**0.5), 0, 0, 0.5**0.5],
                        scale=[1, 1, 1],
                    )
                    for i in range(len(KINDS))
                ),
            ],
        )
        for name in ["base", "finish", "masked"]:
            edits = []
            for i, kind in enumerate(KINDS):
                surface = graph(kind, COLOR)
                values = surface["nodes"][1]["values"]
                values.update(roughness=0.54, amount=0 if name == "base" else 1)
                if kind == "SkinSurface":
                    values.update(reach=12, spread=[1, 0.45, 0.2])
                if name == "masked":
                    # A black stripe in the live recipe mask exposes a pale
                    # strip of the ground. Both caps must retain the finish.
                    ground = graph("ClearCoatSurface", [0.7, 0.8, 0.7])
                    ground["nodes"][1]["values"].update(amount=0, roughness=0.54)
                    edits.append(dict(op="surface", id=str(i + 1), graph=ground))
                    edits.append(
                        dict(
                            op="layers",
                            id=str(i + 1),
                            size=[128, 128],
                            edits=[
                                dict(op="create", name=kind, live=dict(graph=surface)),
                                dict(op="add_mask", layer=1),
                                dict(op="target", layer=1, target="Mask"),
                                stroke([[0, 0.5], [1, 0.5]], [0, 0, 0, 1]),
                            ],
                        )
                    )
                else:
                    edits.append(dict(op="surface", id=str(i + 1), graph=surface))
            scene = client.send("edit", edits=edits)
            project = root / (name + ".pentimento")
            client.send("save", path=str(project))
            with Client(binary) as opened:
                assert opened.send("open", path=str(project)) == scene
                if name == "masked":
                    for i in range(len(KINDS)):
                        ray = dict(
                            origin=[0, 1, 5], direction=[(i - 2.5) * 1.25, 0, -5]
                        )
                        hit = opened.send("raycast", id=str(i + 1), rays=[ray])["hits"][
                            0
                        ]
                        sample = opened.send(
                            "sample_paint", id=str(i + 1), uv=hit["paint_uv"]
                        )
                        assert sample["mask"] == 0, sample
                if render == "native":
                    opened.send("render_viewport", path=str(root / (name + ".png")))
                elif render == "browser":
                    browser(project, root / (name + ".png"))


def lens(binary, root, render):
    """The glass should pass light from a stripe and enlarge it at the center."""
    with Client(binary) as client:
        scene = client.send("inspect")
        look = scene["lighting"]
        view = dict(look["view"], field_of_view=24, tone="Aces", exposure=12)
        sky = dict(look["surroundings"], kind="SoftBox", brightness=0.16)
        profile = dict(scene["render"], width=480, height=240, transparent=True)
        stripe = [0, 1, -1]
        wax = graph("SkinSurface", COLOR)
        wax["nodes"][1]["values"].update(reach=10)
        glass = graph("GlassSurface", [0.97, 0.99, 1])
        glass["nodes"][1]["values"].update(amount=1, roughness=0.01)
        edits = [
            dict(
                op="camera", camera=dict(target=[0, 1, 0], distance=3, yaw=0, pitch=0)
            ),
            dict(op="view", settings=view),
            dict(op="surroundings", settings=sky),
            dict(op="render_profile", settings=profile),
            dict(op="add", kind="Cube", name="Stripe", position=stripe),
            dict(
                op="transform",
                id="1",
                position=stripe,
                rotation_xyzw=[0, 0, 0, 1],
                scale=[0.14, 1.2, 0.05],
            ),
            dict(op="surface", id="1", graph=graph("GlowSurface", [1, 0.003, 0.003])),
            dict(op="add", kind="Sphere", name="Candle", position=[0.98, 1, 0]),
            dict(op="surface", id="2", graph=wax),
        ]
        for name in ["stripe", "lens"]:
            client.send("edit", edits=edits)
            path = root / (name + ".pentimento")
            client.send("save", path=str(path))
            output = root / (name + ".png")
            if render == "native":
                client.send("render_viewport", path=str(output))
            elif render == "browser":
                browser(path, output)
            edits = [
                dict(op="add", kind="Sphere", name="Glass", position=[0, 1, 0]),
                dict(op="surface", id="3", graph=glass),
            ]


def refraction(root):
    def red_width(name):
        image = Image.open(root / (name + ".png")).convert("RGB")
        assert image.size == (480, 240)
        return sum(
            r > g + 65 and r > b + 65
            for r, g, b in (image.getpixel((x, 120)) for x in range(145, 335))
        )

    bare = red_width("stripe")
    glass = red_width("lens")
    print("Stripe width in pixels, bare and through glass", bare, glass, flush=True)
    assert bare > 6 and glass >= 1.2 * bare
    image = Image.open(root / "lens.png").convert("RGBA")
    assert image.getpixel((10, 120))[3] == 0
    # The backdrop has zero radiance here, but studio reflections remain.
    top = image.crop((207, 45, 215, 65))
    bottom = image.crop((207, 120, 215, 140))
    assert min(ImageStat.Stat(top).mean[:3]) > max(ImageStat.Stat(bottom).mean[:3]) + 10
    assert top.getchannel("A").getextrema() == (255, 255)


def browser(project, output):
    subprocess.run(
        ["node", "tests/browser/workflow.mjs"],
        env=dict(os.environ, INPUT_PROJECT=str(project), OUTPUT_VIEWPORT=str(output)),
        check=True,
        timeout=180,
    )


def check(root):
    base = Image.open(root / "base.png").convert("RGBA")
    finish = Image.open(root / "finish.png").convert("RGBA")
    masked = Image.open(root / "masked.png").convert("RGBA")
    assert base.size == finish.size == masked.size == (WIDTH, HEIGHT)
    for image in [base, finish, masked]:
        assert image.getpixel((10, 10))[3] == 0
        assert image.getpixel((75, 100))[3] == 255
    assert min(ImageStat.Stat(finish.crop((60, 50, 80, 65))).mean[:3]) > 15
    paint = ImageChops.difference(masked.convert("RGB"), finish.convert("RGB"))
    delta = ImageChops.difference(base.convert("RGB"), finish.convert("RGB"))
    weak = []
    for i, kind in enumerate(KINDS):
        bounds = i * 150 + 8, 25, (i + 1) * 150 - 8, 175
        change = delta.crop(bounds)
        error = max(ImageStat.Stat(change).mean)
        r, g, b = change.split()
        changed = sum(ImageChops.lighter(r, ImageChops.lighter(g, b)).histogram()[5:])
        print(
            kind,
            "changed pixels",
            changed,
            "mean absolute difference",
            round(error, 3),
            flush=True,
        )
        center = i * 150 + 75
        band = max(ImageStat.Stat(paint.crop((center - 25, 96, center + 25, 104))).mean)
        top = max(ImageStat.Stat(paint.crop((center - 16, 60, center + 16, 68))).mean)
        print(
            kind,
            "mask stripe",
            round(band, 2),
            "unmasked cap",
            round(top, 2),
            flush=True,
        )
        if changed < 70 or error < 0.2 or band < 12 or top > 9:
            weak.append(kind)
    assert not weak, weak


def compare(root, reference):
    for name in ["base", "finish", "masked", "stripe", "lens"]:
        first = Image.open(reference / (name + ".png")).convert("RGBA")
        second = Image.open(root / (name + ".png")).convert("RGBA")
        assert first.size == second.size
        delta = ImageChops.difference(first, second)
        mean = max(ImageStat.Stat(delta).mean)
        # Drivers disagree on the coverage of a few silhouette samples.
        outliers = max(sum(channel.histogram()[17:]) for channel in delta.split())
        print(name, "maximum channel mean", round(mean, 3), "pixels above 16", outliers)
        assert mean <= 2 and outliers < first.width * first.height * 0.005


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("root", type=Path)
    parser.add_argument(
        "--render",
        choices=["native", "browser", "verify"],
        default="native",
        help="Choose the native or browser renderer, or verify existing captures.",
    )
    parser.add_argument("--compare", type=Path, help="Folder with reference captures")
    args = parser.parse_args()
    root = args.root.resolve()
    if args.render != "verify":
        root.mkdir(parents=True, exist_ok=True)
        study(args.binary, root, args.render)
        lens(args.binary, root, args.render)
    check(root)
    refraction(root)
    if args.compare:
        compare(root, args.compare)
