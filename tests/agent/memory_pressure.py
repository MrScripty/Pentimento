"""Exercise real address-space pressure in a child on Linux."""

from pathlib import Path
import sys
import tempfile

from layers import graph, layers
from workflow import Client


def limit(client, headroom):
    import resource
    pid = client.child.pid
    status = Path(f"/proc/{pid}/status").read_text().splitlines()
    used = next(int(line.split()[1]) for line in status if line.startswith("VmSize:")) * 1024
    old = resource.prlimit(pid, resource.RLIMIT_AS)
    cap = used + headroom
    assert old[1] == resource.RLIM_INFINITY or cap <= old[1]
    resource.prlimit(pid, resource.RLIMIT_AS, (cap, old[1]))
    return lambda: resource.prlimit(pid, resource.RLIMIT_AS, old)


def exercise(binary, root):
    safe = root / "safe.pentimento"
    large = root / "recipe.pentimento"
    add = dict(op="add", name="Vessel", kind="Sphere", position=[0, 0, 0])
    finish = graph("VelvetSurface", [0.9, 0.08, 0.2])
    recipe = layers(dict(op="create", name="Fabric", live=dict(graph=finish)),
                    dict(op="delete", layer=0), size=[2048, 2048])
    with Client(binary) as maker:
        expected = maker.send("edit", edits=[add, recipe])
        maker.send("save", path=str(large))
    # This file needs substantially more memory to work with than to read.
    assert large.stat().st_size < 1 << 20
    with Client(binary) as agent:
        start = agent.send("edit", edits=[add])
        agent.send("save", path=str(safe))
        good = safe.read_bytes()
        original_files = set(root.iterdir())
        restore = limit(agent, 128 << 20)
        try:
            for op, code, args in [
                ("open", "file_error", dict(path=str(large))),
                ("edit", "rejected_edit", dict(edits=[
                    dict(op="rename", id="1", name="Should roll back"),
                    dict(op="paint", id="1", uv=[0.5, 0.5], size=4096, radius=2,
                         rgba=[1, 0, 0, 1])])),
            ]:
                failure = agent.send(op, error=code, **args)
                assert "memory" in failure["message"].lower(), failure
                assert agent.send("inspect") == start and not agent.unsaved
                assert safe.read_bytes() == good
            changed = agent.send("edit", edits=[dict(op="rename", id="1", name="Still editable")])
            assert agent.send("undo") == start and agent.send("redo") == changed
            agent.send("save", path=str(safe))
        finally:
            restore()
        assert agent.send("open", path=str(large)) == expected
        assert agent.send("open", path=str(safe)) == changed
        assert set(root.iterdir()) == original_files
    print("Low memory preserved the project, edits, history and last save. Retry succeeded.")


if __name__ == "__main__":
    if sys.platform == "linux":
        with tempfile.TemporaryDirectory() as folder:
            exercise(sys.argv[1], Path(folder).resolve())
