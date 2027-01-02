"""Exercise animated geometry through the public API and a process restart."""
import json
from math import isclose
from pathlib import Path
import sys
import tempfile

from layers import layers
from workflow import Client


def sample(binary, root, *, reimport=True):
    clip = "Lift"
    cursor = dict(clip=clip, seconds=0.5)
    path = root / "animated.pentimento"
    glb = root / "animated.glb"
    with Client(binary) as client:
        client.send("edit", edits=[dict(op="add", kind="Cube", position=[0, 0, 0], name="Block")])
        bind = client.send("geometry", id="1")["positions"]
        # Top vertices follow a child joint. An independent shape key
        # stretches them sideways, starting a quarter second later.
        n = len(bind)
        rig = dict(
            bones=[dict(name="base"), dict(name="top", parent=0)],
            joints=[[1, 0, 0, 0] if y > 0 else [0, 0, 0, 0] for x, y, z in bind],
            weights=[[1, 0, 0, 0]] * n,
            shapes=[dict(name="Lean", deltas=[[0.75, 0, 0] if y > 0 else [0, 0, 0] for x, y, z in bind])],
            clips=[dict(name=clip, tracks=[
                dict(target=dict(property="translation", bone=1), times=[0, 1], values=[0, 0, 0, 0, 2, 0]),
                dict(target=dict(property="weights"), times=[0.25, 1], values=[0, 1]),
            ])],
        )
        setup = dict(op="rig", id="1", rig=rig)
        pose = dict(op="pose", id="1", cursor=cursor)
        bad = dict(setup, rig=dict(rig, weights=[[1, 0, 0, 0]]))
        client.send("edit", edits=[bad], error="rejected_edit")
        assert client.send("geometry", id="1")["rig"] is None
        scene = client.send("edit", edits=[setup, pose])
        geometry = client.send("geometry", id="1")
        assert geometry["bind"] == bind
        assert scene["objects"][0]["cursor"] == cursor
        for (x, y, z), (a, b, c) in zip(bind, geometry["positions"], strict=True):
            assert isclose(a, x + (0.25 if y > 0 else 0), abs_tol=1e-6)
            assert isclose(b, y + (1 if y > 0 else 0), abs_tol=1e-6)
            assert c == z
        assert client.send("undo")["objects"][0]["clips"] == []
        assert client.send("redo") == scene
        client.send("save", path=str(path))
        client.send("render", path=str(root / "before.png"), settings=dict(width=96, height=96))
    with Client(binary) as client:
        assert client.send("open", path=str(path)) == scene
        assert client.send("geometry", id="1") == geometry
        client.send("render", path=str(root / "after.png"), settings=dict(width=96, height=96))
        assert (root / "before.png").read_bytes() == (root / "after.png").read_bytes()
        end = dict(pose, cursor=dict(clip=clip, seconds=1))
        client.send("edit", edits=[end])
        final = client.send("geometry", id="1")["positions"]
        assert final != geometry["positions"]
        client.send("edit", edits=[pose])
        assert client.send("geometry", id="1") == geometry
        client.send("export", path=str(glb))
        data = glb.read_bytes()
        info = json.loads(data[20:20 + int.from_bytes(data[12:16], "little")])
        assert len(info["skins"][0]["joints"]) == 2
        assert info["meshes"][0]["extras"]["targetNames"] == ["Lean"]
        assert len(info["animations"][0]["channels"]) == 2
        # The timeline stands in the middle of the clip. Other programs would take
        # that for the rest pose, and so would every channel that a clip leaves out.
        assert info["meshes"][0]["weights"] == [0]
        top = info["nodes"][info["skins"][0]["joints"][1]]
        assert top["translation"] == [0, 0, 0], top
        client.send("edit", edits=[dict(op="rig", id="1", rig=None)])
        frozen = client.send("geometry", id="1")
        assert frozen["rig"] is None and frozen["positions"] == geometry["positions"]
    if reimport:
        with Client(binary) as client:
            opened = client.send("edit", edits=[dict(op="import", path=str(glb))])
            obj = opened["objects"][0]
            assert obj["clips"] == [clip], obj
            restored = client.send("geometry", id=obj["id"])
            assert restored["rig"]["shapes"][0]["name"] == "Lean"
            assert restored["positions"] == bind
            client.send("edit", edits=[dict(pose, id=obj["id"])])
            assert client.send("geometry", id=obj["id"])["positions"] == geometry["positions"]
            client.send("edit", edits=[dict(end, id=obj["id"])])
            assert client.send("geometry", id=obj["id"])["positions"] == final
            client.send("save", path=str(root / "reimported.pentimento"))
        glb.unlink()
        with Client(binary) as client:
            client.send("open", path=str(root / "reimported.pentimento"))
            client.send("edit", edits=[dict(pose, id=obj["id"])])
            assert client.send("geometry", id=obj["id"])["positions"] == geometry["positions"]


def materials(binary, root):
    """A pattern keeps its place on a surface that a pose moves."""
    clouds = dict(nodes=[dict(id=1, kind="Material"), dict(id=2, kind="Noise", values=dict(size=20))],
                  links=[dict(output="color", input="color", **{"from": 2, "to": 1})])
    clip = "Move"
    pose = dict(op="pose", id="1", cursor=dict(clip=clip, seconds=1))
    uvs = [[u / 8, v / 8] for u in range(1, 8) for v in range(1, 8)]
    with Client(binary) as client:
        client.send("edit", edits=[
            dict(op="add", kind="Cube", position=[0, 0, 0], name="Block"),
            layers(dict(op="create", name="Clouds", live=dict(graph=clouds)), size=[64, 64])])
        bind = client.send("geometry", id="1")["positions"]
        rig = dict(
            bones=[dict(name="base")], joints=[[0, 0, 0, 0]] * len(bind),
            weights=[[1, 0, 0, 0]] * len(bind),
            clips=[dict(name=clip, tracks=[
                dict(target=dict(property="translation", bone=0), times=[0, 1], values=[0, 0, 0, 0, 2, 0])])])

        def colors():
            return [client.send("sample_paint", id="1", uv=uv)["rgba"] for uv in uvs]

        def picture(name):
            client.send("render_project", path=str(root / name))
            return (root / name).read_bytes()

        rest = colors()
        assert len({tuple(c) for c in rest}) > 10
        still = picture("rest.png")
        client.send("edit", edits=[dict(op="rig", id="1", rig=rig), pose])
        assert colors() == rest
        assert picture("moved.png") != still
        # The joint lifts what stands lower, so nothing has moved in the end.
        client.send("edit", edits=[dict(op="move", id="1", position=[0, -2, 0])])
        assert picture("same.png") == still
        client.send("edit", edits=[layers(dict(op="bake", layer=1))])
        assert colors() == rest


def authoring(binary, root):
    """Build and amend an animation through individual operations."""
    def edit(op, **fields):
        return dict(op="animate", id="1", edit=dict(op=op, **fields))

    def key(seconds, values, target, **fields):
        return edit("key", clip="Jump", seconds=seconds, values=values, target=target, **fields)

    with Client(binary) as client:
        client.send("edit", edits=[dict(op="add", kind="Cube", name="Seed", position=[0, 0, 0])])
        bind = client.send("geometry", id="1")["positions"]
        joint = edit("joint", name="Stem", position=[0, 0, 0], radius=1)
        child = edit("joint", name="Tip", parent=0, position=[0, 0.5, 0], radius=1)
        shape = edit("shape", name="Stretch", center=[0, 0.5, 0], radius=1, offset=[0.5, 0, 0])
        move = dict(property="translation", bone=1)
        morph = dict(property="weights")
        client.send("edit", edits=[joint, child, shape, key(0, [0, 0.5, 0], move),
                                  key(1, [0, 1.5, 0], move), key(0, [0], morph, interpolation="cubic_spline"),
                                  key(1, [1], morph), edit("shape", name="Side", center=[0, 0, 0],
                                                          radius=1, offset=[0, 0, 1])])
        old = client.send("geometry", id="1")
        assert old["rig"]["clips"][0]["tracks"][1]["values"] == [0] * 8 + [1, 0, 0, 0]
        assert old["positions"] != bind
        for i, (_, y, _) in enumerate(bind):
            assert (old["positions"][i] != bind[i]) == (y > 0)
        client.send("edit", edits=[key(0.5, [0.5, 1], morph), key(1, [0], morph)], error="rejected_edit")
        assert client.send("geometry", id="1") == old
        client.send("edit", edits=[key(0.5, [0.5, 1], morph), key(0.5, [0.25, 1], morph)])
        assert client.send("geometry", id="1")["rig"]["clips"][0]["tracks"][1]["times"] == [0, 0.5, 1]
        client.send("edit", edits=[edit("delete_key", seconds=0.5, clip="Jump", target=morph),
                                  edit("rename_clip", clip="Jump", name="Hop"),
                                  dict(op="pose", id="1", cursor=dict(clip="Hop", seconds=1))])
        assert client.send("geometry", id="1")["positions"] == old["positions"]
        client.send("save", path=str(root / "hop.pentimento"))
    with Client(binary) as client:
        client.send("open", path=str(root / "hop.pentimento"))
        assert client.send("geometry", id="1")["positions"] == old["positions"]
        client.send("edit", edits=[edit("remove_clip", clip="Hop")])
        assert client.send("geometry", id="1")["positions"] == bind
        client.send("undo")
        client.send("edit", edits=[edit("freeze")])
        assert client.send("geometry", id="1")["positions"] == old["positions"]
        assert client.send("geometry", id="1")["rig"] is None



def timing(binary, root):
    """Transfer keys across neighbours and stretch an independent cubic take."""
    move = dict(property="translation", bone=0)
    size = dict(property="scale", bone=0)

    def edit(op, **fields):
        return dict(op="animate", id="1", edit=dict(op=op, clip="Slow", **fields))

    def geometry(client):
        return client.send("geometry", id="1")

    path = root / "timing.pentimento"
    glb = root / "timing.glb"
    # Each cubic key contains an incoming tangent, translation and outgoing
    # tangent. Using different nonzero values catches tuple misalignment.
    tuples = [[0, 0, 0, 0, 0, 0, 0, 4, 0],
              [1, 2, 0, 1, 1, 0, -2, 0, 0],
              [2, 0, 0, 1, 0, 0, 0, 0, 0]]
    take = dict(name="Hop", tracks=[
        dict(target=move, times=[0, 0.5, 1], values=sum(tuples, []), interpolation="cubic_spline"),
        dict(target=size, times=[0, 0.75, 1], values=[1, 1, 1, 2, 2, 2, 1, 1, 1], interpolation="step"),
    ])
    with Client(binary) as client:
        client.send("edit", edits=[
            dict(op="add", kind="Cube", name="Box", position=[0, 0, 0]),
            dict(op="rig", id="1", rig=dict(bones=[dict(name="Root")], clips=[take])),
            dict(op="pose", id="1", cursor=dict(clip="Hop", seconds=0.25)),
        ])
        old = geometry(client)
        copy = dict(op="animate", id="1", edit=dict(op="copy_clip", clip="Hop", name="Slow"))
        retime = edit("retime_clip", duration=2)
        scene = client.send("edit", edits=[copy, retime])
        assert scene["objects"][0]["cursor"] == dict(clip="Slow", seconds=0.5)
        current = geometry(client)
        assert current["positions"] == old["positions"]
        original, slow = current["rig"]["clips"]
        assert original == old["rig"]["clips"][0]
        motion, steps = slow["tracks"]
        assert motion["times"] == [0, 1, 2] and steps["times"] == [0, 1.5, 2]
        assert motion["values"] == [v if 3 <= i <= 5 else v/2 for key in tuples for i, v in enumerate(key)]
        client.send("undo")
        assert geometry(client) == old
        assert client.send("redo") == scene
        for bad in [
            copy, edit("retime_clip", duration=0), edit("retime_clip", duration=1e-40),
            edit("copy_key", seconds=0, to_seconds=1.5),
            edit("move_key", seconds=0, to_seconds=1.5),
            edit("move_key", seconds=1, to_seconds=1, target=move),
            edit("copy_key", seconds=1, to_seconds=-1, target=move),
            edit("move_key", seconds=1, to_seconds=0.5, target=size),
        ]:
            client.send("edit", edits=[bad], error="rejected_edit")
            assert geometry(client) == current
        finish = client.send("edit", edits=[
            edit("move_key", seconds=1, to_seconds=2.5, target=move),
            edit("copy_key", seconds=2.5, to_seconds=0.5, target=move),
            edit("move_key", seconds=2, to_seconds=0.25),
            edit("copy_key", seconds=0.25, to_seconds=3),
        ])
        assert finish["objects"][0]["cursor"] == dict(clip="Slow", seconds=3)
        result = geometry(client)
        source, final = result["rig"]["clips"]
        assert source == original
        a, b = final["tracks"]
        assert a["times"] == [0, 0.25, 0.5, 2.5, 3]
        assert b["times"] == [0, 0.25, 1.5, 3]
        assert a["values"] == sum((motion["values"][i*9:i*9+9] for i in [0, 2, 1, 1, 2]), [])
        assert b["values"] == [1, 1, 1] * 2 + [2, 2, 2, 1, 1, 1]
        assert client.send("undo") == scene
        assert geometry(client) == current
        assert client.send("redo") == finish
        client.send("save", path=str(path))
    with Client(binary) as client:
        assert client.send("open", path=str(path)) == finish
        assert geometry(client) == result
        client.send("export", path=str(glb))
    with Client(binary) as client:
        obj = client.send("edit", edits=[dict(op="import", path=str(glb))])["objects"][0]
        imported = client.send("geometry", id=obj["id"])
        assert imported["rig"]["clips"] == result["rig"]["clips"]


def skinning(binary, root):
    """A fifth influence spans multiple glTF joint groups without dropping any."""
    path = root / "weights.pentimento"
    glb = root / "weights.glb"

    def transfer(region, *, source=0, destination=4, amount=0.5):
        return dict(op="animate", id="1", edit=dict(op="transfer_weights", source=source,
                    destination=destination, amount=amount, region=region))

    def sample(c, indices):
        return c.send("sample_skin", id="1", indices=indices)["vertices"]

    def weights(v):
        influences = {w["joint"]: w["weight"] for w in v["weights"]}
        assert len(influences) == len(v["weights"]) and isclose(sum(influences.values()), 1.)
        return influences

    with Client(binary) as c:
        c.send("edit", edits=[dict(op="add", kind="Cube", name="Palm", position=[0, 0, 0])])
        bind = c.send("geometry", id="1")["positions"]
        n = len(bind)
        bones = [dict(name="Root")] + [dict(name=f"Child {i}", parent=0) for i in range(1, 5)]
        clip = dict(name="Bend", tracks=[dict(target=dict(property="translation", bone=4),
                                              times=[0, 1], values=[0, 0, 0, 0, 2, 0])])
        rig = dict(bones=bones, clips=[clip], joints=[[0, 1, 2, 3]]*n, weights=[[0.25]*4]*n)
        scene = c.send("edit", edits=[dict(op="rig", id="1", rig=rig),
                                      dict(op="pose", id="1", cursor=dict(clip="Bend", seconds=1))])
        hit = c.send("raycast", rays=[dict(origin=[0.1, 0.2, 2], direction=[0, 0, -1])])["hits"][0]
        corners = hit["vertices"]
        assert len(corners) == 3 and len(set(corners)) == 3
        points = sample(c, corners)
        for dim in range(3):
            coordinate = sum(p["position"][dim] * a for p, a in
                             zip(points, hit["sample"]["barycentric"], strict=True))
            assert isclose(coordinate, hit["local_position"][dim], abs_tol=1e-6)
        selected = dict(kind="vertices", indices=list(reversed(corners)))
        before = sample(c, list(range(n)))
        assert [v["bind"] for v in before] == bind
        for invalid in [
                transfer(selected, amount=0), transfer(selected, amount=1.01),
                transfer(selected, destination=0), transfer(selected, source=5),
                transfer(dict(selected, indices=[1, 1])), transfer(dict(selected, indices=[])),
                transfer(dict(selected, indices=[n])),
                transfer(dict(kind="sphere", center=[0, 0, 0], radius=0)),
                transfer(dict(kind="sphere", center=[0, 0, 0], radius=2, hardness=-1)),
                transfer(dict(kind="sphere", center=[8, 0, 0], radius=0.1))]:
            c.send("edit", edits=[transfer(selected), invalid], error="rejected_edit")
            assert sample(c, list(range(n))) == before
        c.send("sample_skin", id="1", indices=[n], error="invalid_request")
        c.send("edit", edits=[transfer(selected)])
        one = sample(c, list(range(n)))
        for i, vertex in enumerate(one):
            if i not in corners:
                assert vertex == before[i]
                continue
            assert weights(vertex) == {0: 0.125, 1: 0.25, 2: 0.25, 3: 0.25, 4: 0.125}
            assert vertex["position"][1] == bind[i][1] + 0.25
        assert c.send("undo") == scene
        assert sample(c, list(range(n))) == before
        c.send("redo")
        assert sample(c, list(range(n))) == one
        # A bind-space sphere catches all hard-edge copies of a corner,
        # even if a prior edit moved only one of them.
        center = bind[corners[0]]
        sphere = dict(kind="sphere", center=center, radius=0.125, hardness=0.25)
        brush = dict(source=1, destination=4, amount=0.5, center=center,
                     radius=sphere["radius"], hardness=sphere["hardness"])
        stats = c.send("preview_weights", id="1", brush=brush)
        assert stats["brush"] == brush and stats["vertices"] == n
        assert stats["affected"] == bind.count(center)
        assert stats["max_transfer"] == stats["mean_transfer"] == 0.125
        far = c.send("preview_weights", id="1", brush=dict(brush, center=[8, 0, 0]))
        assert far["affected"] == far["max_transfer"] == far["mean_transfer"] == 0
        for bad in (dict(destination=1), dict(hardness=1.1), dict(amount=0), dict(radius=0)):
            c.send("preview_weights", id="1", brush=dict(brush, **bad), error="invalid_request")
        assert sample(c, list(range(n))) == one
        c.send("edit", edits=[transfer(sphere, source=1)])
        after = sample(c, list(range(n)))
        for prev, vertex in zip(one, after, strict=True):
            if vertex["bind"] == center:
                assert weights(vertex)[1] == 0.125
                assert weights(vertex)[4] == weights(prev).get(4, 0) + 0.125
            else:
                assert vertex == prev
        assert len(c.send("geometry", id="1")["rig"]["joints"]) == n * 2
        c.send("save", path=str(path))
    with Client(binary) as c:
        c.send("open", path=str(path))
        assert sample(c, list(range(n))) == after
        c.send("export", path=str(glb))
    with Client(binary) as c:
        c.send("edit", edits=[dict(op="import", path=str(glb)),
                              dict(op="pose", id="1", cursor=dict(clip="Bend", seconds=1))])
        assert sample(c, list(range(n))) == after


def pose_queries(binary, root):
    """Sample a parented rig in a transformed object without moving the live cursor."""
    with Client(binary) as c:
        scene = c.send("open", path=str(root / "animated.pentimento"))
        assert scene["objects"][0]["rig"] == dict(joints=2, shapes=1)
        parent = dict(op="key", clip="Lift", seconds=0, target=dict(property="translation", bone=0),
                      values=[1, 0, 0])
        moved = c.send("edit", edits=[
            dict(op="animate", id="1", edit=parent),
            dict(op="transform", id="1", position=[10, -4, 2], scale=[2, 3, 4], rotation_xyzw=[0, 0, 1, 0]),
        ])
        revision = c.revision
        rest = c.send("sample_animation", id="1", cursor=None)
        assert "tracks" not in rest and "mesh" not in rest and rest["cursor"] is None
        assert rest["shapes"] == [dict(name="Lean", weight=0)]
        assert rest["joints"][1]["world_from_joint"][12:] == [10, -4, 2, 1]
        for time in (1, 2):
            cursor = dict(clip="Lift", seconds=time)
            sample = c.send("sample_animation", id="1", cursor=cursor, include_tracks=True)
            assert sample["cursor"] == cursor and sample["shapes"] == [dict(name="Lean", weight=1)]
            assert sample["tracks"] == c.send("geometry", id="1")["rig"]["clips"][0]["tracks"]
            base, child = sample["joints"]
            assert base["parent"] is None and base["world_from_joint"][12:] == [8, -4, 2, 1]
            assert child["name"] == "top" and child["parent"] == 0
            assert child["local"]["translation"] == [0, 2, 0]
            assert child["object_from_joint"][12:] == [1, 2, 0, 1]
            assert child["world_from_joint"][12:] == [8, -10, 2, 1]
        for cursor in [dict(clip="Lift", seconds=-1), dict(clip="Missing", seconds=0)]:
            c.send("sample_animation", id="1", cursor=cursor, error="invalid_request")
        assert c.revision == revision and c.send("inspect") == moved
        assert c.send("undo") == scene and not c.unsaved


def curves(binary, root):
    """Author tangents in scene units and verify the actual interpolated positions."""
    target = dict(property="translation", bone=1)

    def edit(op, **fields):
        return dict(op="animate", id="1", edit=dict(op=op, clip="Lift", target=target, **fields))

    def mode(interpolation):
        return edit("set_interpolation", interpolation=interpolation)

    def slopes(seconds, incoming, outgoing):
        return edit("set_tangents", seconds=seconds, incoming=[0, incoming, 0], outgoing=[0, outgoing, 0])

    def check(c, vertical):
        mesh = c.send("geometry", id="1")
        for (x, y, z), (a, b, d) in zip(mesh["bind"], mesh["positions"], strict=True):
            assert a == x and d == z
            assert isclose(b, y + (vertical if y > 0 else 0), abs_tol=1e-6), (y, b, vertical)
        return mesh

    path = root / "eased.pentimento"
    glb = root / "eased.glb"
    with Client(binary) as c:
        c.send("open", path=str(root / "animated.pentimento"))
        c.send("edit", edits=[dict(op="pose", id="1", cursor=dict(clip="Lift", seconds=0.25))])
        linear = check(c, 0.5)
        c.send("edit", edits=[slopes(0, 1, 2)], error="rejected_edit")
        c.send("edit", edits=[mode("step")])
        check(c, 0)
        c.send("edit", edits=[mode("cubic_spline")])
        flat = check(c, 0.3125)
        c.send("edit", edits=[slopes(0, 0, 4), slopes(1, -1, 0)])
        edited = check(c, 0.921875)
        assert edited["rig"]["clips"][0]["tracks"][1] == linear["rig"]["clips"][0]["tracks"][1]
        c.send("undo")
        assert check(c, 0.3125) == flat
        c.send("redo")
        assert check(c, 0.921875) == edited
        for invalid in [slopes(0.25, 0, 0), edit("set_tangents", seconds=0, incoming=[1], outgoing=[1])]:
            c.send("edit", edits=[slopes(1, 1, 1), invalid], error="rejected_edit")
            assert check(c, 0.921875) == edited
        c.send("edit", edits=[edit("smooth_curve")])
        assert check(c, 0.3125) == flat
        c.send("edit", edits=[mode("linear")])
        assert check(c, 0.5) == linear
        c.send("undo")
        c.send("undo")
        assert check(c, 0.921875) == edited
        c.send("save", path=str(path))
    with Client(binary) as c:
        c.send("open", path=str(path))
        assert check(c, 0.921875) == edited
        c.send("export", path=str(glb))
    with Client(binary) as c:
        c.send("edit", edits=[dict(op="import", path=str(glb))])
        check(c, 0)
        c.send("edit", edits=[dict(op="pose", id="1", cursor=dict(clip="Lift", seconds=0.25))])
        assert check(c, 0.921875)["rig"]["clips"] == edited["rig"]["clips"]


def sequence(binary, root):
    """A moving rig and shape key plus a second animated actor, with no session edits."""
    base = root / "take.1.png"
    old = b"Earlier artwork"
    base.write_bytes(old)
    outputs = [root / f"take.1-{i:06d}.png" for i in range(1, 4)]
    names = list(map(str, outputs))
    profile = dict(width=91, height=65, samples=2, bounces=1, transparent=True, seed=187)
    targets = [dict(id="1", clip="Lift"), dict(id="2", clip="Right")]
    times = dict(start_seconds=0.125, fps=2.5, frames=3)
    request = dict(path=str(base), targets=targets, range=times)
    take = dict(name="Right", tracks=[
        dict(target=dict(property="translation", bone=0), times=[0, 1], values=[0, 0, 0, 1, 0, 0])])
    project = str(root / "two.pentimento")
    with Client(binary) as client:
        api = client.send("describe")
        assert "render_animation" in api["commands"] and "render_animation" in api["cancellable"]
        client.send("open", path=str(root / "animated.pentimento"))
        scene = client.send("edit", edits=[
            dict(op="add", kind="Cube", name="Other", position=[1.25, 0, 0]),
            dict(op="rig", id="2", rig=dict(bones=[dict(name="Root")], clips=[take])),
            dict(op="render_profile", settings=profile),
        ])
        client.send("save", path=project)
        revision = client.revision
        for bad in [
            dict(range=dict(times, frames=0)), dict(range=dict(times, fps=0)),
            dict(range=dict(times, fps=1e-80)), dict(range=dict(times, start_seconds=-1)),
            dict(targets=[targets[0], targets[0]]), dict(targets=[dict(id="1", clip="Absent")]),
            dict(targets=[dict(id="9", clip="Lift")]), dict(profile=dict(samples=0)),
            dict(path="relative.png"), dict(path=str(root / "video.mp4")),
        ]:
            client.send("render_animation", **dict(request, **bad), error="invalid_request")
        assert not any(p.exists() for p in outputs)
        outputs[0].write_bytes(old)
        outputs[2].write_bytes(old)
        collision = client.send("render_animation", **request, replace=[names[0]], error="file_error")
        assert collision["conflicts"] == [names[0], names[2]]
        assert collision["recovery"] == "review_destinations"
        assert not outputs[1].exists() and outputs[0].read_bytes() == outputs[2].read_bytes() == old
        written = client.send("render_animation", **request, replace=collision["conflicts"])
        assert written["path"] == names[0] and written["files"] == names
        images = [p.read_bytes() for p in outputs]
        assert len(set(images)) == 3 and base.read_bytes() == old
        assert client.revision == revision and not client.unsaved and "changes" not in client.last_response
        assert client.last_response["can_undo"] and not client.last_response["can_redo"]
        assert client.send("inspect") == scene
        exr = str(root / "linear.EXR")
        one = dict(request, path=exr, range=dict(times, frames=1), profile=dict(profile, width=13))
        file = Path(client.send("render_animation", **one)["path"])
        assert file.name == "linear-000001.EXR" and file.read_bytes().startswith(b"\x76\x2f\x31\x01")
        assert client.send("render_animation", **one, error="file_error")["conflicts"] == [str(file)]
        assert client.send("inspect") == scene
        assert len(client.send("undo")["objects"]) == 1
        assert client.send("redo") == scene
    with Client(binary) as client:
        assert client.send("open", path=project) == scene
        client.send("render_animation", **request, replace=names)
        assert [p.read_bytes() for p in outputs] == images
        # Cleaned frames share their light with those around them. Without that, each is
        # the same as a still at its time.
        raw = dict(profile, denoise=False)
        client.send("render_animation", **request, profile=raw, replace=names)
        frames = [p.read_bytes() for p in outputs]
        assert not set(frames) & set(images)
        client.send("edit", edits=[dict(op="render_profile", settings=raw)])
        for index, image in enumerate(frames):
            seconds = times["start_seconds"] + index / times["fps"]
            client.send("edit", edits=[
                dict(op="pose", id=t["id"], cursor=dict(clip=t["clip"], seconds=seconds))
                for t in targets
            ])
            still = root / f"still{index}.png"
            client.send("render_project", path=str(still))
            assert still.read_bytes() == image, index
        assert not list(root.glob(".pentimento-export-*"))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        sample(sys.argv[1], Path(folder).resolve())
        sequence(sys.argv[1], Path(folder).resolve())
        skinning(sys.argv[1], Path(folder).resolve())
        pose_queries(sys.argv[1], Path(folder).resolve())
        curves(sys.argv[1], Path(folder).resolve())
        authoring(sys.argv[1], Path(folder).resolve())
        materials(sys.argv[1], Path(folder).resolve())
        timing(sys.argv[1], Path(folder).resolve())
    print("Rigging, shape keys, animation, frame sequences, export and reimport passed")
