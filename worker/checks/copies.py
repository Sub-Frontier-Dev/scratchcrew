#!/usr/bin/env python3
"""Find copied code in the change of a work tree, with jscpd.

Usage: copies.py WORKTREE CHANGE
CHANGE is the JSON of "scratchcrew change". jscpd is an existing copy detector for more than 150
languages. This script only runs it, if it is installed, and keeps the copies of which one
side holds a line that the change wrote. Any other copy is not the fault of this change.
It prints nothing if all is well or if jscpd is not installed. The exit status is always 0,
because the checks only advise.
"""
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from comments import load_change, written

MIN_LINES = 8
MAX_FINDINGS = 15


def copies(root, change):
    jscpd = shutil.which("jscpd")
    if not jscpd or not change["files"]:
        return []
    skip = tuple(change["output"])
    ignore = ["--ignore", ",".join(f"{folder}**" for folder in skip)] if skip else []
    with tempfile.TemporaryDirectory() as out:
        try:
            subprocess.run([jscpd, "--silent", "--min-lines", str(MIN_LINES), "--reporters", "json", "--output", out, *ignore, "."],
                           cwd=root, capture_output=True, timeout=300)
            report = json.loads((Path(out) / "jscpd-report.json").read_text())
        except (OSError, ValueError, subprocess.TimeoutExpired):
            return []
    found = []
    for clone in report.get("duplicates", []):
        first, second = clone.get("firstFile", {}), clone.get("secondFile", {})
        same = (first.get("name"), first.get("start")) == (second.get("name"), second.get("start"))
        built = str(first.get("name")).startswith(skip) or str(second.get("name")).startswith(skip) if skip else False
        ours = any(written(change, side.get("name"), side.get("start", 0), side.get("end", 0)) for side in (first, second))
        if not same and not built and ours:
            found.append(f"{first.get('name')}:{first.get('start')}-{first.get('end')} and "
                         f"{second.get('name')}:{second.get('start')}-{second.get('end')}: "
                         f"{clone.get('lines')} lines are the same.")
    return found


def main():
    root = Path(sys.argv[1])
    found = copies(root, load_change(sys.argv[2]))
    if found:
        print("Copy check of the harness (jscpd). Fix these: move the shared part to one place, or say in the report why the copy must stay.")
        for line in found[:MAX_FINDINGS]:
            print("- " + line)
        if len(found) > MAX_FINDINGS:
            print(f"- and {len(found) - MAX_FINDINGS} more")


if __name__ == "__main__":
    main()
