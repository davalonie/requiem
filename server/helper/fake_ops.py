"""Operations for the server's helper tests (REQUIEM_HELPER_EXTRA=fake_ops). Never loaded in
production: they sleep, crash, leave a child process or a temporary file on purpose."""

import os
import subprocess
import time


def register(op, Job, Failure):
    @op("echo")
    def echo(job, args):
        return args

    @op("sleep")
    def sleep(job, args):
        """Sleeps `ms`, checking for cancellation every 10 ms and reporting progress."""
        end = time.monotonic() + args.get("ms", 0) / 1000
        step = 0
        while time.monotonic() < end:
            job.check()
            time.sleep(0.01)
            step += 1
            if step % 10 == 0:
                job.progress({"step": step})
        return {"slept": args.get("ms", 0), "tag": args.get("tag")}

    @op("crash")
    def crash(job, args):
        os._exit(3)

    @op("child")
    def child(job, args):
        """Starts a long child, as yt-dlp starts ffmpeg, and reports its pid."""
        proc = subprocess.Popen(["sleep", "600"])
        job.progress({"child": proc.pid})
        while True:
            job.check()
            time.sleep(0.01)

    @op("tempfile")
    def tempfile(job, args):
        path = os.path.join(os.environ["TMPDIR"], "partial.m4a")
        with open(path, "wb") as f:
            f.write(b"\0" * 1024)
        return {"path": path}

    @op("fail")
    def fail(job, args):
        raise Failure("transient", "provider unreachable", True)

    @op("peak")
    def peak(job, args):
        for line in open("/proc/self/status"):
            if line.startswith("VmHWM:"):
                return {"kb": int(line.split()[1])}
        return {"kb": None}

    if os.environ.get("REQUIEM_HELPER_FAKE_RESOLVE") != "1":
        return
    resolved = {"count": 0}

    @op("resolve")
    def resolve(job, args):
        """Stands in for yt-dlp: a URL that names how many resolutions this helper made."""
        resolved["count"] += 1
        time.sleep(0.05)
        expires = int(time.time()) + 6 * 3600
        return {"url": f"https://fixture.invalid/{args['videoId']}?expire={expires}&n={resolved['count']}",
                "headers": {"User-Agent": "fixture"}, "expires": expires, "ext": "m4a"}
