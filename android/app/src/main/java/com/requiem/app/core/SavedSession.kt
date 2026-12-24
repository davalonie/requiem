package com.requiem.app.core

import com.google.gson.Gson
import com.google.gson.JsonParser
import com.google.gson.reflect.TypeToken
import com.google.gson.stream.JsonWriter
import com.requiem.app.data.api.Song
import java.io.StringWriter

/** The session as it is kept on the phone: Core's own document and what the app knows of each song. */
data class SavedSession(val core: String, val songs: Map<String, Song>) {
    fun toJson(gson: Gson): String = StringWriter().also { text ->
        JsonWriter(text).use { out ->
            out.beginObject()
            out.name("core").jsonValue(core)
            out.name("songs").jsonValue(gson.toJson(songs))
            out.endObject()
        }
    }.toString()

    companion object {
        /** Null when there is nothing usable: a damaged file starts empty. */
        fun parse(text: String?, gson: Gson): SavedSession? {
            if (text.isNullOrBlank()) return null
            return runCatching {
                val all = JsonParser.parseString(text).asJsonObject
                SavedSession(all.getAsJsonObject("core").toString(),
                    gson.fromJson(all.getAsJsonObject("songs"), object : TypeToken<Map<String, Song>>() {}.type))
            }.getOrNull()
        }
    }
}
