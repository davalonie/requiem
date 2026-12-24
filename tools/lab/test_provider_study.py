"""Regression tests for the #86 study analysis (tools/lab/provider_study.py). No network."""

import provider_study as ps


def song(title, artists=("Omara Portuondo",), seconds=174, video="v1", available=True):
    return {"title": title, "artists": [{"name": a} for a in artists], "duration_seconds": seconds,
            "videoId": video, "isAvailable": available}


def test_a_disabled_song_or_one_without_video_is_not_available():
    for result in (song("Veinte Años", available=False), song("Veinte Años", video=None)):
        level, _ = ps.classify([result], "Veinte años", ["Omara Portuondo"], 174_000)
        assert level == "unavailableOnService"


def test_live_remix_and_original_are_different_recordings():
    cases = [
        ("Me maten", "Me Maten (Live at NPR's Tiny Desk)"),
        ("Me maten (Live at NPR's Tiny Desk)", "Me Maten"),
        ("Don't Start Now", "Don't Start Now (Yaeji Remix)"),
        ("Don't Start Now (Yaeji remix)", "Don't Start Now (Purple Disco Machine Remix)"),
        ("Ruido", "Ruido - En Directo"),
        ("Ruido", "Ruido (Versión Acústica)"),
    ]
    for wanted, offered in cases:
        level, _ = ps.classify([song(offered)], wanted, ["Omara Portuondo"], 174_000)
        assert level == "versionMismatch", (wanted, offered)


def test_remaster_and_credits_are_the_same_recording():
    for wanted, offered in [
        ("Quiero Hablar Contigo", "Quiero Hablar Contigo (Remasterizado)"),
        ("La bien paga - LosDelGas", "La bien pagá (feat. Kutxi Romero)"),
        ("Tyrant (Remix)", "Tyrant (Remix)"),
        ("Me maten (Live at NPR's Tiny Desk)", "Me Maten - Live"),
    ]:
        assert ps.version(wanted) == ps.version(offered), (wanted, offered)


def test_a_later_full_match_is_not_hidden_by_an_earlier_partial_one():
    results = [song("Quiero Hablar Contigo", seconds=300, video="long"),
               song("Quiero Hablar Contigo (Live)", video="live"),
               song("Quiero Hablar Contigo", video="right")]
    level, found = ps.classify(results, "Quiero hablar contigo", ["Omara Portuondo"], 174_000)
    assert (level, found["videoId"]) == ("metadataMatch", "right")


def test_the_most_informative_partial_outcome_is_reported():
    results = [song("Otra Cosa"), song("Quiero Hablar Contigo (Live)"), song("Quiero Hablar Contigo", seconds=300)]
    assert ps.classify(results, "Quiero hablar contigo", ["Omara Portuondo"], 174_000)[0] == "differentLength"
    assert ps.classify([], "x", ["y"], None)[0] == "notFound"
    assert ps.classify([song("Quiero Hablar Contigo", artists=("Otra",))], "Quiero hablar contigo",
                       ["Omara Portuondo"], 174_000)[0] == "notFound"


class FakeApi:
    def __init__(self, results, page):
        self.results, self.page = results, page

    def search(self, *args, **kwargs):
        return self.results

    def get_song(self, video_id):
        return self.page


def checker(results, page):
    yt = ps.YouTubeMusic.__new__(ps.YouTubeMusic)
    yt.api, yt.calls = FakeApi(results, page), []
    ps.time.sleep = lambda _seconds: None
    return yt


OK_PAGE = {"playabilityStatus": {"status": "OK", "audioOnlyPlayability": {"audioOnlyPlayabilityRenderer": {
    "audioOnlyAvailability": "FEATURE_AVAILABILITY_ALLOWED"}}}}


def test_metadata_availability_and_verified_playback_are_separate_levels():
    args = ("Quiero hablar contigo", ["Omara Portuondo"], 174_000)
    verified = checker([song("Quiero Hablar Contigo")], OK_PAGE).check(*args, lambda _v: (True, None))
    assert (verified["metadata"], verified["available"], verified["verified"]) == (True, True, True)
    assert verified["level"] == "playbackVerified"

    failed = checker([song("Quiero Hablar Contigo")], OK_PAGE).check(*args, lambda _v: (False, "DownloadError"))
    assert (failed["level"], failed["available"], failed["verified"]) == ("playbackFailed", True, False)

    blocked = {"playabilityStatus": {"status": "UNPLAYABLE"}}
    refused = checker([song("Quiero Hablar Contigo")], blocked).check(*args, lambda _v: (True, None))
    assert (refused["level"], refused["metadata"], refused["available"]) == ("notPlayableOnService", True, False)

    video_only = {"playabilityStatus": {"status": "OK", "audioOnlyPlayability": {"audioOnlyPlayabilityRenderer": {
        "audioOnlyAvailability": "FEATURE_AVAILABILITY_BLOCKED"}}}}
    assert ps.service_playable(video_only) == (False, "FEATURE_AVAILABILITY_BLOCKED")

    nothing = checker([song("Quiero Hablar Contigo", available=False)], OK_PAGE).check(*args, lambda _v: (True, None))
    assert (nothing["level"], nothing["metadata"]) == ("unavailableOnService", False)


def row(mbid, shared):
    return {"mbid": mbid, "sharedTitles": shared}


def test_tied_homonyms_are_not_confirmed():
    assert ps.identity_verdict([row("a", 3), row("b", 3)], "a") == "tied"
    assert ps.identity_verdict([row("a", 3), row("b", 1)], "a") == "confirmed"
    assert ps.identity_verdict([row("a", 1), row("b", 3)], "a") == "wrongArtist"
    assert ps.identity_verdict([row("a", 0), row("b", 0)], "a") == "noLibraryEvidence"
    assert ps.identity_verdict([], "a") == "noLibraryEvidence"


def test_photo_coverage_counts_each_artist_once():
    photo = {"wikidata": "Q1", "file": "x.jpg", "image": {"type": "image", "value": {"reusable": True, "license": "CC0"}}}
    seeds = [{"images": {"rels-b": photo, "seed-1": {"wikidata": None}}},
             {"images": {"rels-b": photo, "seed-2": {"wikidata": "Q2", "file": None}}}]
    coverage = ps.photo_coverage(seeds)
    assert (coverage["uniqueArtists"], coverage["wikidata"], coverage["photo"], coverage["reusable"]) == (3, 2, 1, 1)
