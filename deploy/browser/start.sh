#!/usr/bin/env bash
# Start Weston (no screen, real GPU, VNC), the web viewer and the browser server.
set -euo pipefail
cd /opt/scratchcrew-browser
resolution=${VNC_RESOLUTION:-1920x1080}
spoof=${SPOOF_WEBGL:-0}
run=/tmp/run
mkdir -p "$run/xdg" /profile
chmod 700 "$run/xdg"
export XDG_RUNTIME_DIR="$run/xdg" WAYLAND_DISPLAY=wayland-0
rm -f "$XDG_RUNTIME_DIR/wayland-0"* /profile/Singleton{Lock,Socket,Cookie}

# Weston with no screen. Its VNC output is for a person who wants to look.
printf '[core]\nidle-time=0\n\n[output]\nname=vnc\nmode=%s\n' "$resolution" >"$run/weston.ini"
weston -B headless,vnc -c "$run/weston.ini" --socket=wayland-0 --port=5900 \
  --disable-transport-layer-security --use-gl --no-outputs &
for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/wayland-0" ] && break; sleep 0.1; done
[ -S "$XDG_RUNTIME_DIR/wayland-0" ] || { echo "Weston did not create its socket" >&2; exit 1; }

mkdir -p "$run/web"
printf '<!DOCTYPE html><meta http-equiv="refresh" content="0; url=/vnc.html?autoconnect=true&resize=scale">' >"$run/web/index.html"
for item in vnc.html core app vendor; do ln -sfn "/usr/share/novnc/$item" "$run/web/$item"; done
websockify --web "$run/web" 6080 127.0.0.1:5900 >/dev/null 2>&1 &

random() { python3 -c "import random; print(random.uniform(0.0, $1))"; }
sed -e "s/__CANVAS_SALT__/$(random 0.0008)/" -e "s/__AUDIO_SALT__/$(random 0.00008)/" fingerprint.js >"$run/fingerprint.js"
# Browser settings. Each safety wall stays unless the .env file switches it off.
python3 -I - "$run/mcp.json" <<'PY'
import json, os, sys
config = json.loads(open("mcp.json").read().replace("__USER_AGENT__", open("user-agent.txt").read()))
options = config["browser"]["launchOptions"]
options["chromiumSandbox"] = os.environ.get("CHROMIUM_SANDBOX", "1") == "1"
if not options["chromiumSandbox"]:
    options["args"].append("--no-sandbox")
if os.environ.get("SITE_ISOLATION", "1") != "1":
    options["args"].append("--disable-features=IsolateOrigins,site-per-process")
json.dump(config, open(sys.argv[1], "w"))
PY

if [ "$spoof" = 1 ]; then scripts=(stealth-webgl.js "$run/fingerprint.js" webgl.js)
else scripts=(stealth-nowebgl.js "$run/fingerprint.js"); fi

playwright-mcp --config "$run/mcp.json" --init-script "${scripts[@]}" \
  --shared-browser-context --port 8931 --host 0.0.0.0 --allowed-hosts "${ALLOWED_HOSTS:-127.0.0.1:8931}" --output-dir /tmp/run/output &
server=$!
# On "stop", close the browser first, so that the profile saves its cookies.
trap 'kill -TERM $server 2>/dev/null; wait $server 2>/dev/null; exit 0' TERM INT
# If one of the three programs stops, stop the container.
wait -n
