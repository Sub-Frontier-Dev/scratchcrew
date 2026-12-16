#!/usr/bin/env python3
"""The smallest possible scheduler for scratchcrew. It gives each role the model that it asks for.

Run it, then set `scheduler = "http://127.0.0.1:8900"` in the `[llm]` table of scratchcrew.toml.
Change the function `plan` to make your own rules. See docs/scheduler.md.
"""
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def plan(demand):
    # demand["context_window"] is a wish. If your server gives another size, add
    # "context_window" to the reply. With demand["jobs"] == 0, load nothing.
    return {"model": demand["model"], "reason": "the requested model"}


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path != "/v1/plan":
            self.send_error(404)
            return
        demand = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        body = json.dumps(plan(demand)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


ThreadingHTTPServer(("127.0.0.1", 8900), Handler).serve_forever()
