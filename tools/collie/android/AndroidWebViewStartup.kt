package dev.collie.prototype

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewOutcomeReceiver
import androidx.webkit.WebViewStartUpConfig
import androidx.webkit.WebViewStartUpResult
import androidx.webkit.WebViewStartupException
import java.util.concurrent.Executor
import kotlin.concurrent.thread

internal fun androidWebViewStartup(context: Context): WebViewStartup {
    val app = context.applicationContext
    val main = Handler(Looper.getMainLooper())
    return WebViewStartup { finished ->
        fun startSafely(task: () -> Unit) {
            try {
                task()
            } catch (_: RuntimeException) {
                main.post { finished(false) }
            } catch (_: LinkageError) {
                main.post { finished(false) }
            }
        }
        val background = Executor { task ->
            thread(isDaemon = true, name = "collie-webview-startup") { startSafely(task::run) }
        }
        startSafely {
            WebViewCompat.startUpWebView(
                app,
                WebViewStartUpConfig.Builder(background).build(),
                object : WebViewOutcomeReceiver<WebViewStartUpResult, WebViewStartupException> {
                    override fun onResult(result: WebViewStartUpResult) = finished(true)
                    override fun onError(error: WebViewStartupException) = finished(false)
                },
            )
        }
    }
}
