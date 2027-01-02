"""A provider that refuses songs with yt-dlp's own words, for `playback_failures_lab.py`.

Loaded into the real helper (REQUIEM_HELPER_EXTRA=failing_provider). Only the extraction is replaced, so the
operation that answers and the classifier that reads the message are the real ones. What happens to a video depends
on how its id starts. Each extraction is one line of REQUIEM_FAILING_LOG.
"""
from __future__ import annotations

import os
import time

HINT = "Use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ"
# As yt-dlp 2026.10.26 writes them (extractor/youtube/_video.py), around what YouTube says.
SAYS = {
    "gone": "Video unavailable. This video is no longer available because the YouTube account associated with this "
            "video has been terminated.",
    "priv": "Private video. Sign in if you've been granted access to this video. " + HINT,
    "ages": "Sign in to confirm your age. This video may be inappropriate for some users. " + HINT,
    "land": "Video unavailable. The uploader has not made this video available in your country",
    "rate": "Video unavailable. This content isn't available, try again later. The current session has been rate-limited "
            "by YouTube for up to an hour. It is recommended to use `-t sleep` to add a delay between video requests to "
            "avoid exceeding the rate limit. For more information, refer to  https://github.com/yt-dlp/yt-dlp/wiki/"
            "Extractors#this-content-isnt-available-try-again-later",
    "capt": "Video unavailable. YouTube is requiring a captcha challenge before playback",
    "bots": "Sign in to confirm you’re not a bot. " + HINT,
    "netw": "Unable to download API page: HTTPSConnection(host='www.youtube.com', port=443): Read timed out. "
            "(read timeout=20.0) (caused by TransportError('timed out'))",
    "oddo": "Something nobody has seen before",
}


def register(op, Job, Failure):
    def extract(video):
        with open(os.environ["REQUIEM_FAILING_LOG"], "a") as log:
            log.write(video + "\n")
        kind = video[:4]
        time.sleep(0.3)
        if kind == "slow":
            time.sleep(60)
        if kind == "dead":
            os._exit(3)
        raise RuntimeError(f"ERROR: [youtube] {video}: {SAYS[kind]}")

    op.__globals__["_resolver"].resolve = extract
