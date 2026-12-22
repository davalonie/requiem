"""Starts a built Requiem image without network and checks what it carries, how it rests and how it stops (#91)."""
import argparse
import os
import subprocess
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CHECK = """
import json, re, sqlite3, subprocess
from urllib.request import urlopen

def get(path):
    with urlopen('http://127.0.0.1:8000' + path, timeout=5) as response:
        return response.headers.get_content_type(), response.read()

if json.loads(get('/health')[1]) != {'status': 'ok'}:
    raise SystemExit('The server is not healthy.')
scripts = re.findall(r'/assets/[A-Za-z0-9_.-]+[.]js', get('/')[1].decode())
if not scripts:
    raise SystemExit('The built web is not served.')
modules = {name for script in scripts for name in re.findall(r'[A-Za-z0-9_]+-[A-Za-z0-9_-]+[.]wasm', get(script)[1].decode())}
if not modules or any(get('/assets/' + name)[0] != 'application/wasm' for name in modules):
    raise SystemExit('Requiem Core is not in the web.')
for name in ('requiem.db', 'cache.db'):
    with sqlite3.connect(f'file:/app/data/{name}?mode=ro', uri=True) as db:
        if db.execute('pragma quick_check').fetchone()[0] != 'ok':
            raise SystemExit(f'{name} is damaged.')
for tool in (['ffmpeg', '-version'], ['ffprobe', '-version'], ['deno', '--version'], ['requiem-convert', '--help']):
    subprocess.run(tool, check=True, stdout=subprocess.DEVNULL)
asked = ''.join(json.dumps({'id': n, 'op': op}) + '\\n' for n, op in enumerate(['version']))
answer = subprocess.run(['python3', '/app/helper/requiem_helper.py'], input=asked, capture_output=True, text=True, check=True)
version = [json.loads(line)['result'] for line in answer.stdout.splitlines() if 'result' in line][0]
if not version['ytDlp']:
    raise SystemExit('The helper has no yt-dlp.')
import ytmusicapi
print('helper:', version)
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", help="Tag or ID of a built image")
    image = parser.parse_args().image
    docker = ["docker", "--config", os.environ.get("DOCKER_CONFIG", str(ROOT / "runtime/docker-config"))]
    name = f"requiem-smoke-{uuid.uuid4().hex}"

    def run(*args, **options):
        result = subprocess.run([*docker, *args], capture_output=True, text=True, **options)
        if result.returncode:
            raise SystemExit(f"docker {args[0]} failed:\n{result.stdout[-1000:]}{result.stderr[-2000:]}")
        return result.stdout.strip()

    def processes():
        return [line.split(None, 1)[1] for line in run("top", name, "-eo", "pid,args").splitlines()[1:]]

    run("run", "--pull=never", "--detach", "--name", name, "--network", "none", "--read-only", "--cap-drop", "ALL",
        "--security-opt", "no-new-privileges", "--tmpfs", "/tmp:mode=1777", "--tmpfs", "/app/data:uid=1000,gid=1000",
        "--tmpfs", "/app/cache:uid=1000,gid=1000", "--tmpfs", "/music:uid=1000,gid=1000", image)
    try:
        for _ in range(60):
            if run("inspect", "-f", "{{.State.Health.Status}}", name) == "healthy":
                break
            time.sleep(1)
        else:
            raise SystemExit("The image never became healthy:\n" + run("logs", name))
        # The health check has run by now, and nothing else has: only the server may be there.
        for _ in range(3):
            run("exec", name, "requiem-server", "health")
        if processes() != ["requiem-server"]:
            raise SystemExit(f"At rest there is more than the server: {processes()}")
        anon = run("exec", name, "awk", "$1 == \"anon\" {printf \"%.1f\", $2 / 1048576}", "/sys/fs/cgroup/memory.stat")
        print(run("exec", name, "python3", "-c", CHECK, timeout=90))
        started = time.monotonic()
        run("stop", "--time", "10", name)
        took, code = time.monotonic() - started, run("inspect", "-f", "{{.State.ExitCode}}", name)
        if code != "0" or took > 8:
            raise SystemExit(f"It did not stop cleanly: code {code} after {took:.1f} s.")
        print(f"ok: health, web, Core, SQLite, converter, FFmpeg, Deno and helper; at rest only the server, {anon} MiB "
              f"of its own memory; stopped in {took:.1f} s.")
    finally:
        subprocess.run([*docker, "rm", "-f", name], check=True, stdout=subprocess.DEVNULL)


if __name__ == "__main__":
    main()
