#!/bin/bash
# What the labs need on a Mac of GitHub: the server of Requiem, a real Navidrome, ffmpeg and their Python. In `lab/`.
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p lab
case $(uname -m) in
  arm64) for=arm64 sum=9b33af9570ada5767eb4f020f6bb1fec7bbda3c0c4970cc568463de0b558b304 ;;
  *) for=amd64 sum=e98ba3537b2ff272e3bb3968c17136a4f651646e443acc9a46d0cf5c81841e4f ;;
esac
curl -fsSL -o lab/navidrome.tar.gz "https://github.com/navidrome/navidrome/releases/download/v0.66.0/navidrome_0.66.0_darwin_$for.tar.gz"
echo "$sum  lab/navidrome.tar.gz" | shasum -a 256 -c
tar -xzf lab/navidrome.tar.gz -C lab navidrome
brew list ffmpeg >/dev/null 2>&1 || brew install --quiet ffmpeg
brew list xcodegen >/dev/null 2>&1 || brew install --quiet xcodegen
python3 -m venv lab/venv
lab/venv/bin/pip install -q -r middleware/requirements-dev.txt
cargo build --locked -p requiem-server
