package com.requiem.app.data

import android.content.Intent
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.security.MessageDigest
import kotlin.concurrent.thread
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/** The file of a newer version over HTTP, and what Android does with it. The server is on the device. */
@RunWith(AndroidJUnit4::class)
class AppUpdateTest {
    private class Sent(val size: Long, val announced: Long = size, val open: () -> InputStream)

    private val files = mutableMapOf<String, Sent>()
    private val socket = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val context = instrumentation.targetContext
    private val target = File(context.cacheDir, "update-test.apk")

    init {
        thread(isDaemon = true) {
            while (true) {
                val one = runCatching { socket.accept() }.getOrNull() ?: break
                runCatching {
                    one.use {
                        val lines = it.getInputStream().bufferedReader().let { r -> generateSequence { r.readLine()?.takeIf(String::isNotEmpty) }.toList() }
                        val file = files[lines.first().split(' ')[1].drop(1)]
                        val out = it.getOutputStream()
                        out.write("HTTP/1.1 ${if (file == null) "404 No" else "200 OK"}\r\nContent-Length: ${file?.announced ?: 0}\r\nConnection: close\r\n\r\n".toByteArray())
                        file?.open()?.use { input -> input.copyTo(out) }
                        out.flush()
                    }
                }
            }
        }
    }

    @After fun close() {
        socket.close()
        target.delete()
    }

    private val update = AppUpdate(context, "http://127.0.0.1:${socket.localPort}")
    private fun sum(input: InputStream) = MessageDigest.getInstance("SHA-256").also { d -> input.use { i -> val b = ByteArray(65536); while (true) { val n = i.read(b); if (n < 0) break; d.update(b, 0, n) } } }
        .digest().joinToString("") { "%02x".format(it) }
    private fun text(value: String) = Sent(value.length.toLong()) { value.byteInputStream() }
    private fun publish(version: String, content: ByteArray, checksum: String = sum(content.inputStream()), announced: Int = content.size) {
        files["v$version/Requiem-$version.apk"] = Sent(content.size.toLong(), announced.toLong()) { content.inputStream() }
        files["v$version/Requiem-$version.apk.sha256"] = text("$checksum  Requiem-$version.apk\n")
    }

    @Test fun theFileArrivesWholeAndSaysHowFarItIs() = runBlocking {
        val content = ByteArray(300_000) { (it % 251).toByte() }
        publish("1.0.0-rc.9", content)
        val told = mutableListOf<Double>()
        update.download("1.0.0-rc.9", target) { told += it }
        assertArrayEquals(content, target.readBytes())
        assertTrue("$told", told.size > 2 && told == told.sorted() && told.last() <= 1.0)
    }

    private inline fun <reified E : Exception> refuses(version: String): E {
        try { runBlocking { update.download(version, target) {} } } catch (e: Exception) { return e as E }
        fail("it took $version"); error("")
    }

    @Test fun anotherFileAnUnpublishedVersionAndACutAreRefused() {
        publish("1.0.1", ByteArray(5000), checksum = "0".repeat(64))
        refuses<AppUpdate.Failed>("1.0.1")
        refuses<AppUpdate.Failed>("1.0.2")
        publish("1.0.3", ByteArray(5000), announced = 9000)
        refuses<IOException>("1.0.3")
        publish("1.0.4", ByteArray(5000), checksum = "not a checksum")
        refuses<IOException>("1.0.4")
    }

    @Test fun onlyAVersionIsAskedFor() {
        for (odd in listOf("", "latest", "1.0", "../1.0.0", "1.0.0/../../x", "1.0.0-beta", "v1.0.0")) {
            val error = runCatching { runBlocking { update.install(odd) { _, _ -> } } }.exceptionOrNull()
            assertTrue("$odd: $error", error is AppUpdate.Failed)
        }
    }

    @Test fun androidRefusesWhatIsNotThisApp() {
        publish("1.0.5", ByteArray(5000) { 7 })
        val error = runCatching { runBlocking { update.install("1.0.5") { _, _ -> } } }.exceptionOrNull()
        assertTrue("$error", error is AppUpdate.Failed)
        assertFalse(File(context.cacheDir, "update").exists())
        assertEquals(emptyList<Any>(), context.packageManager.packageInstaller.mySessions)
    }

    /** With `-e published 1.0.0-rc.3`: that file from GitHub arrives whole, and is not this debug build. */
    @Test fun aPublishedVersionArrives() {
        val version = InstrumentationRegistry.getArguments().getString("published")
        assumeTrue(version != null)
        val told = mutableListOf<Pair<String, Double>>()
        val error = runCatching { runBlocking { AppUpdate(context).install(version!!) { phase, fraction -> told += phase to fraction } } }.exceptionOrNull()
        assertTrue("$error", error is AppUpdate.Failed)
        assertEquals("$error", "installing" to 1.0, told.last())
        assertTrue("$told", told.count { it.first == "downloading" } > 20)
    }

    /** With `-e apk PATH`, a real newer build: when it works, Android replaces the app and this process ends. */
    @Test fun aNewerBuildReplacesThisOne() {
        val apk = InstrumentationRegistry.getArguments().getString("apk")?.let(::File)
        assumeTrue(apk != null)
        files["v9.9.9/Requiem-9.9.9.apk"] = Sent(apk!!.length()) { apk.inputStream() }
        files["v9.9.9/Requiem-9.9.9.apk.sha256"] = text(sum(apk.inputStream()))
        val screen = instrumentation.startActivitySync(Intent(context, com.requiem.app.web.MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        val error = runCatching { runBlocking { AppUpdate(screen, "http://127.0.0.1:${socket.localPort}").install("9.9.9") { _, _ -> } } }.exceptionOrNull()
        fail("still here: $error")
    }
}
