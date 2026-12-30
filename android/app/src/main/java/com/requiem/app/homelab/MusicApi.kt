package com.requiem.app.homelab

import com.requiem.app.t
import com.google.gson.JsonObject
import com.google.gson.annotations.SerializedName
import com.requiem.app.data.api.Song
import retrofit2.Response
import retrofit2.http.*

data class MusicTrack(
    val source: String,
    @SerializedName("source_id") val sourceId: String,
    val title: String,
    val artist: String,
    val album: String = "",
    val duration: Double? = null,
    @SerializedName("recording_mbid") val recordingMbid: String? = null,
    @SerializedName("artist_mbids") val artistMbids: List<String> = emptyList(),
    val isrc: String? = null,
) {
    fun toSong(): Song = Song(
        id=when(source){"youtube"->"preview|$sourceId";"authorized_http"->"external|$sourceId";else->sourceId},
        parent=null,title=title,album=album,artist=artist,track=null,year=null,genre=null,coverArt=null,
        duration=duration?.toInt()?:0,bitRate=null,contentType=null,suffix=null,size=null,albumId=null,
        artistId=null,type=null,created=null,starred=null,musicTrack=this,
    )
}
fun Song.asMusicTrack(): MusicTrack = musicTrack ?: MusicTrack(
    source=when {id.startsWith("preview|")->"youtube";id.startsWith("external|")->"authorized_http";else->"navidrome"},
    sourceId=id.substringAfter('|', id), title=title, artist=artist, album=album?:"", duration=duration.takeIf{it>0}?.toDouble(),
    recordingMbid=musicBrainzId?.takeIf{validMbid(it)},
    artistMbids=artists.orEmpty().mapNotNull{it.musicBrainzId?.takeIf{value->validMbid(value)}}.distinct().take(20),
    isrc=isrc?.firstOrNull{it.matches(Regex("[A-Z]{2}[A-Z0-9]{3}[0-9]{7}"))},
)
private fun validMbid(value:String)=value.matches(Regex("[a-fA-F0-9]{8}(-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}"))
/** [pending]: somebody else added the song and it is not in this person's library yet, so it cannot sound. */
data class MixedItem(val id: String, val track: MusicTrack, val pending: Boolean = false)
data class MixedPlaylist(val id: String?=null, val name: String, val revision: Int=0, val items: List<MixedItem> = emptyList(), val coverArt: String? = null)
data class PlaylistBody(val name:String,val revision:Int,val items:List<MixedItem>)
data class MixedSummary(val id:String, val name:String, val revision:Int, @SerializedName("item_count") val itemCount:Int, val coverArt:String? = null)
data class MixedLists(val playlists:List<MixedSummary>)
data class SourceList(val tracks:List<MusicTrack>)
data class Recording(val title:String,val artist:String,val album:String?=null,val duration:Double?=null,val isrc:String?=null)
data class Candidate(val track:MusicTrack,val score:Double,val reasons:List<String>)
data class PlayEvent(val id:String,val track:MusicTrack,
    @SerializedName("started_at") val startedAt:Long,
    @SerializedName("listened_seconds") val listenedSeconds:Double)

data class PlaylistContext(val kind:String,val id:String)
data class RecentPlaylist(val kind:String,val id:String,val name:String,val coverArt:String?,val covers:List<CoverRef>?=null)
data class CoverRef(val source:String,@SerializedName("source_id") val sourceId:String,val cover:String?)
data class GeneratedItem(val id:String,val track:MusicTrack,val cover:String?)
data class GeneratedPlaylist(val key:String,val kind:String,val name:String,val description:String,val state:String,
    val error:String?,val updated:Long,val count:Int,val covers:List<CoverRef>?,val items:List<GeneratedItem>?)
data class WeeklyReport(val proposed:Int=0,val listed:Int=0)
data class HomeStatus(val updating:Boolean,val checked:Long?,val profile:String?,val error:String?,val weekly:WeeklyReport?=null)
data class HomePlaylists(val playlists:List<GeneratedPlaylist>,val status:HomeStatus)
data class HomeArtist(val name:String,val channelId:String,val thumbnail:String?,val similarTo:String?)
data class HomeArtists(val artists:List<HomeArtist>)
data class HomeRefresh(val status:HomeStatus)
data class PlaybackSettings(@SerializedName("continue_similar") val continueSimilar:Boolean=true)
data class SavingRequest(val ids:List<String>)
data class ContinueRequest(val artists:List<String>,val exclude:List<String>, val videoId:String? = null,
    /** The song that ended: the server looks for what fits it. */ val track:MusicTrack? = null)
/** A queue about one song. */
data class RadioRequest(val track:MusicTrack)
data class RadioSongs(val items:List<GeneratedItem> = emptyList())
/** What a person thinks of a song from outside the library; those of the library are Navidrome's. */
data class TrackPreference(val track:MusicTrack,val favorite:Boolean,val rating:Int=0)
data class TrackPreferences(val items:List<TrackPreference> = emptyList())
data class ContinueBatch(val enabled:Boolean=true,val items:List<GeneratedItem> = emptyList())
data class SavedCopy(val id:String,val name:String,val count:Int)
data class RecentPlaylists(val playlists:List<RecentPlaylist>)
data class ImportSummary(val importId:String,val name:String,val total:Int,
    val hasPendingWork:Boolean?=null,val legacySkipped:Int?=null)
data class ImportHistory(val imports:List<ImportSummary>)
data class ImportStart(val url:String,val playlistId:String?=null)
data class ImportItem(val track:Recording,val state:String,val candidates:List<Candidate>,val selected:MusicTrack?,val acoustic:JsonObject?,
    val choiceRevision:Int?=null,val reviewOrder:Long?=null,val reason:String?=null,
    @SerializedName("comparison_reason") val comparisonReason:String?=null,val manualPending:Boolean?=null)
data class ImportJob(val importId:String,val name:String,val status:String,val revision:Int,val total:Int,val current:Int,
    val downloaded:Int,val existing:Int,val failed:Int,val items:List<ImportItem>,val sourceInfo:JsonObject?,val unavailable:Int?,
    val acceptingDecisions:Boolean?=null,val manualInboxAvailable:Boolean?=null,
    val hasPendingWork:Boolean?=null,val legacySkipped:Int?=null,val error:String?=null)
data class ImportDecision(val revision:Int,val action:String,val index:Int?=null,
    @SerializedName("source_id") val sourceId:String?=null,val query:String?=null,val itemRevision:Int?=null)

data class NewRelease(val id: String, val title: String, val artist: String, val type: String,
    val date: String, val upcoming: Boolean, val hasCover: Boolean)
data class ReleaseCalendar(val preparing: Boolean, val items: List<NewRelease>)
data class ReleaseTracks(val items: List<GeneratedItem>, val preparing: Boolean)

interface MusicApi {
    @GET("/api/home/releases") suspend fun releases(): Response<ReleaseCalendar>
    @GET("/api/home/releases/{id}") suspend fun releaseTracks(@Path("id") id: String): Response<ReleaseTracks>
    @GET("/api/manual-inbox") suspend fun manualInbox(@Tag auth:com.requiem.app.data.repository.AuthSnapshot):Response<ManualInboxResult>
    @POST("/api/manual-inbox/{id}/upload") suspend fun uploadManualInbox(@Path("id") id:String,
        @Header("X-Item-Revision") revision:Int,@Body audio:okhttp3.RequestBody,
        @Tag auth:com.requiem.app.data.repository.AuthSnapshot):Response<ManualInboxItem>
    @POST("/api/manual-inbox/{id}/refresh") suspend fun refreshManualInbox(@Path("id") id:String,
        @Body body:ManualInboxRevision,@Tag auth:com.requiem.app.data.repository.AuthSnapshot):Response<ManualInboxItem>
    @HTTP(method="DELETE",path="/api/manual-inbox/{id}",hasBody=true) suspend fun removeManualInbox(@Path("id") id:String,
        @Body body:ManualInboxRevision,@Tag auth:com.requiem.app.data.repository.AuthSnapshot):Response<JsonObject>
    @GET("/api/recent-playlists") suspend fun recentPlaylists(@Query("kinds") kinds:String="generated"):Response<RecentPlaylists>
    @GET("/api/home/playlists") suspend fun homePlaylists():Response<HomePlaylists>
    @GET("/api/home/playlists/{key}") suspend fun homePlaylist(@Path("key") key:String):Response<GeneratedPlaylist>
    @GET("/api/home/artists") suspend fun homeArtists():Response<HomeArtists>
    @POST("/api/home/playlists/refresh") suspend fun refreshHome(@Header("X-Music-Owner") owner:String):Response<HomeRefresh>
    @POST("/api/home/weekly") suspend fun activateWeekly(@Header("X-Music-Owner") owner:String):Response<HomeRefresh>
    @POST("/api/home/playlists/{key}/save") suspend fun saveGenerated(@Path("key") key:String,@Header("X-Music-Owner") owner:String):Response<SavedCopy>
    @POST("/api/recent-playlists") suspend fun rememberPlaylist(@Header("X-Music-Owner") owner:String,@Body body:PlaylistContext):Response<JsonObject>
    @GET("/api/home/settings") suspend fun playbackSettings():Response<PlaybackSettings>
    @PUT("/api/home/settings") suspend fun savePlaybackSettings(@Header("X-Music-Owner") owner:String,@Body body:PlaybackSettings):Response<PlaybackSettings>
    @PUT("/api/playlist-covers/{kind}/{id}") suspend fun uploadCover(@Path("kind") kind:String, @Path("id") id:String, @Header("X-Music-Owner") owner:String, @Body image:okhttp3.RequestBody, @Tag auth:com.requiem.app.data.repository.AuthSnapshot?=null): Response<Map<String,String>>
    @PUT("/api/artist-photos/{id}") suspend fun chooseArtistPhoto(@Path("id") id:String, @Header("X-Music-Owner") owner:String, @Body image:okhttp3.RequestBody, @Tag auth:com.requiem.app.data.repository.AuthSnapshot): Response<Map<String,String>>
    @POST("/api/home/continue") suspend fun continueSimilar(@Header("X-Music-Owner") owner:String,@Body body:ContinueRequest):Response<ContinueBatch>
    @POST("/api/home/radio") suspend fun radio(@Body body:RadioRequest):Response<RadioSongs>
    @GET("/api/track-preferences") suspend fun trackPreferences():Response<TrackPreferences>
    @PUT("/api/track-preferences") suspend fun saveTrackPreference(@Header("X-Music-Owner") owner:String,@Body body:TrackPreference):Response<JsonObject>
    @GET("/api/imports") suspend fun imports():Response<ImportHistory>
    @GET("/api/import/{id}") suspend fun importJob(@Path("id") id:String):Response<ImportJob>
    @POST("/api/import/spotify") suspend fun startImport(@Header("X-Music-Owner") owner:String,@Body body:ImportStart):Response<ImportSummary>
    @POST("/api/import/{id}/decision") suspend fun importDecision(@Path("id") id:String,@Header("X-Music-Owner") owner:String,@Body body:ImportDecision):Response<ImportJob>
    @POST("/api/import/{id}/cancel") suspend fun pauseImport(@Path("id") id:String,@Header("X-Music-Owner") owner:String):Response<ImportJob>
    @POST("/api/stream/preparar") suspend fun prepareSaving(@Body body:SavingRequest):Response<Unit>
    @POST("/api/preview/{id}/prepare") suspend fun prepare(@Path("id") id:String,@Header("X-Music-Owner") owner:String,
        @Tag auth:com.requiem.app.data.repository.AuthSnapshot?=null):Response<JsonObject>
    @GET("/api/sources") suspend fun sources(): Response<SourceList>
    @GET("/api/mixed-playlists") suspend fun playlists(): Response<MixedLists>
    @GET("/api/mixed-playlists/{id}") suspend fun playlist(@Path("id") id:String): Response<MixedPlaylist>
    @POST("/api/mixed-playlists") suspend fun create(@Header("X-Music-Owner") owner:String,@Body body:PlaylistBody): Response<MixedPlaylist>
    @PUT("/api/mixed-playlists/{id}") suspend fun update(@Path("id") id:String,@Header("X-Music-Owner") owner:String,@Body body:PlaylistBody): Response<MixedPlaylist>
    @DELETE("/api/mixed-playlists/{id}") suspend fun delete(@Path("id") id:String,@Query("revision") revision:Int,@Header("X-Music-Owner") owner:String): Response<JsonObject>
    @POST("/api/mixed-playlists/{id}/export-navidrome") suspend fun export(@Path("id") id:String,@Header("X-Music-Owner") owner:String,@Body revision:Map<String,Int>): Response<JsonObject>
    @GET("/api/listening/summary") suspend fun summary(@Query("period") period: String): Response<ListeningSummary>
    @POST("/api/listening/events") suspend fun listen(@Header("X-Music-Owner") owner:String,@Body event:PlayEvent): Response<JsonObject>
    @GET("/api/sources/{source}/{id}/capabilities") suspend fun capabilities(@Path("source") source:String,@Path("id") id:String,
        @Tag auth:com.requiem.app.data.repository.AuthSnapshot?=null): Response<Map<String,Boolean>>
    @POST("/api/sources/{id}/save") suspend fun saveSource(@Path("id") id:String,@Header("X-Music-Owner") owner:String): Response<JsonObject>
}
suspend fun MusicApi.canKeepOffline(tracks: List<MusicTrack>, auth: com.requiem.app.data.repository.AuthSnapshot): Boolean =
    tracks.all { it.source == "navidrome" || capabilities(it.source, it.sourceId, auth).checked()["offline"] == true }

fun <T> Response<T>.checked(): T {
    if(!isSuccessful) throw IllegalStateException(when(code()) {
        401->t("Sesión caducada", "Session expired");403->t("Acción no autorizada", "Action not allowed");404->t("Recurso no disponible", "Resource unavailable");
        409->t("Ha cambiado la cuenta o la playlist. Recarga antes de guardar.", "The account or the playlist changed. Reload before saving.");
        424->t("Vincula tu cuenta de recomendaciones", "Link your recommendations account");else->t("Servicio no disponible (HTTP ${code()})", "Service unavailable (HTTP ${code()})")
    })
    return body() ?: throw IllegalStateException(t("Respuesta vacía", "Empty answer"))
}

data class ListenRank(val name: String, val seconds: Double, val count: Int, val track: MusicTrack)
data class ListenBucket(val date: String, val seconds: Double)
data class RecentListen(val at: Long, val track: MusicTrack)
data class ListeningSummary(val seconds: Double, val count: Int, val distinct: Int, val artists: List<ListenRank>,
    val songs: List<ListenRank>, val albums: List<ListenRank>, val recent: List<RecentListen>, val series: List<ListenBucket>)
