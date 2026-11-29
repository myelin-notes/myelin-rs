#!/usr/bin/env python3
# Usage: run `cargo run --release -p client --features automation`, then scripts/ui_perf.py [--port N] [scenario ...]
import argparse, json, math, time, urllib.request

PORT = 3847


def call(tool, **args):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}).encode()
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}/mcp", data=body, headers={"Content-Type": "application/json"})
    res = json.load(urllib.request.urlopen(req))["result"]
    if res.get("isError"):
        raise RuntimeError(f"{tool}: {res['content'][0]['text']}")
    return res["content"][0].get("text")


def stats():
    return json.loads(call("frame_stats"))


def go(screen):
    if screen == "canvas":
        if "canvas.toolbar.tool.pen" in call("ui_tree", filter="canvas.toolbar.tool.pen"):
            return
        call("ui_click", id="shell.sidebar.nav.home")
        time.sleep(0.3)
        call("ui_click", id="home.open-canvas")
    else:
        call("ui_click", id=f"shell.sidebar.nav.{screen}")
    time.sleep(0.5)


def hover():
    for i in range(300):
        call("ui_hover", x=20 + (i * 13) % 1400 if i % 2 else 20 + (i * 5) % 240, y=60 + (i * 29) % 800)
        time.sleep(0.017)


def scroll():
    for i in range(120):
        call("ui_scroll", x=150, y=500, dx=0, dy=40 if i < 60 else -40)
        time.sleep(0.017)


def draw():
    call("ui_click", id="canvas.toolbar.tool.pen")
    time.sleep(0.3)
    stats()
    for s in range(10):
        pts = [(500 + i * 1.5, 250 + s * 30 + 30 * math.sin(i / 12)) for i in range(400)]
        call("ui_pointer", x=pts[0][0], y=pts[0][1], phase="down")
        for x, y in pts[1:]:
            call("ui_pointer", x=x, y=y, phase="move")
        call("ui_pointer", x=pts[-1][0], y=pts[-1][1], phase="up")


def panels():
    for _ in range(10):
        for trigger in ("canvas.toolbar.tool.pen", "canvas.toolbar.insert", "canvas.title.export"):
            call("ui_click", id=trigger)
            time.sleep(0.2)
            call("ui_key", keystroke="escape")
            time.sleep(0.2)


def full_refresh():
    # A keyboard/mouse modality change refreshes the whole window, like a theme switch or live resize.
    for i in range(8):
        call("ui_key", keystroke="shift")
        time.sleep(0.12)
        call("ui_hover", x=700, y=500 + i)
        time.sleep(0.12)


SCENARIOS = {
    "canvas.hover": ("canvas", hover),
    "canvas.scroll-sidebar": ("canvas", scroll),
    "canvas.draw": ("canvas", draw),
    "canvas.panels": ("canvas", panels),
    "canvas.refresh": ("canvas", full_refresh),
    "home.refresh": ("home", full_refresh),
    "library.refresh": ("library", full_refresh),
    "library.scroll": ("library", lambda: [(call("ui_scroll", x=900, y=600, dx=0, dy=60 if i < 40 else -60), time.sleep(0.017)) for i in range(80)]),
    "settings.refresh": ("settings", full_refresh),
    "settings.scroll": ("settings", lambda: [(call("ui_scroll", x=1000, y=600, dx=0, dy=80 if i < 40 else -80), time.sleep(0.017)) for i in range(80)]),
}


def main():
    global PORT
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=PORT)
    ap.add_argument("scenarios", nargs="*", default=list(SCENARIOS))
    a = ap.parse_args()
    PORT = a.port
    print(f"{'scenario':24} {'frames':>6} {'p50':>7} {'p95':>7} {'max':>7}")
    for name in a.scenarios:
        screen, run = SCENARIOS[name]
        go(screen)
        stats()
        run()
        time.sleep(0.3)
        s = stats()
        flag = "" if s["p95_ms"] < 4 and s["max_ms"] < 8 else "  OVER"
        print(f"{name:24} {s['frames_since_last_call']:6} {s['p50_ms']:7.2f} {s['p95_ms']:7.2f} {s['max_ms']:7.2f}{flag}")


if __name__ == "__main__":
    main()
