#!/usr/bin/env bash
# Package the Crosstrees desktop app as a Linux .deb (operator directive:
# Linux build is fine for now; Windows/macOS bundling waits for CI).
# Output: target/release/bundle/deb/*.deb
set -euo pipefail
cd "$(dirname "$0")/.."
# Node 22 first (Vite 8 needs >=22.12; the system default may be older),
# then the user-level pnpm.
export PATH="$HOME/.local/node-v22.24.0-linux-x64/bin:$HOME/.npm-global/bin:$PATH"
cd crates/crosstrees-shell
pnpm exec tauri build --bundles deb
echo
echo "Bundle written to: target/release/bundle/deb/"