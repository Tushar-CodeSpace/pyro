#!/usr/bin/env bash
set -euo pipefail

REPO_URL="${PYRO_APT_URL:-https://tushar-codespace.github.io/pyro/apt}"
KEYRING="/etc/apt/keyrings/pyro.gpg"
LIST_FILE="/etc/apt/sources.list.d/pyro.list"

usage() {
    cat <<'EOF'
Usage:
  scripts/install-apt.sh              Configure APT repo and install pyro
  scripts/install-apt.sh --upgrade    Update APT index and upgrade pyro
  scripts/install-apt.sh --local <file.deb>
                                      Install or upgrade pyro from a local .deb
EOF
}

case "${1:-}" in
    -h|--help)
        usage
        exit 0
        ;;
    --upgrade)
        sudo apt update
        sudo apt install --only-upgrade -y pyro
        exit 0
        ;;
    --local)
        DEB_FILE="${2:-}"
        if [[ -z "${DEB_FILE}" || ! -f "${DEB_FILE}" ]]; then
            echo "error: provide a valid .deb file path" >&2
            usage >&2
            exit 1
        fi
        sudo apt install -y "${DEB_FILE}"
        exit 0
        ;;
    "")
        ;;
    *)
        echo "error: unknown option: $1" >&2
        usage >&2
        exit 1
        ;;
esac

if ! command -v curl >/dev/null 2>&1; then
    echo "error: curl is required to fetch the APT signing key" >&2
    exit 1
fi

sudo mkdir -p /etc/apt/keyrings
curl -fsSL "${REPO_URL}/pyro.gpg" | sudo tee "${KEYRING}" >/dev/null
echo "deb [signed-by=${KEYRING}] ${REPO_URL} stable main" | sudo tee "${LIST_FILE}" >/dev/null

sudo apt update
sudo apt install -y pyro
echo "Installed pyro. Upgrade later with: sudo apt update && sudo apt upgrade pyro"
