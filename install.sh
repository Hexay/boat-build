#!/bin/sh
# Installs boat-build into ~/.local/bin (or $BOAT_BUILD_DIR):
#   curl -fsSL https://raw.githubusercontent.com/Hexay/boat-build/main/install.sh | sh
set -eu

REPO="${BOAT_BUILD_REPO:-Hexay/boat-build}"
TAG="${BOAT_BUILD_TAG:-latest}"
DIR="${BOAT_BUILD_DIR:-$HOME/.local/bin}"

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) target=x86_64-unknown-linux-musl ;;
  Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-musl ;;
  Darwin-x86_64) target=x86_64-apple-darwin ;;
  Darwin-arm64) target=aarch64-apple-darwin ;;
  MINGW* | MSYS* | CYGWIN*)
    echo "boat-build: on Windows run install.ps1 in PowerShell, or npm i -g boat-build" >&2
    exit 1 ;;
  *) echo "boat-build: no build for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac

asset="boat-build-$target.tar.gz"
if [ "$TAG" = latest ]; then
  base="https://github.com/$REPO/releases/latest/download"
else
  base="https://github.com/$REPO/releases/download/$TAG"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT INT TERM
curl -fsSL "$base/$asset" -o "$tmp/$asset"
curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS"

expected="$(awk -v a="$asset" '$2 == a || $2 == "*" a { print $1 }' "$tmp/SHA256SUMS")"
if [ -z "$expected" ] || [ "$(printf '%s\n' "$expected" | wc -l)" -ne 1 ]; then
  echo "boat-build: no single checksum for $asset in SHA256SUMS" >&2; exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmp/$asset" | awk '{print $1}')"
else
  actual="$(shasum -a 256 "$tmp/$asset" | awk '{print $1}')"
fi
if [ "$actual" != "$expected" ]; then
  echo "boat-build: checksum mismatch for $asset (expected $expected, got $actual)" >&2; exit 1
fi

tar -xzf "$tmp/$asset" -C "$tmp"
mkdir -p "$DIR"
install -m 755 "$tmp/boat-build" "$DIR/boat-build"
echo "installed $DIR/boat-build ($("$DIR/boat-build" --version))"
case ":$PATH:" in
  *":$DIR:"*) ;;
  *) echo "add $DIR to your PATH to run boat-build from anywhere" ;;
esac
