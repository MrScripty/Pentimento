#!/usr/bin/env python3
"""Produce a reviewable runtime pin from an official Linux CEF minimal archive.

Run only when updating cef-dll-sys. Check the archive's name and SHA-1 against
the CEF distribution index before committing the generated JSON. Nothing is
extracted or executed. The launcher checks installed resources against this pin.
"""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import tarfile


def manifest(path):
    with path.open("rb") as source:
        sha256 = hashlib.file_digest(source, "sha256").hexdigest()
        source.seek(0)
        sha1 = hashlib.file_digest(source, "sha1").hexdigest()
    files = {}
    root = path.name.removesuffix(".tar.bz2")
    with tarfile.open(path, "r|bz2", bufsize=1024 * 1024) as archive:
        for item in archive:
            if not item.isfile():
                continue
            parts = PurePosixPath(item.name).relative_to(root).parts
            if parts == ("CREDITS.html",):
                name = parts[0]
            elif parts[0] in ("Resources", "Release"):
                name = "/".join(parts[1:])
            else:
                continue
            if ".." in parts or name in files:
                raise ValueError(f"Invalid resource {item.name}")
            with archive.extractfile(item) as stream:
                files[name] = hashlib.file_digest(stream, "sha256").hexdigest()
    if "libcef.so" not in files or "locales/en-US.pak" not in files:
        raise ValueError("Expected the Linux minimal CEF distribution")
    return {"name": path.name, "sha1": sha1, "sha256": sha256, "files": files}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    print(json.dumps(manifest(parser.parse_args().archive), indent=2, sort_keys=True))
