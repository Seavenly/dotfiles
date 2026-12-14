package android.webkit

import android.app.Activity
import android.graphics.Canvas

fun interface ValueCallback<T> {
    fun onReceiveValue(value: T)
}

open class WebView(@Suppress("UNUSED_PARAMETER") activity: Activity) {
    var url: String? = null
    val title: String? = null
    var visibility: Int = 0
    var reloads = 0
    var lastScript: String? = null
    private var scriptCallback: ValueCallback<String>? = null
    var scrollX = 0
    var scrollY = 0
    var width = 0
    var height = 0
    var layoutParams: android.view.ViewGroup.LayoutParams? = null
    fun scrollTo(x: Int, y: Int) { scrollX = x; scrollY = y }
    fun onPause() {}
    fun onResume() {}
    fun canGoBack() = false
    var focused = false
    fun hasFocus() = focused
    fun reload() { reloads++ }
    fun stopLoading() {}
    fun findAllAsync(@Suppress("UNUSED_PARAMETER") query: String) {}
    fun findNext(@Suppress("UNUSED_PARAMETER") forwards: Boolean) {}
    fun clearMatches() {}
    fun draw(@Suppress("UNUSED_PARAMETER") canvas: Canvas) {}
    fun loadUrl(address: String) { url = address; reloads++ }
    fun evaluateJavascript(script: String, callback: ValueCallback<String>?) {
        lastScript = script
        scriptCallback = callback
    }
    fun completeScript(value: String) {
        val callback = scriptCallback
        scriptCallback = null
        callback?.onReceiveValue(value)
    }
}
