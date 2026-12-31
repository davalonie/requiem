package com.requiem.app.web

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.view.View
import android.view.ViewGroup
import android.webkit.JavascriptInterface
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.SystemBarStyle
import androidx.activity.addCallback
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import app.tauri.plugin.JSObject
import coil.fetch.SourceResult
import coil.imageLoader
import coil.request.Options
import com.google.gson.Gson
import com.requiem.app.BuildConfig
import com.requiem.app.R
import com.requiem.app.data.repository.AuthSnapshot
import com.requiem.app.data.repository.PreferencesRepository
import com.requiem.app.offline.OfflineManager
import com.requiem.app.playback.CoverSizes
import com.requiem.app.playback.MusicPlayer
import dagger.hilt.android.AndroidEntryPoint
import io.github.davalonie.requiem.TauriActivity
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import okhttp3.OkHttpClient
import java.io.FilterInputStream
import javax.inject.Inject

/**
 * The only screen: Requiem's interface, which Tauri carries inside the app (src-tauri). The page is the sign-in one or
 * an account's library, and loads again when that changes. Music, downloads and the car are not here: they are in the
 * services, and go on without this screen.
 */
@AndroidEntryPoint
class MainActivity : TauriActivity() {
    @Inject lateinit var listenOutbox: com.requiem.app.homelab.ListenOutbox
    @Inject lateinit var downloadTracker: com.requiem.app.data.repository.DownloadTracker
    @Inject lateinit var warmer: com.requiem.app.playback.ConnectionWarmer
    @Inject lateinit var notices: com.requiem.app.playback.PlaybackNotices
    @Inject lateinit var prefs: PreferencesRepository
    @Inject lateinit var player: MusicPlayer
    @Inject lateinit var library: com.requiem.app.data.repository.LibraryRepository
    @Inject lateinit var streamCache: com.requiem.app.playback.StreamCache
    @Inject lateinit var musicApi: com.requiem.app.homelab.MusicApi
    @Inject lateinit var autoConnections: com.requiem.app.auto.AutoConnectionLog
    @Inject lateinit var offline: OfflineManager
    @Inject lateinit var lists: com.requiem.app.data.lists.PhoneLists
    @Inject lateinit var http: OkHttpClient
    @Inject lateinit var gson: Gson
    @Inject lateinit var network: com.requiem.app.playback.NetworkMonitor
    @Inject lateinit var api: com.requiem.app.data.api.RequiemApi

    val login = SignInCommands(this)
    val music = MusicCommands(this)
    val files = FileCommands(this)

    // ── Whose page is open ────────────────────────────────────────────────────

    /** The account of the open page; empty on the sign-in one, null before there is a page. */
    @Volatile private var pageAccount: String? = null
    val account: String get() = pageAccount.orEmpty()

    /** The session, if it is still the one of the open page: an order of a page left behind is refused. */
    fun auth(): AuthSnapshot = prefs.cachedAuth.also {
        check(it.namespace == account && it.sessionId.isNotBlank())
    }

    private fun accountOf(auth: AuthSnapshot) = if (auth.sessionId.isBlank()) "" else auth.namespace

    /** What the page has to know before its first line, so it asks for it without waiting. */
    private inner class Page {
        /** Whether somebody is signed in, and whether what the page keeps by itself was another account's. */
        @JavascriptInterface fun state(): String {
            val now = accountOf(runBlocking { prefs.authState.first() })
            pageAccount = now
            val kept = getSharedPreferences("page", Context.MODE_PRIVATE)
            val other = now.isNotEmpty() && kept.getString("account", "") != now
            if (other) kept.edit().putString("account", now).apply()
            runOnUiThread(::followPage)
            return JSObject().put("signedIn", now.isNotEmpty()).put("forget", other).toString()
        }
    }

    private var telling: Job? = null
    private fun followPage() {
        telling?.cancel()
        telling = if (account.isEmpty()) null else lifecycleScope.launch { music.tellPage(this) }
        web?.let(ViewCompat::requestApplyInsets)
    }

    /** An event for the open page: `requiem-NAME`, with its detail. */
    fun tell(name: String, detail: JSObject = JSObject()) {
        web?.evaluateJavascript("window.dispatchEvent(new CustomEvent('requiem-$name',{detail:$detail}))", null)
    }

    // ── What Android asks the person ──────────────────────────────────────────

    private var requestingNotifications = false
    private val notifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        requestingNotifications = false
    }

    fun showDownloadNotifications() {
        if (android.os.Build.VERSION.SDK_INT >= 33 && !requestingNotifications &&
            checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            requestingNotifications = true
            notifications.launch(android.Manifest.permission.POST_NOTIFICATIONS)
        }
    }

    private var picking: CompletableDeferred<Uri?>? = null
    private val documents = registerForActivityResult(ActivityResultContracts.OpenDocument()) { picking?.complete(it) }

    /** The file the person chooses, or null if they choose none. One picker at a time. */
    suspend fun pickFile(types: Array<String>): Uri? {
        check(picking == null) { "a picker is already open" }
        val answer = CompletableDeferred<Uri?>().also { picking = it }
        try {
            documents.launch(types)
            return answer.await()
        } finally {
            picking = null
        }
    }

    // ── The page ──────────────────────────────────────────────────────────────

    private var web: WebView? = null

    // Chromium reads these encoded bytes directly. Coil owns freshness, disk keys and network scheduling.
    private fun coverResponse(url: String): WebResourceResponse {
        val loader = imageLoader
        val options = Options(applicationContext, diskCacheKey = url)
        val fetcher = requireNotNull(loader.components.newFetcher(Uri.parse(url), options, loader)).first
        val result = runBlocking { fetcher.fetch() } as SourceResult
        try {
            auth()
            val type = result.mimeType
            require(type in setOf("image/png", "image/jpeg", "image/webp", "image/gif", "image/avif"))
            val stream = object : FilterInputStream(result.source.source().inputStream()) {
                override fun close() = result.source.close()
            }
            return WebResourceResponse(type, null, 200, "OK", mapOf("Cache-Control" to "no-store"), stream)
        } catch (e: Exception) {
            result.source.close()
            throw e
        }
    }

    private val fonts = mapOf(
        "/android-font/inter_regular.ttf" to R.font.inter_regular,
        "/android-font/inter_medium.ttf" to R.font.inter_medium,
        "/android-font/inter_semibold.ttf" to R.font.inter_semibold,
        "/android-font/inter_bold.ttf" to R.font.inter_bold,
    )

    /** What the page asks for that is not inside it: the app's fonts, and covers through the app's own store. */
    private fun fromThePhone(request: WebResourceRequest): WebResourceResponse? {
        val uri = request.url
        val path = uri.path.orEmpty()
        if (request.method != "GET" || request.isForMainFrame) return null
        val local = uri.host == PAGE_HOST && uri.scheme == "https"
        if (local) fonts[path]?.let { return WebResourceResponse("font/ttf", null, resources.openRawResource(it)) }
        val libraryArt = local && path == "/api/library/getCoverArt"
        val releaseArt = local && path.matches(Regex("/api/home/releases/[a-f0-9-]{36}/cover"))
        val publicArt = !local && uri.scheme in setOf("http", "https") &&
            request.requestHeaders.entries.any { it.key.equals("Accept", true) && it.value.startsWith("image/") }
        if (!(libraryArt || releaseArt || publicArt)) return null
        return runCatching {
            val session = auth()
            val url = when {
                libraryArt -> {
                    val id = requireNotNull(uri.getQueryParameter("id"))
                    require(!id.startsWith("http://", true) && !id.startsWith("https://", true))
                    val size = uri.getQueryParameter("size")?.toIntOrNull() ?: 300
                    if (size == CoverSizes.PLAYER) CoverSizes.player({ session.coverArtUrl(id, it) }, imageLoader)
                    else session.coverArtUrl(id, size)
                }
                releaseArt -> "${session.serverUrl.trimEnd('/')}$path?account=${session.namespace}"
                else -> uri.toString()
            }
            coverResponse(url)
        }.getOrElse { WebResourceResponse("text/plain", "utf-8", 404, "Not Found", emptyMap(), null) }
    }

    /** Tauri's own client, with [fromThePhone] before it. */
    private inner class PageClient(private val tauri: WebViewClient) : WebViewClient() {
        override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? =
            fromThePhone(request) ?: tauri.shouldInterceptRequest(view, request)
        /** The page never becomes another one. A link out of it that the person touched opens in their browser. */
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            val uri = request.url
            if (uri.scheme == "https" && uri.host == PAGE_HOST) return tauri.shouldOverrideUrlLoading(view, request)
            if (request.hasGesture() && uri.scheme in setOf("http", "https"))
                runCatching { startActivity(Intent(Intent.ACTION_VIEW, uri).addCategory(Intent.CATEGORY_BROWSABLE)) }
            return true
        }
        override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) = tauri.onPageStarted(view, url, favicon)
        override fun onPageCommitVisible(view: WebView, url: String) {
            tauri.onPageCommitVisible(view, url)
            tellWidth(view, again = true)
        }
        override fun onPageFinished(view: WebView, url: String) {
            tauri.onPageFinished(view, url)
            tellWidth(view, again = true)
        }
        override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) =
            tauri.doUpdateVisitedHistory(view, url, isReload)
        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) =
            tauri.onReceivedError(view, request, error)
        override fun onFormResubmission(view: WebView, dontResend: Message, resend: Message) =
            tauri.onFormResubmission(view, dontResend, resend)

        /** Android took the page's memory, usually with the app in the background. Unanswered, it would close the whole
         *  app and the music with it. */
        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            if (view === web) recreate()
            return true
        }
    }

    override fun onWebViewCreate(webView: WebView) {
        web = webView
        webView.addJavascriptInterface(Page(), "RequiemPage")
        webView.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> tellWidth(webView, again = false) }
        followKeyboard(webView)
        makeRoomForBars(webView)
        // Tauri gives the page its own client before it leaves this turn of the main thread. (webView.post would wait
        // until the page is on the screen.)
        Handler(Looper.getMainLooper()).post { webView.webViewClient = PageClient(webView.webViewClient) }
        onBackPressedDispatcher.addCallback(this) {
            webView.evaluateJavascript("window.dispatchEvent(new Event('requiem-back', {cancelable:true}))") { bubble ->
                if (bubble != "false") {
                    isEnabled = false
                    onBackPressedDispatcher.onBackPressed()
                    isEnabled = true
                }
            }
        }
    }

    /**
     * The page is under the system bars and reads their size with env(safe-area-inset-*). A WebView before
     * [SAFE_AREA_WEBVIEW] answers 0, so there the page gets only the room between them. The sign-in page also
     * makes room for the keyboard, which covers the library's (followKeyboard).
     */
    private fun makeRoomForBars(web: WebView) {
        val knows = (WebView.getCurrentWebViewPackage()?.versionName?.substringBefore('.')?.toIntOrNull() ?: 0) >= SAFE_AREA_WEBVIEW
        val bars = WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
        ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { view, insets ->
            val around = insets.getInsets(bars)
            val keyboard = if (pageAccount == "") insets.getInsets(WindowInsetsCompat.Type.ime()).bottom else 0
            if (knows) {
                view.setPadding(0, 0, 0, keyboard)
                if (keyboard == 0) insets
                else WindowInsetsCompat.Builder(insets).setInsets(bars, Insets.of(around.left, around.top, around.right, 0)).build()
            } else {
                view.setPadding(around.left, around.top, around.right, maxOf(around.bottom, keyboard))
                WindowInsetsCompat.Builder(insets).setInsets(bars, Insets.NONE).build()
            }
        }
    }

    /**
     * The keyboard covers the bottom bar and the mini player, as in a native app (edge-to-edge, no
     * resize). The page gets how much of it the keyboard covers, in CSS px, as --ime, and only the
     * content makes room for it.
     */
    private var imeCss = -1
    private fun followKeyboard(web: WebView) {
        fun publish(insets: androidx.core.view.WindowInsetsCompat?) {
            val ime = insets?.getInsets(androidx.core.view.WindowInsetsCompat.Type.ime())?.bottom ?: 0
            val place = IntArray(2).also { web.getLocationOnScreen(it) }
            val keyboardTop = window.decorView.height - ime
            val covered = if (ime > 0) (place[1] + web.height - keyboardTop).coerceAtLeast(0) else 0
            val css = Math.round(covered / resources.displayMetrics.density)
            if (css == imeCss) return
            imeCss = css
            web.evaluateJavascript("(()=>{const r=document.documentElement;r.style.setProperty('--ime','${css}px');" +
                "r.classList.toggle('ime-open',$css>0)})()", null)
        }
        androidx.core.view.ViewCompat.setWindowInsetsAnimationCallback(web,
            object : androidx.core.view.WindowInsetsAnimationCompat.Callback(DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
                override fun onProgress(insets: androidx.core.view.WindowInsetsCompat,
                                        running: MutableList<androidx.core.view.WindowInsetsAnimationCompat>) =
                    insets.also { publish(androidx.core.view.ViewCompat.getRootWindowInsets(window.decorView)) }
                override fun onEnd(animation: androidx.core.view.WindowInsetsAnimationCompat) =
                    publish(androidx.core.view.ViewCompat.getRootWindowInsets(window.decorView))
            })
        // Without an animation (a hardware keyboard, a rotation) the layout still changes.
        window.decorView.viewTreeObserver.addOnGlobalLayoutListener {
            publish(androidx.core.view.ViewCompat.getRootWindowInsets(window.decorView))
        }
    }

    /**
     * Chromium rounds the WebView's width in CSS px up and lays the page out to that: 720 px at density
     * 1.625 is 443.08 CSS px, laid out as 444.31 (722 px), and the last 2 px fall off the screen. The page
     * gets the real width as --page-w and lays itself out to it (main.css), on every load and on every
     * change of size.
     */
    private var pageWidth = ""
    private fun tellWidth(web: WebView, again: Boolean) {
        if (web.width == 0) return
        val css = String.format(java.util.Locale.ROOT, "%.4f", web.width / resources.displayMetrics.density)
        if (css == pageWidth && !again) return
        pageWidth = css
        web.evaluateJavascript("document.documentElement.style.setProperty('--page-w','${css}px')", null)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(SystemBarStyle.dark(Color.TRANSPARENT), SystemBarStyle.dark(Color.TRANSPARENT))
        if (BuildConfig.DEBUG) WebView.setWebContentsDebuggingEnabled(true)
        super.onCreate(savedInstanceState)
        lifecycleScope.launch { repeatOnLifecycle(Lifecycle.State.STARTED) { warmer.keepWarm() } }
        lifecycleScope.launch {
            // Signed in, signed out or another account: the page starts again, with nothing of the last one at hand.
            prefs.authState.collect {
                if (pageAccount != null && pageAccount != accountOf(it)) web?.run { clearCache(true); reload() }
            }
        }
    }

    override fun onDestroy() {
        val page = web
        web = null
        super.onDestroy()
        // Tauri lets go of the page but does not close it: it would go on asking for the state, with its memory.
        page?.run {
            (parent as? ViewGroup)?.removeView(this)
            destroy()
        }
    }

    private companion object {
        /** Where Tauri serves the interface from inside the app. */
        const val PAGE_HOST = "tauri.localhost"
        /** The first WebView that tells the page the size of the system bars. */
        const val SAFE_AREA_WEBVIEW = 140
    }
}
