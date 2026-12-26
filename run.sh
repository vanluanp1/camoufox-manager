#!/usr/bin/env bash
# Quick-start launcher for camoufox-manager on Linux (CachyOS / Arch / Ubuntu).
# Usage:
#   ./run.sh                 -> Launch Native Desktop GUI (+ background Local API/Web UI)
#   ./run.sh --headless      -> Run server-only mode (Web UI + REST API + HTTP MCP, no GUI)
#   ./run.sh --mcp           -> Run MCP Stdio mode (JSON-RPC 2.0 on stdout)
#   ./run.sh --rebuild [...] -> Rebuild release binary before launching
# All launcher notices write to stderr so `./run.sh --mcp` keeps stdout clean for JSON-RPC.
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

if [[ -d "$HOME/.cargo/bin" && ":$PATH:" != *":$HOME/.cargo/bin:"* ]]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi

REBUILD=0
DEV_MODE=0
PASS_ARGS=()

for arg in "$@"; do
  case "$arg" in
    --rebuild)
      REBUILD=1
      ;;
    --dev)
      DEV_MODE=1
      ;;
    *)
      PASS_ARGS+=("$arg")
      ;;
  esac
done

if [[ "$DEV_MODE" -eq 1 ]]; then
  BIN="$SCRIPT_DIR/target/debug/camoufox-manager"
  if [[ "$REBUILD" -eq 1 || ! -x "$BIN" ]]; then
    echo "[run.sh] Building debug binary..." >&2
    cargo build >&2
  fi
else
  BIN="$SCRIPT_DIR/target/release/camoufox-manager"
  if [[ "$REBUILD" -eq 1 || ! -x "$BIN" ]]; then
    echo "[run.sh] Building release binary (first build may take a moment)..." >&2
    cargo build --release >&2
  fi
fi

# Detect whether user is starting MCP Stdio mode
IS_MCP=0
for arg in ${PASS_ARGS[@]+"${PASS_ARGS[@]}"}; do
  if [[ "$arg" == "--mcp" ]]; then
    IS_MCP=1
    break
  fi
done

if [[ "$IS_MCP" -eq 0 ]]; then
  echo "[run.sh] Starting camoufox-manager from $BIN" >&2
  echo "[run.sh] Modes: default = Native GUI | --headless = Server only | --mcp = MCP Stdio | --rebuild = Rebuild" >&2
fi

exec "$BIN" ${PASS_ARGS[@]+"${PASS_ARGS[@]}"}
