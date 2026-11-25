#!/usr/bin/env python3
"""Build the client for the browser and serve it on http://127.0.0.1:8080.

Usage: python scripts/web.py [--release]   (works on macOS, Linux and Windows)

Requires: trunk, and a nightly toolchain with the wasm32-unknown-unknown target and
rust-src (wasm threads rebuild std with atomics).
"""
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# Same flags as gpui_web's hello_web example: shared memory for wasm_thread workers.
RUSTFLAGS = " ".join([
    "-C target-feature=+atomics,+bulk-memory,+mutable-globals",
    "-C link-arg=--shared-memory",
    "-C link-arg=--max-memory=1073741824",
    "-C link-arg=--import-memory",
    "-C link-arg=--export=__wasm_init_tls",
    "-C link-arg=--export=__tls_size",
    "-C link-arg=--export=__tls_align",
    "-C link-arg=--export=__tls_base",
])


def run(*cmd, **kw):
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True, **kw)


def main():
    trunk = shutil.which("trunk")
    if not trunk:
        sys.exit("trunk not found: cargo install trunk --locked")
    env = dict(os.environ,
               RUSTUP_TOOLCHAIN="nightly",
               CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS=RUSTFLAGS,
               CARGO_UNSTABLE_BUILD_STD="std,panic_abort")
    try:
        run(trunk, "serve", *sys.argv[1:],
            cwd=ROOT / "crates" / "client", env=env)
    except KeyboardInterrupt:
        pass
    except subprocess.CalledProcessError as e:
        sys.exit(e.returncode)


if __name__ == "__main__":
    main()
