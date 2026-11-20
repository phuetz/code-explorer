#!/usr/bin/env bash
# ──────────────────────────────────────────────────────────────────────
# Code Explorer — Release Build Script
#
# Produces:
#   1. code-explorer CLI binary          → target/release/code-explorer(.exe)
#   2. Code Explorer Desktop installer   → target/release/bundle/
#
# Usage:
#   ./build-release.sh          # build both CLI + Desktop
#   ./build-release.sh cli      # CLI only
#   ./build-release.sh desktop  # Desktop with its CLI sidecar
# ──────────────────────────────────────────────────────────────────────
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

# Colors
GREEN='\033[0;32m'
CYAN='\033[0;36m'
YELLOW='\033[1;33m'
RED='\033[0;31m'
NC='\033[0m'

info()  { echo -e "${CYAN}[INFO]${NC}  $*"; }
ok()    { echo -e "${GREEN}[OK]${NC}    $*"; }
warn()  { echo -e "${YELLOW}[WARN]${NC}  $*"; }
err()   { echo -e "${RED}[ERR]${NC}   $*"; exit 1; }

MODE="${1:-all}"
if [[ $# -gt 0 ]]; then shift; fi
case "$MODE" in all|cli|desktop) ;; *) err "Usage: $0 [all|cli|desktop] [Tauri build options]" ;; esac
# Linux J1 ships the DEB and RPM installers. AppImage's linuxdeploy has
# additional host requirements and can be requested explicitly via --bundles.
if [[ $# -eq 0 && "$(uname -s)" == "Linux" ]]; then
    set -- --bundles deb,rpm
fi
BUILD_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
[[ "$BUILD_TARGET_DIR" = /* ]] || BUILD_TARGET_DIR="$ROOT/$BUILD_TARGET_DIR"

# ─── Pre-flight checks ──────────────────────────────────────────────

info "Checking prerequisites..."

command -v cargo >/dev/null 2>&1 || err "cargo not found. Install Rust: https://rustup.rs"
command -v python3 >/dev/null 2>&1 || err "python3 not found"

if [[ "$MODE" == "all" || "$MODE" == "desktop" ]]; then
    command -v npm >/dev/null 2>&1 || err "npm not found. Install Node.js: https://nodejs.org"
    command -v cargo-tauri >/dev/null 2>&1 || {
        warn "cargo-tauri not found, installing..."
        cargo install tauri-cli --locked
    }
fi

ok "Prerequisites OK"

# ─── Step 1: Build CLI ──────────────────────────────────────────────

if [[ "$MODE" == "all" || "$MODE" == "cli" || "$MODE" == "desktop" ]]; then
    info "Building CLI (release)..."
    python3 scripts/build-release-cli.py

    # Locate binary
    if [[ -f "$BUILD_TARGET_DIR/release/code-explorer.exe" ]]; then
        CLI_BIN="$BUILD_TARGET_DIR/release/code-explorer.exe"
    else
        CLI_BIN="$BUILD_TARGET_DIR/release/code-explorer"
    fi

    CLI_SIZE=$(du -h "$CLI_BIN" | cut -f1)
    ok "CLI binary: $CLI_BIN ($CLI_SIZE)"
fi

# ─── Step 2: Build Desktop ──────────────────────────────────────────

if [[ "$MODE" == "all" || "$MODE" == "desktop" ]]; then
    info "Installing frontend dependencies..."
    cd crates/code-explorer-desktop/ui
    npm ci
    cd "$ROOT"

    info "Building Desktop app (release)..."
    cd crates/code-explorer-desktop
    cargo tauri build "$@"
    cd "$ROOT"

    # Find installer output
    BUNDLE_DIR="$BUILD_TARGET_DIR/release/bundle"
    if [[ -d "$BUNDLE_DIR" ]]; then
        ok "Desktop installers:"
        find "$BUNDLE_DIR" -type f \( -name "*.msi" -o -name "*.exe" -o -name "*.dmg" -o -name "*.AppImage" -o -name "*.deb" -o -name "*.rpm" \) 2>/dev/null | while read -r f; do
            SIZE=$(du -h "$f" | cut -f1)
            echo -e "       $f ($SIZE)"
        done
    else
        warn "Bundle directory not found at $BUNDLE_DIR"
    fi
fi

# ─── Summary ─────────────────────────────────────────────────────────

echo ""
echo -e "${GREEN}════════════════════════════════════════${NC}"
echo -e "${GREEN}  Build complete!${NC}"
echo -e "${GREEN}════════════════════════════════════════${NC}"

if [[ "$MODE" == "all" || "$MODE" == "cli" || "$MODE" == "desktop" ]]; then
    echo -e "  CLI:     ${CYAN}${CLI_BIN:-target/release/code-explorer}${NC}"
fi
if [[ "$MODE" == "all" || "$MODE" == "desktop" ]]; then
    echo -e "  Desktop: ${CYAN}$BUILD_TARGET_DIR/release/bundle/${NC}"
fi
echo ""
