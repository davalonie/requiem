package com.requiem.app.offline

/** Mirror of Media3's Download.STATE_* values we care about, kept here so the maths stays JVM-testable. */
object DownloadStates {
    const val QUEUED = 0
    const val STOPPED = 1
    const val DOWNLOADING = 2
    const val COMPLETED = 3
    const val FAILED = 4
    const val REMOVING = 5
    const val RESTARTING = 7
}

/** How one song of the downloads is: only [DONE] can be played without a connection. */
enum class SongCopy { DONE, COMING, FAILED }

/**
 * The bytes decide, not the record: a song whole in the cache is here even if its download is queued again, and one
 * whose record says «completed» without its bytes is not.
 */
fun songCopy(state: Int?, whole: Boolean): SongCopy = when {
    whole -> SongCopy.DONE
    state == DownloadStates.FAILED || state == DownloadStates.COMPLETED -> SongCopy.FAILED
    else -> SongCopy.COMING
}

/** Progress of one collection from how each of its songs is. */
fun collectionProgress(ids: List<String>, copies: Map<String, SongCopy>): OfflineProgress {
    val count = ids.groupingBy { copies[it] ?: SongCopy.COMING }.eachCount()
    return OfflineProgress(done = count[SongCopy.DONE] ?: 0, total = ids.size, failed = count[SongCopy.FAILED] ?: 0,
        running = SongCopy.COMING in count)
}

/** What to tell the person when a collection goes from [before] to [now]: true it is whole, false it has failed. */
fun downloadNews(before: OfflineProgress?, now: OfflineProgress): Boolean? = when {
    before == null || !before.running || now.running -> null
    now.complete -> true
    now.failed > 0 -> false
    else -> null
}

/** The songs of the downloads that have to be asked for: those not whole that nothing is bringing. */
fun songsToAsk(ids: List<String>, states: Map<String, Int>, whole: Set<String>): List<String> =
    ids.distinct().filter { it !in whole && states[it] !in BRINGING }

private val BRINGING = setOf(DownloadStates.QUEUED, DownloadStates.STOPPED, DownloadStates.DOWNLOADING, DownloadStates.RESTARTING)
