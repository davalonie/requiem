package com.requiem.app.data.lists

import com.google.gson.Gson
import com.google.gson.JsonArray
import com.google.gson.JsonElement
import com.google.gson.JsonObject
import com.google.gson.JsonParseException
import com.google.gson.JsonParser
import com.requiem.app.data.repository.AuthSnapshot
import com.requiem.app.t
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import java.io.IOException
import java.util.UUID

/** An order of the page to the server, and its answer. */
data class Ask(val method: String, val path: String, val body: String? = null, val albumGroups: Boolean = false)
data class Answer(val status: Int, val text: String) {
    val ok: Boolean get() = status in 200..299
}

/** What the server last said, kept on the phone. Names: `local`, `mixed`, `starred`, `local:ID` and `mixed:ID`. */
interface ListShelf {
    suspend fun read(account: String, name: String): JsonElement?
    suspend fun write(account: String, name: String, value: JsonElement)
    /** Every song of the library this phone knows. */
    suspend fun songs(account: String): List<JsonObject>
}

/** Where the changes nobody has sent yet are kept. */
interface DraftShelf {
    fun read(account: String): String?
    fun write(account: String, text: String)
    /** Keeps what cannot be read apart, so it is not lost under what comes next. */
    fun setAside(account: String)
}

/** The name and order a change started from. */
data class ListBase(val name: String, val keys: List<String>)

/**
 * A playlist changed on this phone and not sent yet. Without [base] it was made here; without [mine] it was deleted.
 * [known]: the lists the server had before this one was first sent, to find it if that answer was lost.
 */
data class ListDraft(val kind: String, val id: String, val base: ListBase?, val mine: JsonObject?, val known: List<String>? = null)

/** [ids]: lists made here, by the id they had until the server gave them theirs. */
data class ListDrafts(val lists: List<ListDraft> = emptyList(), val favourites: Map<String, Boolean> = emptyMap(),
    val ids: Map<String, String> = emptyMap()) {
    val empty: Boolean get() = lists.isEmpty() && favourites.isEmpty()
}

/**
 * Playlists and favourites without a connection. The page asks as it always does; when the server cannot be reached
 * the answer comes from here: what the phone last saw, with the person's own changes on top. Those changes are kept
 * on the phone and sent as soon as the server answers, on the list as it is then ([mergeKeys]).
 */
class OfflineLists(
    private val shelf: ListShelf,
    private val draftShelf: DraftShelf,
    private val gson: Gson,
    private val session: () -> AuthSnapshot,
    private val online: () -> Boolean,
    /** Throws [IOException] when there is no answer. */
    private val send: suspend (AuthSnapshot, Ask) -> Answer,
    /** A list as the person sees it, whenever that changes: `(account, kind, list)`. */
    private val seen: (String, String, JsonObject) -> Unit = { _, _, _ -> },
    private val changed: (String, ListDrafts) -> Unit = { _, _ -> },
    private val say: (String) -> Unit = {},
    private val now: () -> Long = System::currentTimeMillis,
) {
    private val lock = Mutex()
    private val sending = Mutex()
    private var loaded: Pair<String, ListDrafts>? = null
    @Volatile private var silentUntil = 0L

    /** The connection is back: ask again at once. */
    fun retryNow() { silentUntil = 0 }
    private fun reachable() = online() && now() >= silentUntil

    // ── What is not sent yet ──────────────────────────────────────────────────

    private fun drafts(account: String): ListDrafts {
        loaded?.takeIf { it.first == account }?.let { return it.second }
        val read = draftShelf.read(account)?.let { text ->
            try { gson.fromJson(text, ListDrafts::class.java) } catch (_: JsonParseException) {
                draftShelf.setAside(account)
                say(t("No se han podido leer los cambios de playlists que estaban sin enviar. El archivo se conserva.",
                    "The playlist changes waiting to be sent could not be read. The file is kept."))
                null
            }
        }
        return ListDrafts(read?.lists.orEmpty(), read?.favourites.orEmpty(), read?.ids.orEmpty()).also { loaded = account to it }
    }

    /** On disk first: what the person is told is saved, is. */
    private fun keep(account: String, next: ListDrafts) {
        draftShelf.write(account, gson.toJson(next))
        loaded = account to next
        changed(account, next)
    }

    private fun ListDrafts.of(kind: String, id: String) = lists.find { it.kind == kind && it.id == id }
    private fun ListDrafts.with(draft: ListDraft) =
        if (of(draft.kind, draft.id) == null) copy(lists = lists + draft)
        else copy(lists = lists.map { if (it.kind == draft.kind && it.id == draft.id) draft else it })
    private fun ListDrafts.without(kind: String, id: String) = copy(lists = lists.filterNot { it.kind == kind && it.id == id })

    suspend fun waiting(): ListDrafts = lock.withLock { drafts(session().namespace) }
    /** The id the server gave to a list made here, or the same one. */
    suspend fun realId(id: String): String = waiting().ids[id] ?: id

    // ── A list as the person sees it ──────────────────────────────────────────

    private fun rowsName(kind: String) = if (kind == LOCAL) "entry" else "items"
    private fun rows(kind: String, list: JsonObject): List<JsonObject> =
        list.getAsJsonArray(rowsName(kind))?.map { it.asJsonObject }.orEmpty()
    private fun keys(kind: String, list: JsonObject): List<String> = rows(kind, list).map { it.text("id").orEmpty() }
        .let { if (kind == LOCAL) songKeys(it) else it }
    private fun base(kind: String, list: JsonObject) = ListBase(list.text("name").orEmpty(), keys(kind, list))

    private fun withRows(kind: String, list: JsonObject, rows: List<JsonObject>): JsonObject = list.deepCopy().apply {
        add(rowsName(kind), JsonArray().apply { rows.forEach(::add) })
        if (kind == LOCAL) {
            addProperty("songCount", rows.size)
            addProperty("duration", rows.sumOf { it.number("duration") })
        }
    }

    /** [server] with the changes of [draft] on it. Null when the person deleted it, or nothing is known of it. */
    private fun merged(draft: ListDraft?, server: JsonObject?): JsonObject? {
        if (draft == null) return server
        val mine = draft.mine ?: return null
        val base = draft.base ?: return mine
        if (server == null) return mine
        val known = keys(draft.kind, mine).zip(rows(draft.kind, mine)).toMap() + keys(draft.kind, server).zip(rows(draft.kind, server))
        val order = mergeKeys(base.keys, keys(draft.kind, mine), keys(draft.kind, server))
        return withRows(draft.kind, server, order.mapNotNull(known::get)).apply {
            if (mine.text("name") != base.name) addProperty("name", mine.text("name"))
        }
    }

    private suspend fun onShelf(account: String, kind: String, id: String) = shelf.read(account, "$kind:$id") as? JsonObject
    private suspend fun current(account: String, kind: String, id: String): JsonObject? =
        merged(drafts(account).of(kind, id), onShelf(account, kind, id))

    /** The list with this id as this phone has it, with what is not sent yet. Null when it is not known. */
    suspend fun list(kind: String, id: String): JsonObject? = lock.withLock {
        val account = session().namespace
        current(account, kind, drafts(account).ids[id] ?: id)
    }

    /** The rows of [kind] the server gave, or the last ones it did, with what is not sent yet. */
    suspend fun listing(kind: String): JsonArray? = lock.withLock { listing(session(), kind) }

    private suspend fun listing(owner: AuthSnapshot, kind: String): JsonArray? {
        val drafts = drafts(owner.namespace).lists.filter { it.kind == kind }
        val server = shelf.read(owner.namespace, kind) as? JsonArray ?: if (drafts.isEmpty()) return null else JsonArray()
        val out = JsonArray()
        for (row in server.map { it.asJsonObject }) {
            val draft = drafts.find { it.id == row.text("id") }
            if (draft == null) { out.add(row); continue }
            merged(draft, onShelf(owner.namespace, kind, draft.id))?.let { out.add(summary(kind, it, row)) }
        }
        drafts.filter { it.base == null && it.mine != null }.forEach { out.add(summary(kind, it.mine!!, JsonObject())) }
        return out
    }

    private fun summary(kind: String, list: JsonObject, row: JsonObject): JsonObject = row.deepCopy().apply {
        for (name in listOf("id", "name", "owner")) list[name]?.let { add(name, it) }
        val rows = rows(kind, list)
        if (kind == LOCAL) {
            addProperty("songCount", rows.size)
            list["duration"]?.let { add("duration", it) }
            return@apply
        }
        if (!has("revision")) addProperty("revision", 0)
        if (!has("updated")) addProperty("updated", now() / 1000)
        addProperty("item_count", rows.size)
        add("covers", JsonArray().apply {
            rows.map { it.getAsJsonObject("track") }.distinctBy { it.text("source") to it.text("source_id") }.take(4).forEach { track ->
                add(JsonObject().apply { add("source", track["source"]); add("source_id", track["source_id"]); add("cover", null) })
            }
        })
    }

    /** The server gave this Navidrome playlist to another part of the app. Returns it as the person has it. */
    suspend fun sawLocal(owner: AuthSnapshot, list: JsonObject): JsonObject? = saw(owner, LOCAL, list)
    private suspend fun saw(owner: AuthSnapshot, kind: String, list: JsonObject): JsonObject? = lock.withLock {
        val id = list.text("id") ?: return@withLock list
        shelf.write(owner.namespace, "$kind:$id", list)
        merged(drafts(owner.namespace).of(kind, id), list)
    }?.also { seen(owner.namespace, kind, it) }

    // ── Changes made here ─────────────────────────────────────────────────────

    /** False when this list is not on the phone, so it cannot be changed without the server. */
    private suspend fun edit(owner: AuthSnapshot, kind: String, id: String, change: suspend (JsonObject) -> JsonObject): Boolean {
        val account = owner.namespace
        val drafts = drafts(account)
        val draft = drafts.of(kind, id)
        val server = onShelf(account, kind, id)
        val next = change(merged(draft, server) ?: return false)
        val from = if (draft != null && draft.base == null) null else server?.let { base(kind, it) } ?: draft?.base
        keep(account, if (from != null && from == base(kind, next)) drafts.without(kind, id)
            else drafts.with(ListDraft(kind, id, from, next, draft?.known)))
        seen(account, kind, next)
        return true
    }

    private suspend fun songOf(account: String, id: String, known: List<JsonObject>): JsonObject =
        known.find { it.text("id") == id } ?: shelf.songs(account).find { it.text("id") == id }
            ?: (shelf.read(account, LOCAL) as? JsonArray)?.firstNotNullOfOrNull { row ->
                onShelf(account, LOCAL, row.asJsonObject.text("id").orEmpty())?.let { rows(LOCAL, it) }?.find { it.text("id") == id }
            }
            // The server says its name when the list is read again.
            ?: JsonObject().apply { addProperty("id", id); addProperty("title", t("Canción", "Song")); addProperty("artist", ""); addProperty("duration", 0) }

    // ── The page's orders ─────────────────────────────────────────────────────

    /**
     * The answer to [ask]: the server's, or this phone's when the server cannot be reached and the order is about
     * playlists or favourites. [known]: songs whose names are at hand. Throws [IOException] when neither can answer.
     */
    suspend fun answer(ask: Ask, known: List<JsonObject> = emptyList()): Answer {
        val owner = session()
        val url = "http://phone${ask.path}".toHttpUrl()
        if (!aboutLists(url)) return send(owner, ask)
        if (reachable() && !waiting().empty) deliver()
        val named = renamed(owner, ask)
        val order = Order("http://phone${named.path}".toHttpUrl(), named)
        val held = lock.withLock { heldHere(owner, order) }
        if (held || !reachable()) here(owner, order, known)?.let { return it }
        val got = try { send(owner, named) } catch (e: IOException) {
            silentUntil = now() + SILENCE_MS
            return here(owner, order, known, sent = true) ?: throw e
        }
        if (got.status in GATEWAY) return here(owner, order, known, sent = true) ?: got
        return if (got.ok) remember(owner, order, got) else got
    }

    private class Order(val url: HttpUrl, val ask: Ask) {
        val segments: List<String> = url.pathSegments
        val verb: String? = segments.getOrNull(2)?.takeIf { segments[1] == "library" }
        fun query(name: String) = url.queryParameter(name)
        /** Where getStarred and getStarred2 put their songs. */
        val block: String get() = "s" + verb.orEmpty().removePrefix("getS")
        /** The one list this is about, if any: its kind and id. */
        val about: Pair<String, String>? = when {
            verb in setOf("getPlaylist", "deletePlaylist") -> query("id")?.let { LOCAL to it }
            verb == "updatePlaylist" -> query("playlistId")?.let { LOCAL to it }
            segments[1] == "playlists" && segments.size == 4 && segments[3] in setOf("edit", "membership") -> LOCAL to segments[2]
            segments[1] == "mixed-playlists" && segments.size == 3 -> MIXED to segments[2]
            else -> null
        }
    }

    private fun aboutLists(url: HttpUrl): Boolean = url.pathSegments.let { s ->
        s.getOrNull(1) in setOf("playlists", "mixed-playlists", "playlist-covers") ||
            s.getOrNull(1) == "library" && s.getOrNull(2) in LIBRARY_VERBS
    }

    /** A list made here is asked for by its old id until the page reads its lists again. */
    private suspend fun renamed(owner: AuthSnapshot, ask: Ask): Ask = lock.withLock {
        drafts(owner.namespace).ids.entries.fold(ask) { a, (old, new) ->
            if (old in a.path || a.body?.contains(old) == true) a.copy(path = a.path.replace(old, new), body = a.body?.replace(old, new)) else a
        }
    }

    /** The server cannot answer this yet: it is about a list with changes it has not taken. */
    private fun heldHere(owner: AuthSnapshot, order: Order): Boolean {
        val drafts = drafts(owner.namespace)
        order.about?.let { (kind, id) ->
            val draft = drafts.of(kind, id) ?: return false
            return order.ask.method != "GET" || order.verb in setOf("deletePlaylist", "updatePlaylist") || draft.base == null
        }
        return order.segments[1] == "playlists" && order.segments.getOrNull(2) == "membership" && !drafts.empty
    }

    private fun subsonic(name: String? = null, value: JsonElement? = null) = Answer(200, JsonObject().apply {
        add("subsonic-response", JsonObject().apply {
            addProperty("status", "ok"); addProperty("version", "1.16.1")
            if (name != null) add(name, value)
        })
    }.toString())
    private fun json(status: Int = 200, vararg fields: Pair<String, Any?>) =
        Answer(status, gson.toJson(mapOf(*fields)))
    private val missing = json(404, "detail" to "playlist not found")
    private val stale = json(409, "detail" to "playlist changed; reload before saving")

    /** The lists the server had, for one it may have made without the answer arriving. */
    private suspend fun serverIds(account: String, kind: String): List<String> =
        (shelf.read(account, kind) as? JsonArray)?.mapNotNull { it.asJsonObject.text("id") }.orEmpty()

    /** What this phone answers by itself, or null when it cannot. [sent]: the server may have done it all the same. */
    private suspend fun here(owner: AuthSnapshot, order: Order, known: List<JsonObject>, sent: Boolean = false): Answer? = lock.withLock {
        val account = owner.namespace
        val body = order.ask.body?.let { JsonParser.parseString(it).asJsonObject }
        val read = order.ask.method == "GET"
        when (order.verb) {
            "getPlaylists" -> return@withLock listing(owner, LOCAL)?.let { subsonic("playlists", JsonObject().apply { add("playlist", it) }) }
            "createPlaylist" -> {
                val name = order.query("name")?.takeIf { order.query("playlistId") == null } ?: return@withLock null
                val list = JsonObject().apply {
                    addProperty("id", "$MADE_HERE${UUID.randomUUID()}"); addProperty("name", name); addProperty("owner", owner.username)
                    addProperty("songCount", 0); addProperty("duration", 0); add("entry", JsonArray())
                }
                keep(account, drafts(account).with(ListDraft(LOCAL, list.text("id")!!, null, list, if (sent) serverIds(account, LOCAL) else null)))
                return@withLock subsonic("playlist", list)
            }
            "star", "unstar" -> {
                val ids = order.url.queryParameterValues("id").filterNotNull().ifEmpty { return@withLock null }
                val drafts = drafts(account)
                keep(account, drafts.copy(favourites = drafts.favourites + ids.associateWith { order.verb == "star" }))
                return@withLock subsonic()
            }
            "getStarred", "getStarred2" -> {
                val songs = favourites(account, known) ?: return@withLock null
                return@withLock subsonic(order.block, JsonObject().apply { add("song", songs) })
            }
        }
        if (order.about == null) return@withLock when {
            order.segments[1] == "mixed-playlists" && order.segments.size == 2 && read ->
                listing(owner, MIXED)?.let { json(200, "playlists" to it) }
            order.segments[1] == "mixed-playlists" && order.segments.size == 2 && order.ask.method == "POST" -> {
                val list = JsonObject().apply {
                    addProperty("id", UUID.randomUUID().toString()); add("name", body!!["name"]); addProperty("revision", 0)
                    addProperty("updated", now() / 1000); add("items", body["items"] ?: JsonArray())
                }
                keep(account, drafts(account).with(ListDraft(MIXED, list.text("id")!!, null, list, if (sent) serverIds(account, MIXED) else null)))
                Answer(201, list.toString())
            }
            order.segments.getOrNull(2) == "membership" && read -> membership(owner, order, known)
            else -> null
        }
        val (kind, id) = order.about
        val list = current(account, kind, id)
        if (list == null) return@withLock if (drafts(account).of(kind, id) != null) missing else null
        when {
            order.verb == "getPlaylist" -> subsonic("playlist", list)
            order.verb == "deletePlaylist" -> { remove(account, kind, id); subsonic() }
            order.verb == "updatePlaylist" -> {
                val name = order.query("name")?.takeIf { order.url.querySize == 2 } ?: return@withLock null
                edit(owner, kind, id) { it.deepCopy().apply { addProperty("name", name) } }
                subsonic()
            }
            kind == MIXED && read -> Answer(200, list.toString())
            kind == MIXED && order.ask.method == "DELETE" -> { remove(account, kind, id); json(200, "ok" to true) }
            kind == MIXED && order.ask.method == "PUT" -> {
                val items = body!!.getAsJsonArray("items") ?: JsonArray()
                if (items.size() > MAX_ITEMS) return@withLock json(422)
                if (body["revision"]?.asInt != list["revision"]?.asInt) return@withLock stale
                edit(owner, kind, id) { it.deepCopy().apply { add("name", body["name"]); add("items", items) } }
                Answer(200, current(account, kind, id).toString())
            }
            order.segments.last() == "edit" -> {
                val ids = rows(LOCAL, list).map { it.text("id").orEmpty() }
                val songs = body!!.getAsJsonArray("songs").map { it.asString }
                if (songs != ids) {
                    if (body.getAsJsonArray("expected").map { it.asString } != ids) return@withLock stale
                    val named = rows(LOCAL, list).associateBy { it.text("id") }
                    val next = songs.map { named[it] ?: songOf(account, it, known) }
                    edit(owner, kind, id) { withRows(LOCAL, it, next) }
                }
                json(200, "count" to songs.size)
            }
            order.segments.last() == "membership" -> {
                val song = body!!["song"].asString
                val rows = rows(LOCAL, list)
                val has = rows.any { it.text("id") == song }
                val included = body["included"].asBoolean
                if (included != has) {
                    val next = if (included) rows + songOf(account, song, known) else rows.filter { it.text("id") != song }
                    edit(owner, kind, id) { withRows(LOCAL, it, next) }
                }
                json(200, "ok" to true)
            }
            else -> null
        }
    }

    private suspend fun remove(account: String, kind: String, id: String) {
        val drafts = drafts(account)
        val draft = drafts.of(kind, id)
        // Made here and never sent: the server never hears of it.
        if (draft != null && draft.base == null && draft.known == null) return keep(account, drafts.without(kind, id))
        keep(account, drafts.with(ListDraft(kind, id, draft?.base ?: onShelf(account, kind, id)?.let { base(kind, it) }, null, draft?.known)))
    }

    private suspend fun favourites(account: String, known: List<JsonObject>): JsonArray? {
        val wanted = drafts(account).favourites
        val kept = shelf.read(account, STARRED) as? JsonArray
        val songs = kept?.map { it.asJsonObject } ?: shelf.songs(account).filter { !it.text("starred").isNullOrEmpty() }.ifEmpty { if (wanted.isEmpty()) return null else emptyList() }
        val here = songs.map { it.text("id") }.toSet()
        val date = java.time.Instant.ofEpochMilli(now()).toString()
        return JsonArray().apply {
            for ((id, on) in wanted) if (on && id !in here) add(songOf(account, id, known).deepCopy().apply { addProperty("starred", date) })
            songs.filter { wanted[it.text("id")] != false }.forEach(::add)
        }
    }

    private suspend fun membership(owner: AuthSnapshot, order: Order, known: List<JsonObject>): Answer? {
        val song = order.query("song") ?: return null
        val account = owner.namespace
        val local = listing(owner, LOCAL) ?: return null
        suspend fun holding(kind: String, rows: JsonArray?, has: (JsonObject) -> Boolean) = rows?.map { it.asJsonObject }.orEmpty()
            .filter { kind == MIXED || it.text("owner") == owner.username }.mapNotNull { it.text("id") }
            .filter { id -> current(account, kind, id)?.let { rows(kind, it) }.orEmpty().any(has) }
        val playlists = holding(LOCAL, local) { it.text("id") == song }
        val mixed = holding(MIXED, listing(owner, MIXED)) { it.getAsJsonObject("track").let { t -> t.text("source") == "navidrome" && t.text("source_id") == song } }
        val favourite = favourites(account, known)?.any { it.asJsonObject.text("id") == song } == true
        return if (order.query("summary") == "true") json(200, "saved" to (favourite || playlists.isNotEmpty() || mixed.isNotEmpty()))
            else json(200, "favorite" to favourite, "playlists" to playlists, "mixed" to mixed)
    }

    /** Keeps what the server gave, and gives it to the page with what is not sent yet. */
    private suspend fun remember(owner: AuthSnapshot, order: Order, got: Answer): Answer {
        val account = owner.namespace
        val answer = runCatching { JsonParser.parseString(got.text).asJsonObject }.getOrNull() ?: return got
        val sub = answer.getAsJsonObject("subsonic-response")
        if (sub != null && sub.text("status") != "ok") return got
        val kind = order.about?.first
        return when {
            order.verb == "getPlaylists" -> {
                val rows = sub?.getAsJsonObject("playlists")?.getAsJsonArray("playlist") ?: JsonArray()
                lock.withLock { shelf.write(account, LOCAL, rows); if (drafts(account).empty) got else here(sub, "playlists", listing(owner, LOCAL)) }
            }
            order.verb == "getPlaylist" -> {
                val list = saw(owner, LOCAL, sub?.getAsJsonObject("playlist") ?: return got) ?: return missing
                if (waiting().of(LOCAL, order.about!!.second) == null) got else subsonic("playlist", list)
            }
            order.verb == "getStarred" || order.verb == "getStarred2" -> lock.withLock {
                val block = sub?.getAsJsonObject(order.block)
                shelf.write(account, STARRED, block?.getAsJsonArray("song") ?: JsonArray())
                if (drafts(account).favourites.isEmpty()) got
                else subsonic(order.block, (block?.deepCopy() ?: JsonObject()).apply { add("song", favourites(account, emptyList())) })
            }
            kind == MIXED && order.ask.method in setOf("GET", "PUT") -> saw(owner, MIXED, answer)?.let { Answer(got.status, it.toString()) } ?: missing
            order.segments[1] == "mixed-playlists" && order.segments.size == 2 -> if (order.ask.method == "GET") lock.withLock {
                shelf.write(account, MIXED, answer.getAsJsonArray("playlists") ?: JsonArray())
                if (drafts(account).empty) got else json(200, "playlists" to listing(owner, MIXED))
            } else got.also { saw(owner, MIXED, answer) }
            else -> got
        }
    }
    private fun here(sub: JsonObject?, name: String, rows: JsonArray?) = subsonic(name, (sub?.getAsJsonObject(name)?.deepCopy() ?: JsonObject()).apply { add("playlist", rows) })

    /** Reads the songs of the mixed lists that are new or have changed, so they open without a connection too. */
    suspend fun fetchMixed() {
        val owner = session()
        val rows = lock.withLock { shelf.read(owner.namespace, MIXED) as? JsonArray } ?: return
        for (row in rows.map { it.asJsonObject }) {
            val id = row.text("id") ?: continue
            val kept = lock.withLock { onShelf(owner.namespace, MIXED, id) }
            if (kept != null && kept["revision"] == row["revision"] && rows(MIXED, kept).none { it["pending"]?.asBoolean == true }) continue
            if (session() != owner || !reachable()) return
            val got = send(owner, Ask("GET", "/api/mixed-playlists/$id"))
            if (!got.ok) return
            saw(owner, MIXED, JsonParser.parseString(got.text).asJsonObject)
        }
    }

    // ── Sending ───────────────────────────────────────────────────────────────

    private class Later : Exception()
    /** The server will never take it. */
    private class Refused : Exception()

    /** Sends what was changed here. What the server cannot take now stays for the next time. */
    suspend fun deliver() = sending.withLock {
        val owner = session()
        if (owner.sessionId.isBlank() || !reachable()) return@withLock
        val start = lock.withLock { drafts(owner.namespace) }
        if (start.empty) return@withLock
        var sent = 0
        try {
            for ((id, on) in start.favourites) {
                // A song that is no longer there has no favourite to keep.
                try { library(owner, Ask("GET", "/api/library/${if (on) "star" else "unstar"}?id=${encoded(id)}")) }
                catch (_: Later) { continue } catch (_: Refused) { }
                lock.withLock {
                    val drafts = drafts(owner.namespace)
                    if (drafts.favourites[id] == on) keep(owner.namespace, drafts.copy(favourites = drafts.favourites - id))
                }
                sent++
            }
            for (draft in start.lists) {
                try { deliver(owner, draft); sent++ } catch (_: Later) { continue } catch (_: Refused) {
                    lock.withLock { keep(owner.namespace, drafts(owner.namespace).without(draft.kind, draft.id)) }
                    // Deleting what is already gone is what the person wanted.
                    if (draft.mine != null) draft.mine.text("name").let { say(t("No se han podido guardar en el servidor tus cambios en «$it»: la playlist ya no existe o no admite el cambio.",
                        "Your changes to «$it» could not be saved on the server: the playlist is gone or does not allow them.")) }
                }
            }
        } catch (_: IOException) {
            silentUntil = now() + SILENCE_MS
        }
        if (sent > 0 && lock.withLock { drafts(owner.namespace).empty })
            say(t("Los cambios que hiciste sin conexión ya están guardados en el servidor.", "The changes you made offline are now saved on the server."))
    }

    /** An answer that says something; otherwise [Later] or, when no try will ever do, [Refused]. */
    private suspend fun post(owner: AuthSnapshot, ask: Ask, allowed: Set<Int> = emptySet()): Answer {
        if (session() != owner) throw Later()
        val got = send(owner, ask)
        return when {
            got.ok || got.status in allowed -> got
            got.status == 401 || got.status == 429 || got.status >= 500 -> throw Later()
            else -> throw Refused()
        }
    }

    /** The code Navidrome refused with, or null when it did not. */
    private fun failure(got: Answer): Int? {
        val sub = JsonParser.parseString(got.text).asJsonObject.getAsJsonObject("subsonic-response") ?: return 0
        return if (sub.text("status") == "ok") null else sub.getAsJsonObject("error")?.get("code")?.asInt ?: 0
    }
    private suspend fun library(owner: AuthSnapshot, ask: Ask): JsonObject {
        val got = post(owner, ask)
        when (failure(got)) { null -> Unit; NOT_FOUND, FORBIDDEN -> throw Refused(); else -> throw Later() }
        return JsonParser.parseString(got.text).asJsonObject.getAsJsonObject("subsonic-response")
    }

    private suspend fun deliver(owner: AuthSnapshot, first: ListDraft) {
        val account = owner.namespace
        val draft = if (first.base == null) (create(owner, first) ?: return) else first
        // What the person has in front, to go on from there if they change it again meanwhile.
        val shown = lock.withLock { merged(draft, onShelf(account, draft.kind, draft.id)) }
        repeat(TRIES) {
            val server = when (draft.kind) {
                LOCAL -> library(owner, Ask("GET", "/api/library/getPlaylist?id=${encoded(draft.id)}")).getAsJsonObject("playlist") ?: throw Later()
                else -> JsonParser.parseString(post(owner, Ask("GET", "/api/mixed-playlists/${draft.id}")).text).asJsonObject
            }
            val saved = save(owner, draft, server) ?: return@repeat
            lock.withLock {
                val drafts = drafts(account)
                val last = drafts.of(draft.kind, draft.id)
                if (saved.size() > 0) shelf.write(account, "${draft.kind}:${draft.id}", saved)
                keep(account, if (last == null || last.mine == draft.mine) drafts.without(draft.kind, draft.id)
                    else drafts.with(last.copy(base = shown?.let { base(draft.kind, it) } ?: last.base, known = null)))
                merged(drafts(account).of(draft.kind, draft.id), saved.takeIf { it.size() > 0 })
            }?.let { seen(account, draft.kind, it) }
            return
        }
        throw Later()
    }

    /** The list as the server has it afterwards (empty when deleted), or null when it changed meanwhile. */
    private suspend fun save(owner: AuthSnapshot, draft: ListDraft, server: JsonObject): JsonObject? {
        val next = merged(draft, server)
        if (draft.kind == MIXED) {
            val at = "/api/mixed-playlists/${draft.id}"
            if (next == null) return if (post(owner, Ask("DELETE", "$at?revision=${server["revision"].asInt}"), setOf(409)).status == 409) null else JsonObject()
            if (base(MIXED, next) == base(MIXED, server)) return server
            val got = post(owner, Ask("PUT", at, mixedBody(next, server["revision"].asInt)), setOf(409))
            return if (got.status == 409) null else JsonParser.parseString(got.text).asJsonObject
        }
        if (next == null) { library(owner, Ask("GET", "/api/library/deletePlaylist?id=${encoded(draft.id)}")); return JsonObject() }
        val name = next.text("name").orEmpty()
        if (name != server.text("name")) library(owner, Ask("GET", "/api/library/updatePlaylist?playlistId=${encoded(draft.id)}&name=${encoded(name)}"))
        val before = rows(LOCAL, server).map { it.text("id").orEmpty() }
        val after = rows(LOCAL, next).map { it.text("id").orEmpty() }
        if (before != after && post(owner, Ask("POST", "/api/playlists/${encoded(draft.id)}/edit",
                gson.toJson(mapOf("expected" to before, "songs" to after))), setOf(409)).status == 409) return null
        return next
    }

    private fun mixedBody(list: JsonObject, revision: Int): String = JsonObject().apply {
        add("name", list["name"]); addProperty("revision", revision)
        add("items", JsonArray().apply { rows(MIXED, list).forEach { item -> add(JsonObject().apply { add("id", item["id"]); add("track", item["track"]) }) } })
    }.toString()

    /** Makes on the server a list made here, and goes on with it under its new id. Null when nothing is left to do. */
    private suspend fun create(owner: AuthSnapshot, draft: ListDraft): ListDraft? {
        val account = owner.namespace
        val name = draft.mine?.text("name").orEmpty()
        val local = draft.kind == LOCAL
        val there = if (local) library(owner, Ask("GET", "/api/library/getPlaylists")).getAsJsonObject("playlists")?.getAsJsonArray("playlist")
            else JsonParser.parseString(post(owner, Ask("GET", "/api/mixed-playlists")).text).asJsonObject.getAsJsonArray("playlists")
        val rows = there?.map { it.asJsonObject }.orEmpty()
        // Sent before, and the answer was lost: it is there already.
        var id = draft.known?.let { known -> rows.find { it.text("id") !in known && it.text("name") == name && it.number(if (local) "songCount" else "item_count") == 0 }?.text("id") }
        if (id == null) {
            if (draft.mine == null) { lock.withLock { keep(account, drafts(account).without(draft.kind, draft.id)) }; return null }
            lock.withLock { drafts(account).let { now -> now.of(draft.kind, draft.id)?.let { keep(account, now.with(it.copy(known = rows.mapNotNull { r -> r.text("id") }))) } } }
            id = if (local) library(owner, Ask("GET", "/api/library/createPlaylist?name=${encoded(name)}")).getAsJsonObject("playlist")?.text("id")
                else JsonParser.parseString(post(owner, Ask("POST", "/api/mixed-playlists", gson.toJson(mapOf("name" to name, "revision" to 0, "items" to emptyList<String>())))).text).asJsonObject.text("id")
            // The next try finds it among the lists.
            if (id == null) throw Later()
        }
        val made = id
        return lock.withLock {
            val drafts = drafts(account)
            // It has gone on changing on the phone while it was made.
            val last = drafts.of(draft.kind, draft.id) ?: draft.copy(mine = null)
            val mine = last.mine?.deepCopy()?.apply { addProperty("id", made) }
            val moved = ListDraft(draft.kind, made, ListBase(name, emptyList()), mine)
            keep(account, drafts.without(draft.kind, draft.id).with(moved)
                .copy(ids = (drafts.ids + (draft.id to made)).entries.toList().takeLast(IDS_KEPT).associate { it.key to it.value }))
            moved
        }
    }

    private fun encoded(text: String) = java.net.URLEncoder.encode(text, "UTF-8").replace("+", "%20")

    companion object {
        const val LOCAL = "local"
        const val MIXED = "mixed"
        const val STARRED = "starred"
        /** Every Navidrome playlist made on this phone and not sent yet starts like this. */
        const val MADE_HERE = "phone-"
        /** After no answer, the phone answers by itself for this long before it asks again. */
        const val SILENCE_MS = 15_000L
        private val GATEWAY = 502..504
        private const val TRIES = 4
        private const val MAX_ITEMS = 500
        private const val IDS_KEPT = 100
        private const val NOT_FOUND = 70
        private const val FORBIDDEN = 50
        private val LIBRARY_VERBS = setOf("getPlaylists", "getPlaylist", "createPlaylist", "updatePlaylist", "deletePlaylist",
            "star", "unstar", "getStarred", "getStarred2")
    }
}

internal fun JsonObject.text(name: String): String? = get(name)?.takeIf { it.isJsonPrimitive }?.asString
internal fun JsonObject.number(name: String): Int = get(name)?.takeIf { it.isJsonPrimitive }?.asInt ?: 0
