package com.requiem.app.web

import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import org.json.JSONArray
import org.json.JSONObject

/** One order of the page: what it carries, and its answer. A value of another type counts as missing. */
class Call(private val invoke: Invoke) {
    val data: JSObject = invoke.getArgs()

    fun getString(name: String, default: String? = null): String? = data.opt(name) as? String ?: default
    fun getBoolean(name: String, default: Boolean? = null): Boolean? = data.opt(name) as? Boolean ?: default
    fun getInt(name: String, default: Int? = null): Int? = data.opt(name) as? Int ?: default
    fun getDouble(name: String, default: Double? = null): Double? = (data.opt(name) as? Number)?.toDouble() ?: default
    fun getObject(name: String): JSONObject? = data.optJSONObject(name)
    fun getArray(name: String): JSONArray? = data.optJSONArray(name)

    fun resolve(answer: JSObject? = null) = if (answer == null) invoke.resolve() else invoke.resolve(answer)
    fun reject(message: String) = invoke.reject(message)
}
