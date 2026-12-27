#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

if [[ ! -x "${ROOT_DIR}/pyroc/target/release/pyro" ]]; then
    echo "Building pyro release binary..."
    (cd "${ROOT_DIR}/pyroc" && cargo build --release)
fi

python3 "${SCRIPT_DIR}/run_benchmarks.py" "$@"
