package com.requiem.app.data.lists

import com.google.gson.Gson
import com.google.gson.JsonArray
import com.google.gson.JsonElement
import com.google.gson.JsonObject
import com.google.gson.JsonParser
import com.requiem.app.data.repository.AuthSnapshot
import kotlinx.coroutines.runBlocking
import okhttp3.HttpUrl.Companion.toHttpUrl
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.IOException

/** The playlists of a phone that loses the server, against a small server with its same rules. */
class OfflineListsTest {
    private val gson = Gson()
    private fun parse(text: String) = JsonParser.parseString(text).asJsonObject

    private inner class Server {
        var up = true
        /** The next order is done, but its answer never arrives. */
        var loseAnswer = false
        /** Runs just before the next change is taken: somebody else's. */
        var before: (() -> Unit)? = null
        val asked = mutableListOf<String>()
        val local = linkedMapOf("p1" to ("Coche" to mutableListOf("a", "b")), "p2" to ("Casa" to mutableListOf("c")))
        val mixed = linkedMapOf(MIXED to Triple("Fiesta", 1, mutableListOf("i1" to "a", "i2" to "b")))
        val stars = mutableSetOf("a")
        private var next = 10

        private fun song(id: String) = """{"id":"$id","title":"T$id","artist":"X","duration":100}"""
        private fun track(id: String) = """{"source":"navidrome","source_id":"$id","title":"T$id","artist":"X","album":"","duration":100,"artist_mbids":[]}"""
        private fun sub(body: String = "") = Answer(200, """{"subsonic-response":{"status":"ok","version":"1.16.1"$body}}""")
        private val gone = Answer(200, """{"subsonic-response":{"status":"failed","error":{"code":70,"message":"no"}}}""")
        private fun detail(id: String) = mixed.getValue(id).let { (name, revision, items) ->
            """{"id":"$id","name":"$name","revision":$revision,"updated":1,"items":[${items.joinToString(",") { """{"id":"${it.first}","track":${track(it.second)}}""" }}]}""" }
        private fun row(id: String) = local.getValue(id).let { """"id":"$id","name":"${it.first}","owner":"ana","songCount":${it.second.size},"duration":0""" }

        suspend fun answer(ask: Ask): Answer {
            if (!up) throw IOException("sin conexión")
            asked += "${ask.method} ${ask.path}"
            if (ask.method != "GET" || Regex("create|update|delete|star\\?").containsMatchIn(ask.path)) before?.let { before = null; it() }
            val got = handle(ask)
            if (loseAnswer) { loseAnswer = false; throw IOException("se perdió la respuesta") }
            return got
        }
        private fun handle(ask: Ask): Answer {
            val url = "http://x${ask.path}".toHttpUrl()
            val s = url.pathSegments
            val body = ask.body?.let(::parse)
            fun q(name: String) = url.queryParameter(name)!!
            if (s[1] == "library") return when (s[2]) {
                "getPlaylists" -> sub(""","playlists":{"playlist":[${local.keys.joinToString(",") { "{${row(it)}}" }}]}""")
                "getPlaylist" -> if (q("id") !in local) gone else sub(""","playlist":{${row(q("id"))},"entry":[${local.getValue(q("id")).second.joinToString(",", transform = ::song)}]}""")
                "createPlaylist" -> "n${next++}".let { local[it] = q("name") to mutableListOf(); sub(""","playlist":{${row(it)},"entry":[]}""") }
                "updatePlaylist" -> { local[q("playlistId")] = q("name") to local.getValue(q("playlistId")).second; sub() }
                "deletePlaylist" -> if (local.remove(q("id")) == null) gone else sub()
                "star" -> { stars += q("id"); sub() }
                "unstar" -> { stars -= q("id"); sub() }
                "getStarred2" -> sub(""","starred2":{"song":[${stars.joinToString(",", transform = ::song)}]}""")
                else -> error(s[2])
            }
            if (s[1] == "playlists" && s.last() == "edit") {
                val songs = local[s[2]]?.second ?: return Answer(404, "{}")
                if (songs != body!!.getAsJsonArray("expected").map { it.asString }) return Answer(409, "{}")
                songs.clear(); songs += body.getAsJsonArray("songs").map { it.asString }
                return Answer(200, """{"count":${songs.size}}""")
            }
            if (s.size == 2) {
                if (ask.method == "GET") return Answer(200, """{"playlists":[${mixed.entries.joinToString(",") { """{"id":"${it.key}","name":"${it.value.first}","revision":${it.value.second},"updated":1,"item_count":${it.value.third.size},"covers":[]}""" }}]}""")
                val id = "00000000-0000-4000-8000-0000000000${next++}"
                mixed[id] = Triple(body!!["name"].asString, 1, mutableListOf())
                return Answer(201, detail(id))
            }
            val list = mixed[s[2]] ?: return Answer(404, "{}")
            return when (ask.method) {
                "GET" -> Answer(200, detail(s[2]))
                "DELETE" -> { mixed.remove(s[2]); Answer(200, """{"ok":true}""") }
                else -> {
                    if (body!!["revision"].asInt != list.second) return Answer(409, "{}")
                    mixed[s[2]] = Triple(body["name"].asString, list.second + 1, body.getAsJsonArray("items").map { it.asJsonObject }
                        .map { it["id"].asString to it.getAsJsonObject("track")["source_id"].asString }.toMutableList())
                    Answer(200, detail(s[2]))
                }
            }
        }
    }

    private val server = Server()
    private val disk = mutableMapOf<String, JsonElement>()
    private val changes = mutableMapOf<String, String>()
    private val said = mutableListOf<String>()
    private var clock = 0L
    private val shelf = object : ListShelf {
        override suspend fun read(account: String, name: String) = disk["$account/$name"]
        override suspend fun write(account: String, name: String, value: JsonElement) { disk["$account/$name"] = parse("""{"v":$value}""")["v"] }
        override suspend fun songs(account: String) = listOf(parse("""{"id":"z","title":"Zeta","artist":"X","duration":60}"""))
    }
    private var user = AuthSnapshot("http://casa", "ana", "u1", "s1")
    /** The app, opened again each time: only what is on disk goes on. */
    private fun open() = OfflineLists(shelf, object : DraftShelf {
        override fun read(account: String) = changes[account]
        override fun write(account: String, text: String) { changes[account] = text }
        override fun setAside(account: String) { changes["$account.aparte"] = changes.remove(account)!! }
    }, gson, { user }, { true }, { _, ask -> server.answer(ask) }, say = { said += it }, now = { clock })
    private var phone = open()

    private fun ask(method: String, path: String, body: Any? = null) = runBlocking { phone.answer(Ask(method, path, body?.let(gson::toJson))) }
    private fun lib(path: String) = parse(ask("GET", "/api/library/$path").also { assertEquals(200, it.status) }.text).getAsJsonObject("subsonic-response")
    private fun lists() = lib("getPlaylists").getAsJsonObject("playlists").getAsJsonArray("playlist").map { it.asJsonObject }
    private fun songs(id: String) = lib("getPlaylist?id=$id").getAsJsonObject("playlist").getAsJsonArray("entry").map { it.asJsonObject["id"].asString }
    private fun edit(id: String, expected: List<String>, songs: List<String>) = ask("POST", "/api/playlists/$id/edit", mapOf("expected" to expected, "songs" to songs)).status
    private fun mixed(id: String = MIXED) = parse(ask("GET", "/api/mixed-playlists/$id").text)
    private fun items(list: JsonObject) = list.getAsJsonArray("items").map { it.asJsonObject.getAsJsonObject("track")["source_id"].asString }
    private fun entry(id: String, song: String) = parse("""{"id":"$id","track":{"source":"navidrome","source_id":"$song","title":"T","artist":"X"}}""")
    private fun put(list: JsonObject, id: String = MIXED) = ask("PUT", "/api/mixed-playlists/$id", mapOf("name" to list["name"], "revision" to list["revision"], "items" to list["items"]))

    /** Everything seen once with connection, and then the server goes away. */
    private fun lose() { lists(); songs("p1"); songs("p2"); ask("GET", "/api/mixed-playlists"); mixed(); lib("getStarred2"); server.up = false }
    private fun back() { server.up = true; clock += OfflineLists.SILENCE_MS; runBlocking { phone.deliver() } }
    private fun waiting() = runBlocking { phone.waiting() }

    @Test fun aPlaylistIsReadAndChangedWithoutTheServer() {
        lose()
        assertEquals(listOf("a", "b"), songs("p1"))
        assertEquals(200, edit("p1", listOf("a", "b"), listOf("b", "z")))
        assertEquals(listOf("b", "z"), songs("p1"))
        assertEquals(2, lists().first { it["id"].asString == "p1" }["songCount"].asInt)
        lib("updatePlaylist?playlistId=p1&name=Viaje")
        assertEquals(listOf("Viaje", "Casa"), lists().map { it["name"].asString })
        assertEquals(listOf("a", "b"), server.local.getValue("p1").second)
        back()
        assertEquals("Viaje" to listOf("b", "z"), server.local.getValue("p1"))
        assertTrue(waiting().empty)
        assertEquals(1, said.size)
    }

    @Test fun theChangesSurviveClosingTheApp() {
        lose()
        edit("p1", listOf("a", "b"), listOf("a"))
        phone = open()
        assertEquals(listOf("a"), songs("p1"))
        back()
        assertEquals(listOf("a"), server.local.getValue("p1").second)
    }

    @Test fun whatWasChangedElsewhereMeanwhileStays() {
        lose()
        edit("p1", listOf("a", "b"), listOf("b", "z"))
        server.local["p1"] = "Coche nuevo" to mutableListOf("a", "b", "c")
        back()
        assertEquals("Coche nuevo" to listOf("b", "c", "z"), server.local.getValue("p1"))
    }

    @Test fun aChangeThatArrivesWhileSendingIsNotOverwritten() {
        lose()
        edit("p1", listOf("a", "b"), listOf("a", "b", "z"))
        server.before = { server.local.getValue("p1").second += "c" }
        back()
        assertEquals(listOf("a", "b", "c", "z"), server.local.getValue("p1").second)
        assertTrue(waiting().empty)
    }

    @Test fun aLostAnswerDoesNotRepeatTheChange() {
        songs("p1"); lists()
        server.loseAnswer = true
        assertEquals(200, edit("p1", listOf("a", "b"), listOf("a", "b", "z")))
        back()
        assertEquals(listOf("a", "b", "z"), server.local.getValue("p1").second)
    }

    @Test fun aListMadeWithoutTheServerIsMadeOnceAndKeepsWorkingUnderItsOldId() {
        lose()
        val id = lib("createPlaylist?name=Nueva%20lista").getAsJsonObject("playlist")["id"].asString
        assertEquals(200, ask("PUT", "/api/playlists/$id/membership", mapOf("song" to "z", "included" to true)).status)
        assertEquals(listOf("z"), songs(id))
        assertTrue(lists().any { it["name"].asString == "Nueva lista" && it["owner"].asString == "ana" && it["songCount"].asInt == 1 })
        server.up = true; server.loseAnswer = false
        // The server makes it and the answer is lost: the next time it is found, not made again.
        clock += OfflineLists.SILENCE_MS
        var listed = false
        val real = server
        val lossy = OfflineLists(shelf, object : DraftShelf {
            override fun read(account: String) = changes[account]
            override fun write(account: String, text: String) { changes[account] = text }
            override fun setAside(account: String) = fail()
        }, gson, { user }, { true }, { _, ask -> if (!listed && "createPlaylist" in ask.path) { listed = true; real.loseAnswer = true }; real.answer(ask) }, now = { clock })
        runBlocking { lossy.deliver() }
        assertTrue(listed)
        phone = open()
        back()
        assertEquals(1, server.local.values.count { it.first == "Nueva lista" })
        assertEquals(listOf("z"), server.local.values.first { it.first == "Nueva lista" }.second)
        assertEquals(listOf("z"), songs(id))
        assertEquals(200, edit(id, listOf("z"), listOf("z", "a")))
        assertEquals(listOf("z", "a"), server.local.values.first { it.first == "Nueva lista" }.second)
    }

    @Test fun aListMadeAndDeletedWithoutTheServerNeverReachesIt() {
        lose()
        val id = lib("createPlaylist?name=Efímera").getAsJsonObject("playlist")["id"].asString
        lib("deletePlaylist?id=$id")
        back()
        // It only looks whether the first try, which had no answer, made it.
        assertFalse(server.asked.any { "createPlaylist" in it })
        assertTrue(waiting().empty)
    }

    @Test fun deletingWaitsForTheServer() {
        lose()
        lib("deletePlaylist?id=p2")
        assertEquals(listOf("p1"), lists().map { it["id"].asString })
        assertEquals(404, ask("GET", "/api/library/getPlaylist?id=p2").status)
        assertTrue("p2" in server.local)
        back()
        assertFalse("p2" in server.local)
    }

    @Test fun aMixedListIsChangedAndJoinedByEntry() {
        lose()
        val list = mixed()
        val items = list.getAsJsonArray("items")
        val moved = JsonArray().apply { add(items[1]); add(items[0]); add(entry("i3", "z")) }
        list.add("items", moved)
        assertEquals(200, put(list).status)
        assertEquals(listOf("b", "a", "z"), items(mixed()))
        // The page has an older copy than the phone.
        assertEquals(409, put(list.deepCopy().apply { addProperty("revision", 9) }).status)
        server.mixed[MIXED] = Triple("Fiesta", 5, mutableListOf("i1" to "a", "i2" to "b", "i9" to "c"))
        back()
        assertEquals(listOf("b", "a", "c", "z"), server.mixed.getValue(MIXED).third.map { it.second })
        assertEquals(listOf("b", "a", "c", "z"), items(mixed()))
        assertTrue(waiting().empty)
    }

    @Test fun aMixedListIsMadeAndDeletedWithoutTheServer() {
        lose()
        val made = parse(ask("POST", "/api/mixed-playlists", mapOf("name" to "Boda", "revision" to 0, "items" to emptyList<String>())).also { assertEquals(201, it.status) }.text)
        val id = made["id"].asString
        assertEquals(200, put(made.apply { add("items", JsonArray().apply { add(entry("i7", "z")) }) }, id).status)
        assertEquals(200, ask("DELETE", "/api/mixed-playlists/$MIXED?revision=1").status)
        assertEquals(listOf("Boda"), parse(ask("GET", "/api/mixed-playlists").text).getAsJsonArray("playlists").map { it.asJsonObject["name"].asString })
        back()
        assertEquals(listOf("Boda"), server.mixed.values.map { it.first })
        assertEquals(listOf("i7" to "z"), server.mixed.values.first().third)
        assertEquals(listOf("z"), items(mixed(id)))
    }

    @Test fun whereASongIsSavedIsAnsweredFromThePhone() {
        lose()
        ask("PUT", "/api/playlists/p2/membership", mapOf("song" to "a", "included" to true))
        lib("unstar?id=a"); lib("star?id=z")
        val where = parse(ask("GET", "/api/playlists/membership?song=a&mixed=true").text)
        assertEquals(listOf("p1", "p2"), where.getAsJsonArray("playlists").map { it.asString })
        assertEquals(listOf(MIXED), where.getAsJsonArray("mixed").map { it.asString })
        assertFalse(where["favorite"].asBoolean)
        assertTrue(parse(ask("GET", "/api/playlists/membership?song=z&summary=true&mixed=true").text)["saved"].asBoolean)
        assertEquals(listOf("z"), lib("getStarred2").getAsJsonObject("starred2").getAsJsonArray("song").map { it.asJsonObject["id"].asString })
        back()
        assertEquals(setOf("z"), server.stars)
        assertEquals(listOf("c", "a"), server.local.getValue("p2").second)
    }

    @Test fun changesToAPlaylistThatIsGoneAreToldAndDoNotStopTheOthers() {
        lose()
        edit("p1", listOf("a", "b"), listOf("a")); edit("p2", listOf("c"), listOf("c", "z"))
        server.local.remove("p1")
        back()
        assertEquals(listOf("c", "z"), server.local.getValue("p2").second)
        assertTrue(said.first().contains("Coche"))
        assertTrue(waiting().empty)
    }

    @Test fun whatIsChangedAgainWhileItIsSentGoesNext() {
        lose()
        edit("p1", listOf("a", "b"), listOf("a", "b", "z"))
        server.up = true
        clock += OfflineLists.SILENCE_MS
        server.local.getValue("p1").second += "c"
        // While the first change travels the person removes a song.
        server.before = { runBlocking { change("p1", listOf("a", "b", "z"), listOf("b", "z")) } }
        runBlocking { phone.deliver() }
        assertEquals(listOf("p1"), waiting().lists.map { it.id })
        runBlocking { phone.deliver() }
        assertEquals(listOf("b", "c", "z"), server.local.getValue("p1").second)
        assertTrue(waiting().empty)
    }
    /** As the page does it when the server has just stopped answering. */
    private suspend fun change(id: String, expected: List<String>, songs: List<String>) {
        server.up = false
        clock -= 1
        phone.javaClass.getDeclaredField("silentUntil").apply { isAccessible = true }.setLong(phone, Long.MAX_VALUE)
        assertEquals(200, phone.answer(Ask("POST", "/api/playlists/$id/edit", gson.toJson(mapOf("expected" to expected, "songs" to songs)))).status)
        phone.retryNow()
        server.up = true
    }

    @Test fun anotherAccountSeesNothingOfIt() {
        lose()
        edit("p1", listOf("a", "b"), listOf("a"))
        user = AuthSnapshot("http://casa", "bruno", "u2", "s2")
        assertTrue(waiting().empty)
        try { ask("GET", "/api/library/getPlaylist?id=p1"); fail() } catch (_: IOException) { }
        val before = server.asked.size
        back()
        assertEquals(before, server.asked.size)
        user = AuthSnapshot("http://casa", "ana", "u1", "s3")
        runBlocking { phone.deliver() }
        assertEquals(listOf("a"), server.local.getValue("p1").second)
    }

    @Test fun whatIsNotAboutPlaylistsStillFails() {
        lose()
        try { ask("GET", "/api/home/playlists"); fail() } catch (_: IOException) { }
    }

    @Test fun unreadableChangesAreKeptApart() {
        changes[user.namespace] = "{roto"
        assertTrue(waiting().empty)
        assertEquals("{roto", changes["${user.namespace}.aparte"])
        assertNull(changes[user.namespace])
    }

    private companion object { const val MIXED = "00000000-0000-4000-8000-000000000001" }
}
