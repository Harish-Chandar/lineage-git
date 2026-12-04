#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TARGET_DIR="$SCRIPT_DIR/target/release"

echo "Building lineage in release mode..."
cd "$SCRIPT_DIR"
cargo build --release

if [[ ! -f "$TARGET_DIR/lineage" ]]; then
    echo "Error: Build succeeded but lineage binary not found at $TARGET_DIR/lineage"
    exit 1
fi

if [[ -z "${PREFIX:-}" ]]; then
    USER_BIN="$HOME/.local/bin"
    if [[ -d "$(dirname "$USER_BIN")" ]] && [[ -w "$(dirname "$USER_BIN")" ]]; then
        INSTALL_DIR="$USER_BIN"
        USE_SUDO=false
    else
        INSTALL_DIR="/usr/local/bin"
        USE_SUDO=true
    fi
else
    INSTALL_DIR="$PREFIX/bin"
    USE_SUDO=false
fi

echo "Installing lineage to $INSTALL_DIR..."

# Kill any running lineage processes
# Use a subprocess to avoid matching the current script
if command -v pkill >/dev/null 2>&1; then
    (pkill -f "^lineage$" 2>/dev/null || true) &
fi
sleep 0.2

if [[ "$USE_SUDO" == true ]]; then
    sudo mkdir -p "$INSTALL_DIR"
    sudo cp "$TARGET_DIR/lineage" "$INSTALL_DIR/lineage"
    sudo chmod +x "$INSTALL_DIR/lineage"
else
    mkdir -p "$INSTALL_DIR"
    cp "$TARGET_DIR/lineage" "$INSTALL_DIR/lineage"
    chmod +x "$INSTALL_DIR/lineage"
fi

echo "Successfully installed lineage to $INSTALL_DIR/lineage"
echo ""

# Add to PATH if needed
if [[ "$INSTALL_DIR" == "$HOME/.local/bin" ]] && ! [[ ":$PATH:" == *":$HOME/.local/bin:"* ]]; then
    echo "Note: $HOME/.local/bin is not in your PATH."
    echo "Add this to your shell profile (~/.bashrc, ~/.zshrc, etc.):"
    echo ""
    echo "    export PATH=\"\$HOME/.local/bin:\$PATH\""
    echo ""
fi

echo "You can now run 'lineage'"
