#!/bin/bash
# What tools/lab/installed_app_lab.py needs on a Windows computer of GitHub: an Ubuntu inside WSL with the server's own
# needs, and a real Navidrome. The server of Requiem is built before, in the job `server` of app-build.yml.
set -euo pipefail
cd "$(dirname "$0")/../.."
if [[ ${1-} == inside ]]; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq
  apt-get install -y -qq --no-install-recommends ca-certificates curl ffmpeg python3-venv >/dev/null
  mkdir -p /opt/lab
  curl -fsSL -o /opt/lab/navidrome.tar.gz https://github.com/navidrome/navidrome/releases/download/v0.66.0/navidrome_0.66.0_linux_amd64.tar.gz
  echo "97e01f314a3539e3a9d6d5872180a41a51aa1de027aa9ba336fb7bedd0a9d916  /opt/lab/navidrome.tar.gz" | sha256sum -c
  tar -xzf /opt/lab/navidrome.tar.gz -C /opt/lab navidrome
  install -m 755 lab-server/requiem-server /opt/lab/requiem-server
  python3 -m venv /opt/lab/venv
  /opt/lab/venv/bin/pip install -q -r middleware/requirements-dev.txt
  exit
fi
export MSYS_NO_PATHCONV=1 WSL_UTF8=1
# Either may hang for ever, once in a while.
for again in 1 2 3; do
  timeout -k 5 200 wsl --install -d Ubuntu-24.04 --no-launch --web-download &&
    timeout -k 5 240 wsl -d Ubuntu-24.04 -u root -- bash tools/app/lab-windows.sh inside && break
  ((again < 3))
  echo "::warning::Ubuntu was not ready, attempt $again"
  timeout 60 wsl --unregister Ubuntu-24.04 || true
  timeout 60 wsl --shutdown || true
done
python -m pip install -q playwright==1.65.0 pillow==13.0.0 winrt-runtime==4.2.1 winrt-Windows.Foundation==4!10.0.28000.3231 \
  winrt-Windows.Foundation.Collections==4!10.0.28000.3231 winrt-Windows.Media==4!10.0.28000.3231 \
  winrt-Windows.Media.Control==4!10.0.28000.3231 winrt-Windows.Storage.Streams==4!10.0.28000.3231
