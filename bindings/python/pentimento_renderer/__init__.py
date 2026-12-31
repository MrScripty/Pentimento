"""Synchronous client for a dedicated local Pentimento renderer process."""

import array
import base64
import itertools
import json
import subprocess
import sys
from contextlib import contextmanager


class RenderError(RuntimeError):
    """A rejected command. The worker remains available for subsequent calls."""

    def __init__(self, error):
        self.code = error["code"]
        super().__init__(error["message"])


class Worker:
    """Use one worker per serial command stream. Use separate workers in parallel."""

    def __init__(self, *command):
        self._process = subprocess.Popen(
            command or ("pentimento-render-agent",),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )
        self._ids = itertools.count(1)
        try:
            self.limits = self.request("describe")["limits"]
        except BaseException:
            self.close()
            raise

    def close(self):
        proc = self._process
        if not proc.stdin.closed:
            try:
                proc.stdin.close()
            finally:
                proc.stdout.close()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def request(self, op, **params):
        """Send one versioned command and unwrap its response."""
        key = str(next(self._ids))
        request = {"version": 1, "request_id": key, "command": {"op": op, **params}}
        data = json.dumps(request, allow_nan=False, separators=(",", ":")).encode()
        if hasattr(self, "limits") and len(data) > self.limits["request_bytes"]:
            raise ValueError("Request exceeds worker capacity")
        proc = self._process
        proc.stdin.write(data + b"\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
        if not line:
            raise EOFError("Renderer exited before returning a reply")
        reply = json.loads(line)
        if reply["version"] != 1 or reply["request_id"] != key:
            raise RuntimeError("Response does not match the request")
        if "error" in reply:
            raise RenderError(reply["error"])
        return reply["result"]

    def upload(self, target, data, **metadata):
        """Stage contiguous bytes, float32 attributes or uint32 triangle indices.

        Return an entry for load's buffers list. A successful load consumes it.
        Supply packed little-endian bytes or a native array.array instance.
        """
        if isinstance(data, array.array):
            expected = "I" if target == "indices" else "f"
            if target == "texture" and metadata.get("format") == "rgba8":
                expected = "B"
            if data.typecode != expected or data.itemsize != (1 if expected == "B" else 4):
                raise ValueError(f"Expected array typecode {expected}")
            if sys.byteorder != "little" and data.itemsize > 1:
                data = data[:]
                data.byteswap()
        view = memoryview(data).cast("B")
        size = self.limits["chunk_bytes"]
        handle = self.request("begin_upload", byte_length=len(view))["upload_id"]
        try:
            for offset in range(0, len(view), size):
                frame = view[offset:offset + size]
                reply = self.request(
                    "upload_chunk", upload_id=handle, offset=offset,
                    data_base64=base64.b64encode(frame).decode("ascii"),
                )
                if reply["offset"] != offset + len(frame):
                    raise RuntimeError("Unexpected upload offset")
        except Exception:
            self.request("discard_upload", upload_id=handle)
            raise
        return {**metadata, "target": target, "upload_id": handle}

    @contextmanager
    def chunks(self, result):
        """Yield an iterator over a chunked result. Release even on early exit."""
        handle = result["handle"]
        length = result["byte_length"]

        def blocks():
            offset = 0
            while offset < length:
                count = min(length - offset, self.limits["chunk_bytes"])
                part = self.request("read_chunk", handle=handle, offset=offset, length=count)
                data = base64.b64decode(part["data_base64"], validate=True)
                if (part["handle"], part["offset"], part["length"], len(data)) != (
                    handle, offset, count, count
                ):
                    raise RuntimeError("Invalid chunk response")
                yield data
                offset += count

        try:
            yield blocks()
        finally:
            self.request("release", handle=handle)

    def linear(self, op="render", **params):
        """Return (report, packed top-down float32 premultiplied RGBA)."""
        result = self.request(op, format="rgba32f", **params)
        rgba = array.array("f")
        with self.chunks(result) as blocks:
            for block in blocks:
                rgba.frombytes(block)
        if sys.byteorder != "little":
            rgba.byteswap()
        report = result["report"]
        width, height = report["size"]
        if len(rgba) != width * height * 4:
            raise RuntimeError("Incomplete linear image")
        return report, rgba

    def preview(self, op="render", **params):
        """Return display-encoded sRGB PNG bytes using the installed view."""
        result = self.request(op, format="preview", **params)
        return base64.b64decode(result["data_base64"], validate=True)
