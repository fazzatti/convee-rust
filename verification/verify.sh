#!/usr/bin/env bash
# Use one checksummed solver distribution for proof runs and local replay.
set -euo pipefail
cd "$(dirname "$0")"
python3 -B audit.py
version=4.11.0
case "$(uname -sm)" in
    "Darwin arm64") platform=arm64-macos-13; hash=c90c75e7d5db9c6ccbb7127840dfe43f0ac938b039a7ebed146d8ead383a572f ;;
    "Darwin x86_64") platform=x64-macos-13; hash=5fc0de946c5b2fad33f16bd22a5b06f4fd0dfa7f6d770284237e3f1f3ca9f73d ;;
    "Linux x86_64") platform=x64-ubuntu-22.04; hash=a46a9ff7cdd720f7955854c78e95df13f4cfe6b80691b05f8654fe19e8267179 ;;
    *) echo "Run dafny verify models/*.dfy with Dafny $version" >&2; exit 1 ;;
esac
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
url="https://github.com/dafny-lang/dafny/releases/download/v$version/dafny-$version-$platform.zip"
curl --proto '=https' --proto-redir '=https' --fail --silent --show-error --location --connect-timeout 15 --max-time 120 --retry 3 --retry-all-errors "$url" -o "$scratch/dafny.zip"
(cd "$scratch" && printf '%s  dafny.zip\n' "$hash" | shasum -a 256 -c -)
unzip -q "$scratch/dafny.zip" -d "$scratch"
"$scratch/dafny/dafny" --version
"$scratch/dafny/dafny" verify models/*.dfy --verification-time-limit 30
python3 -B model_mutations.py "$scratch/dafny/dafny"
