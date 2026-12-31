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


def graph(lib, nd, style, port):
    t = nd.getType()

    doc = mx.createDocument()
    doc.setDataLibrary(lib)
    n = doc.addNodeInstance(nd, "probe")
    if t == "displacementshader":
        return displacement_graph(doc, n, style)
    if t in ("filename", "string"):
        return resource_graph(doc, n, style)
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
    if (
        kind
        not in value_types
        | {"multioutput", "surfaceshader", "filename", "string", "displacementshader"}
        and nd.getName() != "ND_surfacematerial"
    ):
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
        if not core and nd.getType() not in ("surfaceshader", "displacementshader"):
            continue
        ports = (
            [p.getName() for p in nd.getActiveOutputs()]
            if nd.getType() == "multioutput"
            else [""]
        )
        for style in ("explicit", "compact") if core else ("surface",):
            for port in ports:
                state, reason = probe(worker, library, nd, style, port, output)
                rows.append(
                    (name, nd.getNodeString(), nd.getType(), style, port, state, reason)
                )
                if core:
                    states[name][style].append(state)
                else:
                    print(name, state, reason)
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
        for folder in ("compact", "explicit", "surface"):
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
