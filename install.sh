#!/usr/bin/env bash
# Auralis one-shot installer for Linux x86_64.
#
# Installs:
#   - Nightcap 0.7.0 (pinned Flatpak bundle) + blocks updates past 0.7.0
#   - Auralis release binaries, icons, desktop launcher and license notices
#   - luau-compile (release 735) in ~/.cache/luaria/luau-compile
#
# Usage:
#   ./install.sh [--skip-nightcap] [--skip-luau] [--skip-deps]
#   AURALIS_VERSION=v1.1.0 ./install.sh
#
# Run without root; sudo is only used if system packages need installing.

set -euo pipefail

AURALIS_REPO="${AURALIS_REPO:-exonoxic/Auralis}"
AURALIS_TAG="${AURALIS_VERSION:-}"
AURALIS_BIN_DIR="${AURALIS_BIN_DIR:-$HOME/.local/bin}"
AURALIS_DATA_DIR="${AURALIS_DATA_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}}"
AURALIS_SRC_DIR="${AURALIS_SOURCE_DIR:-$HOME/Auralis}"

NIGHTCAP_VERSION="0.7.0"
NIGHTCAP_ASSET="Nightcap-x86_64.flatpak"
NIGHTCAP_URL="https://github.com/CoderDayton/nightcap/releases/download/v${NIGHTCAP_VERSION}/${NIGHTCAP_ASSET}"
NIGHTCAP_SHA256="9857c42a8d7054059a0941a5d0bbfa4fb7bb08ebea57c98e15e2a82ea2332c64"

SKIP_NIGHTCAP=0
SKIP_LUAU=0
SKIP_DEPS=0

usage() {
    sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
    case "$1" in
        --skip-nightcap) SKIP_NIGHTCAP=1 ;;
        --skip-luau) SKIP_LUAU=1 ;;
        --skip-deps) SKIP_DEPS=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
    esac
    shift
done

log() { printf '\n==> %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

if [ "$(uname -s)" != "Linux" ]; then
    die "this installer supports Linux only (use WSL2 Ubuntu on Windows)"
fi
if [ "$(uname -m)" != "x86_64" ]; then
    die "this release bundle is for x86_64 Linux (detected $(uname -m))"
fi

as_root() {
    if [ "$(id -u)" -eq 0 ]; then
        "$@"
    elif command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    else
        die "sudo is required to install missing system packages"
    fi
}

have() { command -v "$1" >/dev/null 2>&1; }

missing_deps=()
for cmd in curl tar sha256sum; do
    have "$cmd" || missing_deps+=("$cmd")
done
if [ "$SKIP_NIGHTCAP" -eq 0 ]; then
    have flatpak || missing_deps+=("flatpak")
fi
if [ "$SKIP_LUAU" -eq 0 ]; then
    for cmd in git make c++; do
        have "$cmd" || missing_deps+=("$cmd")
    done
fi
if have ldconfig; then
    ldconfig -p 2>/dev/null | grep 'libgtk-4\.so' >/dev/null || missing_deps+=("libgtk-4")
    ldconfig -p 2>/dev/null | grep 'libwebkitgtk-6\.0' >/dev/null || missing_deps+=("libwebkitgtk-6.0")
fi

if [ "${#missing_deps[@]}" -gt 0 ] && [ "$SKIP_DEPS" -eq 0 ]; then
    log "Installing missing system packages: ${missing_deps[*]}"
    if have apt-get; then
        as_root apt-get update -qq
        as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq \
            libgtk-4-1 libwebkitgtk-6.0-4 flatpak curl tar coreutils git build-essential
    elif have pacman; then
        as_root pacman -S --needed --noconfirm \
            gtk4 webkitgtk-6.0 flatpak curl tar coreutils git base-devel
    elif have dnf; then
        as_root dnf install -y \
            gtk4 webkitgtk6.0 flatpak curl tar coreutils git make gcc-c++
    else
        die "missing packages (${missing_deps[*]}); install GTK4, WebKitGTK 6.0, flatpak, curl, tar, git, make and a C++ compiler manually"
    fi
elif [ "${#missing_deps[@]}" -gt 0 ]; then
    warn "missing packages ignored (${missing_deps[*]}) because --skip-deps was used"
fi

TMPDIR="$(mktemp -d)"
trap 'rm -rf "$TMPDIR"' EXIT

install_nightcap() {
    log "Installing Nightcap ${NIGHTCAP_VERSION} Flatpak"
    flatpak remote-add --user --if-not-exists flathub \
        https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak install --user --noninteractive -y flathub \
        org.gnome.Platform/x86_64/50 >/dev/null

    local installed
    installed="$(flatpak info --user io.github.CoderDayton.nightcap 2>/dev/null \
        | awk -F': *' '/Version:/ {print $2; exit}' || true)"
    if [ "$installed" != "$NIGHTCAP_VERSION" ]; then
        curl -fL --retry 3 -o "$TMPDIR/$NIGHTCAP_ASSET" "$NIGHTCAP_URL"
        printf '%s  %s\n' "$NIGHTCAP_SHA256" "$TMPDIR/$NIGHTCAP_ASSET" | sha256sum -c -
        flatpak install --user --bundle --reinstall --noninteractive -y "$TMPDIR/$NIGHTCAP_ASSET"
    else
        echo "Nightcap ${NIGHTCAP_VERSION} is already installed"
    fi

    flatpak mask --user io.github.CoderDayton.nightcap
    flatpak info --user io.github.CoderDayton.nightcap \
        | grep -E 'ID:|Version:|Branch:|Commit:' || true
}

resolve_tag() {
    if [ -n "$AURALIS_TAG" ]; then
        case "$AURALIS_TAG" in
            v*) printf '%s' "$AURALIS_TAG" ;;
            *) printf 'v%s' "$AURALIS_TAG" ;;
        esac
        return
    fi
    local tag
    tag="$(curl -fsSIL -o /dev/null -w '%{url_effective}' \
        "https://github.com/${AURALIS_REPO}/releases/latest" 2>/dev/null \
        | sed -n 's#.*/tag/##p' | tr -d '\r' | head -1 || true)"
    [ -n "$tag" ] || tag="v1.1.0"
    printf '%s' "$tag"
}

install_auralis() {
    local tag asset base_url stage
    tag="$(resolve_tag)"
    asset="auralis-linux-x86_64.tar.gz"
    base_url="https://github.com/${AURALIS_REPO}/releases/download/${tag}"

    log "Installing Auralis ${tag}"
    curl -fL --retry 3 -o "$TMPDIR/$asset" "$base_url/$asset"
    curl -fL --retry 3 -o "$TMPDIR/SHA256SUMS" "$base_url/SHA256SUMS"
    ( cd "$TMPDIR" && sha256sum -c SHA256SUMS )
    tar -xzf "$TMPDIR/$asset" -C "$TMPDIR"
    stage="$TMPDIR/auralis"
    if [ ! -f "$stage/bin/luaria" ]; then
        die "downloaded archive is missing auralis/bin/luaria"
    fi

    install -d "$AURALIS_BIN_DIR" "$AURALIS_DATA_DIR/applications"
    for b in luaria luaria-cli luaria-mcp luaria-gtk; do
        if [ -f "$stage/bin/$b" ]; then
            install -m 0755 "$stage/bin/$b" "$AURALIS_BIN_DIR/$b"
        fi
    done

    for size in 48 64 128 256 512; do
        if [ -f "$stage/icons/$size.png" ]; then
            local icon_dir="$AURALIS_DATA_DIR/icons/hicolor/${size}x${size}/apps"
            install -d "$icon_dir"
            install -m 0644 "$stage/icons/$size.png" "$icon_dir/luaria.png"
        fi
    done
    if [ -f "$stage/luaria.svg" ]; then
        local svg_dir="$AURALIS_DATA_DIR/icons/hicolor/scalable/apps"
        install -d "$svg_dir"
        install -m 0644 "$stage/luaria.svg" "$svg_dir/luaria.svg"
    fi

    local docs="$AURALIS_DATA_DIR/doc/auralis"
    install -d "$docs/LICENSES"
    for f in LICENSE NOTICE THIRD_PARTY_NOTICES.md; do
        if [ -f "$stage/$f" ]; then
            install -m 0644 "$stage/$f" "$docs/$f"
        fi
    done
    if [ -f "$stage/LICENSES/Luaria-MIT.txt" ]; then
        install -m 0644 "$stage/LICENSES/Luaria-MIT.txt" "$docs/LICENSES/Luaria-MIT.txt"
    fi

    local desktop="$AURALIS_DATA_DIR/applications/dev.luaria.executor.desktop"
    cat > "$desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Auralis
GenericName=Script executor
Comment=Runs Luau scripts in the open Roblox client
Exec=env LUARIA_WRAP=1 $AURALIS_BIN_DIR/luaria
TryExec=$AURALIS_BIN_DIR/luaria
Icon=luaria
Terminal=false
Categories=Development;
Keywords=roblox;luau;script;executor;
StartupNotify=true
StartupWMClass=dev.luaria.executor
EOF
    chmod 0644 "$desktop"

    if have gtk-update-icon-cache; then
        gtk-update-icon-cache -q -t -f "$AURALIS_DATA_DIR/icons/hicolor" 2>/dev/null || true
    fi
    if have update-desktop-database; then
        update-desktop-database -q "$AURALIS_DATA_DIR/applications" 2>/dev/null || true
    fi
    echo "Auralis ${tag} installed to $AURALIS_BIN_DIR/luaria"
}

install_luau_compile() {
    local compiler="${LUAU_COMPILE_PATH:-$HOME/.cache/luaria/luau-compile}"
    if [ -x "$compiler" ]; then
        log "luau-compile already exists at $compiler"
        return
    fi
    log "Building luau-compile (Luau release 735, one time)"
    if [ ! -d "$AURALIS_SRC_DIR/.git" ]; then
        local tag
        tag="$(resolve_tag)"
        git clone --quiet --depth 1 --branch "$tag" \
            "https://github.com/${AURALIS_REPO}.git" "$AURALIS_SRC_DIR" \
            || git clone --quiet --depth 1 \
                "https://github.com/${AURALIS_REPO}.git" "$AURALIS_SRC_DIR"
    fi
    bash "$AURALIS_SRC_DIR/tools/luau.sh"
    [ -x "$compiler" ] || die "luau-compile was not produced at $compiler"
    echo "luau-compile installed at $compiler"
}

if [ "$SKIP_NIGHTCAP" -eq 0 ]; then
    install_nightcap
fi
install_auralis
if [ "$SKIP_LUAU" -eq 0 ]; then
    install_luau_compile
fi

cat <<EOF

Done.

Next steps:
  1. Launch Nightcap ${NIGHTCAP_VERSION}, sign in and join a Roblox experience (Roblox 2.749.1427).
  2. Launch Auralis from your app menu or run: $AURALIS_BIN_DIR/luaria
  3. If it shows disconnected, open Settings -> Client -> Attach client.
  4. Create a script in Editor and press Ctrl+Enter to run it.

Auralis updates automatically from GitHub Releases. Nightcap is pinned to
${NIGHTCAP_VERSION}; remove the pin with:
  flatpak mask --remove --user io.github.CoderDayton.nightcap
EOF
