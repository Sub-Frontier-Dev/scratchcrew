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
saved = os.path.join(here, "answers", f"{tool}-{asked.get('project', '')}")
if tool == "index_repository":
    # A test puts the file "by-folder" beside this program to name the project of a folder by that
    # folder, as the real program does, and the file "slow" to make each build take a while. If that file
    # names projects, only their builds wait, until the file is gone or does not name them any more.
    folder = os.path.basename(asked.get("repo_path", "").rstrip("/"))
    name = asked.get("name") or ("repo-" + folder if os.path.exists(os.path.join(here, "by-folder")) else "repo")
    import time

    def held():
        try:
            return open(os.path.join(here, "slow")).read().split()
        except FileNotFoundError:
            return None

    if held() == []:
        time.sleep(1.5)
    for _ in range(400):
        if name not in (held() or []):
            break
        time.sleep(0.05)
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
elif tool == "index_status" and os.path.exists(os.path.join(here, "gone")):
    # A test puts the file "gone" beside this program to make each project unknown.
    print(json.dumps({"content": [{"type": "text", "text": json.dumps({"error": "project not found or not indexed"})}], "isError": True}))
    sys.exit()
elif tool == "index_status" and any(r[0] == asked.get("project") for r in rows):
    answer = {"project": asked["project"], "status": "ready"}
elif tool == "get_graph_schema":
    # A file with "fn " or "class " defines something, and each other file has only its own node.
    folder = next((r[1] for r in rows if r[0] == asked["project"]), here)
    texts = [open(os.path.join(at, name)).read() for at, _, names in os.walk(folder) for name in names]
    kinds = {"Project": 1, "Module": len(texts), "Function": sum("fn " in text or "class " in text for text in texts)}
    answer = {"node_labels": [{"label": label, "count": count} for label, count in kinds.items()]}
elif tool == "get_code_snippet" and os.path.exists(saved):
    print(json.dumps({"content": [{"type": "text", "text": open(saved).read()}]}))
    sys.exit()
elif tool in ("search_graph", "search_code"):
    project = asked.get("project", "")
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
