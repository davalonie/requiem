package com.requiem.app.core

import com.google.gson.JsonObject
import com.google.gson.JsonParser
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/** Kotlin → JNI → Core gives the answers of the shared examples (tests/contracts), as the browser and Rust do. */
class NativeCoreContractTest {
    private fun contracts(name: String) = File(System.getProperty("requiem.contracts"), name)
    private fun read(file: File) = JsonParser.parseString(file.readText())

    @Test fun everySharedExampleGivesTheSameAnswers() {
        val files = contracts("playback").listFiles { f -> f.extension == "json" }!!
        assertTrue("examples not found", files.size >= 13)
        for (file in files) {
            val doc = read(file).asJsonObject
            var session = NativeCore.create(doc["config"].toString())
            doc["steps"].asJsonArray.map { it.asJsonObject }.forEachIndexed { i, step ->
                val at = "${file.name} step $i"
                if (step.has("restart")) {
                    val saved = NativeCore.save(session)
                    NativeCore.release(session)
                    session = NativeCore.restore(saved)
                    assertEquals(at, step["expectSnapshot"], JsonParser.parseString(NativeCore.snapshot(session)))
                } else {
                    assertEquals(at, step["expect"], JsonParser.parseString(NativeCore.handle(session, step["input"].toString())))
                }
            }
            assertEquals(file.name, doc["finalSnapshot"], JsonParser.parseString(NativeCore.snapshot(session)))
            NativeCore.release(session)
        }
    }

    @Test fun everySharedChoiceOfCopyIsTheSame() {
        for (case in read(contracts("offline/choices.json")).asJsonArray.map(::obj)) {
            val copies = NativeCore.copies()
            assertEquals(case["note"].asString, case["choice"],
                JsonParser.parseString(NativeCore.choose(copies, case["request"].toString(), 0)))
            NativeCore.releaseCopies(copies)
        }
    }

    @Test fun aReleasedSessionIsAnErrorAndNotACrash() {
        val session = NativeCore.create("""{"sessionId":"s1","account":"acct","seed":1}""")
        NativeCore.release(session)
        val gone = assertThrows(RuntimeException::class.java) { NativeCore.snapshot(session) }
        assertEquals("Rust error: unknown session", gone.message)
        val wrong = assertThrows(RuntimeException::class.java) { NativeCore.create("""{"account":"canción secreta"}""") }
        assertTrue(wrong.message!!, "secreta" !in wrong.message!!)
    }

    @Test fun textsWithAnyCharacterArriveWhole() {
        val session = NativeCore.create("""{"sessionId":"s1","account":"acct","seed":1}""")
        val title = "Añoranza — 夜に駆ける 🎧 \"comillas\" \\ \u0000 fin"
        val track = JsonObject().apply {
            addProperty("source", "navidrome"); addProperty("id", "a"); addProperty("title", title); addProperty("artist", "Mar")
        }
        val envelope = JsonParser.parseString(
            """{"version":1,"sessionId":"s1","commandId":"c1","atMs":0,"type":"replaceQueue","tracks":[]}""").asJsonObject
        envelope["tracks"].asJsonArray.add(track)
        NativeCore.handle(session, JsonObject().apply { addProperty("input", "command"); add("envelope", envelope) }.toString())
        val entry = JsonParser.parseString(NativeCore.snapshot(session)).asJsonObject["entries"].asJsonArray[0].asJsonObject
        assertEquals(title, entry["track"].asJsonObject["title"].asString)
        NativeCore.release(session)
    }

    private fun obj(e: com.google.gson.JsonElement) = e.asJsonObject
}
