package com.requiem.app.data.api

import com.google.gson.JsonDeserializationContext
import com.google.gson.JsonDeserializer
import com.google.gson.JsonElement
import com.google.gson.reflect.TypeToken
import java.lang.reflect.Type

/**
 * The JSON shape of /api/search in this beta: {"songs": [...], "artists": [...]}, either list possibly missing or
 * null. The old bare list of songs is no longer read: a server that old fails the API check first (ApiCompat).
 */
class SearchResponseDeserializer : JsonDeserializer<SearchResponse> {
    private val songsListType: Type = object : TypeToken<List<SearchResult>>() {}.type
    private val artistsListType: Type = object : TypeToken<List<ArtistResult>>() {}.type

    override fun deserialize(
        json: JsonElement,
        typeOfT: Type,
        context: JsonDeserializationContext,
    ): SearchResponse {
        val obj = json.asJsonObject
        val songs: List<SearchResult> =
            obj.get("songs")?.takeIf { !it.isJsonNull }?.let { context.deserialize(it, songsListType) }
                ?: emptyList()
        val artists: List<ArtistResult> =
            obj.get("artists")?.takeIf { !it.isJsonNull }?.let { context.deserialize(it, artistsListType) }
                ?: emptyList()
        return SearchResponse(songs = songs, artists = artists)
    }
}
