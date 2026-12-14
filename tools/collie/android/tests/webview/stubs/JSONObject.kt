package org.json

class JSONObject {
    private val entries = mutableMapOf<String, Any?>()
    fun put(key: String, value: Any?): JSONObject = apply { entries[key] = value }
    fun put(key: String, value: Long): JSONObject = put(key, value as Any)
    fun put(key: String, value: Int): JSONObject = put(key, value as Any)
    fun put(key: String, value: Boolean): JSONObject = put(key, value as Any)
    fun getDouble(key: String): Double = (entries.getValue(key) as Number).toDouble()
    fun optString(key: String): String = entries[key] as? String ?: ""
    fun optInt(key: String, fallback: Int): Int = entries[key] as? Int ?: fallback
    fun optJSONObject(key: String): JSONObject? = entries[key] as? JSONObject
    override fun toString(): String = entries.toString()

    companion object {
        @JvmField val NULL: Any = object {
            override fun toString(): String = "null"
        }
        @JvmStatic fun quote(value: String): String = "\"" + value.replace("\\", "\\\\").replace("\"", "\\\"") + "\""
    }
}

class JSONTokener(private val value: String) {
    fun nextValue(): Any? = when (value) {
        "true" -> true
        "false" -> false
        "null" -> JSONObject.NULL
        else -> error("Unexpected browser result in fixture: $value")
    }
}
