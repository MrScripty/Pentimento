"""Measure document acceptance by a local Pentimento worker using MaterialX 1.39.4.

Install the SDK separately. See docs/materialx-coverage.md for the scope, port
selection, and limitations of this probe. No network or editor is required.
"""

import argparse
from collections import Counter, defaultdict
import csv
import json
import math
import os
from pathlib import Path
import subprocess

import MaterialX as mx


def request(worker, op, **fields):
    envelope = {"version": 1, "request_id": "probe", "command": {"op": op, **fields}}
    worker.stdin.write(json.dumps(envelope) + "\n")
    worker.stdin.flush()
    reply = json.loads(worker.stdout.readline())
    if reply["request_id"] != "probe" or reply["version"] != 1:
        raise RuntimeError(reply)
    return reply


def load(worker):
    scene = {
        "materials": [{}],
        "textures": [
            {"width": 1, "height": 1, "rgba": [128, 64, 192, 255]},
            {"width": 2, "height": 1, "rgba": [255, 0, 0, 255, 0, 255, 0, 255]},
        ],
        "meshes": [
            {
                "id": 1,
                "positions": [[-10, -10, 0], [10, -10, 0], [0, 10, 0]],
                "uvs": [[0, 0], [1, 0], [0.5, 1]],
                "indices": [0, 1, 2],
            }
        ],
    }
    reply = request(
        worker,
        "load",
        scene=scene,
        images=[
            {"key": "probe.png", "texture": 0},
            {"key": "selector.png", "texture": 1},
        ],
    )
    if "error" in reply:
        raise RuntimeError(reply["error"])


value_types = {
    "matrix33",
    "matrix44",
    "float",
    "vector2",
    "vector3",
    "vector4",
    "color3",
    "color4",
    "integer",
    "boolean",
}


def resource_graph(doc, node, style):
    # At u=0.4 the closest texel is red, while linear filtering also
    # contributes green. Ignoring a binding or selecting the wrong file
    # therefore changes the measured output.
    kind = node.getType()
    category = node.getCategory()
    selector = "selector.png" if kind == "filename" else "closest"
    key = {"constant": "value", "dot": "in", "geompropvalueuniform": "default"}[
        category
    ]
    if category == "geompropvalueuniform":
        node.addInput("geomprop", "string").setValueString("resource")
        if style == "compact":
            selector = "probe.png" if kind == "filename" else "linear"
    node.addInput(key, kind).setValueString(selector)
    if style == "compact":
        node.removeAttribute("nodedef")
    image = doc.addNode("image", "texture", "color3")
    image.addInput("texcoord", "vector2").setValueString("0.4,0.5")
    if kind == "filename":
        image.setConnectedNode("file", node)
        image.addInput("filtertype", "string").setValueString("closest")
    else:
        image.addInput("file", "filename").setValueString("selector.png")
        image.setConnectedNode("filtertype", node)
    sink = doc.addNode("surface_unlit", "sink", "surfaceshader")
    sink.setConnectedNode("emission_color", image)
    return doc


def displacement_graph(doc, node, style):
    # The original mesh is at Z = 0. A shader that emits its displaced
    # world-space Z exposes a missing bind or cumulative edits numerically.
    def set_offset(leaf, kind):
        value = "0.25" if kind == "float" else "0.05,0.05,0.25"
        leaf.addInput("displacement", kind).setValueString(value)
        leaf.addInput("scale", "float").setValueString("2")

    if node.getCategory() == "displacement":
        set_offset(node, node.getNodeDef().getInput("displacement").getType())
    else:
        height = doc.addNode("displacement", "height", "displacementshader")
        set_offset(height, "float")
        if node.getCategory() == "dot":
            node.setConnectedNode("in", height)
            if style == "explicit":
                node.addInput("note", "string").setValueString("measure height")
        else:
            vector = doc.addNode("displacement", "vector", "displacementshader")
            set_offset(vector, "vector3")
            vector.getInput("scale").setValueString("4")
            node.setConnectedNode("fg", vector)
            node.setConnectedNode("bg", height)
            node.addInput("mix", "float").setValueString("0.5")
    if style == "compact":
        node.removeAttribute("nodedef")
    position = doc.addNode("position", "world", "vector3")
    position.addInput("space", "string").setValueString("world")
    depth = doc.addNode("extract", "z", "float")
    depth.setConnectedNode("in", position)
    depth.addInput("index", "integer").setValueString("2")
    surface = doc.addNode("surface_unlit", "red", "surfaceshader")
    surface.setConnectedNode("emission", depth)
    surface.addInput("emission_color", "color3").setValueString("1,0,0")
    material = doc.addNode("surfacematerial", "sink", "material")
    material.setConnectedNode("surfaceshader", surface)
    material.setConnectedNode("displacementshader", node)
    return doc


def transport_graph(doc, node, style):
    category = node.getCategory()
    if style == "compact":
        node.removeAttribute("nodedef")
    if node.getType() == "lightshader":
        lamp = node
        if category == "dot":
            lamp = doc.addNode("directional_light", "lamp", "lightshader")
            node.setConnectedNode("in", lamp)
            if style == "explicit":
                node.addInput("note", "string").setValueString("directional reference")
        color = "1,0.5,0.25"
        if category == "light":
            emission = doc.addNode("uniform_edf", "emission", "EDF")
            emission.addInput("color", "color3").setValueString(color)
            lamp.setConnectedNode("edf", emission)
            lamp.addInput("intensity", "float").setValueString("1")
            lamp.addInput("exposure", "float").setValueString("1")
        else:
            lamp.addInput("color", "color3").setValueString(color)
            local = category in ("point_light", "spot_light")
            lamp.addInput("intensity", "float").setValueString("8" if local else "2")
            if local:
                lamp.addInput("position", "vector3").setValueString("0,0,1")
                lamp.addInput("decay_rate", "float").setValueString("2")
            if category != "point_light":
                lamp.addInput("direction", "vector3").setValueString("0,0,-1")
            if category == "spot_light":
                lamp.addInput("inner_angle", "float").setValueString("0.9")
                lamp.addInput("outer_angle", "float").setValueString("0.7")
        return doc

    def fill(volume, key, coefficients):
        vdf = doc.addNode("absorption_vdf", key, "VDF")
        vdf.addInput("absorption", "vector3").setValueString(coefficients)
        volume.setConnectedNode("vdf", vdf)

    base = (
        node if category == "volume" else doc.addNode("volume", "base", "volumeshader")
    )
    fill(base, "low", "0.2,0.4,0.8")
    if category == "volumematerial":
        node.setConnectedNode("volumeshader", base)
        return doc
    if category == "dot":
        node.setConnectedNode("in", base)
        if style == "explicit":
            node.addInput("note", "string").setValueString("absorption reference")
    if category == "mix":
        second = doc.addNode("volume", "second", "volumeshader")
        fill(second, "high", "0.6,0.8,1.2")
        node.setConnectedNode("bg", base)
        node.setConnectedNode("fg", second)
        node.addInput("mix", "float").setValueString("0.25")
    sink = doc.addNode("volumematerial", "sink", "material")
    sink.setConnectedNode("volumeshader", node)
    return doc


def render_receiver(worker):
    reply = request(
        worker,
        "render",
        format="stats",
        size=[1, 1],
        samples=1,
        job={"settings": {"eye": [0, 0, 2], "vertical_fov": 1, "bounces": 0}},
    )
    if "error" in reply:
        raise RuntimeError(reply)
    return reply["result"]["mean_rgba"]


def connected_surface(doc, node):
    color = doc.addNode("constant", "albedo", "color3")
    color.addInput("value", "color3").setValueString("0.5,0.25,0.125")
    if node.getCategory() == "disney_principled":
        node.setConnectedNode("baseColor", color)
        specular = doc.addNode("constant", "level", "float")
        specular.addInput("value", "float").setValueString("0.25")
        node.setConnectedNode("specular", specular)
        node.addInput("specularTint", "float").setValueString("0.5")
        node.addInput("roughness", "float").setValueString("0.625")
        node.addInput("metallic", "float").setValueString("0.2")
        node.addInput("ior", "float").setValueString("2.0")
    else:
        diffuse = doc.addNode("oren_nayar_diffuse_bsdf", "matte", "BSDF")
        diffuse.setConnectedNode("color", color)
        diffuse.addInput("weight", "float").setValueString("0.5")
        emitter = doc.addNode("uniform_edf", "emitter", "EDF")
        emitter.addInput("color", "color3").setValueString("0.125,0.25,1")
        node.setConnectedNode("bsdf", diffuse)
        node.setConnectedNode("edf", emitter)
    return doc


def surface_probe(worker, nd, xml):
    base = [0.5, 0.25, 0.125]
    # Calibrate the dielectric response against explicit F0, independently
    # of the IOR port. The cosine of the illuminating direction is one.
    material = {
        "base_color": base + [1],
        "dielectric_f0": [0.08 * 0.25 * (0.5 + 0.5 * c) for c in base],
        "roughness": 0.625,
        "metallic": 0.2,
    }
    scene = {
        "materials": [material],
        "meshes": [
            {
                "id": 1,
                "positions": [[-2, -2, 0], [2, -2, 0], [0, 2, 0]],
                "indices": [0, 1, 2],
            }
        ],
    }
    lamp = {
        "kind": "directional",
        "direction": [0, 0, 1],
        "color": [1, 1, 1],
        "intensity": math.pi,
    }
    reply = request(
        worker,
        "load",
        scene=scene,
        lights={"sources": [lamp], "environment": [0, 0, 0]},
    )
    if "error" in reply:
        raise RuntimeError(reply)
    if nd.getName() == "ND_disney_principled":
        expected = render_receiver(worker)
        if expected[0] < 0.1:
            raise RuntimeError("Disney reference did not light the receiver")
    else:
        # At zero roughness the BSDF gives weight * base / pi, plus EDF.
        expected = [0.5 * c + e for c, e in zip(base, [0.125, 0.25, 1])] + [1]
    reply = request(
        worker, "set_materials", materials=[{"object": 1, "name": "probe", "xml": xml}]
    )
    if "error" in reply:
        raise RuntimeError(reply)
    actual = render_receiver(worker)
    if len(actual) != 4 or not all(
        math.isclose(x, y, abs_tol=1e-5) for x, y in zip(actual, expected)
    ):
        raise RuntimeError(
            f"{nd.getName()} connected expected {expected}, got {actual}"
        )
    return "accepted", ""


def transport_probe(worker, nd, xml, style):
    binding = {"xml": xml, "name": "probe"}
    category = nd.getNodeString()
    if nd.getType() == "lightshader":
        # Compare against a built-in, unoccluded lamp on the same diffuse
        # receiver. Point and spot calibration is at one unit on axis.
        scene = {
            "materials": [{"dielectric_f0": [0, 0, 0]}],
            "meshes": [
                {
                    "id": 1,
                    "positions": [[-2, -2, 0], [2, -2, 0], [0, 2, 0]],
                    "indices": [0, 1, 2],
                }
            ],
        }
        lamp = {
            "kind": "directional",
            "direction": [0, 0, 1],
            "color": [1, 0.5, 0.25],
            "intensity": 2,
        }
        if category in ("point_light", "spot_light", "light"):
            lamp = {
                "kind": "point",
                "position": [0, 0, 1],
                "color": [1, 0.5, 0.25],
                "intensity": 8 * math.pi,
            }
        if category == "light":
            binding["properties"] = {
                "pentimento:position": {"type": "vector3", "value": [0, 0, 1]}
            }
        reference = request(
            worker,
            "load",
            scene=scene,
            lights={"sources": [lamp], "environment": [0, 0, 0]},
        )
        if "error" in reference:
            raise RuntimeError(reference)
        expected = render_receiver(worker)
        if expected[0] < 0.1:
            raise RuntimeError("reference lamp did not illuminate receiver")
        reply = request(
            worker,
            "load",
            scene=scene,
            lights={"environment": [0, 0, 0]},
            materialx_lights=[binding],
        )
        tolerance = 0.0004
    else:
        # Unit-thickness convex slab against white, no surface response.
        vertices = [
            [x, y, z]
            for z in (0.5, 1.5)
            for x, y in ((-1, -1), (1, -1), (1, 1), (-1, 1))
        ]
        faces = [0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7]
        for i in range(4):
            j = (i + 1) % 4
            faces.extend([i, j, j + 4, i, j + 4, i + 4])
        scene = {
            "materials": [{}],
            "meshes": [{"id": 1, "positions": vertices, "indices": faces}],
        }
        binding["object"] = 1
        if category != "volumematerial":
            binding["name"] = "sink"
        reply = request(worker, "load", scene=scene, materials=[binding])
        expected = [
            math.exp(-(x + (0.1 if category == "mix" else 0))) for x in (0.2, 0.4, 0.8)
        ] + [1]
        tolerance = 0.00005
    if "error" in reply:
        if reply["error"]["code"] != "invalid_material":
            raise RuntimeError(reply)
        return "rejected", reply["error"]["message"]
    actual = render_receiver(worker)
    if len(actual) != 4 or not all(
        math.isclose(x, y, abs_tol=tolerance) for x, y in zip(actual, expected)
    ):
        raise RuntimeError(
            f"{nd.getName()} ({style}) expected {expected}, got {actual}"
        )
    return "accepted", ""


def graph(lib, nd, style, port):
    t = nd.getType()

    doc = mx.createDocument()
    doc.setDataLibrary(lib)
    n = doc.addNodeInstance(nd, "probe")
    if t in ("lightshader", "volumeshader") or nd.getName() == "ND_volumematerial":
        return transport_graph(doc, n, style)
    if t == "displacementshader":
        return displacement_graph(doc, n, style)
    if t in ("filename", "string"):
        return resource_graph(doc, n, style)
    if style == "connected":
        return connected_surface(doc, n)
    if style == "surface":
        return doc
    for i in nd.getActiveInputs():
        key = i.getName()
        if i.getType() == "surfaceshader":
            if key != "backsurfaceshader":
                n.setConnectedNode(
                    key, doc.addNode("surface_unlit", "leaf_" + key, "surfaceshader")
                )
            continue
        if key == "displacementshader":
            continue
        if not i.hasValueString():
            continue  # geometric binding
        if style == "compact" and key in ("fromspace", "tospace"):
            n.addInput(key, i.getType()).setValueString(
                "object" if key == "fromspace" else "world"
            )
            continue
        if (
            style == "compact"
            and i.getType() != "filename"
            and (
                i.getIsUniform()
                or i.getType() == "string"
                or key
                in (
                    "fps",
                    "note",
                    "frameoffset",
                    "layer",
                    "framerange",
                    "frameendaction",
                )
            )
        ):
            continue
        v = i.getValueString() if i.getType() != "filename" else "probe.png"
        n.addInput(key, i.getType()).setValueString(v)
    if style == "compact":
        n.removeAttribute("nodedef")
        if not n.getNodeDef() or n.getNodeDef().getName() != nd.getName():
            n.setNodeDefString(nd.getName())
    if t in value_types | {"multioutput"}:
        sink = doc.addNode("surface_unlit", "sink", "surfaceshader")
        if t in ("float", "multioutput"):
            sink.setConnectedNode("emission", n)
            if t == "multioutput":
                inp = sink.getInput("emission")
                inp.setType("float")
                inp.setOutputString(port)
        elif t in ("matrix33", "matrix44"):
            adapt = doc.addNode("determinant", "adapter", "float")
            adapt.setConnectedNode("in", n)
            sink.setConnectedNode("emission", adapt)
        elif t == "color3":
            sink.setConnectedNode("emission_color", n)
        else:
            adapt = doc.addNode("convert", "adapter", "color3")
            adapt.setConnectedNode("in", n)
            sink.setConnectedNode("emission_color", adapt)
    return doc


def probe(worker, lib, nd, style, port, output):
    kind = nd.getType()
    if kind not in value_types | {
        "multioutput",
        "surfaceshader",
        "filename",
        "string",
        "displacementshader",
        "lightshader",
        "volumeshader",
    } and nd.getName() not in ("ND_surfacematerial", "ND_volumematerial"):
        return "untested", f"No isolated output adapter for {kind}"
    xml = mx.writeToXmlString(graph(lib, nd, style, port))
    if output:
        stem = nd.getName() + ("_" + port if port else "")
        (output / style / (stem + ".mtlx")).write_text(xml, encoding="utf-8")
    # Validate the exchanged XML, including overload selection after omitting
    # defaults. A broken fixture must never count against the renderer.
    check = mx.createDocument()
    check.setDataLibrary(lib)
    mx.readFromXmlString(check, xml)
    valid, error = check.validate()
    if not valid:
        raise ValueError(f"{nd.getName()} ({style}) failed SDK validation: {error}")
    for node in check.getNodes():
        actual = node.getNodeDef()
        if not actual or node.getName() == "probe" and actual.getName() != nd.getName():
            raise ValueError(
                f"{nd.getName()} ({style}) failed overload resolution on {node.getName()}"
            )
    if kind in ("lightshader", "volumeshader") or nd.getName() == "ND_volumematerial":
        state = transport_probe(worker, nd, xml, style)
        load(worker)
        return state
    if style == "connected":
        state = surface_probe(worker, nd, xml)
        load(worker)
        return state
    root = "probe" if kind in {"surfaceshader", "material"} else "sink"
    binding = {"object": 1, "xml": xml, "name": root}
    if nd.getNodeString() == "geompropvalueuniform" and style == "compact":
        binding["properties"] = {
            "resource": {
                "type": kind,
                "value": "selector.png" if kind == "filename" else "closest",
            }
        }
    reply = request(worker, "set_materials", materials=[binding])
    if "error" in reply:
        if reply["error"]["code"] != "invalid_material":
            raise RuntimeError(reply)
        return "rejected", reply["error"]["message"]
    reply = request(
        worker,
        "render",
        format="stats",
        size=[1, 1],
        samples=1,
        job={"settings": {"eye": [0, 0, 2], "bounces": 0}},
    )
    if "error" in reply or not all(map(math.isfinite, reply["result"]["mean_rgba"])):
        raise RuntimeError(f"{nd.getName()} ({style}) failed worker sampling: {reply}")
    if kind in ("filename", "string", "displacementshader"):
        red = 1.0
        if kind == "displacementshader":
            red = 0.75 if nd.getNodeString() == "mix" else 0.5
        expected = [red, 0, 0, 1]
        actual = reply["result"]["mean_rgba"]
        if len(actual) != 4 or not all(
            math.isclose(x, y, abs_tol=1e-5) for x, y in zip(actual, expected)
        ):
            raise RuntimeError(
                f"{nd.getName()} ({style}) expected {expected}, got {actual}"
            )
    return "accepted", ""


def measure(worker, library, output):
    rows = []
    states = defaultdict(lambda: defaultdict(list))
    categories = defaultdict(set)
    for nd in sorted(library.getNodeDefs(), key=lambda n: n.getName()):
        name = nd.getName()
        core = nd.getSourceUri().endswith("stdlib_defs.mtlx")
        if not core and nd.getType() not in (
            "surfaceshader",
            "displacementshader",
            "lightshader",
            "volumeshader",
        ):
            continue
        ports = (
            [p.getName() for p in nd.getActiveOutputs()]
            if nd.getType() == "multioutput"
            else [""]
        )
        styles = ("explicit", "compact") if core else ("surface",)
        if name in ("ND_surface", "ND_disney_principled"):
            styles = ("surface", "connected")
        for style in styles:
            for port in ports:
                state, reason = probe(worker, library, nd, style, port, output)
                rows.append(
                    (name, nd.getNodeString(), nd.getType(), style, port, state, reason)
                )
                if core:
                    states[name][style].append(state)
                else:
                    print(name, style, state, reason)
        if core:
            # Count an overload as accepted only if all output ports passed
            # together under at least one of the two tested serializations.
            categories[nd.getNodeString()].add(name)
    if output:
        with (output / "results.tsv").open("w", newline="", encoding="utf-8") as stream:
            writer = csv.writer(stream, delimiter="\t")
            writer.writerow(
                ["nodedef", "category", "type", "style", "port", "result", "reason"]
            )
            writer.writerows(rows)
    summaries = {}
    for name, styles in states.items():
        if all(set(v) == {"untested"} for v in styles.values()):
            summaries[name] = "untested"
        else:
            passed = [k for k, v in styles.items() if set(v) == {"accepted"}]
            summaries[name] = (
                "both"
                if len(passed) == 2
                else (passed[0] + " only" if passed else "rejected")
            )
    counts = Counter(summaries.values())
    accepted = len(states) - counts["untested"] - counts["rejected"]
    print(
        f"MaterialX {mx.__version__} stdlib_defs.mtlx: {accepted}/{len(states) - counts['untested']} tested, {len(states)} total"
    )
    print("By definition:", dict(counts))
    missing = []
    for category, names in categories.items():
        failures = sum(summaries[n] == "rejected" for n in names)
        if failures:
            missing.append(f"{category} ({failures})")
    print("Rejected overloads:", ", ".join(sorted(missing)) or "none")
    return accepted


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path, help="Path to pentimento-render-agent")
    parser.add_argument(
        "--output",
        type=Path,
        help="Save SDK XML fixtures and results.tsv into a new directory",
    )
    parser.add_argument(
        "--minimum",
        type=int,
        default=0,
        help="Fail below this accepted stdlib definition count",
    )
    args = parser.parse_args()
    if args.output:
        args.output.mkdir(parents=True)
        for folder in ("compact", "explicit", "surface", "connected"):
            (args.output / folder).mkdir()
    library = mx.createDocument()
    mx.loadLibraries(
        mx.getDefaultDataLibraryFolders(), mx.getDefaultDataSearchPath(), library
    )
    if not library.getNodeDef("ND_surface_unlit"):
        raise RuntimeError("Missing MaterialX standard library")
    with subprocess.Popen(
        [args.worker.resolve()],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        env={**os.environ, "RAYON_NUM_THREADS": "1"},
    ) as worker:
        load(worker)
        accepted = measure(worker, library, args.output)
    if worker.returncode or accepted < args.minimum:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
