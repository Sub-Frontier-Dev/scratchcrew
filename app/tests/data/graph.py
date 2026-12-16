#!/usr/bin/env python3
import json, os, sys
here = os.path.dirname(os.path.abspath(__file__))
if sys.argv[1:] == ["--version"]:
    print("codebase-memory-mcp 0.13.0")
    sys.exit()
tool, asked = sys.argv[3], json.load(sys.stdin)
with open(os.path.join(here, "calls"), "a") as log:
    log.write(json.dumps({"tool": tool, **asked}) + "\n")
known = os.path.join(here, "projects")
rows = [line.split("\t") for line in open(known).read().splitlines() if line] if os.path.exists(known) else []
if tool == "index_repository":
    name = asked.get("name") or "repo"
    open(known, "a").write(name + "\t" + asked.get("repo_path", "") + "\n")
    answer = {"project": name}
elif tool == "list_projects" and asked.get("format") != "json":
    print(json.dumps({"content": [{"type": "text", "text": f"projects: {len(rows)}  (cols: name root_path)"}]}))
    sys.exit()
elif tool == "list_projects":
    answer = {"projects": [{"name": r[0], "root_path": r[1] if len(r) > 1 else "", "size_bytes": 1048576} for r in rows]}
elif tool == "delete_project":
    open(known, "w").write("".join("\t".join(r) + "\n" for r in rows if r[0] != asked["project"]))
    answer = {"deleted": asked["project"]}
elif tool in ("search_graph", "search_code"):
    project = asked.get("project", "")
    saved = os.path.join(here, "answers", f"{tool}-{project}")
    cols = ["name", "label", "lines", "in", "out"]
    if asked.get("format") != "json":
        text = "results: 0  (cols: qn label file)\ntotal: 0\n"
    elif os.path.exists(saved):
        text = open(saved).read()
    elif "deep" in project and tool == "search_graph":
        text = json.dumps({"cols": cols, "groups": [{"qn_prefix": f"{project}.pkg", "file": "pkg/Deep.x", "rows": [["Deep", "Class", "1-2", 0, 0]]}], "total": 1})
    else:
        text = json.dumps({"cols": cols, "groups": [], "total": 0}) if tool == "search_graph" else '{"files":[],"total_results":0}'
    print(json.dumps({"content": [{"type": "text", "text": text}]}))
    sys.exit()
else:
    answer = {}
print(json.dumps({"content": [{"type": "text", "text": json.dumps(answer)}], "structuredContent": answer}))
