#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 ]]; then
    echo "Usage: $0 <deb_dir> <apt_out_dir>" >&2
    exit 1
fi

DEB_DIR="$(cd "$1" && pwd)"
OUT_DIR="$2"
KEY_ID="${APT_GPG_KEY_ID:-}"

for tool in dpkg-scanpackages apt-ftparchive gpg; do
    if ! command -v "${tool}" >/dev/null 2>&1; then
        echo "error: required tool '${tool}' not found" >&2
        exit 1
    fi
done

if [[ -z "${KEY_ID}" ]]; then
    KEY_ID="$(gpg --list-secret-keys --with-colons | awk -F: '$1 == "sec" { print $5; exit }')"
fi
if [[ -z "${KEY_ID}" ]]; then
    echo "error: no GPG secret key found; set APT_GPG_KEY_ID or import a key" >&2
    exit 1
fi

rm -rf "${OUT_DIR}"
mkdir -p "${OUT_DIR}/pool/main/p/pyro"

shopt -s nullglob
DEBS=("${DEB_DIR}"/*.deb)
shopt -u nullglob
if [[ ${#DEBS[@]} -eq 0 ]]; then
    echo "error: no .deb files found in ${DEB_DIR}" >&2
    exit 1
fi

cp -f "${DEBS[@]}" "${OUT_DIR}/pool/main/p/pyro/"

# Discover all architectures present in the pool.
ARCHES=()
for deb in "${OUT_DIR}/pool/main/p/pyro/"*.deb; do
    arch="$(dpkg-deb -f "${deb}" Architecture)"
    seen=0
    for existing in "${ARCHES[@]}"; do
        if [[ "${existing}" == "${arch}" ]]; then
            seen=1
            break
        fi
    done
    if [[ ${seen} -eq 0 ]]; then
        ARCHES+=("${arch}")
    fi
done

cd "${OUT_DIR}"
for arch in "${ARCHES[@]}"; do
    bin_dir="dists/stable/main/binary-${arch}"
    mkdir -p "${bin_dir}"
    dpkg-scanpackages --arch "${arch}" pool/ /dev/null > "${bin_dir}/Packages"
    gzip -9 -c "${bin_dir}/Packages" > "${bin_dir}/Packages.gz"
done

ARCH_LIST="${ARCHES[*]}"
apt-ftparchive \
    -o "APT::FTPArchive::Release::Origin=pyro" \
    -o "APT::FTPArchive::Release::Label=pyro" \
    -o "APT::FTPArchive::Release::Suite=stable" \
    -o "APT::FTPArchive::Release::Codename=stable" \
    -o "APT::FTPArchive::Release::Architectures=${ARCH_LIST}" \
    -o "APT::FTPArchive::Release::Components=main" \
    -o "APT::FTPArchive::Release::Description=pyro APT repository" \
    release dists/stable > dists/stable/Release

GPG_OPTS=(--batch --yes --pinentry-mode loopback --local-user "${KEY_ID}")
if [[ -n "${APT_GPG_PASSPHRASE:-}" ]]; then
    GPG_OPTS+=(--passphrase "${APT_GPG_PASSPHRASE}")
fi

gpg "${GPG_OPTS[@]}" --armor --detach-sign --output dists/stable/Release.gpg dists/stable/Release
gpg "${GPG_OPTS[@]}" --clearsign --output dists/stable/InRelease dists/stable/Release
gpg --batch --yes --export "${KEY_ID}" > pyro.gpg

echo "Generated signed APT repository at ${OUT_DIR} for architectures: ${ARCH_LIST}"
