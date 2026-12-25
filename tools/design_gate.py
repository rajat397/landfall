#!/usr/bin/env python3
"""Deterministic completion gate.

Reads a status file (JSON) that tracks every design capability and fails when:

  * an item is `done` without a `check` command that passes,
  * an item is `deferred` without recorded user approval,
  * an item is `required` and not `done`,
  * an item has an unknown status.

`pending` is allowed: it means "not done", which is the honest state. The point
is that `done` can never be claimed without a command that proves it.

Usage: design_gate.py STATUS.json [--quiet]
Exit: 0 if no violations, 1 otherwise.
"""

import json
import subprocess
import sys
from pathlib import Path


def main(argv: list[str]) -> int:
    if not argv:
        print(__doc__)
        return 2
    path = Path(argv[0])
    quiet = "--quiet" in argv
    data = json.loads(path.read_text())
    items = data.get("items", [])
    errors: list[str] = []
    counts = {"done": 0, "pending": 0, "deferred": 0}

    for item in items:
        name = item.get("id", "?")
        status = item.get("status")
        if status == "done":
            check = item.get("check")
            if not check:
                errors.append(f"{name}: done without a check")
                continue
            try:
                result = subprocess.run(
                    check, shell=True, capture_output=True, text=True,
                    timeout=item.get("timeout", 600), cwd=data.get("root", "."),
                )
            except subprocess.TimeoutExpired:
                errors.append(f"{name}: check timed out after {item.get('timeout', 600)}s")
                continue
            output = result.stdout + result.stderr
            expect = item.get("expect", "")
            if result.returncode != 0 or expect not in output:
                errors.append(f"{name}: check failed (exit {result.returncode}) {output[-300:]}")
            else:
                counts["done"] += 1
        elif status == "deferred":
            counts["deferred"] += 1
            if not item.get("approved"):
                errors.append(f"{name}: deferred without user approval")
        elif status == "pending":
            counts["pending"] += 1
            if item.get("required"):
                errors.append(f"{name}: required but pending")
        else:
            errors.append(f"{name}: unknown status {status!r}")

    if not quiet:
        print(
            f"{len(items)} items: {counts['done']} done, "
            f"{counts['deferred']} deferred, {counts['pending']} pending"
        )
    for error in errors:
        print(f"FAIL {error}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
