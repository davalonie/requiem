package com.requiem.app.playback

import android.app.PendingIntent
import android.content.Context
import android.os.Bundle
import android.os.SystemClock
import android.provider.MediaStore
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.CommandButton
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaConstants
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionError
import androidx.media3.session.SessionResult
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.gson.Gson
import com.requiem.app.AppEntry
import com.requiem.app.auto.CarChoice
import com.requiem.app.auto.CarFavourites
import com.requiem.app.auto.CarLibrary
import com.requiem.app.auto.VoiceRequest
import com.requiem.app.auto.isCar
import com.requiem.app.auto.recentKind
import com.requiem.app.data.api.Song
import com.requiem.app.data.repository.LibraryRepository
import com.requiem.app.data.repository.PreferencesRepository
import com.requiem.app.homelab.MusicApi
import com.requiem.app.homelab.PlaylistContext
import com.requiem.app.t
import dagger.hilt.android.qualifiers.ApplicationContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.delay
import kotlinx.coroutines.guava.await
import kotlinx.coroutines.guava.future
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import javax.inject.Inject
import javax.inject.Singleton

/**
 * What the car, the headphones, the watch and the system may do with the session. What there is to listen to is
 * CarLibrary's; what plays next, Requiem Core's.
 */
@UnstableApi
@Singleton
class LibrarySessionCallback @Inject constructor(
    @ApplicationContext private val context: Context,
    private val repository: LibraryRepository,
    private val musicApi: MusicApi,
    private val prefs: PreferencesRepository,
    private val gson: Gson,
    private val routeGuard: RoutePauseGuard,
    private val connectionLog: com.requiem.app.auto.AutoConnectionLog,
    private val playback: PlaybackSession,
    private val car: CarLibrary,
    private val favourites: CarFavourites,
) : MediaLibraryService.MediaLibrarySession.Callback {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    fun cancelPending() { scope.coroutineContext.cancelChildren() }

    companion object {
        private const val CMD_SHUFFLE = "com.requiem.app.SHUFFLE"
        private const val CMD_REPEAT = "com.requiem.app.REPEAT"
        private const val CMD_LIKE = "com.requiem.app.LIKE"
        private const val CMD_RADIO = "com.requiem.app.RADIO"
        private const val SIGN_IN_MS = 5_000L
        private val COMMANDS = listOf(CMD_SHUFFLE, CMD_REPEAT, CMD_LIKE, CMD_RADIO, CarLibrary.ROW_QUEUE, CarLibrary.ROW_RADIO)

        /** What each song's row in the car offers besides playing it. */
        fun rowButtons(): List<CommandButton> = listOf(
            CommandButton.Builder(CommandButton.ICON_QUEUE_ADD).setSessionCommand(SessionCommand(CarLibrary.ROW_QUEUE, Bundle.EMPTY))
                .setDisplayName(t("Añadir a la cola", "Add to queue")).build(),
            CommandButton.Builder(CommandButton.ICON_RADIO).setSessionCommand(SessionCommand(CarLibrary.ROW_RADIO, Bundle.EMPTY))
                .setDisplayName(t("Radio de la canción", "Song radio")).build(),
        )
    }

    // ── The buttons of the car ────────────────────────────────────────────────
    // Android Auto's now-playing screen doesn't surface shuffle and repeat reliably from the player commands, so they
    // are custom session commands, with Media3's built-in icons so every surface (Auto, notification, Wear) renders
    // them the same.

    override fun onConnect(
        session: MediaSession,
        controller: MediaSession.ControllerInfo,
    ): MediaSession.ConnectionResult {
        if (!com.requiem.app.security.AccountScope.controllerAllowed(
                controller.uid, android.os.Process.myUid(), controller.isTrusted)) {
            return MediaSession.ConnectionResult.reject()
        }
        // Diagnostics for "Android Auto sometimes doesn't show Requiem" (see Settings).
        if (controller.packageName != context.packageName) {
            connectionLog.record(controller.packageName, "connected")
        }
        // Do NOT build on super.onConnect(): since Media3 1.9 it returns a placeholder
        // with EMPTY command sets (a "callback not implemented" marker), so deriving
        // from it silently strips every controller of play/prepare/set-queue.
        // Grant the full default set to every controller, as the app always has —
        // the phone UI, Android Auto, Bluetooth and system UI all need it.
        val sessionCommands = MediaSession.ConnectionResult.DEFAULT_SESSION_AND_LIBRARY_COMMANDS.buildUpon()
            .apply { COMMANDS.forEach { add(SessionCommand(it, Bundle.EMPTY)) } }
            .build()
        return MediaSession.ConnectionResult.AcceptedResultBuilder(session, controller)
            .setAvailableSessionCommands(sessionCommands)
            .setAvailablePlayerCommands(MediaSession.ConnectionResult.DEFAULT_PLAYER_COMMANDS)
            .setMediaButtonPreferences(buildMediaButtons(session.player))
            .build()
    }

    override fun onCustomCommand(
        session: MediaSession,
        controller: MediaSession.ControllerInfo,
        customCommand: SessionCommand,
        args: Bundle,
    ): ListenableFuture<SessionResult> {
        val player = session.player
        val row = args.getString(MediaConstants.EXTRA_KEY_MEDIA_ID)
        when (customCommand.customAction) {
            CMD_SHUFFLE -> player.shuffleModeEnabled = !player.shuffleModeEnabled
            CMD_REPEAT -> player.repeatMode = when (player.repeatMode) {
                Player.REPEAT_MODE_OFF -> Player.REPEAT_MODE_ALL
                Player.REPEAT_MODE_ALL -> Player.REPEAT_MODE_ONE
                else -> Player.REPEAT_MODE_OFF
            }
            CMD_LIKE -> return answering(session, controller, t("No se pudo guardar el favorito", "Could not save the favourite")) {
                playback.host.view.current?.let { favourites.toggle(it, playback.host) } == true
            }
            CMD_RADIO -> return answering(session, controller, nothingAlike()) { continueWithRadio() }
            CarLibrary.ROW_QUEUE -> return answering(session, controller, t("No se pudo añadir a la cola", "Could not add it to the queue")) {
                row != null && queue(row)
            }
            CarLibrary.ROW_RADIO -> return answering(session, controller, nothingAlike()) { row != null && startRadio(row) }
            else -> return Futures.immediateFuture(SessionResult(SessionError.ERROR_NOT_SUPPORTED))
        }
        session.setMediaButtonPreferences(buildMediaButtons(player))
        return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
    }

    private fun nothingAlike() = t("No hay canciones parecidas ahora mismo", "There are no similar songs right now")

    /** Does [action] and, when it cannot, says [failure] on the car's screen. */
    private fun answering(session: MediaSession, controller: MediaSession.ControllerInfo, failure: String,
                          action: suspend () -> Boolean): ListenableFuture<SessionResult> = scope.future {
        val done = signedIn() && action()
        if (!done) say(session, controller, failure)
        SessionResult(if (done) SessionResult.RESULT_SUCCESS else SessionError.ERROR_UNKNOWN)
    }

    private fun say(session: MediaSession, controller: MediaSession.ControllerInfo, text: String) =
        session.sendError(controller, SessionError(SessionError.ERROR_UNKNOWN, text))

    /** The song playing goes on, and after it come songs like it instead of the rest of the queue. */
    private suspend fun continueWithRadio(): Boolean {
        val host = playback.host
        val about = host.view.current ?: return false
        val songs = car.radio(about)
        val view = host.view
        if (songs.isEmpty() || view.current?.id != about.id || view.preview != null) return false
        val after = view.order.drop(view.order.indexOf(view.currentIndex) + 1).mapNotNull { view.entries.getOrNull(it)?.entryId }
        if (after.isNotEmpty()) host.command("remove", "entryIds" to after)
        host.command("append", "tracks" to songs.map(host::known))
        return true
    }

    private suspend fun startRadio(row: String): Boolean {
        val epoch = routeGuard.epoch
        val about = car.song(row) ?: return false
        val songs = car.radio(about)
        if (songs.isEmpty() || epoch != routeGuard.epoch) return false
        routeGuard.explicitPlay()
        playback.tryServerAgain()
        playback.host.replace(listOf(about) + songs, 0)
        return true
    }

    /** As on the phone: after the song playing and what was already queued by hand. An empty queue just plays it. */
    private suspend fun queue(row: String): Boolean {
        val song = car.song(row) ?: return false
        val host = playback.host
        if (host.view.queue.isEmpty()) {
            routeGuard.explicitPlay()
            host.replace(listOf(song), 0)
        } else host.command("enqueue", "tracks" to listOf(host.known(song)))
        return true
    }

    /** The like, shuffle, repeat and radio buttons as they are now. The first ones are the ones always in view. */
    fun buildMediaButtons(player: Player): ImmutableList<CommandButton> {
        fun button(icon: Int, command: String, name: String) = CommandButton.Builder(icon)
            .setSessionCommand(SessionCommand(command, Bundle.EMPTY)).setDisplayName(name).build()
        val shuffleOn = player.shuffleModeEnabled
        val shuffle = button(if (shuffleOn) CommandButton.ICON_SHUFFLE_ON else CommandButton.ICON_SHUFFLE_OFF, CMD_SHUFFLE,
            if (shuffleOn) t("Aleatorio activado", "Shuffle on") else t("Aleatorio desactivado", "Shuffle off"))
        val (repeatIcon, repeatName) = when (player.repeatMode) {
            Player.REPEAT_MODE_ONE -> CommandButton.ICON_REPEAT_ONE to t("Repetir esta canción", "Repeat one")
            Player.REPEAT_MODE_ALL -> CommandButton.ICON_REPEAT_ALL to t("Repetir la cola", "Repeat all")
            else -> CommandButton.ICON_REPEAT_OFF to t("Repetición desactivada", "Repeat off")
        }
        val repeat = button(repeatIcon, CMD_REPEAT, repeatName)
        val song = playback.host.view.current ?: return ImmutableList.of(shuffle, repeat)
        val liked = favourites.likes(song)
        val like = button(if (liked) CommandButton.ICON_HEART_FILLED else CommandButton.ICON_HEART_UNFILLED, CMD_LIKE,
            if (liked) t("Quitar de favoritos", "Remove from favourites") else t("Añadir a favoritos", "Add to favourites"))
        return ImmutableList.of(shuffle, like, repeat, button(CommandButton.ICON_RADIO, CMD_RADIO, t("Radio de la canción", "Song radio")))
    }

    /**
     * Android Auto sends a Play when the person touches it, or by itself when they told it to start the music in the
     * car. Both are obeyed, unlike the one headphones send when they come back (RoutePauseGuard).
     */
    @Suppress("OVERRIDE_DEPRECATION") // The only one asked before the command is done.
    override fun onPlayerCommandRequest(session: MediaSession, controller: MediaSession.ControllerInfo, playerCommand: Int): Int {
        if (playerCommand == Player.COMMAND_PLAY_PAUSE && isCar(controller.packageName))
            routeGuard.carAsks(SystemClock.elapsedRealtime())
        return SessionResult.RESULT_SUCCESS
    }

    // ── Signed-out handling ──────────────────────────────────────────────────
    // Without a session every library call 401s and the browse tree would just be
    // empty. A root-level error would make Android Auto refuse the connection
    // outright, so instead we keep the tree and show a placeholder entry, and send
    // the session an authentication error carrying a "Sign in" action that opens
    // the phone app (which shows the login screen).

    private fun isSignedIn(): Boolean =
        prefs.cachedSessionId.isNotBlank() && prefs.cachedServerUrl.isNotBlank()

    /**
     * The car may be what starts the app: the account it was left with is still being read then, and what it was
     * playing after that. Until both are open, a song chosen would be lost.
     */
    private suspend fun signedIn(): Boolean = withTimeoutOrNull(SIGN_IN_MS) {
        playback.ready()
        while (browseSession() != null && !playback.host.isOpen) delay(20)
        browseSession() != null
    } == true

    private fun browseSession(): String? = prefs.cachedAuth.let {
        if (it.sessionId.isBlank() || it.userId.isBlank()) null else it.namespace + ":" + it.sessionId
    }

    private fun signInRequiredError(): SessionError {
        val signIn = PendingIntent.getActivity(
            context,
            0,
            AppEntry.intent(context),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val extras = Bundle().apply {
            putString(MediaConstants.EXTRAS_KEY_ERROR_RESOLUTION_ACTION_LABEL_COMPAT, t("Iniciar sesión", "Sign in"))
            putParcelable(MediaConstants.EXTRAS_KEY_ERROR_RESOLUTION_ACTION_INTENT_COMPAT, signIn)
        }
        return SessionError(
            SessionError.ERROR_SESSION_AUTHENTICATION_EXPIRED,
            t("Inicia sesión en ${com.requiem.app.BuildConfig.APP_NAME} en el teléfono", "Sign in to ${com.requiem.app.BuildConfig.APP_NAME} on the phone"),
            extras,
        )
    }

    /** Goes on with the session's queue when Auto/Bluetooth/system UI asks for it, without the phone's screen. */
    override fun onPlaybackResumption(
        mediaSession: MediaSession,
        controller: MediaSession.ControllerInfo,
        isForPlayback: Boolean,
    ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
        val epoch = routeGuard.epoch
        return scope.future {
            check(routeGuard.permits(epoch)) { "Playback paused after output disconnect" }
            check(playback.ready()) { "sign in required" }
            check(routeGuard.permits(epoch)) { "Output changed while resuming" }
            val view = playback.host.view
            if (view.queue.isEmpty()) {
                // Pressing Play in the car with nothing left from before: something the person likes.
                val choice = if (isForPlayback && isCar(controller.packageName) && signedIn()) car.anything() else null
                checkNotNull(choice) { "nothing to resume" }
                check(routeGuard.permits(epoch)) { "Output changed while choosing" }
                return@future start(mediaSession, choice)
            }
            // The same entries: the player recognises its own queue and does not start it again.
            MediaSession.MediaItemsWithStartPosition(
                ImmutableList.copyOf(view.queue.mapIndexed { i, song ->
                    playableItem(song, repository, gson).inEntry(view.entries[i].entryId)
                }),
                view.currentIndex.coerceAtLeast(0),
                view.positionMs,
            )
        }
    }

    override fun onGetLibraryRoot(
        session: MediaLibraryService.MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        params: MediaLibraryService.LibraryParams?
    ): ListenableFuture<LibraryResult<MediaItem>> {
        if (browser.packageName != context.packageName) {
            connectionLog.record(browser.packageName, if (isSignedIn()) "opened the library" else "opened the library (signed out)")
        }
        val rootItem = folder("root", t("Biblioteca de ${com.requiem.app.BuildConfig.APP_NAME}", "${com.requiem.app.BuildConfig.APP_NAME} Library"))
        val asked = params?.extras ?: Bundle.EMPTY
        rootTabs = asked.getInt(MediaConstants.EXTRAS_KEY_ROOT_CHILDREN_LIMIT, 0).takeIf { it > 0 }
        // How folders and songs look where a folder does not say otherwise.
        val look = Bundle().apply {
            putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
            putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
        }
        return Futures.immediateFuture(LibraryResult.ofItem(rootItem, MediaLibraryService.LibraryParams.Builder().setExtras(look).build()))
    }

    /** How many entries the car shows across the top, when it said so. */
    @Volatile private var rootTabs: Int? = null

    private fun folder(id: String, title: String, subtitle: String? = null): MediaItem = MediaItem.Builder().setMediaId(id)
        .setMediaMetadata(MediaMetadata.Builder().setIsBrowsable(true).setIsPlayable(false).setTitle(title).setSubtitle(subtitle).build())
        .build()

    private fun signInPlaceholderItem(): MediaItem = folder("signin", t("Inicia sesión en el teléfono", "Sign in on the phone"),
        t("Abre ${com.requiem.app.BuildConfig.APP_NAME} para iniciar sesión y vuelve", "Open ${com.requiem.app.BuildConfig.APP_NAME} to sign in, then come back"))

    override fun onGetChildren(
        session: MediaLibraryService.MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        parentId: String,
        page: Int,
        pageSize: Int,
        params: MediaLibraryService.LibraryParams?
    ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = scope.future {
        fun signedOut(): LibraryResult<ImmutableList<MediaItem>> {
            session.sendError(browser, signInRequiredError())
            return LibraryResult.ofItemList(ImmutableList.copyOf(if (parentId == "root") listOf(signInPlaceholderItem()) else emptyList()), params)
        }
        if (!signedIn()) return@future signedOut()
        val account = browseSession()
        val items = car.children(parentId, rootTabs)
        // A 401 mid-browse makes the auth interceptor drop the session; say so rather than returning an empty folder.
        if (account != browseSession()) return@future signedOut()
        LibraryResult.ofItemList(ImmutableList.copyOf(browsePage(items, page, pageSize)), params)
    }

    /** Any folder may be watched: when its content changes, the car reads it again (PlaybackService). */
    override fun onSubscribe(
        session: MediaLibraryService.MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        parentId: String,
        params: MediaLibraryService.LibraryParams?,
    ): ListenableFuture<LibraryResult<Void>> {
        // The classic browser has already been sent the content; Media3's waits to be told to read it.
        if (browser.controllerVersion != MediaSession.ControllerInfo.LEGACY_CONTROLLER_VERSION)
            session.notifyChildrenChanged(browser, parentId, Int.MAX_VALUE, params)
        return Futures.immediateFuture(LibraryResult.ofVoid())
    }

    override fun onGetItem(
        session: MediaLibraryService.MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        mediaId: String,
    ): ListenableFuture<LibraryResult<MediaItem>> = scope.future {
        val song = if (signedIn()) car.song(mediaId) else null
        if (song == null) LibraryResult.ofError(SessionError.ERROR_BAD_VALUE) else LibraryResult.ofItem(car.songRow(song, mediaId), null)
    }

    // ── Search ────────────────────────────────────────────────────────────────

    /** The last search, so onGetSearchResult doesn't ask the server again. */
    private val searchCache = ScopedSearchCache<MediaItem>()

    override fun onSearch(
        session: MediaLibraryService.MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        query: String,
        params: MediaLibraryService.LibraryParams?,
    ): ListenableFuture<LibraryResult<Void>> = scope.future {
        val account = if (signedIn()) browseSession() else null
        val results = if (account == null) emptyList() else car.search(query)
        if (account == null || account != browseSession()) {
            session.sendError(browser, signInRequiredError())
            // Without an answer the car would wait for ever.
            session.notifySearchResultChanged(browser, query, 0, params)
            return@future LibraryResult.ofVoid()
        }
        searchCache.put(account, query, results)
        // Tell the browser (Android Auto) results are ready, otherwise it spins forever waiting and never calls
        // onGetSearchResult.
        session.notifySearchResultChanged(browser, query, results.size, params)
        LibraryResult.ofVoid()
    }

    override fun onGetSearchResult(
        session: MediaLibraryService.MediaLibrarySession,
        browser: MediaSession.ControllerInfo,
        query: String,
        page: Int,
        pageSize: Int,
        params: MediaLibraryService.LibraryParams?,
    ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = scope.future {
        val account = browseSession()
        val results = if (account == null) emptyList() else searchCache.get(account, query) ?: car.search(query)
        val pageItems = if (account == null || account != browseSession()) emptyList() else browsePage(results, page, pageSize)
        LibraryResult.ofItemList(ImmutableList.copyOf(pageItems), params)
    }

    // ── Playing what was chosen ───────────────────────────────────────────────

    override fun onAddMediaItems(
        mediaSession: MediaSession,
        controller: MediaSession.ControllerInfo,
        mediaItems: MutableList<MediaItem>
    ): ListenableFuture<MutableList<MediaItem>> = scope.future {
        check(signedIn()) { "sign in required" }
        // A car or a watch returns only the id of what it was shown.
        mediaItems.map { item ->
            if (item.mediaMetadata.title != null) item
            else playableItem(checkNotNull(car.song(item.mediaId)) { "unknown song" }, repository, gson)
        }.toMutableList()
    }

    /**
     * A row of the car, or what the person asked for by voice, comes as a single item with an id or some words. It
     * becomes the whole list it belongs to, from the song touched, so the rest of the list queues up.
     */
    override fun onSetMediaItems(
        mediaSession: MediaSession,
        controller: MediaSession.ControllerInfo,
        mediaItems: MutableList<MediaItem>,
        startIndex: Int,
        startPositionMs: Long,
    ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
        // Choosing a song is asking for it, also after the headphones went away. Only a Play alone is not obeyed then.
        val epoch = routeGuard.explicitPlay()
        playback.tryServerAgain()
        val single = mediaItems.singleOrNull()
        val said = single?.requestMetadata?.searchQuery
        if (single == null || (said == null && single.mediaMetadata.title != null))
            return super.onSetMediaItems(mediaSession, controller, mediaItems, startIndex, startPositionMs)
        return scope.future {
            if (!signedIn()) {
                mediaSession.sendError(controller, signInRequiredError())
                error("sign in required")
            }
            val account = browseSession()
            val request = said?.let { voiceRequest(it, single.requestMetadata.extras) }
            if (request?.anything == true && playback.host.view.queue.isNotEmpty())
                return@future onPlaybackResumption(mediaSession, controller, true).await()
            val choice = when {
                request == null -> car.choice(single.mediaId)
                request.anything -> car.anything()
                else -> car.spokenChoice(request)
            }
            check(account == browseSession()) { "account changed while loading queue" }
            check(routeGuard.permits(epoch)) { "Output changed while loading queue" }
            if (choice == null) {
                say(mediaSession, controller, if (request == null || request.anything) t("No se pudo reproducir", "Could not play it")
                    else t("No se ha encontrado «${request.words}»", "Could not find “${request.words}”"))
                error("nothing to play")
            }
            start(mediaSession, choice)
        }
    }

    private fun start(session: MediaSession, choice: CarChoice): MediaSession.MediaItemsWithStartPosition {
        if (choice.shuffle && !session.player.shuffleModeEnabled) session.player.shuffleModeEnabled = true
        val list = choice.list
        val kind = list?.let { recentKind(it.type) }
        if (kind != null) scope.launch { runCatching { musicApi.rememberPlaylist(prefs.cachedUserId, PlaylistContext(kind, list.id)) } }
        val items: List<Song> = choice.songs
        return MediaSession.MediaItemsWithStartPosition(ImmutableList.copyOf(items.map { playableItem(it, repository, gson) }),
            choice.index, C.TIME_UNSET)
    }

    /** The parts of what was said, when the Assistant told them apart. */
    private fun voiceRequest(query: String, extras: Bundle?): VoiceRequest {
        fun text(key: String) = extras?.getString(key)
        return VoiceRequest(query, when (text(MediaStore.EXTRA_MEDIA_FOCUS)) {
            MediaStore.Audio.Artists.ENTRY_CONTENT_TYPE -> VoiceRequest.Focus.ARTIST
            MediaStore.Audio.Albums.ENTRY_CONTENT_TYPE -> VoiceRequest.Focus.ALBUM
            @Suppress("DEPRECATION") MediaStore.Audio.Playlists.ENTRY_CONTENT_TYPE -> VoiceRequest.Focus.PLAYLIST
            MediaStore.Audio.Genres.ENTRY_CONTENT_TYPE -> VoiceRequest.Focus.GENRE
            "vnd.android.cursor.item/audio" -> VoiceRequest.Focus.SONG
            else -> VoiceRequest.Focus.ANY
        }, title = text(MediaStore.EXTRA_MEDIA_TITLE), artist = text(MediaStore.EXTRA_MEDIA_ARTIST),
            album = text(MediaStore.EXTRA_MEDIA_ALBUM), playlist = text("android.intent.extra.playlist"))
    }
}
