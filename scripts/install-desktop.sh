#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
RAW_EXEC_PATH="${1:-$REPO_DIR/target/release/camoufox-manager}"

canonicalize_path() {
    local input="$1"
    if [[ "$input" == "~/"* ]]; then
        input="$HOME/${input#"~/"}"
    fi
    if command -v realpath >/dev/null 2>&1 && realpath -m / >/dev/null 2>&1; then
        realpath -m -- "$input"
        return 0
    fi
    if [[ "$input" != /* ]]; then
        input="$PWD/$input"
    fi
    local dir base
    dir="$(dirname -- "$input")"
    base="$(basename -- "$input")"
    if [[ -d "$dir" ]]; then
        printf '%s/%s\n' "$(cd "$dir" && pwd)" "$base"
    else
        printf '%s\n' "$input"
    fi
}

escape_desktop_string() {
    local s="$1"
    s="${s//\\/\\\\}"
    printf '%s' "$s"
}

escape_desktop_exec() {
    local s="$1"
    # Escape % -> %% for Freedesktop Exec field codes.
    s="${s//%/%%}"
    if [[ "$s" =~ [[:space:]\"\'\\\>\<\~\|\&\;\$\*\?\#\(\)\`] ]]; then
        # Level 2 (Exec double-quoted arg) escaping for \, ", `, $
        s="${s//\\/\\\\}"
        s="${s//\"/\\\"}"
        s="${s//\`/\\\`}"
        s="${s//\$/\\\$}"
        # Level 1 (.desktop string value) escaping for \
        s="${s//\\/\\\\}"
        printf '"%s"' "$s"
    else
        printf '%s' "$s"
    fi
}

EXEC_PATH="$(canonicalize_path "$RAW_EXEC_PATH")"
if [[ "$EXEC_PATH" == *$'\n'* || "$EXEC_PATH" == *$'\r'* ]]; then
    echo "Error: executable path must not contain newlines" >&2
    exit 1
fi

EXEC_DIR="$(dirname -- "$EXEC_PATH")"
if [[ "$EXEC_DIR" == "$REPO_DIR/target/release" \
   || "$EXEC_DIR" == "$REPO_DIR/target/debug" \
   || "$EXEC_DIR" == "$REPO_DIR"/target/*/release \
   || "$EXEC_DIR" == "$REPO_DIR"/target/*/debug ]]; then
    WORK_DIR="$REPO_DIR"
else
    WORK_DIR="$EXEC_DIR"
fi

ICON_BASE="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
TEMPLATE="$REPO_DIR/assets/camoufox-manager.desktop.template"
DESKTOP_DEST="$APP_DIR/camoufox-manager.desktop"

for size in 64 256 512; do
    src="$REPO_DIR/assets/icon-${size}.png"
    dst_dir="$ICON_BASE/${size}x${size}/apps"
    if [[ ! -f "$src" ]]; then
        echo "Error: missing icon asset $src" >&2
        exit 1
    fi
    mkdir -p "$dst_dir"
    cp -f "$src" "$dst_dir/camoufox-manager.png"
done

mkdir -p "$APP_DIR"
EXEC_CMD="$(escape_desktop_exec "$EXEC_PATH")"
TRY_EXEC="$(escape_desktop_string "$EXEC_PATH")"
WORK_DIR_ESCAPED="$(escape_desktop_string "$WORK_DIR")"

# Prevent Bash 5.2+ patsub_replacement from interpreting '&' or '\' in replacement paths.
shopt -u patsub_replacement 2>/dev/null || true
CONTENT="$(<"$TEMPLATE")"
CONTENT="${CONTENT//__EXEC_CMD__/$EXEC_CMD}"
CONTENT="${CONTENT//__TRY_EXEC__/$TRY_EXEC}"
CONTENT="${CONTENT//__WORK_DIR__/$WORK_DIR_ESCAPED}"
printf '%s\n' "$CONTENT" > "$DESKTOP_DEST"
chmod 644 "$DESKTOP_DEST"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
fi

if command -v kbuildsycoca6 >/dev/null 2>&1; then
    kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
elif command -v kbuildsycoca5 >/dev/null 2>&1; then
    kbuildsycoca5 --noincremental >/dev/null 2>&1 || true
fi

echo "Installed Camoufox Manager desktop shortcut: $DESKTOP_DEST"
echo "Installed icons into: $ICON_BASE/{64x64,256x256,512x512}/apps/camoufox-manager.png"
echo "Executable path: $EXEC_PATH"
echo "Working directory: $WORK_DIR"
