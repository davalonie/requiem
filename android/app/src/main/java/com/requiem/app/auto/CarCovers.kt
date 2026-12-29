package com.requiem.app.auto

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.graphics.Bitmap
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.util.Base64
import androidx.core.graphics.drawable.toBitmap
import coil.annotation.ExperimentalCoilApi
import coil.request.ImageRequest
import coil.request.SuccessResult
import com.requiem.app.data.repository.AuthSnapshot
import com.requiem.app.data.repository.PreferencesRepository
import dagger.hilt.EntryPoint
import dagger.hilt.InstallIn
import dagger.hilt.android.EntryPointAccessors
import dagger.hilt.components.SingletonComponent
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import java.io.ByteArrayOutputStream
import java.io.FileNotFoundException
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.ConcurrentHashMap
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Covers for the car. Android Auto reads them from another process, which has neither the account's session nor
 * permission to use the network of ours, and only takes `content://` addresses. Each one is asked for when its row is
 * seen, so a list opens at once however long it is.
 *
 * Every address is signed with a key of this installation, for the account in use: another app can read the covers it
 * was given, and cannot make this one fetch anything else.
 */
object CarCovers {
    /** Also what the car draws large while a song plays. One size, so each cover is downloaded once. */
    const val SIZE = 600

    /** The address of [cover], a library id or a whole URL; null without one. */
    fun uri(context: Context, cover: String?, account: AuthSnapshot): Uri? {
        if (cover.isNullOrBlank() || account.sessionId.isBlank()) return null
        val mine = signed.takeIf { it.account == account } ?: Signed(account).also { signed = it }
        return mine.uris.getOrPut(cover) { make(context, cover, mine.namespace) }
    }

    /** The addresses already made: a queue of thousands of songs is described again each time it changes. */
    private class Signed(val account: AuthSnapshot) {
        val namespace = account.namespace
        val uris = ConcurrentHashMap<String, Uri>()
    }
    @Volatile private var signed = Signed(AuthSnapshot())

    private fun make(context: Context, cover: String, namespace: String): Uri =
        Uri.Builder().scheme("content").authority(authority(context))
            .appendPath(sign(key(context), namespace, cover)).appendQueryParameter("cover", cover).build()

    /** What an address of [uri] stands for; null when it is not one of this account's. */
    fun original(context: Context, uri: Uri, account: AuthSnapshot): String? {
        if (uri.authority != authority(context) || account.sessionId.isBlank()) return null
        val cover = uri.getQueryParameter("cover") ?: return null
        val given = uri.pathSegments.singleOrNull() ?: return null
        val right = sign(key(context), account.namespace, cover)
        return cover.takeIf { MessageDigest.isEqual(given.toByteArray(), right.toByteArray()) }
    }

    private fun authority(context: Context) = "${context.packageName}.covers"

    internal fun sign(key: ByteArray, account: String, cover: String): String =
        Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(key, "HmacSHA256")) }
            .doFinal("$account\n$cover".toByteArray()).joinToString("") { "%02x".format(it) }

    @Volatile private var kept: ByteArray? = null

    @Synchronized private fun key(context: Context): ByteArray = kept ?: run {
        val prefs = context.getSharedPreferences("car_covers", Context.MODE_PRIVATE)
        val saved = prefs.getString("key", null)?.let { Base64.decode(it, Base64.NO_WRAP) }
        (saved ?: ByteArray(32).also {
            SecureRandom().nextBytes(it)
            prefs.edit().putString("key", Base64.encodeToString(it, Base64.NO_WRAP)).apply()
        }).also { kept = it }
    }
}

class CarCoverProvider : ContentProvider() {
    @EntryPoint
    @InstallIn(SingletonComponent::class)
    interface Needs { fun prefs(): PreferencesRepository }

    override fun onCreate() = true
    override fun getType(uri: Uri): String = "image/*"

    @OptIn(ExperimentalCoilApi::class)
    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw FileNotFoundException("read only")
        val context = requireNotNull(context).applicationContext
        val account = EntryPointAccessors.fromApplication(context, Needs::class.java).prefs().cachedAuth
        val cover = CarCovers.original(context, uri, account) ?: throw FileNotFoundException("no such cover")
        val url = account.coverArtUrl(cover, CarCovers.SIZE)
        val loader = coil.Coil.imageLoader(context)
        fun kept(): ParcelFileDescriptor? = runCatching {
            loader.diskCache?.openSnapshot(url)?.use {
                ParcelFileDescriptor.open(it.data.toFile(), ParcelFileDescriptor.MODE_READ_ONLY)
            }
        }.getOrNull()
        kept()?.let { return it }
        val image = runBlocking {
            withTimeoutOrNull(WAIT_MS) {
                loader.execute(ImageRequest.Builder(context).data(url).allowHardware(false).build())
            }
        } as? SuccessResult ?: throw FileNotFoundException("the cover did not arrive")
        kept()?.let { return it }
        // Not kept on the phone (a source that does not allow it, or no room).
        val bytes = ByteArrayOutputStream().also { image.drawable.toBitmap().compress(Bitmap.CompressFormat.JPEG, 85, it) }.toByteArray()
        return openPipeHelper(uri, "image/jpeg", null, bytes) { output, _, _, _, data ->
            runCatching { ParcelFileDescriptor.AutoCloseOutputStream(output).use { it.write(data) } }
        }
    }

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, order: String?): Cursor? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, args: Array<out String>?): Int = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?): Int = 0

    private companion object { const val WAIT_MS = 10_000L }
}
