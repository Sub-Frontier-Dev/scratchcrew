#!/usr/bin/env python3
"""Check the comments of the change of a work tree.

Usage: comments.py WORKTREE CHANGE [NAME...]
CHANGE is the JSON of "scratchcrew change": the files of the change and the lines that it wrote.
Each NAME is a checklist line that the task or its plan names, such as C12.
It prints nothing if all is well. Otherwise it prints findings for the worker or the
reviewer. The exit status is always 0, because the checks only advise.
"""
import json
import re
import sys
from pathlib import Path

MAX_RATIO = 0.25
MIN_LINES = 30
MAX_FINDINGS = 25

SLASH = {".kt", ".kts", ".java", ".js", ".mjs", ".ts", ".rs", ".go", ".c", ".h", ".cpp", ".gradle", ".scala", ".swift"}
HASH = {".py", ".sh", ".bash", ".yml", ".yaml", ".toml", ".properties", ".rb", ".tf"}
HASH_NAMES = {"Dockerfile", "Makefile"}
DASH = {".lua", ".sql", ".hs", ".elm", ".ada", ".adb", ".ads", ".vhd", ".vhdl"}

# A comment that tells history or points to the planning is wrong. The code stays when the
# plan is gone.
HISTORY = re.compile(
    r"review finding|finding \d|decisions\.md|(?-i:\bSPEC\b)|\bused to\b|\bno longer\b|\bpreviously\b|"
    r"\bformerly\b|\biteration \d|(?-i:\b(?:Task|Ticket|Review) #?\d{1,3}\b)|\bwas changed\b|\bnow uses\b",
    re.IGNORECASE,
)


def names_pattern(names):
    """A pattern for the given names as words of their own, or None without names.

    A letter or a digit next to a name makes another word. An underscore or a dash does not,
    because identifiers and file names join their words with them.
    """
    return re.compile(rf"(?<![A-Za-z0-9])(?:{'|'.join(map(re.escape, names))})(?![A-Za-z0-9])") if names else None


def load_change(path):
    """The change that "scratchcrew change" names: its files, the lines that it wrote, its output folders."""
    return json.loads(Path(path).read_text(encoding="utf-8"))


def written(change, name, first, last):
    """True if the change wrote one of the lines from first to last of the file."""
    return any(start <= last and first <= end for start, end in change["lines"].get(name, []))


def comment_kind(path):
    if path.name in HASH_NAMES or path.name.startswith("Dockerfile"):
        return "hash"
    if path.suffix in SLASH:
        return "slash"
    if path.suffix in HASH:
        return "hash"
    if path.suffix in DASH:
        return "dash"
    return None


def classify(lines, kind):
    """Return a list of (line number, text) for comment lines, and the line numbers of code."""
    comments, code = [], []
    in_block = False
    for number, raw in enumerate(lines, 1):
        text = raw.strip()
        if not text:
            continue
        if kind == "slash":
            if in_block:
                comments.append((number, text))
                in_block = "*/" not in text
                continue
            if text.startswith("//"):
                comments.append((number, text))
            elif text.startswith("/*"):
                comments.append((number, text))
                in_block = "*/" not in text
            else:
                code.append(number)
        elif kind == "dash":
            if in_block:
                comments.append((number, text))
                in_block = "]]" not in text
            elif text.startswith("--[[") or text.startswith("{-"):
                comments.append((number, text))
                in_block = "]]" not in text and "-}" not in text
            elif text.startswith("--"):
                comments.append((number, text))
            else:
                code.append(number)
        else:
            if text.startswith("#") and not text.startswith("#!"):
                comments.append((number, text))
            else:
                code.append(number)
    return comments, code


def main():
    root, change = Path(sys.argv[1]), load_change(sys.argv[2])
    checklist = names_pattern(sys.argv[3:])
    findings = []
    for name in change["files"]:
        path = root / name
        kind = comment_kind(path)
        if kind is None:
            continue
        try:
            lines = path.read_text(encoding="utf-8").splitlines()
        except (UnicodeDecodeError, OSError):
            continue
        comments, code = classify(lines, kind)
        comments = [(number, text) for number, text in comments if written(change, name, number, number)]
        total = len(comments) + sum(1 for number in code if written(change, name, number, number))
        if total >= MIN_LINES and len(comments) / total > MAX_RATIO:
            findings.append(f"{name}: {round(100 * len(comments) / total)}% of the lines are comments, in the lines that this change wrote. The limit is {round(100 * MAX_RATIO)}%. Delete the comments that repeat the code or tell history.")
        for number, text in comments:
            if HISTORY.search(text) or (checklist and checklist.search(text)):
                findings.append(f"{name}:{number}: a comment that tells history or points to the plan, the spec or a review. Keep its reason, if it has one, and delete only the reference: {text[:90]}")
        for number in code if checklist else []:
            found = checklist.search(lines[number - 1]) if written(change, name, number, number) else None
            if found:
                findings.append(f"{name}:{number}: a name or a text of the code holds {found.group()}, a line of the checklist. It means nothing to a reader without the plan. Say what is required in words: {lines[number - 1].strip()[:90]}")
    if findings:
        print("Comment check of the harness. Fix these: a comment says why the code is so, as it is now, and the code names no line of the plan.")
        for finding in findings[:MAX_FINDINGS]:
            print("- " + finding)
        if len(findings) > MAX_FINDINGS:
            print(f"- and {len(findings) - MAX_FINDINGS} more")


if __name__ == "__main__":
    main()
