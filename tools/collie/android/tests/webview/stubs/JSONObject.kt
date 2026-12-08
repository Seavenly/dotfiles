package org.json

class JSONObject {
    private val entries = mutableMapOf<String, Any?>()
    fun put(key: String, value: Any?): JSONObject = apply { entries[key] = value }
    fun put(key: String, value: Long): JSONObject = put(key, value as Any)
    fun put(key: String, value: Boolean): JSONObject = put(key, value as Any)
    override fun toString(): String = entries.toString()

    companion object {
        @JvmStatic fun quote(value: String): String = "\"" + value.replace("\\", "\\\\").replace("\"", "\\\"") + "\""
    }
}
