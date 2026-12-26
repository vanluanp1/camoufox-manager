#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
EXEC_PATH="${1:-$REPO_DIR/target/release/camoufox-manager}"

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
ESCAPED_EXEC="$(printf '%s\n' "$EXEC_PATH" | sed 's/[&|\\]/\\&/g')"
ESCAPED_WORK_DIR="$(printf '%s\n' "$REPO_DIR" | sed 's/[&|\\]/\\&/g')"
sed -e "s|__EXEC_PATH__|${ESCAPED_EXEC}|g" \
    -e "s|__WORK_DIR__|${ESCAPED_WORK_DIR}|g" \
    "$TEMPLATE" > "$DESKTOP_DEST"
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
