#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"
if [[ "$(uname -s)" != Linux || "$(uname -m)" != x86_64 ]]; then
    echo '实验包目前需要 Linux x86_64 构建机。' >&2
    exit 1
fi
VERSION="$(awk -F '"' '/^version = / { print $2; exit }' Cargo.toml)"
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]+)?$ ]]; then
    echo 'Cargo.toml 未指定有效的应用版本。' >&2
    exit 1
fi
OUTPUT_DIR="${VELORA_PACKAGE_OUTPUT_DIR:-$REPO_ROOT/dist}"
PACKAGE_NAME="velora-$VERSION-linux-x64-experimental"
mkdir -p "$OUTPUT_DIR"
PACKAGE_WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/velora-linux-package.XXXXXX")"
STAGED_ARCHIVE="$(mktemp "$OUTPUT_DIR/.${PACKAGE_NAME}.XXXXXX")"
cleanup() {
    rm -rf -- "$PACKAGE_WORK_DIR"
    rm -f -- "$STAGED_ARCHIVE"
}
trap cleanup EXIT

cargo build --release --locked --bin velora
PAYLOAD="$PACKAGE_WORK_DIR/$PACKAGE_NAME"
mkdir -p "$PAYLOAD"
install -m 755 "${CARGO_TARGET_DIR:-$REPO_ROOT/target}/release/velora" "$PAYLOAD/velora"
install -m 644 LICENSE-APACHE "$PAYLOAD/LICENSE-APACHE"
python3 scripts/package-provenance.py prepare "$PAYLOAD" "$PAYLOAD/velora"
test -s "$PAYLOAD/BUILD-INPUTS.json"
test -s "$PAYLOAD/THIRD-PARTY.txt"
tar -czf "$STAGED_ARCHIVE" -C "$PACKAGE_WORK_DIR" "$PACKAGE_NAME"
chmod 644 "$STAGED_ARCHIVE"
mv -f -- "$STAGED_ARCHIVE" "$OUTPUT_DIR/$PACKAGE_NAME.tar.gz"
