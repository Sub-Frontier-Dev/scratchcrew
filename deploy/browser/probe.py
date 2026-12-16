#!/usr/bin/env python3
"""Talk to one browser container directly and report what a web page sees.

Usage: probe.py MCP_URL [SCREENSHOT_DIR]
"""
import base64
import json
import sys
import time
import urllib.request

URL = sys.argv[1]
SESSION = {}


def rpc(method, params=None, notify=False):
    body = {"jsonrpc": "2.0", "method": method, "params": params or {}}
    if not notify:
        body["id"] = 1
    headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream", **SESSION}
    reply = urllib.request.urlopen(urllib.request.Request(URL, json.dumps(body).encode(), headers), timeout=120)
    if reply.headers.get("mcp-session-id"):
        SESSION["mcp-session-id"] = reply.headers["mcp-session-id"]
    if notify:
        return None
    if "event-stream" in reply.headers.get("content-type", ""):
        for line in reply:
            if line.startswith(b"data:"):
                message = json.loads(line[5:])
                if "id" in message:
                    return message
    return json.load(reply)


def call(name, arguments=None):
    return rpc("tools/call", {"name": name, "arguments": arguments or {}})["result"]


def text(result):
    return "\n".join(c.get("text", "") for c in result["content"])


rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "probe", "version": "1"}})
rpc("notifications/initialized", notify=True)
print("tools:", " ".join(t["name"] for t in rpc("tools/list")["result"]["tools"]))

call("browser_navigate", {"url": "https://example.com"})
print(text(call("browser_evaluate", {"function": """() => {
  const gl = document.createElement('canvas').getContext('webgl2');
  const info = gl && gl.getExtension('WEBGL_debug_renderer_info');
  return {
    userAgent: navigator.userAgent,
    webdriver: navigator.webdriver,
    platform: navigator.platform,
    languages: navigator.languages,
    brands: navigator.userAgentData && navigator.userAgentData.brands.map(b => b.brand + ' ' + b.version),
    plugins: navigator.plugins.length,
    renderer: info ? gl.getParameter(info.UNMASKED_RENDERER_WEBGL) : null,
    vendor: info ? gl.getParameter(info.UNMASKED_VENDOR_WEBGL) : null,
    window: [window.outerWidth, window.outerHeight, screen.width, screen.height],
  };
}"""})))

if len(sys.argv) > 2:
    for name, url, wait in (("sannysoft", "https://bot.sannysoft.com", 8),
                            ("creepjs", "https://abrahamjuliot.github.io/creepjs/", 25)):
        call("browser_navigate", {"url": url})
        time.sleep(wait)
        shot = call("browser_take_screenshot", {"fullPage": True, "type": "png"})
        for item in shot["content"]:
            if item.get("type") == "image":
                path = f"{sys.argv[2]}/{name}.png"
                open(path, "wb").write(base64.b64decode(item["data"]))
                print("saved", path)
        if name == "creepjs":
            body = text(call("browser_evaluate", {"function": "() => document.body.innerText.slice(0, 3500)"}))
            open(f"{sys.argv[2]}/creepjs.txt", "w").write(body)
call("browser_close")
