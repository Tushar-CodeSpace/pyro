#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:-}"
if [[ -z "${VERSION}" ]]; then
    if tag="$(git -C "${ROOT_DIR}" describe --tags --abbrev=0 2>/dev/null)"; then
        VERSION="${tag#v}"
    else
        VERSION="0.3.0"
    fi
fi

# Strip any leading 'v' for Debian version compatibility.
VERSION="${VERSION#v}"
ARCH="${ARCH:-$(dpkg --print-architecture)}"
OUT_DIR="${OUT_DIR:-${ROOT_DIR}/dist}"
PKG_NAME="pyro_${VERSION}_${ARCH}"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

echo "Building pyro ${VERSION} (${ARCH})..."
cargo build --manifest-path "${ROOT_DIR}/pyroc/Cargo.toml" --release
cargo build --manifest-path "${ROOT_DIR}/tools/pyro-interp/Cargo.toml" --release

mkdir -p \
    "${STAGE_DIR}/DEBIAN" \
    "${STAGE_DIR}/usr/bin" \
    "${STAGE_DIR}/usr/share/doc/pyro" \
    "${OUT_DIR}"

install -m 0755 "${ROOT_DIR}/pyroc/target/release/pyro" "${STAGE_DIR}/usr/bin/pyro"
install -m 0755 "${ROOT_DIR}/tools/pyro-interp/target/release/pyro-interp" "${STAGE_DIR}/usr/bin/pyro-interp"
install -m 0644 "${ROOT_DIR}/LICENSE" "${STAGE_DIR}/usr/share/doc/pyro/copyright"

cat > "${STAGE_DIR}/DEBIAN/control" <<EOF
Package: pyro
Version: ${VERSION}
Section: devel
Priority: optional
Architecture: ${ARCH}
Depends: libc6
Recommends: rustc
Homepage: https://github.com/Tushar-CodeSpace/pyro
Maintainer: Tushar-CodeSpace
Description: Static native Python (.py) compiler and bundled bytecode interpreter
 pyro compiles a typed static subset of Python (.py) to standalone native
 executables via Rust, and includes pyro-interp for dynamic scripts.
EOF

DEB_PATH="${OUT_DIR}/${PKG_NAME}.deb"
dpkg-deb --root-owner-group --build "${STAGE_DIR}" "${DEB_PATH}"
echo "Built ${DEB_PATH}"
