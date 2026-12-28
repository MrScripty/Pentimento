"""Check real ENOSPC inside a small, private Linux tmpfs.

Run with python3 -B tests/agent/storage_pressure.py /path/to/pentimento-agent.
No root privileges, user data or changes to the host mount table are needed.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from workflow import Client


def exercise(binary, folder):
    subprocess.run(["mount", "-t", "tmpfs", "-o", "size=4m,nodev,nosuid,noexec", "tmpfs", str(folder)], check=True)
    try:
        path = folder / "safe.pentimento"
        with Client(binary) as agent:
            original = agent.send("edit", edits=[dict(op="add", kind="Cube", name="Seed", position=[0, 0, 0])])
            agent.send("save", path=str(path))
            good = path.read_bytes()
            contents = set(folder.iterdir())
            latest = agent.send("edit", edits=[dict(op="add", kind="Sphere", name="Fruit", position=[1, 0, 0])])
            with tempfile.TemporaryFile(dir=folder) as filler:
                disk = os.statvfs(folder)
                assert disk.f_blocks * disk.f_frsize <= 4 << 20
                # Enough for the first block of the new container, then a short write.
                os.posix_fallocate(filler.fileno(), 0, (disk.f_bavail - 1) * disk.f_frsize)
                refused = agent.send("save", path=str(path), error="file_error")
                assert "os error 28" in refused["message"], refused
                assert agent.send("inspect") == latest and agent.unsaved
                assert path.read_bytes() == good and set(folder.iterdir()) == contents
                with Client(binary) as other:
                    assert other.send("open", path=str(path)) == original
                refused = agent.send("export", path=str(folder / "out.obj"), error="file_error")
                assert "os error 28" in refused["message"], refused
                assert set(folder.iterdir()) == contents
            agent.send("save", path=str(path))
            assert not agent.unsaved and set(folder.iterdir()) == contents
        with Client(binary) as other:
            assert other.send("open", path=str(path)) == latest
            other.send("export", path=str(folder / "out.obj"))
            assert (folder / "out.obj").is_file()
        print("Full disk kept the last project, removed partial writes, and allowed save and export on retry")
    finally:
        subprocess.run(["umount", str(folder)], check=True)


if __name__ == "__main__":
    if len(sys.argv) == 2:
        with tempfile.TemporaryDirectory() as folder:
            subprocess.run(["unshare", "--user", "--map-root-user", "--mount", "--fork",
                            sys.executable, "-B", __file__, sys.argv[1], folder], check=True)
    elif len(sys.argv) == 3:
        exercise(sys.argv[1], Path(sys.argv[2]))
    else:
        raise SystemExit(__doc__)
