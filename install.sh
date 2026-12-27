#!/usr/bin/env bash
set -euo pipefail

# Single-command installer for pyro (and pyro-interp).
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/Tushar-CodeSpace/pyro/main/install.sh | bash
#
# Environment overrides:
#   PYRO_REPO      Git repository URL (default: https://github.com/Tushar-CodeSpace/pyro.git)
#   PYRO_APT_URL   Signed APT repo base URL (default: https://tushar-codespace.github.io/pyro/apt)
#   PYRO_HOME      Checkout directory for source installs (default: $HOME/.local/share/pyro)
#   PYRO_BIN_DIR   Symlink directory for source installs (default: $HOME/.local/bin)
#   PYRO_FROM_SRC  Set to 1 to force building from source

REPO_SLUG="Tushar-CodeSpace/pyro"
REPO_URL="${PYRO_REPO:-https://github.com/${REPO_SLUG}.git}"
APT_URL="${PYRO_APT_URL:-https://tushar-codespace.github.io/pyro/apt}"
PYRO_HOME="${PYRO_HOME:-${HOME}/.local/share/pyro}"
PYRO_BIN_DIR="${PYRO_BIN_DIR:-${HOME}/.local/bin}"
KEYRING="/etc/apt/keyrings/pyro.gpg"
LIST_FILE="/etc/apt/sources.list.d/pyro.list"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
    cat <<'EOF'
Install or upgrade pyro with one command:
  curl -fsSL https://raw.githubusercontent.com/Tushar-CodeSpace/pyro/main/install.sh | bash

Optional flags/env:
  PYRO_FROM_SRC=1   Force building from source
  PYRO_BIN_DIR=...  Target dir for source-build symlinks (default: ~/.local/bin)
  PYRO_HOME=...     Source checkout dir (default: ~/.local/share/pyro)
EOF
    exit 0
fi

warn_if_no_rustc() {
    if ! command -v rustc >/dev/null 2>&1; then
        echo ""
        echo "Note: 'rustc' is not on PATH yet. pyro needs rustc to compile .py files."
        echo "Install it via rustup (recommended): curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
        echo "Or on Debian/Ubuntu: sudo apt install -y rustc"
    fi
}

install_via_apt_repo() {
    echo "Installing pyro from signed APT repository (${APT_URL})..."
    sudo mkdir -p /etc/apt/keyrings
    curl -fsSL "${APT_URL}/pyro.gpg" | sudo tee "${KEYRING}" >/dev/null
    echo "deb [signed-by=${KEYRING}] ${APT_URL} stable main" | sudo tee "${LIST_FILE}" >/dev/null
    sudo apt-get update
    sudo apt-get install -y pyro
    echo "Done. Upgrade anytime with: sudo apt update && sudo apt upgrade pyro"
    warn_if_no_rustc
}

try_install_release_deb() {
    local arch deb_url deb_file
    arch="$(dpkg --print-architecture)"
    deb_url="$(
        curl -fsSL "https://api.github.com/repos/${REPO_SLUG}/releases/latest" 2>/dev/null \
            | sed -n "s/.*\"browser_download_url\":[[:space:]]*\"\([^\"]*_${arch}\.deb\)\".*/\1/p" \
            | head -n 1
    )"
    if [[ -z "${deb_url}" ]]; then
        return 1
    fi
    deb_file="${TMP_DIR}/$(basename "${deb_url}")"
    echo "Downloading ${deb_url}..."
    curl -fsSL "${deb_url}" -o "${deb_file}"
    sudo apt-get install -y "${deb_file}"
    echo "Done. Installed from GitHub Release .deb."
    warn_if_no_rustc
    return 0
}

install_from_source() {
    for tool in git cargo; do
        if ! command -v "${tool}" >/dev/null 2>&1; then
            echo "error: '${tool}' is required to build pyro from source." >&2
            echo "Install Rust via: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
            exit 1
        fi
    done

    if [[ -d "${PYRO_HOME}/.git" ]]; then
        echo "Updating existing checkout at ${PYRO_HOME}..."
        git -C "${PYRO_HOME}" fetch --tags origin
        git -C "${PYRO_HOME}" pull --ff-only origin main
    else
        echo "Cloning ${REPO_URL} into ${PYRO_HOME}..."
        mkdir -p "$(dirname "${PYRO_HOME}")"
        git clone --depth 1 "${REPO_URL}" "${PYRO_HOME}"
    fi

    echo "Building pyro and pyro-interp (release mode)..."
    cargo build --manifest-path "${PYRO_HOME}/pyroc/Cargo.toml" --release
    cargo build --manifest-path "${PYRO_HOME}/tools/pyro-interp/Cargo.toml" --release

    mkdir -p "${PYRO_BIN_DIR}"
    ln -sf "${PYRO_HOME}/pyroc/target/release/pyro" "${PYRO_BIN_DIR}/pyro"
    ln -sf "${PYRO_HOME}/tools/pyro-interp/target/release/pyro-interp" "${PYRO_BIN_DIR}/pyro-interp"

    echo "Installed pyro and pyro-interp into ${PYRO_BIN_DIR}."
    case ":${PATH}:" in
        *":${PYRO_BIN_DIR}:"*) ;;
        *)
            echo "Add ${PYRO_BIN_DIR} to your PATH:"
            echo "  export PATH=\"${PYRO_BIN_DIR}:\$PATH\""
            ;;
    esac
    warn_if_no_rustc
}

if [[ "${PYRO_FROM_SRC:-0}" != "1" ]] \
    && command -v apt-get >/dev/null 2>&1 \
    && command -v dpkg >/dev/null 2>&1 \
    && command -v sudo >/dev/null 2>&1 \
    && command -v curl >/dev/null 2>&1; then
    if curl -fsSLI "${APT_URL}/pyro.gpg" >/dev/null 2>&1; then
        install_via_apt_repo
        exit 0
    fi
    if try_install_release_deb; then
        exit 0
    fi
fi

install_from_source
