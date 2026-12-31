"""Optional direct-light check with Blender's Cycles CPU and a rectangular form factor."""

import argparse
import hashlib
import json
from math import pi, radians, tan
import os
from pathlib import Path
import sys
import tempfile

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "bindings/python"))
from pentimento_renderer import Worker

WIDTH, HEIGHT = 96, 64
EYE, FOV = 2.0, 50.0
COLOR = (0.7, 0.45, 0.2)
WALL = (-3., 3., -3., 3., 0.)
BLOCKER = (-0.23, 0.24, -0.29, 0.15, 2.3)
LIGHT = (-0.84, 0.54, -0.44, 0.64, 3.5)
RADIANCE = 25.0
SAMPLES = 256
NOISY = 4


def analytic():
    """Projected solid angle divided by pi, averaged over 4x4 subpixel centers."""
    step = 2 * EYE * tan(radians(FOV / 2)) / HEIGHT
    y, x = np.mgrid[:HEIGHT * 4, :WIDTH * 4]
    x = ((x + 0.5) / 4 - WIDTH / 2) * step
    y = (HEIGHT / 2 - (y + 0.5) / 4) * step
    h = LIGHT[4]

    # div((x,y)/(2*(h²+x²+y²))) = h²/(h²+x²+y²)². Integrate
    # along each edge to obtain the exact irradiance for a point on the wall.
    def edge(a, lo, hi):
        d = np.hypot(a, h)
        return a * (np.arctan(hi / d) - np.arctan(lo / d)) / (2 * d)

    def integral(left, right, bottom, top):
        return (edge(right, bottom, top) - edge(left, bottom, top)
                + edge(top, left, right) - edge(bottom, left, right))

    # Perspective-project the blocker from each receiver to the light plane.
    full = [a - p for a, p in zip(LIGHT, (x, x, y, y))]
    shadow = [(a - p) * h / BLOCKER[4] for a, p in zip(BLOCKER, (x, x, y, y))]
    horizontal = np.clip(shadow[:2], full[0], full[1])
    vertical = np.clip(shadow[2:], full[2], full[3])
    blocked = integral(*horizontal, *vertical)
    intensity = (integral(*full) - blocked) * RADIANCE / pi
    return intensity.reshape(HEIGHT, 4, WIDTH, 4).mean(axis=(1, 3))[:, :, None] * COLOR


def rgb(rgba):
    pixels = np.asarray(rgba).reshape(HEIGHT, WIDTH, 4)
    if not np.isfinite(pixels).all() or not np.allclose(pixels[:, :, 3], 1):
        raise ValueError("Expected finite, opaque pixels throughout the frame")
    return pixels[:, :, :3].copy()


def pentimento(agent, sampler):
    def mesh(key, bounds):
        a, b, c, d, z = bounds
        return dict(id=key, material=key - 1, indices=[0, 1, 2, 0, 2, 3],
                    positions=[[a, c, z], [b, c, z], [b, d, z], [a, d, z]])

    scene = dict(
        meshes=[mesh(1, WALL), mesh(2, BLOCKER), mesh(3, LIGHT)],
        materials=[{}, {"base_color": [0, 0, 0, 1]}, {"emission": [RADIANCE] * 3}],
    )
    shader = f"""<materialx version="1.39">
      <oren_nayar_diffuse_bsdf name="diffuse" type="BSDF">
        <input name="color" type="color3" value="{','.join(map(str, COLOR))}"/>
        <input name="roughness" type="float" value="0"/>
      </oren_nayar_diffuse_bsdf>
      <surface name="wall" type="surfaceshader">
        <input name="bsdf" type="BSDF" nodename="diffuse"/>
      </surface>
    </materialx>"""
    job = dict(device="cpu", output_space="rec709", view=dict(sampler=sampler),
               settings=dict(eye=[0, 0, EYE], target=[0, 0, 0], vertical_fov=FOV,
                             bounces=0, seed=132, denoise=False))
    with Worker(agent) as worker:
        worker.request("load", working_space="rec709", scene=scene,
                       lights={"environment": [0, 0, 0]},
                       materials=[dict(object=1, xml=shader, name="wall")])

        def render(samples, denoise=False):
            _, pixels = worker.linear(size=[WIDTH, HEIGHT], samples=samples,
                                      job={**job, "denoise": denoise})
            return rgb(pixels)

        return render(SAMPLES), render(NOISY), render(NOISY, True)


def blender(bpy, folder, noisy):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    render = scene.render
    render.engine = "CYCLES"
    render.resolution_x, render.resolution_y = WIDTH, HEIGHT
    render.resolution_percentage = 100
    render.threads_mode, render.threads = "FIXED", 4
    render.image_settings.file_format = "OPEN_EXR"
    render.image_settings.color_depth = "32"
    render.image_settings.exr_codec = "ZIP"
    scene.cycles.device = "CPU"
    scene.cycles.samples = SAMPLES
    scene.cycles.max_bounces = 0
    scene.cycles.pixel_filter_type = "BOX"
    scene.cycles.use_adaptive_sampling = False
    scene.cycles.use_denoising = False
    scene.world = bpy.data.worlds.new("Black")
    scene.world.color = (0, 0, 0)
    camera = bpy.data.cameras.new("Pinhole")
    camera.sensor_fit = "VERTICAL"
    camera.sensor_height = 24.
    camera.lens = 12. / tan(radians(FOV / 2))
    scene.camera = bpy.data.objects.new("Camera", camera)
    scene.collection.objects.link(scene.camera)
    scene.camera.location.z = EYE

    def plane(bounds, color, emission=False):
        x0, x1, y0, y1, z = bounds
        bpy.ops.mesh.primitive_plane_add(size=1, location=((x0 + x1) / 2, (y0 + y1) / 2, z))
        obj = bpy.context.active_object
        obj.scale = (x1 - x0, y1 - y0, 1)
        mat = bpy.data.materials.new("Surface")
        obj.data.materials.append(mat)
        mat.use_nodes = True
        tree = mat.node_tree
        tree.nodes.clear()
        node = tree.nodes.new("ShaderNodeEmission" if emission else "ShaderNodeBsdfDiffuse")
        node.inputs["Color"].default_value = (*color, 1.)
        if emission:
            node.inputs["Strength"].default_value = RADIANCE
        else:
            node.inputs["Roughness"].default_value = 0.
        output = tree.nodes.new("ShaderNodeOutputMaterial")
        tree.links.new(node.outputs[0], output.inputs["Surface"])

    plane(WALL, COLOR)
    plane(BLOCKER, (0., 0., 0.))
    plane(LIGHT, (1., 1., 1.), emission=True)

    def extract(name):
        render.filepath = str(folder / name)
        bpy.ops.render.render(write_still=True)
        image = bpy.data.images.load(render.filepath)
        # Blender's internal image storage starts at the bottom row.
        return rgb(image.pixels[:])[::-1]

    cycles = extract("cycles.exr")
    # Use the compositor's Open Image Denoise on the exact Pentimento input.
    image = bpy.data.images.new("Raw", width=WIDTH, height=HEIGHT, float_buffer=True)
    rgba = np.ones((HEIGHT, WIDTH, 4), dtype=np.float32)
    rgba[:, :, :3] = noisy[::-1]
    image.pixels.foreach_set(rgba.ravel())
    image.update()
    scene.cycles.samples = 1
    scene.use_nodes = True
    tree = scene.node_tree
    tree.nodes.clear()
    source = tree.nodes.new("CompositorNodeImage")
    source.image = image
    denoise = tree.nodes.new("CompositorNodeDenoise")
    denoise.use_hdr = True
    output = tree.nodes.new("CompositorNodeComposite")
    # First bypass the filter to catch any implicit color conversion,
    # incorrect row ordering or precision loss on the compositor route.
    bypass = tree.links.new(source.outputs["Image"], output.inputs["Image"])
    if not np.array_equal(extract("input.exr"), noisy):
        raise ValueError("Blender changed the noisy input before filtering")
    tree.links.remove(bypass)
    tree.links.new(source.outputs["Image"], denoise.inputs["Image"])
    tree.links.new(denoise.outputs["Image"], output.inputs["Image"])
    oidn = extract("oidn.exr")
    if np.array_equal(oidn, noisy):
        raise ValueError("Blender's denoise node passed through the noisy image")
    return cycles, oidn


def metrics(actual, reference):
    error = actual - reference
    return dict(rmse=float(np.mean(error ** 2) ** 0.5), bias=float(np.mean(error)),
                relative_l1=float(np.abs(error).sum() / np.abs(reference).sum()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("agent", type=Path)
    parser.add_argument("--sampler", choices=("independent", "halton"), default="independent")
    args = parser.parse_args()
    agent_hash = hashlib.sha256(args.agent.read_bytes()).hexdigest()
    reference = analytic()
    direct, noisy, filtered = pentimento(args.agent.resolve(), args.sampler)
    with tempfile.TemporaryDirectory() as directory:
        for key in ("HOME", "TMPDIR", "XDG_CACHE_HOME", "XDG_CONFIG_HOME"):
            os.environ[key] = directory
        import bpy
        cycles, oidn = blender(bpy, Path(directory), noisy)
    results = dict(sampler=args.sampler, blender=bpy.app.version_string, numpy=np.__version__,
                   agent_sha256=agent_hash,
                   pentimento_vs_cycles=metrics(direct, cycles),
                   pentimento_vs_integral=metrics(direct, reference),
                   cycles_vs_integral=metrics(cycles, reference),
                   noisy_vs_integral=metrics(noisy, reference),
                   native_vs_integral=metrics(filtered, reference),
                   oidn_vs_integral=metrics(oidn, reference))
    print(json.dumps(results, indent=2))
    for key in ("pentimento_vs_cycles", "pentimento_vs_integral", "cycles_vs_integral"):
        if results[key]["relative_l1"] > 0.05:
            raise SystemExit(f"Unexpected direct-light error in {key}")
    for key in ("native_vs_integral", "oidn_vs_integral"):
        if results[key]["rmse"] >= results["noisy_vs_integral"]["rmse"]:
            raise SystemExit(f"Filtering did not reduce error in {key}")


if __name__ == "__main__":
    main()
