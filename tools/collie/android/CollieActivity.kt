package dev.collie.prototype

import android.content.Intent
import android.os.Bundle
import android.view.KeyEvent
import dev.rune.RuneActivity
import org.json.JSONObject

class CollieActivity : RuneActivity() {
    private var web: CollieWebView? = null
    private lateinit var alerts: CollieAlerts

    override fun nativeLibraryName(): String = "collie"

    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary(nativeLibraryName())
        alerts = CollieAlerts(this, ::onCollieAlertEvent)
        setPrivateDirectory(noBackupFilesDir.absolutePath)
        super.onCreate(savedInstanceState)
        alerts.activate(intent)
    }

    fun dispatchCollieAlerts(raw: String) = runOnUiThread {
        if (!isDestroyed) alerts.dispatch(raw)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        alerts.activate(intent)
    }

    override fun onResume() {
        super.onResume()
        alerts.foreground = true
        alerts.status()
    }

    override fun onPause() {
        alerts.foreground = false
        super.onPause()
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
        if (requestCode == HTML_FILE && resultCode == RESULT_OK) {
            data?.data?.let { uri ->
                onCollieWebEvent(JSONObject().put("event", "picked").put("data", uri.toString()).toString())
            }
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        return web?.key(event) == true || super.dispatchKeyEvent(event)
    }

    override fun onDestroy() {
        detachCollieHost()
        web?.clear()
        web = null
        super.onDestroy()
    }

    private external fun setPrivateDirectory(path: String)
    private external fun detachCollieHost()
    private external fun onCollieWebEvent(event: String)
    private external fun onCollieWebCover(width: Int, height: Int, rgba: ByteArray)
    private external fun onCollieAlertEvent(event: String)

    companion object {
        private const val HTML_FILE = 34197
    }
}
