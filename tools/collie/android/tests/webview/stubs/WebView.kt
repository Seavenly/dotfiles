package android.webkit

import android.app.Activity

open class WebView(@Suppress("UNUSED_PARAMETER") activity: Activity) {
    var url: String? = null
    val title: String? = null
    var visibility: Int = 0
    var reloads = 0
    fun onPause() {}
    fun onResume() {}
    fun canGoBack() = false
    var focused = false
    fun hasFocus() = focused
    fun reload() { reloads++ }
    fun loadUrl(address: String) { url = address; reloads++ }
}
