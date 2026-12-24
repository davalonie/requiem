"""Tests for the #86 release-calendar study (tools/lab/calendar_study.py). No network."""

import calendar_study as cs


def test_store_suffixes_and_credits_do_not_split_a_release():
    assert cs.release_key("MADRIZ - Single") == cs.release_key("MADRIZ")
    assert cs.release_key("IMPAGABLES (feat. Hijos de la Ruina) - Single") == cs.release_key("IMPAGABLES")
    assert cs.release_key("HIJOS DE LA RUINA VOL. 4") != cs.release_key("HIJOS DE LA RUINA VOL. 3")


def test_youtube_publish_time_becomes_the_spanish_release_day():
    assert cs.madrid_day("2026-12-10T15:00:38-08:00") == "2026-12-11"
    assert cs.madrid_day("2026-07-01T10:00:00-07:00") == "2026-07-01"
    assert cs.madrid_day(None) is None
    assert cs.madrid_day("not a date") is None


def test_the_window_accepts_years_and_full_dates():
    assert cs.in_window({"day": "2025-01-01"})
    assert not cs.in_window({"day": "2024-12-31"})
    assert cs.in_window({"year": "2026"})
    assert not cs.in_window({"year": "2024"})
    assert not cs.in_window({})


def test_each_source_is_measured_against_the_union():
    sources = {
        "musicbrainz": [{"title": "Viejo", "day": "2019-05-01"}, {"title": "Uno", "day": "2025-02-01"}],
        "itunes": [{"title": "Uno - Single", "day": "2025-02-01"}, {"title": "Dos - Single", "day": "2026-03-04"}],
        "ytm": [{"title": "Dos", "year": "2026", "day": "2026-03-05"}, {"title": "Tres", "year": "2026", "day": None}],
    }
    result = cs.compare(sources)
    assert result["recent"] == 3  # uno, dos, tres; "Viejo" is outside the window
    assert result["perSource"]["musicbrainz"] == {"known": 1, "withDay": 1, "share": 33.3, "shareWithDay": 33.3}
    assert result["perSource"]["ytm"]["known"] == 2 and result["perSource"]["ytm"]["withDay"] == 1
    assert result["agreement"]["itunes~ytm"] == {"compared": 1, "sameDay": 0, "withinOneDay": 1, "differ": []}
    assert result["agreement"]["musicbrainz~itunes"]["sameDay"] == 1
    assert result["combined"]["itunes+ytm"] == {"withDay": 2, "share": 66.7}
    assert result["onlyIn"]["ytm"] == ["tres"]


def _profile(pid, *titles):
    return {"id": pid, "releases": [{"title": t} for t in titles]}


def test_homonym_profiles_are_chosen_by_catalogue_overlap_and_ties_stay_unconfirmed():
    reference = {cs.release_key(t) for t in ("MADRIZ", "SAN JORGE", "CASANOVA")}
    real, other = _profile(1, "MADRIZ - Single", "SAN JORGE"), _profile(2, "Lullabies for Babies")
    assert cs.choose_profile([other, real], reference)[::2] == (real, "confirmed")
    assert cs.choose_profile([_profile(1, "MADRIZ"), _profile(2, "MADRIZ - Single")], reference)[2] == "tied"
    assert cs.choose_profile([other], reference)[2] == "unconfirmed"
    assert cs.choose_profile([real], reference)[1:] == (2, "single")
    assert cs.choose_profile([], reference) == (None, 0, "none")


def test_a_store_date_years_after_the_original_is_reported_with_the_copyright_year():
    mb = [{"title": "Mar y Tierra", "day": "2022-03-11"}, {"title": "Nevermind", "day": "1991-09-24"}]
    store = [{"title": "Mar y Tierra", "day": "2026-01-28", "copyrightYear": "2022"},
             {"title": "Nevermind (Remastered)", "day": "1991-09-24", "copyrightYear": "2011"},
             {"title": "Inédito", "day": "2026-01-01", "copyrightYear": None}]
    rows = cs.reissues(store, mb)
    assert [(r["title"], r["yearsLate"], r["copyrightYear"]) for r in rows] == [
        ("Mar y Tierra", 4, "2022"), ("Nevermind (Remastered)", 0, "2011")]
    assert [r["markedReissue"] for r in rows] == [False, True]


def test_media_fields_never_reach_the_study():
    record = {"collectionName": "X", "releaseDate": "2026-01-01T08:00:00Z", "artworkUrl100": "a", "previewUrl": "b",
              "collectionViewUrl": "c", "cover_xl": "d", "picture": "e", "link": "f", "trackCount": 1}
    assert cs.metadata_only(record) == {"collectionName": "X", "releaseDate": "2026-01-01T08:00:00Z", "trackCount": 1}


def test_store_kinds_and_copyright_years():
    assert [cs.store_kind(t) for t in ("MADRIZ - Single", "Cosas - EP", "Álbum", None)] == ["single", "ep", "album", "album"]
    assert cs.copyright_year("℗ 2026 Recycled J") == "2026"
    assert cs.copyright_year("(P) 1991 Geffen") == "1991"
    assert cs.copyright_year("Sin año") is None


def test_a_homonym_mixed_into_the_profile_is_held_back_but_collaborations_are_not():
    store = [
        {"title": "Ruido - Single", "day": "2025-03-21", "credit": "Nach", "holder": "lbc management"},
        {"title": "Destino", "day": "2025-09-26", "credit": "Nach", "holder": "lbc management"},
        {"title": "Inédito - Single", "day": "2026-02-01", "credit": "Nach", "holder": "lbc management"},
        {"title": "Sain et sauf - Single", "day": "2026-05-01", "credit": "Nach", "holder": "nach"},
        {"title": "NocHes - Single", "day": "2025-11-21", "credit": "Kensi & Nach", "holder": "kensi"},
        {"title": "Viejo - Single", "day": "2019-01-01", "credit": "Nach", "holder": "otro sello"},
    ]
    corroborated = {cs.release_key("Ruido"), cs.release_key("Destino")}
    assert [r["title"] for r in cs.suspects("Nach", store, corroborated)] == ["Sain et sauf - Single"]


def test_copyright_holders_are_compared_without_year_or_symbol():
    assert cs.copyright_holder("℗ 2026 Hijos de la Ruina") == "hijos de la ruina"
    assert cs.copyright_holder("(P) 2025 Nåch") == "nach"
    assert cs.copyright_holder("Distribuido en exclusiva por Sony") == "distribuido en exclusiva por sony"
    assert cs.copyright_holder(None) is None


def test_a_re_uploaded_record_is_not_a_recent_release():
    sources = {
        "itunes": [{"title": "Mar y Tierra", "day": "2022-03-24"}, {"title": "LACOSTA 2.5 - EP", "day": "2026-11-18"}],
        "deezer": [{"title": "Mar y Tierra", "day": "2026-01-28"}, {"title": "LACOSTA 2.5", "day": "2026-11-18"}],
        "ytm": [{"title": "LACOSTA 2.5", "year": "2026", "day": None}],
    }
    result = cs.compare(sources)
    assert result["recent"] == 1
    assert result["perSource"]["deezer"]["known"] == 1
    assert result["agreement"]["itunes~deezer"]["compared"] == 1
