"""Check the agent's self-description, change notices and recovery guidance.

The installed-binary smoke test uses only the Python standard library.
Pass --validate in a development environment with jsonschema installed to
also check actual wire messages against the published JSON Schema documents.
"""
import argparse
import json
import subprocess
from pathlib import Path
import tempfile

from workflow import Client

MESSAGES = ("request", "response", "progress", "cancellation")


def published(binary):
    def output(*args):
        return subprocess.check_output([binary, *args], timeout=30).decode("utf-8")

    assert "(API v1)" in output("--version")
    schemas = {key: json.loads(output("--schema", key)) for key in MESSAGES}
    assert json.loads(output("--schema")) == schemas["request"]
    with Client(binary) as agent:
        for subject, schema in schemas.items():
            assert schema["$schema"].endswith("/draft/2020-12/schema")
            assert schema["properties"]["version"]["const"] == 1
            assert agent.send("schema", subject=subject) == dict(
                kind="schema", subject=subject, schema=schema)
        assert agent.revision == "0" and "changes" not in agent.last_response
        assert agent.send("schema")["schema"] == schemas["request"]
        advertised = agent.send("describe")
        definitions = schemas["request"]["$defs"]
        for label, name in (("commands", "Command"), ("edits", "Edit"),
                            ("animation_edits", "AnimationEdit"),
                            ("layer_edits", "LayerEdit"), ("canvas_edits", "CanvasEdit"),
                            ("sculpt_actions", "SculptAction")):
            variants = definitions[name]["oneOf"]
            keys = [variant["properties"]["op"]["const"] for variant in variants]
            assert sorted(advertised[label]) == sorted(keys), (name, keys)
            assert all(variant["additionalProperties"] is False for variant in variants)
        actions = definitions["ModelAction"]["oneOf"]
        expected = [name for action in actions for name in (
            action["enum"] if "enum" in action else [action["const"]])]
        assert sorted(advertised["model_actions"]) == sorted(expected)
        operations = definitions["ModelOperation"]["oneOf"]
        assert sorted(advertised["model_operations"]) == sorted(v["required"][0] for v in operations)
        catalog = agent.send("material_nodes")
        assert catalog["nodes"] and catalog["masks"] and catalog["mask_shape"]
        for op, member in (("surface", "graph"), ("pose", "cursor"), ("rig", "rig"),
                           ("vertex_colors", "colors"), ("medium", "settings")):
            variant = next(v for v in definitions["Edit"]["oneOf"]
                           if v["properties"]["op"]["const"] == op)
            assert member in variant["required"]
            edit = dict(op=op) if op == "medium" else dict(op=op, id="1")
            failure = agent.send("edit", edits=[edit], error="invalid_request")
            assert failure["recovery"] == "correct_request"
    return schemas


def notices(binary, root, validators):
    with Client(binary) as agent:
        def exchange(op, **data):
            result = agent.send(op, **data)
            if validators:
                validators["request"].validate(agent.last_request)
                validators["response"].validate(agent.last_response)
            return result

        def changes():
            return agent.last_response["changes"]

        exchange("describe")
        initial = exchange("inspect")
        assert "changes" not in agent.last_response
        create = [dict(op="add", kind="Cube", name="A", position=[0, 0, 0]),
                  dict(op="add", kind="Sphere", name="B", position=[2, 0, 0]),
                  dict(op="point_light", lumens=120, position=[1, 2, 3], srgb=[1, 1, 1])]
        plan = exchange("edit", edits=create, dry_run=True)
        proposed = changes()
        assert proposed["objects"] == dict(added=["1", "2"], updated=[], removed=[])
        assert proposed["lights"] == dict(added=[1], updated=[], removed=[])
        assert proposed["look"] and not proposed["camera"] and not proposed["projection"]
        assert agent.revision == "0" and not agent.unsaved and not agent.last_response["can_undo"]
        assert exchange("inspect") == initial
        created = exchange("edit", edits=create)
        assert changes() == proposed and created == dict(plan, kind="scene")
        assert agent.revision == "1" and agent.unsaved
        exchange("geometry", id="1")
        agent.send("sample_animation", id="1", error="invalid_request")
        exchange("sample_animation", id="1", cursor=None, error="invalid_request")
        exchange("polygons", id="1")
        file = exchange("render_animation", targets=[], range=dict(frames=1, fps=23.976),
                        profile=dict(width=16, height=12, samples=1), path=str(root / "curve.png"))
        assert file["files"] == [str(root / "curve-000001.png")]
        assert agent.revision == "1" and "changes" not in agent.last_response
        hit = exchange("raycast", rays=[dict(origin=[0.2, 0.15, 3], direction=[0, 0, -1])])["hits"][0]
        stroke = dict(op="surface_stroke", stroke=dict(samples=[hit["sample"]], radius=0.2,
                      dynamics=dict(tip="Bristle"), channels=dict(roughness=0.3, height=0.005)))
        exchange("edit", edits=[dict(op="layers", id=hit["id"], size=[64, 64],
                                     edits=[stroke])], dry_run=True)
        assert changes()["objects"]["updated"] == ["1"] and agent.revision == "1"
        move = dict(op="move", id="1", position=[1, 0, 0])
        rejected = exchange("edit", edits=[move, dict(move, id="3")], error="rejected_edit")
        assert rejected["edit_index"] == 1 and rejected["recovery"] == "revise_batch"
        assert exchange("edit", edits=[move], revision="0",
                        error="stale_revision")["recovery"] == "inspect_and_replan"
        assert exchange("inspect") == created
        light = created["lighting"]["sources"][0]["light"]
        shot = dict(op="camera", camera=dict(initial["camera"], distance=4))
        edits = [move, dict(op="delete", id="2"), shot,
                 dict(op="light", id=1, light=dict(light, name="Rim"))]
        revised = exchange("edit", edits=edits)
        modified = changes()
        assert modified["objects"] == dict(added=[], updated=["1"], removed=["2"])
        assert modified["lights"] == dict(added=[], updated=[1], removed=[])
        assert modified["look"] and modified["camera"] and not modified["project_replaced"]
        assert exchange("undo") == created
        assert changes()["objects"] == dict(added=["2"], updated=["1"], removed=[])
        assert exchange("redo") == revised and changes() == modified
        exchange("edit", edits=[dict(op="delete_light", id=1)])
        assert changes()["lights"]["removed"] == [1]
        assert exchange("new", error="unsaved_changes")["recovery"] == "save_before_replacing"
        path = str(root / "example.pentimento")
        exchange("save", path=path)
        assert not agent.unsaved and "changes" not in agent.last_response
        assert exchange("new") == initial and changes()["project_replaced"]
        exchange("open", path=path)
        assert changes()["project_replaced"] and not agent.last_response["can_undo"]
        assert exchange("undo", error="empty_history")["recovery"] == "inspect_history"
        edit = dict(op="paint", id="1", uv=[0.5, 0.5], radius=8, size=32, rgba=[1, 0, 0, 1])
        exchange("edit", edits=[edit])
        exchange("sample_paint", id="1", uv=edit["uv"])
        exchange("clear_history")
        assert not agent.last_response["can_undo"] and agent.unsaved
        assert all(not ids for ids in changes()["objects"].values())
        joint = dict(op="joint", name="Root", position=[0, 0, 0], radius=1)
        key = dict(op="key", clip="Up", seconds=0, target=dict(property="translation", bone=0),
                   values=[0, 1, 0], interpolation="cubic_spline")
        exchange("edit", edits=[dict(op="animate", id="1", edit=e) for e in [joint, key]])
        sample = exchange("sample_animation", id="1", cursor=dict(clip="Up", seconds=1),
                          include_tracks=True)
        assert sample["joints"][0]["local"]["translation"] == [0, 1, 0]
        skin = exchange("sample_skin", id="1", indices=[0, 1])
        assert skin["vertices"][0]["weights"] == [dict(joint=0, weight=1)]
        assert sample["tracks"][0]["times"] == [0] and "changes" not in agent.last_response
        exchange("sample_animation", id="1", cursor=None)
        child = dict(joint, parent=0, radius=2, name="Tip")
        exchange("edit", edits=[dict(op="animate", id="1", edit=child)])
        preview = exchange("preview_weights", id="1",
                           brush=dict(source=0, destination=1, center=[0, 0, 0], radius=2, amount=0.5))
        assert preview["affected"] > 0 and "changes" not in agent.last_response
        exchange("undo")
        exchange("undo")
        picture = str(root / "frame.png")
        settings = dict(width=8, height=9, samples=1)
        exchange("render", path=picture, settings=settings)
        conflict = exchange("render_project", path=picture, error="file_error")
        exchange("render", path=picture, settings=settings, replace=conflict["conflicts"])
        assert "changes" not in agent.last_response
        out = str(root / "art.glb")
        exchange("export", path=out)
        conflict = exchange("export", path=out, error="file_error")
        assert conflict["conflicts"] == [out] and conflict["recovery"] == "review_destinations"


def validate_stream(binary, validators):
    add = dict(op="add", name="Study", kind="Cube", position=[0, 0, 0])
    request = dict(version=1, request_id="a", command=dict(op="edit", edits=[add]))
    validators["request"].validate(request)
    assert not validators["request"].is_valid(dict(request, version=2))
    assert not validators["request"].is_valid(dict(request, typo=False))
    validators["cancellation"].validate(dict(version=1, cancel="a"))
    assert not validators["cancellation"].is_valid(dict(version=1, cancel=4))
    output = subprocess.check_output([binary, "--stream"], input=json.dumps(request) + "\n",
                                     text=True, timeout=20)
    *events, response = map(json.loads, output.splitlines())
    assert events and "Ok" in response["result"]
    for progress in events:
        validators["progress"].validate(progress)
    validators["response"].validate(response)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("--validate", action="store_true")
    args = parser.parse_args()
    documents = published(args.binary)
    checks = {}
    if args.validate:
        from jsonschema import Draft202012Validator
        for key, doc in documents.items():
            Draft202012Validator.check_schema(doc)
            checks[key] = Draft202012Validator(doc)
        validate_stream(args.binary, checks)
    with tempfile.TemporaryDirectory() as directory:
        notices(args.binary, Path(directory).resolve(), checks)
    print("Published contracts, planning, changes, history and recovery actions passed")
