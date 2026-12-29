#!/bin/bash
# Local, offline release. The resources and Cargo cache must be prepared first.
set -euo pipefail
umask 077
if [[ $# -ne 1 || "$1" == --help || "$1" == -h ]]; then
    echo 'Usage: ./release.sh NEW_OUTPUT_DIRECTORY'
    exit 0
fi
out="$1"
if [[ "$out" != /* ]]; then out="$PWD/$out"; fi
if [[ -e "$out" || -L "$out" ]]; then
    echo 'Choose a new output directory.' >&2
    exit 2
fi

cd "$(dirname "$0")"
export CARGO_NET_OFFLINE=true
export RUSTUP_AUTO_INSTALL=0
export PYTHONDONTWRITEBYTECODE=1
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export PS_MODEL_DIR="${PS_MODEL_DIR:-$PWD/.resources/astrlink-guard/int8}"
export PS_ORT_LIB="${PS_ORT_LIB:-$PWD/.resources/onnxruntime-osx-arm64-1.32.0/lib/libonnxruntime.1.32.0.dylib}"
py="${PS_PYTHON:-python3}"
if [[ ! -d "$PS_MODEL_DIR" || ! -f "$PS_ORT_LIB" ]]; then
    echo 'Missing AstrLink Guard or ONNX Runtime. Follow the resource setup in README.md.' >&2
    exit 2
fi
"$py" -c 'import sys; assert sys.version_info >= (3, 11), "Python 3.11+ is required"; import numpy'
exec "$py" -B packaging/assemble.py "$out"
