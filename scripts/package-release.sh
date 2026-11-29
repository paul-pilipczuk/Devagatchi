#!/bin/sh
set -eu

binary=$1
destination=$2
case "$(uname -s)" in
  Linux) os=linux ;;
  Darwin) os=macos ;;
  *) echo "Unsupported release OS" >&2; exit 1 ;;
esac
case "$(uname -m)" in
  aarch64|arm64) arch=aarch64 ;;
  x86_64) arch=x86_64 ;;
  *) echo "Unsupported release architecture" >&2; exit 1 ;;
esac

version=$("$binary" --version)
version=${version#devagatchi }
if ! printf '%s\n' "$version" | awk '/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/ {ok=1} END {exit !ok}'; then
  echo "Expected a stable Devagatchi version" >&2
  exit 1
fi

mkdir -p "$destination"
asset=devagatchi-$os-$arch
cp "$binary" "$destination/$asset"
cd "$destination"
printf 'v%s\n' "$version" > version.txt
if [ "$os" = macos ]; then
  shasum -a 256 "$asset" > "$asset.sha256"
else
  sha256sum "$asset" > "$asset.sha256"
fi
