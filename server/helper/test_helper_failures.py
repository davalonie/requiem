"""What the helper makes of yt-dlp's messages: a limit, a song that cannot be had, a bad moment or something new.
Run with the backend's environment: `.venv/bin/python -m pytest server/helper/test_helper_failures.py`.
"""

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))

import requiem_helper as helper  # noqa: E402

HINT = ("Use --cookies-from-browser or --cookies for the authentication. See  https://github.com/yt-dlp/yt-dlp/wiki/FAQ"
        "#how-do-i-pass-cookies-to-yt-dlp  for how to manually pass cookies.")


@pytest.mark.parametrize(("said", "kind", "reason"), [
    # A limit. YouTube also says «Video unavailable» in the first two.
    ("Video unavailable. This content isn't available, try again later. The current session has been rate-limited by "
     "YouTube for up to an hour. It is recommended to use `-t sleep` to add a delay between video requests",
     "limited", "rate limited"),
    ("Video unavailable. YouTube is requiring a captcha challenge before playback", "limited", "captcha"),
    (f"Sign in to confirm you’re not a bot. {HINT}", "limited", "bot check"),
    (f"Sign in to confirm you're not a bot. {HINT}", "limited", "bot check"),
    ("Unable to download API page: HTTP Error 429: Too Many Requests (caused by <HTTPError 429: Too Many Requests>)",
     "limited", "rate limited"),
    # The song cannot be had.
    ("Video unavailable", "unavailable", "video unavailable"),
    ("This video is unavailable", "unavailable", "video unavailable"),
    ("Video unavailable. This video is no longer available because the YouTube account associated with this video has "
     "been terminated.", "unavailable", "video unavailable"),
    ("This video has been removed by the uploader", "unavailable", "video unavailable"),
    ("This video isn't available anymore", "unavailable", "video unavailable"),
    ("The uploader has not made this video available in your country", "unavailable", "video unavailable"),
    ("This video is not available from your location due to geo restriction", "unavailable", "video unavailable"),
    ("Video unavailable. This video contains content from SME, who has blocked it in your country on copyright grounds",
     "unavailable", "video unavailable"),
    (f"Private video. Sign in if you've been granted access to this video. {HINT}", "unavailable", "private video"),
    (f"Sign in to confirm your age. This video may be inappropriate for some users. {HINT}", "unavailable",
     "age-restricted"),
    ("Join this channel to get access to members-only content like this video, and other exclusive perks.",
     "unavailable", "requires sign-in"),
    ("Requested format is not available. Use --list-formats for a list of available formats", "unavailable",
     "no audio format"),
    # A bad moment.
    ("Unable to download API page: HTTPSConnection(host='www.youtube.com', port=443): Read timed out.", "transient",
     "provider unreachable"),
    ("unable to download video data: HTTP Error 403: Forbidden", "transient", "blocked by the provider"),
    ("Unable to download webpage: HTTP Error 503: Service Unavailable", "transient", "provider unreachable"),
    ("An error occurred. Please try again later.", "transient", "provider unreachable"),
    ("The page needs to be reloaded.", "transient", "provider unreachable"),
    # Something new.
    ("Something nobody has seen before", "unknown", "source unavailable or unsupported"),
])
def test_each_message_has_its_kind(said, kind, reason):
    # The id holds words the classifier looks for: only what follows it is read.
    failure = helper.failure_of(RuntimeError(f"ERROR: [youtube] a503-nsig50: {said}"))
    assert (failure.kind, failure.message) == (kind, reason)
    assert failure.retryable == (kind in ("limited", "transient"))
    assert bool(failure.said) == (kind == "unknown")


def test_own_words_carry_nothing_private():
    said = helper.own_words(RuntimeError(
        "ERROR: [youtube] dQw4w9WgXcQ: Could not read https://rr1.googlevideo.com/videoplayback?sig=AbC&ip=10.0.0.7 "
        "from 10.0.0.7 with cookie SID=g.a000pQabcdef (see /home/someone/cookies.txt, mail someone@example.org) "
        "token 4f9aA0b1c2d3 code 1234 for the player’s page"))
    assert said == "Could not read … from … with cookie … (see … mail … token … code 1234 for the player’s page"
    assert len(helper.own_words(RuntimeError("palabra " * 500))) <= 120


def test_what_goes_to_the_server():
    assert helper.failure_of(RuntimeError("ERROR: [youtube] dQw4w9WgXcQ: Video unavailable")).answer() == {
        "kind": "unavailable", "message": "video unavailable", "retryable": False}
    assert helper.failure_of(KeyError("adaptiveFormats")).answer()["kind"] == "unknown"
