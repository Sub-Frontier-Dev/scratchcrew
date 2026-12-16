#!/opt/stealth-venv/bin/python
"""Build the User-Agent and the stealth scripts for the Chromium in this image."""
import glob
import re
import subprocess
from pathlib import Path

from playwright_stealth import Stealth

binary = sorted(glob.glob("/ms-playwright/chromium-*/chrome-linux*/chrome"))[-1]
version = subprocess.run([binary, "--version"], capture_output=True, text=True, check=True).stdout
major = re.search(r"(\d+)\.\d+\.\d+\.\d+", version).group(1)

# A User-Agent without the word "Headless", with the real major version.
ua = (f"Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) "
      f"Chrome/{major}.0.0.0 Safari/537.36")
Path("user-agent.txt").write_text(ua)

# The second file leaves WebGL (graphics inside web pages) alone.
for name, webgl in (("stealth-webgl.js", True), ("stealth-nowebgl.js", False)):
    payload = Stealth(navigator_platform_override="Linux x86_64",
                      navigator_user_agent_override=ua,
                      webgl_vendor=webgl).script_payload
    Path(name).write_text(payload)
print(f"Chromium {major}: {ua}")
