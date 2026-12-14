package dev.collie.prototype

/** Keeps the latest renderer request while the WebView provider starts. Used on the main thread. */
internal class WebViewStartup(private val start: ((Boolean) -> Unit) -> Unit) {
    private var ready = false
    private var starting: Any? = null
    private var pending: ((Boolean) -> Unit)? = null
    val isWaiting: Boolean get() = pending != null

    fun request(load: (Boolean) -> Unit) {
        if (ready) {
            load(true)
            return
        }
        pending = load
        if (starting != null) return
        val attempt = Any()
        starting = attempt
        start { available ->
            if (starting !== attempt) return@start
            starting = null
            ready = available
            val latest = pending
            pending = null
            latest?.invoke(available)
        }
    }

    fun cancel() {
        pending = null
    }
}
