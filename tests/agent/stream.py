"""Opt-in progress and cancellation against the actual line protocol."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile


def exercise(binary, root):
    with subprocess.Popen(
        [binary, "--stream"], text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as process:
        def request(request_id, op, **data):
            print(json.dumps(dict(version=1, request_id=request_id, command=dict(op=op, **data))),
                  file=process.stdin, flush=True)

        def read(request_id):
            response = json.loads(process.stdout.readline())
            assert response["version"] == 1 and response["request_id"] == request_id, response
            return response

        def cancel(request_id):
            print(json.dumps(dict(version=1, cancel=request_id)), file=process.stdin, flush=True)

        add = dict(op="add", kind="Sphere", name="Subject", position=[0, 0, 0])
        request("make", "edit", edits=[add])
        for n in [0, 1]:
            event = read("make")
            assert event["event"] == "progress" and event["unit"] == "edits"
            assert event["completed"] == n and event["total"] == 1
        created = read("make")
        assert created["revision"] == "1" and created["can_undo"]
        # First the cheap rename, then an individual edit with several
        # expensive passes. Cancel while the latter is still in progress.
        request("rebuild", "edit", edits=[
            dict(op="rename", id="1", name="Candidate"),
            dict(op="sculpt_tools", id="1", edits=[
                dict(op="quadrangulate", settings=dict(faces=80000))])])
        assert read("rebuild")["completed"] == 0
        assert read("rebuild")["completed"] == 1
        tick = read("rebuild")
        assert tick["unit"] == "edits" and tick["completed"] == 1
        cancel("rebuild")
        while "result" not in (response := read("rebuild")):
            assert response["completed"] >= 1
        assert response["revision"] == "1" and response["result"]["Err"]["code"] == "cancelled"
        assert response["result"]["Err"]["recovery"] == "retry_at_revision"
        assert "changes" not in response
        request("after", "inspect")
        assert read("after")["result"] == created["result"]
        path = root / "frame.png"
        request("long", "render", path=str(path), settings=dict(width=256, height=256, samples=48))
        event = read("long")
        assert event["unit"] == "scanlines" and event["completed"] == 0
        cancel("long")
        last = 0
        while True:
            response = read("long")
            if "result" in response:
                break
            assert last < response["completed"] <= response["total"] == 256
            last = response["completed"]
        assert response["result"]["Err"]["code"] == "cancelled"
        assert response["result"]["Err"]["recovery"] == "retry_at_revision"
        assert "changes" not in response
        assert response["revision"] == "1" and not path.exists()
        assert not list(root.iterdir()), "cancelled render left files behind"

        # At the second image the first has already been staged. Neither an
        # earlier picture nor a missing file may change on cancellation.
        previous = root / "frame-000001.png"
        previous.write_bytes(b"existing")
        request("frames", "render_animation", path=str(path), targets=[],
                range=dict(frames=8, fps=30), replace=[str(previous)],
                profile=dict(width=96, height=96, samples=3))
        last = 0
        interrupted = False
        while "result" not in (event := read("frames")):
            assert event["unit"] == "scanlines"
            assert last <= event["completed"] <= event["total"] == 8 * 96
            last = event["completed"]
            if last > 96 and not interrupted:
                cancel("frames")
                interrupted = True
        assert interrupted and event["result"]["Err"]["code"] == "cancelled", event
        assert event["revision"] == "1" and event["can_undo"]
        assert list(root.iterdir()) == [previous] and previous.read_bytes() == b"existing"

        # Late cancellations cannot affect the next request. Pipelined queries
        # still arrive in order, even if the first command emits progress.
        cancel("long")
        request("short", "render", path=str(path), settings=dict(width=8, height=8, samples=1))
        request("unchanged", "inspect")
        assert read("short")["completed"] == 0
        assert read("short")["completed"] == 8
        assert read("short")["result"]["Ok"]["files"] == [str(path)]
        assert path.read_bytes().startswith(b"\x89PNG")
        assert read("unchanged")["result"] == created["result"]
        process.stdin.close()
        assert process.wait(timeout=15) == 0


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        exercise(sys.argv[1], Path(folder).resolve())
    print("Progress, cancellation, publication and pipelined request order passed")
