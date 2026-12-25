#!/usr/bin/env python3
"""Strip machine-specific absolute paths from committed rustdoc JSON fixtures.

rustdoc embeds the generating machine's build directory in
``external_crates[].path`` (``/private/tmp/...`` on macOS, ``/tmp/...`` or
``$HOME/...`` on Linux, ``C:\\Users\\...`` on Windows). Code reads only
``external_crates[].name``, so the paths are inert — but they must not be
committed. Run this on every fixture before committing a regeneration:

    python3 tests/fixtures/strip_paths.py tests/fixtures/*.json

Parses the JSON rather than matching path prefixes, so it is
platform-agnostic. Files without an ``external_crates`` object (e.g. the
``mini.json`` stub) are left untouched.
"""

import json
import sys
from pathlib import Path


def strip(path: Path) -> bool:
    try:
        data = json.loads(path.read_text())
    except (OSError, json.JSONDecodeError):
        return False
    external = data.get("external_crates")
    if not isinstance(external, dict):
        return False
    changed = False
    for crate in external.values():
        if isinstance(crate, dict) and crate.get("path"):
            crate["path"] = ""
            changed = True
    if changed:
        path.write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")))
    return changed


def main() -> int:
    for arg in sys.argv[1:]:
        path = Path(arg)
        print(f"{path}: {'stripped' if strip(path) else 'unchanged'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
