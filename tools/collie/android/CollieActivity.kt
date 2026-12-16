package dev.collie.prototype

import android.animation.ValueAnimator
import android.content.Intent
import android.graphics.Rect
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.BadParcelableException
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Parcelable
import android.view.KeyEvent
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import dev.rune.RuneActivity
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt

class CollieActivity : RuneActivity() {
    private var web: CollieWebView? = null
    private var activityStarted = false
    private lateinit var alerts: CollieAlerts
    private val updates by lazy { CollieUpdates(this) }
    private val scrollGesture = CollieScrollGesture(::onCollieScrollRelease, ::onCollieScrollSample)
    private var systemBackCallback: Any? = null

    override fun nativeLibraryName(): String = "collie"

    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary(nativeLibraryName())
        alerts = CollieAlerts(this, ::onCollieAlertEvent)
        setPrivateDirectory(collieDirectory(this).absolutePath)
        setReducedMotion(!ValueAnimator.areAnimatorsEnabled())
        super.onCreate(savedInstanceState)
        runeView.setOnTouchListener { _, event ->
            scrollGesture.observe(event)
            false
        }
        if (Build.VERSION.SDK_INT >= 33) {
            // Register after Rune's default callback so Back reaches its synchronous
            // dispatch with Collie’s navigation context set.
            val callback = OnBackInvokedCallback { dispatchSystemBack() }
            systemBackCallback = callback
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback,
            )
        }
        alerts.activate(intent)
    }

    fun dispatchCollieAlerts(raw: String) {
        if (CollieNotificationDelivery.enqueue(applicationContext, raw)) return
        runOnUiThread { if (!isDestroyed) alerts.dispatch(raw) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        alerts.activate(intent)
    }

    override fun dispatchViewIntent(intent: Intent?): Boolean {
        if (intent == null || intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) {
            return super.dispatchViewIntent(intent)
        }
        val uri = when (intent.action) {
            Intent.ACTION_VIEW -> {
                val data = intent.data
                if (data?.scheme != "content" || !isHtmlView(intent)) {
                    return super.dispatchViewIntent(intent)
                }
                data
            }
            Intent.ACTION_SEND -> if (intent.type == "text/html") sharedDocument(intent) else null
            else -> return super.dispatchViewIntent(intent)
        }
        return openHtmlDocument(uri)
    }

    private fun isHtmlView(intent: Intent): Boolean = try {
        intent.resolveType(contentResolver) == "text/html"
    } catch (_: SecurityException) {
        false
    }

    @Suppress("DEPRECATION")
    private fun sharedDocument(intent: Intent): Uri? = try {
        if (Build.VERSION.SDK_INT >= 33) {
            intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        } else {
            intent.getParcelableExtra<Parcelable>(Intent.EXTRA_STREAM) as? Uri
        }
    } catch (_: BadParcelableException) {
        null
    }

    private fun openHtmlDocument(uri: Uri?): Boolean {
        if (uri?.scheme != "content") return false
        onCollieWebEvent(JSONObject().put("event", "picked").put("data", uri.toString()).toString())
        return true
    }

    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private external fun networkAvailable()
    private external fun setMetered(metered: Boolean, known: Boolean)

    private fun watchNetwork() {
        if (networkCallback != null) return
        val manager = getSystemService(ConnectivityManager::class.java) ?: return
        try {
            // onStart already wakes offline workers. Ignore the initial report
            // of that same network, but accept a handoff or a return after loss.
            val callback = object : ConnectivityManager.NetworkCallback() {
                private var current = manager.activeNetwork

                override fun onAvailable(network: Network) {
                    if (networkCallback !== this || current == network) return
                    current = network
                    setMetered(true, false)
                    networkAvailable()
                }

                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                    if (networkCallback !== this || current != network) return
                    setMetered(!capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED), true)
                }

                override fun onLost(network: Network) {
                    if (networkCallback !== this || current != network) return
                    current = null
                    setMetered(true, false)
                }
            }
            manager.registerDefaultNetworkCallback(callback, Handler(mainLooper))
            networkCallback = callback
        } catch (_: RuntimeException) {
            // Android can deny callback registration. Timed retries still run.
        }
    }

    private fun stopWatchingNetwork() {
        val callback = networkCallback ?: return
        networkCallback = null
        runCatching { getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(callback) }
    }

    override fun onStart() {
        super.onStart()
        activityStarted = true
        setActivityVisible(true)
        watchNetwork()
        web?.setActivityStarted(true)
    }

    override fun onResume() {
        setReducedMotion(!ValueAnimator.areAnimatorsEnabled())
        super.onResume()
        alerts.resume()
    }

    override fun onPause() {
        scrollGesture.reset()
        alerts.pause()
        super.onPause()
    }

    private external fun onCollieScrollRelease(startX: Float, startY: Float,
        endX: Float, endY: Float, velocityY: Float)
    private external fun onCollieScrollSample(phase: Int, elapsedMs: Long, travelY: Float)

    fun setCollieScrollTracing(value: String) {
        scrollGesture.trace(value == "start")
    }

    // Sample on demand when Settings opens or the user taps Start or Refresh.
    fun collieElapsedSeconds(): Long = android.os.SystemClock.elapsedRealtime() / 1000L

    fun collieNetworkBytes(): Long {
        val uid = android.os.Process.myUid()
        val received = android.net.TrafficStats.getUidRxBytes(uid)
        val sent = android.net.TrafficStats.getUidTxBytes(uid)
        return if (received < 0 || sent < 0) -1L else received + sent
    }

    fun checkCollieUpdates(origin: String) {
        runOnUiThread { if (!isDestroyed && !isFinishing) updates.check(origin) }
    }

    override fun onStop() {
        activityStarted = false
        stopWatchingNetwork()
        setActivityVisible(false)
        web?.setActivityStarted(false)
        super.onStop()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == CollieAlerts.PERMISSION_REQUEST) alerts.status()
    }

    fun dispatchCollieWebCommand(raw: String) {
        runOnUiThread {
            if (isDestroyed) return@runOnUiThread
            val operation = JSONObject(raw).optString("op")
            if (operation == "chooseFile") {
                startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                    type = "text/html"
                    addCategory(Intent.CATEGORY_OPENABLE)
                }, HTML_FILE)
            } else {
                val surface = web ?: CollieWebView(
                    this, ::onCollieWebEvent, ::onCollieWebCover, { runeView.requestFocus() },
                    activityStarted, androidWebViewStartup(this),
                )
                    .also { web = it }
                surface.dispatch(raw)
            }
        }
    }

    @Deprecated("Uses the activity's existing document result dispatch")
    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == CollieUpdates.SAVE_APK) {
            updates.saveResult(if (resultCode == RESULT_OK) data?.data else null)
        } else if (requestCode == HTML_FILE && resultCode == RESULT_OK) {
            openHtmlDocument(data?.data)
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        return web?.key(event) == true || super.dispatchKeyEvent(event)
    }

    @Deprecated("Used by Android releases before predictive Back")
    override fun onBackPressed() = dispatchSystemBack()

    private fun dispatchSystemBack() {
        setSystemBackDispatching(true)
        val handled = try {
            runeView.handleBack()
        } finally {
            setSystemBackDispatching(false)
        }
        if (!handled) onUnhandledBack()
    }

    override fun onDestroy() {
        if (Build.VERSION.SDK_INT >= 33) {
            (systemBackCallback as? OnBackInvokedCallback)?.let {
                onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it)
            }
        }
        systemBackCallback = null
        alerts.close()
        stopWatchingNetwork()
        updates.destroy()
        detachCollieHost()
        web?.clear()
        web = null
        super.onDestroy()
    }

    fun dispatchDrawerGestureRegion(raw: String) = runOnUiThread {
        if (isDestroyed || Build.VERSION.SDK_INT < 29) return@runOnUiThread
        if (raw == "null") {
            runeView.systemGestureExclusionRects = emptyList()
            return@runOnUiThread
        }
        val bounds = JSONArray(raw)
        val density = resources.displayMetrics.density
        fun dim(index: Int) = bounds.getDouble(index).toFloat()
        fun px(dp: Float) = (dp * density).roundToInt()
        val left = px(dim(0)).coerceIn(0, runeView.width)
        val right = px(dim(0) + dim(2)).coerceIn(left, runeView.width)
        val top = px(dim(1)).coerceIn(0, runeView.height)
        val bottom = px(dim(1) + dim(3).coerceAtMost(160f)).coerceIn(top, runeView.height)
        val edge = px(dim(4)).coerceIn(0, (right - left) / 2)
        runeView.systemGestureExclusionRects = if (edge > 0 && bottom > top) {
            listOf(Rect(left, top, left + edge, bottom), Rect(right - edge, top, right, bottom))
        } else {
            emptyList()
        }
    }

    fun cryptCollieCredential(name: String, encrypt: Boolean, bytes: ByteArray): ByteArray =
        CollieCredentialCrypto.crypt(name, encrypt, bytes)

    private external fun setActivityVisible(visible: Boolean)
    private external fun setReducedMotion(reduced: Boolean)
    private external fun setSystemBackDispatching(active: Boolean)
    private external fun setPrivateDirectory(path: String)
    private external fun detachCollieHost()
    private external fun onCollieWebEvent(event: String)
    private external fun onCollieWebCover(width: Int, height: Int, rgba: ByteArray)
    private external fun onCollieAlertEvent(event: String)
    external fun prepareCollieAlertService(): Boolean
    external fun cancelCollieAlertServiceStart()

    companion object {
        private const val HTML_FILE = 34197
    }
}
