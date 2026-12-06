package com.requiem.app.data.api

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class ApiCompatTest {
    private fun answer(api: Int, minClient: Int) = """{"api":$api,"min_client_api":$minClient}"""

    @Test
    fun `the same contract works together`() {
        assertNull(ApiCompat.verdict(200, answer(ApiCompat.CLIENT_API, ApiCompat.CLIENT_API)))
    }

    @Test
    fun `an older server asks to update the server`() {
        assertEquals(ApiCompat.Update.SERVER, ApiCompat.verdict(200, answer(ApiCompat.MIN_SERVER_API - 1, 0)))
        assertEquals(ApiCompat.Update.SERVER, ApiCompat.verdict(404, "Not Found"))
    }

    @Test
    fun `a newer server that no longer serves this app asks to update the app`() {
        assertEquals(ApiCompat.Update.APP, ApiCompat.verdict(200, answer(ApiCompat.CLIENT_API + 1, ApiCompat.CLIENT_API + 1)))
    }

    @Test
    fun `a newer server that still serves this app works together`() {
        assertNull(ApiCompat.verdict(200, answer(ApiCompat.CLIENT_API + 1, ApiCompat.CLIENT_API)))
    }

    @Test
    fun `an answer that is not a version is a server problem`() {
        assertThrows(Exception::class.java) { ApiCompat.verdict(500, "") }
        assertThrows(Exception::class.java) { ApiCompat.verdict(200, "<html>") }
    }

    @Test
    fun `each update says which part to update`() {
        assert(ApiCompat.message(ApiCompat.Update.APP).contains("Actualiza la app"))
        assert(ApiCompat.message(ApiCompat.Update.SERVER).contains("Actualiza el servidor"))
    }
}
