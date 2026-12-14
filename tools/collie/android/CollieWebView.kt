package dev.collie.prototype

import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Canvas
import android.net.Uri
import android.os.Handler
import android.view.ActionMode
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebMessage
import android.webkit.WebMessagePort
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import org.json.JSONObject
import org.json.JSONTokener
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.FilterInputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.roundToInt

/** Hosts the native surface behind Collie's shared Browser and Review controls. */
internal class CollieWebView(
    private val activity: Activity,
    private val emit: (String) -> Unit,
    private val emitCover: (Int, Int, ByteArray) -> Unit,
    private val focusRune: () -> Unit,
    initiallyStarted: Boolean,
    private val startup: WebViewStartup,
) {
    private var activityStarted = initiallyStarted
    private var web: WebView? = null
    private var anchor: Uri? = null
    private var localDocument: LocalDocument? = null
    @Volatile private var scope: Scope? = null
    private var generation = 0L
    private var shown = false
    private var covered = false
    private var capturedCover = false
    private var painted = false
    private var reviewKeys = false
    private var reviewPrefix = false
    private var paintToken = 0L
    private var layout = intArrayOf(0, 0, 0, 0)
    private var status = "empty"
    private var committedDocument: String? = null
    private val handler = Handler(activity.mainLooper)
    private var loadAddress: Uri? = null
    private var loadTimeout: Runnable? = null
    private var startupTimeout: Runnable? = null
    private var reportRetryPending = false
    private var reportRetried = false
    private val reportRetry = Runnable(::retryReportLoad)
    private var readingToRestore: Reading? = null
    private var restoringReading: Reading? = null
    private var sampledReading: Reading? = null
    private val announceReading = Runnable(::sampleReadingPoint)
    private var findText = ""
    private var menuSelection: String? = null
    private var focusSelection: String? = null
    private var selectionFocus = 0L
    private var reportScript = ""
    private var draftChannelScript = ""
    private var draftPort: WebMessagePort? = null
    private val revisions = ConcurrentHashMap<String, String>()

    private sealed interface LocalDocument {
        data class Picked(val uri: Uri) : LocalDocument
        data class Example(val html: String) : LocalDocument
    }

    private data class Reading(
        val address: String,
        val revision: String,
        val offset: Int,
        val width: Int,
        val point: JSONObject? = null,
    ) {
        fun payload(): JSONObject = JSONObject().put("offset", offset).put("width", width)
            .put("revision", revision).put("point", point)
    }

    private data class Scope(val origin: Uri, val report: String?) {
        val publishedReport: Boolean get() = report?.startsWith("/reports/") == true

        fun interactive(url: Uri): Boolean = publishedReport &&
            url.path?.endsWith(".interactive.html") == true

        fun allows(url: Uri): Boolean {
            val scheme = url.scheme ?: return false
            if (scheme != origin.scheme || url.host != origin.host ||
                url.effectivePort() != origin.effectivePort() || url.userInfo != null
            ) return false
            val prefix = report ?: return true
            val path = url.path ?: return false
            return path.startsWith(prefix) &&
                url.pathSegments.none { it == "." || it == ".." || it.contains('\\') }
        }
    }

    fun setActivityStarted(started: Boolean) {
        if (activityStarted == started) return
        activityStarted = started
        if (started) {
            web?.onResume()
            armStartupTimeout()
            if (reportRetryPending) retryReportLoad() else armLoadTimeout()
        } else {
            publishReadingPosition()
            handler.removeCallbacks(reportRetry)
            cancelStartupTimeout()
            cancelLoadTimeout()
            web?.onPause()
        }
    }

    fun dispatch(raw: String) {
        val command = JSONObject(raw)
        when (command.optString("op")) {
            "open" -> {
                if (command.has("source")) reportScript = command.getString("source")
                if (command.has("draftChannel")) draftChannelScript = command.getString("draftChannel")
                open(command.getString("url"), command.optBoolean("report"))
            }
            "openFile" -> openLocal(LocalDocument.Picked(Uri.parse(command.getString("url"))))
            "openExample" -> openLocal(LocalDocument.Example(command.getString("html")))
            "show" -> { shown = true; updateVisibility() }
            "hide" -> {
                shown = false
                clearFind()
                updateVisibility()
            }
            "clear" -> clear()
            "layout" -> place(command)
            "cover" -> cover(command.optBoolean("visible"), command.optBoolean("snapshot", true))
            "reviewKeys" -> {
                reviewKeys = command.optBoolean("active")
                reviewPrefix = command.optBoolean("prefix")
            }
            "reload" -> reload()
            "back" -> goBack()
            "focus" -> web?.requestFocus()
            "overview" -> anchor?.let(::loadPage)
            "visit" -> visit(command.getString("path"), command.optJSONObject("reading"))
            "restoreReading" -> restoreCurrentReading(command.optJSONObject("reading"))
            "find" -> find(command.optString("query"), command.optBoolean("backwards"))
            "cancelFind" -> clearFind()
            "script" -> reportCommand(command)
        }
    }

    private fun open(value: String, report: Boolean) {
        val url = Uri.parse(value)
        if (url.scheme !in setOf("http", "https") || url.host.isNullOrEmpty() || url.userInfo != null) {
            error("failed")
            return
        }
        val prefix = if (report) {
            REPORT_PATH.find(url.path.orEmpty())?.groupValues?.get(1)
                ?.takeIf { url.scheme == "http" && url.host == "127.0.0.1" && url.port > 0 }
                ?: run { error("failed"); return }
        } else null
        clear()
        shown = true
        anchor = url
        scope = Scope(url, prefix)
        loadPage(url)
    }

    private fun loadPage(address: Uri) {
        val current = scope ?: return
        if (!current.allows(address) || current.interactive(address)) return
        if (!showsDocument(address.toString())) loading(address)
        render { view -> view.loadUrl(address.toString()) }
    }

    private fun openLocal(document: LocalDocument) {
        clear()
        localDocument = document
        shown = true
        loading()
        val epoch = generation
        kotlin.concurrent.thread(isDaemon = true, name = "collie-html-file") {
            val html = when (document) {
                is LocalDocument.Picked -> readLocal(document.uri)
                is LocalDocument.Example -> document.html
            }
            activity.runOnUiThread {
                if (generation != epoch) return@runOnUiThread
                if (html == null) {
                    error("missing")
                    return@runOnUiThread
                }
                anchor = LOCAL_DOCUMENT
                scope = Scope(LOCAL_DOCUMENT, "/local-document")
                render { view ->
                    view.loadDataWithBaseURL(LOCAL_DOCUMENT.toString(), html, "text/html", "UTF-8", null)
                }
            }
        }
    }

    private fun render(load: (WebView) -> Unit) {
        startup.request { ready ->
            cancelStartupTimeout()
            if (!ready) {
                error("failed")
                return@request
            }
            val view = web ?: createWebView().also {
                // Authored scripts run only in an isolated report frame.
                it.settings.javaScriptEnabled = scope?.publishedReport == true
            }
            load(view)
            armLoadTimeout()
            updateVisibility()
        }
        armStartupTimeout()
    }

    private fun readLocal(uri: Uri): String? {
        return try {
            val source = when (uri.scheme) {
                "content" -> activity.contentResolver.openInputStream(uri)
                else -> null
            }
            source?.use { stream ->
                val output = ByteArrayOutputStream()
                val buffer = ByteArray(8192)
                while (true) {
                    val count = stream.read(buffer)
                    if (count < 0) break
                    if (count > MAX_LOCAL_HTML - output.size()) return@use null
                    output.write(buffer, 0, count)
                }
                output.toString(Charsets.UTF_8.name())
            }
        } catch (_: Exception) {
            null
        }
    }

    @SuppressLint("SetJavaScriptEnabled", "ClickableViewAccessibility")
    private fun createWebView(): WebView {
        val view = object : WebView(activity) {
            override fun startActionMode(callback: ActionMode.Callback, type: Int): ActionMode? {
                if (scope?.report?.startsWith("/reports/") != true) {
                    return super.startActionMode(callback, type)
                }
                val selection = object : ActionMode.Callback2() {
                    override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean {
                        if (!callback.onCreateActionMode(mode, menu)) return false
                        addCommentAction(menu)
                        return true
                    }

                    override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean {
                        val changed = callback.onPrepareActionMode(mode, menu)
                        addCommentAction(menu)
                        return changed
                    }

                    override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean {
                        if (item.itemId != COMMENT_SELECTION) return callback.onActionItemClicked(mode, item)
                        if (evaluate("capture") { captured ->
                            menuSelection = captured as? String
                            mode.finish()
                            if (menuSelection != null) event("shortcut", "comment")
                        }) return true
                        return false
                    }

                    override fun onDestroyActionMode(mode: ActionMode) = callback.onDestroyActionMode(mode)

                    override fun onGetContentRect(mode: ActionMode, view: View, outRect: android.graphics.Rect) {
                        if (callback is ActionMode.Callback2) {
                            callback.onGetContentRect(mode, view, outRect)
                        } else {
                            super.onGetContentRect(mode, view, outRect)
                        }
                    }
                }
                return super.startActionMode(selection, type)
            }
        }
        web = view
        view.settings.apply {
            javaScriptEnabled = false
            allowFileAccess = false
            allowContentAccess = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            domStorageEnabled = false
            javaScriptCanOpenWindowsAutomatically = false
            builtInZoomControls = true
            displayZoomControls = false
            cacheMode = WebSettings.LOAD_NO_CACHE
        }
        CookieManager.getInstance().setAcceptThirdPartyCookies(view, false)
        view.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                if (view !== web) return true
                val url = request.url
                val current = scope ?: return true
                if (!request.isForMainFrame) return !current.allows(url) || !current.interactive(url)
                if (current.interactive(url)) return true
                if (!current.allows(url)) {
                    if (current.report == null && status == "loading" && request.isRedirect) {
                        error("failed")
                    }
                    return true
                }
                if (request.hasGesture()) {
                    reviewFragment(view, url)?.let { fragment ->
                        // Consume the internal link even if an overlay took input before this callback.
                        openReviewLink(fragment)
                        return true
                    }
                }
                val address = url.toString()
                if (current.publishedReport && !showsDocument(address) &&
                    (status != "loading" || !matchesReportLoad(address))
                ) {
                    loading(url)
                }
                return false
            }

            override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
                // WebView can change only the fragment without consulting shouldOverrideUrlLoading.
                if (view !== web || isReload || !showsDocument(url)) return
                val fragment = reviewFragment(view, Uri.parse(url))
                if (fragment == null) {
                    restoreReading(view, url)
                    eventPage(url)
                    return
                }
                val hash = JSONObject.quote("#$fragment")
                view.evaluateJavascript(
                    "if (location.hash === $hash) history.replaceState(history.state, '', location.pathname + location.search)",
                    null,
                )
                openReviewLink(fragment)
            }

            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
                val current = scope
                if (current?.allows(request.url) != true || request.method != "GET" ||
                    (request.isForMainFrame && current.interactive(request.url))) {
                    return response(403, "Blocked")
                }
                return if (current.report?.startsWith("/reports/") == true) {
                    fetchReport(request, current.interactive(request.url))
                } else null
            }

            override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                if (view !== web || reportRetryPending || !matchesReportLoad(url)) return
                closeDraftPort()
                val address = Uri.parse(url)
                if (scope?.allows(address) != true) {
                    view.stopLoading()
                    error("failed")
                    return
                }
                generation++
                clearSelection()
                painted = false
                // A callback can omit the requested fragment on a new document.
                loading(address.takeUnless { scope?.publishedReport == true }, restart = false)
            }

            override fun onPageCommitVisible(view: WebView, url: String) {
                if (scope?.publishedReport == true) acceptPage(view, url, finished = false)
            }

            override fun onPageFinished(view: WebView, url: String) {
                acceptPage(view, url, finished = true)
            }

            override fun onReceivedError(view: WebView, request: WebResourceRequest, cause: WebResourceError) {
                if (view === web && request.isForMainFrame) {
                    val interrupted = when (cause.errorCode) {
                        ERROR_CONNECT, ERROR_HOST_LOOKUP, ERROR_IO, ERROR_TIMEOUT -> true
                        else -> false
                    }
                    failLoad(request.url, "failed", interrupted)
                }
            }

            override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, error: WebResourceResponse) {
                if (view === web && request.isForMainFrame) {
                    val message = when (error.statusCode) {
                        404, 410 -> "missing"
                        else -> "failed"
                    }
                    failLoad(request.url, message, error.statusCode == REPORT_CONNECTION_INTERRUPTED)
                }
            }

            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                if (view === web) {
                    resetRenderer()
                    error("failed")
                }
                return true
            }
        }
        view.setFindListener { active, matches, countingDone ->
            publishFindResult(view, active, matches, countingDone)
        }
        view.setOnScrollChangeListener { _, _, _, _, _ ->
            if (view === web && activityStarted && shown && status == "ready" && scope?.publishedReport == true) {
                handler.removeCallbacks(announceReading)
                handler.postDelayed(announceReading, READING_SETTLE_MS)
            }
        }
        view.addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> restoreAfterLayout(view) }
        view.onFocusChangeListener = View.OnFocusChangeListener { _, focused ->
            focusSelection = null
            val revision = ++selectionFocus
            if (!focused && shown && !covered) evaluate("capture") { value ->
                if (revision == selectionFocus) focusSelection = value as? String
            }
        }
        val content = activity.findViewById<FrameLayout>(android.R.id.content)
        content.addView(view, frame())
        if (!activityStarted) view.onPause()
        return view
    }

    private fun addCommentAction(menu: Menu) {
        if (menu.findItem(COMMENT_SELECTION) == null) {
            menu.add(0, COMMENT_SELECTION, 60, "Comment in Collie")
                .setShowAsAction(MenuItem.SHOW_AS_ACTION_IF_ROOM)
        }
    }

    private fun reviewFragment(view: WebView, url: Uri): String? {
        val currentScope = scope ?: return null
        val currentDocument = committedDocument ?: return null
        if (view !== web || !showsDocument(currentDocument) ||
            currentScope.report?.startsWith("/reports/") != true ||
            !currentScope.allows(Uri.parse(currentDocument)) || !currentScope.allows(url)
        ) return null
        return url.encodedFragment?.takeIf { fragment ->
            (fragment.startsWith("collie-review?") || fragment.startsWith("rune-review?")) &&
                fragment.toByteArray(Charsets.UTF_8).size <= 4096
        }
    }

    private fun fetchReport(request: WebResourceRequest, interactive: Boolean): WebResourceResponse {
        val address = request.url.toString()
        val connection = (URL(address).openConnection(java.net.Proxy.NO_PROXY) as HttpURLConnection)
        connection.instanceFollowRedirects = false
        connection.connectTimeout = 5000
        connection.readTimeout = 15000
        try {
            val code = connection.responseCode
            if (code != 200) {
                connection.disconnect()
                val statusCode = when (code) {
                    404, 410 -> code
                    502, 503, 504 -> REPORT_CONNECTION_INTERRUPTED
                    else -> 502
                }
                return response(statusCode, "Report unavailable")
            }
            val type = connection.contentType.orEmpty().substringBefore(';').trim().lowercase()
            if (type.isBlank() || ((request.isForMainFrame || interactive) && type != "text/html")) {
                connection.disconnect()
                return response(502, "Report unavailable")
            }
            val input = object : FilterInputStream(connection.inputStream) {
                override fun close() {
                    try { super.close() } finally { connection.disconnect() }
                }
            }
            if (request.isForMainFrame) {
                val page = address.substringBefore('#')
                val revision = connection.getHeaderField("ETag")
                if (revision == null) revisions.remove(page) else revisions[page] = revision
            }
            // Apply the sandbox even when talking to a host with older report policies.
            val framePolicy = if (interactive) {
                "; sandbox allow-scripts; script-src 'unsafe-inline'; frame-src 'none'"
            } else {
                "; frame-src 'self'"
            }
            val headers = mapOf(
                "Content-Security-Policy" to REPORT_CONTENT_POLICY + framePolicy,
                "Referrer-Policy" to "no-referrer",
                "X-Content-Type-Options" to "nosniff",
                "Cache-Control" to "no-store",
            )
            return WebResourceResponse(type, "UTF-8", 200, "OK", headers, input)
        } catch (_: IOException) {
            connection.disconnect()
            return response(REPORT_CONNECTION_INTERRUPTED, "Report connection interrupted")
        } catch (_: Exception) {
            connection.disconnect()
            return response(502, "Report unavailable")
        }
    }

    private fun response(status: Int, reason: String) =
        WebResourceResponse("text/plain", "UTF-8", status, reason, emptyMap(), ByteArrayInputStream(ByteArray(0)))

    private fun reportCommand(command: JSONObject) {
        if (command.has("source")) reportScript = command.getString("source")
        val action = command.getString("action")
        if (action == "capture") {
            captureSelection()
            return
        }
        val callback: (Any?) -> Unit = when (action) {
            "outline" -> { value -> event("outline", value ?: JSONObject.NULL) }
            "mark" -> { value -> if (value == true && painted) openDraftPort() }
            else -> { _ -> }
        }
        val args = command.optJSONObject("args") ?: JSONObject()
        if (action == "mark") {
            args.put("paint", ++paintToken)
            painted = (args.optJSONArray("marks")?.length() ?: 0) > 0
        }
        if (!evaluate(action, args, callback)) {
            callback(null)
        }
    }

    private fun captureSelection() {
        val selectedInMenu = menuSelection
        if (selectedInMenu != null) {
            // Finishing Android's selection mode can remove the live range before Rust requests it.
            clearSelection()
            event("selection", selectedInMenu)
            return
        }
        val revision = selectionFocus
        val receive: (Any?) -> Unit = { value ->
            // evaluateJavascript reports an empty range as JSONObject.NULL.
            val selected = value as? String ?: focusSelection.takeIf { revision == selectionFocus }
            if (revision == selectionFocus) {
                focusSelection = null
                selectionFocus++
            }
            event("selection", selected ?: JSONObject.NULL)
        }
        if (!evaluate("capture", receive = receive)) receive(null)
    }

    private fun clearSelection() {
        menuSelection = null
        focusSelection = null
        selectionFocus++
    }

    private fun evaluate(action: String, args: JSONObject = JSONObject(), receive: (Any?) -> Unit): Boolean {
        val page = web ?: return false
        val address = page.url ?: return false
        val target = scope ?: return false
        if (target.report?.startsWith("/reports/") != true || status != "ready" ||
            !target.allows(Uri.parse(address)) || reportScript.isEmpty()
        ) return false
        val epoch = generation
        val options = args.put("action", action).put("address", address)
        val draftChannel = if (action == "mark") draftChannelScript else ""
        val script = """
            (function(args) {
                const {action, address, direction, heading, marks, paint, span, quote, readingPoint, x, y} = args;
                $draftChannel
                $reportScript
            })($options);
        """.trimIndent()
        page.evaluateJavascript(script) { result ->
            if (page === web && generation == epoch && page.url == address) {
                receive(runCatching { JSONTokener(result).nextValue() }.getOrNull())
            }
        }
        return true
    }

    private fun openDraftPort() {
        val page = web ?: return
        val document = committedDocument ?: return
        val target = scope ?: return
        if (draftPort != null || !target.allows(Uri.parse(document))) return
        val epoch = generation
        val origin = Uri.Builder()
            .scheme(target.origin.scheme)
            .encodedAuthority(target.origin.encodedAuthority)
            .build()
        val ports = runCatching { page.createWebMessageChannel() }.getOrNull() ?: return
        draftPort = ports[0]
        try {
            ports[0].setWebMessageCallback(object : WebMessagePort.WebMessageCallback() {
                override fun onMessage(port: WebMessagePort, message: WebMessage) {
                    if (ports[0] !== draftPort || page !== web || epoch != generation ||
                        document != committedDocument || status != "ready" || !shown || covered || !painted
                    ) return
                    val data = message.data?.takeIf { it.length <= 4096 } ?: return
                    val mark = runCatching { JSONObject(data) }.getOrNull() ?: return
                    if (mark.optLong("paint", -1) == paintToken) event("mark", mark)
                }
            })
            page.postWebMessage(WebMessage("collie-report-drafts", arrayOf(ports[1])), origin)
        } catch (_: RuntimeException) {
            closeDraftPort()
            runCatching { ports[1].close() }
        }
    }

    private fun closeDraftPort() {
        val port = draftPort
        draftPort = null
        runCatching { port?.close() }
    }

    private fun visit(path: String, reading: JSONObject?) {
        val start = anchor ?: return
        val target = runCatching { Uri.parse(java.net.URI(start.toString()).resolve(path).toString()) }.getOrNull()
            ?: return
        val current = scope ?: return
        if (!current.allows(target)) return
        val address = target.toString()
        readingToRestore = readBookmark(address, reading)
        if (readingToRestore != null && currentPageAddress() == address) {
            if (status == "ready") {
                web?.let { restoreReading(it, address) }
                eventPage(address)
                return
            }
            if (status == "loading" && matchesReportLoad(address)) {
                eventPage(address)
                return
            }
        }
        if (status == "ready" && current.publishedReport &&
            '#' in address && showsDocument(address)
        ) {
            // Android does not start a new load for a fragment in the current document.
            if (currentPageAddress() != address) web?.loadUrl(address)
            return
        }
        loadPage(target)
    }

    private fun readBookmark(address: String, saved: JSONObject?): Reading? {
        if (scope?.publishedReport != true || saved == null) return null
        val revision = saved.optString("revision")
        val offset = saved.optInt("offset", -1)
        val width = saved.optInt("width", 0)
        return if (revision.isNotEmpty() && offset >= 0 && width > 0) {
            Reading(address, revision, offset, width, saved.optJSONObject("point"))
        } else null
    }

    private fun restoreCurrentReading(saved: JSONObject?) {
        val view = web?.takeIf { status == "ready" } ?: return
        val address = currentPageAddress() ?: return
        readingToRestore = readBookmark(address, saved) ?: return
        restoreAfterLayout(view)
    }

    private fun restoreAfterLayout(view: WebView) {
        val address = readingToRestore?.address?.takeIf { it == currentPageAddress() } ?: return
        if (view !== web) return
        restoreReading(view, address)
        eventPage(address)
    }

    private fun restoreReading(view: WebView, address: String) {
        if (status != "ready" || address != currentPageAddress()) return
        val reading = readingToRestore ?: return
        if (reading.address != address) {
            // A heading link can win the race while the old position is reflowing.
            readingToRestore = null
            restoringReading = null
            return
        }
        // A parked page still has its old dimensions until the new workspace is measured.
        if (restoringReading === reading || !shown || view.width <= 0 ||
            (layout[2] > 0 && view.width != layout[2])
        ) return
        val document = address.substringBefore('#')
        if (scope?.publishedReport == true && revisions[document] == reading.revision) {
            if (view.width == reading.width) {
                view.scrollTo(view.scrollX, reading.offset)
                sampledReading = currentReading(document)?.copy(point = reading.point)
            } else if (reading.point != null) {
                val measuredWidth = view.width
                restoringReading = reading
                val accepted = evaluate("reveal-reading-point", JSONObject().put("readingPoint", reading.point)) { result ->
                    if (restoringReading === reading) restoringReading = null
                    if (readingToRestore === reading) {
                        if (view.width != measuredWidth || (layout[2] > 0 && layout[2] != measuredWidth)) {
                            restoreAfterLayout(view)
                            return@evaluate
                        }
                        readingToRestore = null
                        if (result == true) {
                            sampledReading = currentReading(document)?.copy(point = reading.point)
                        }
                        eventPage(address)
                    }
                }
                if (accepted) return
                restoringReading = null
            }
        }
        readingToRestore = null
    }

    private fun sampleReadingPoint() {
        val document = committedDocument ?: return
        if (readingToRestore != null) return
        val reading = currentReading(document)
        if (reading == null || sampledReading?.copy(point = null) == reading) {
            publishReadingPosition()
            return
        }
        val accepted = evaluate("reading-point") { point ->
            // A result for an earlier scroll must never overwrite a newer position.
            if (readingToRestore == null && currentReading(document) == reading) {
                sampledReading = reading.copy(point = point as? JSONObject)
                publishReadingPosition()
            }
        }
        if (!accepted) publishReadingPosition()
    }

    private fun publishReadingPosition() {
        handler.removeCallbacks(announceReading)
        val document = committedDocument ?: return
        if (!shown || status != "ready" || scope?.publishedReport != true || readingToRestore != null) return
        event("reading", JSONObject().put("document", document).put("epoch", generation)
            .put("reading", readingPosition(document)))
    }

    private fun openReviewLink(fragment: String) {
        if (!shown || covered) return
        publishReadingPosition()
        event("link", fragment)
    }

    private fun goBack() {
        val view = web ?: return
        val history = view.copyBackForwardList()
        if (history.currentIndex <= 0) return
        val previous = history.getItemAtIndex(history.currentIndex - 1)?.url ?: return
        if (!showsDocument(previous)) loading(Uri.parse(previous))
        view.goBack()
    }

    private fun find(query: String, backwards: Boolean) {
        if (query.isEmpty()) {
            clearFind()
            return
        }
        val page = web?.takeIf { status == "ready" } ?: return
        if (findText == query) {
            page.findNext(!backwards)
        } else {
            findText = query
            page.findAllAsync(query)
        }
    }

    private fun clearFind() {
        if (findText.isEmpty()) return
        findText = ""
        web?.clearMatches()
        event("find", "idle")
    }

    private fun publishFindResult(view: WebView, active: Int, matches: Int, done: Boolean) {
        if (view === web && status == "ready" && done && findText.isNotEmpty()) {
            val position = if (active in 0 until matches) active + 1 else 0
            event("find", JSONObject().put("query", findText).put("active", position).put("total", matches))
        }
    }

    private fun place(command: JSONObject) {
        val density = activity.resources.displayMetrics.density
        val next = arrayOf("x", "y", "width", "height")
            .map { (command.getDouble(it) * density).roundToInt().coerceAtLeast(0) }.toIntArray()
        if (shown && next[2] > 0 && next[3] > 0) preserveReadingBeforeResize(next[2])
        layout = next
        web?.layoutParams = frame()
        shown = layout[2] > 0 && layout[3] > 0
        updateVisibility()
        web?.let(::restoreAfterLayout)
    }

    private fun preserveReadingBeforeResize(width: Int) {
        if (readingToRestore != null) return
        val address = currentPageAddress() ?: return
        val current = currentReading(address.substringBefore('#')) ?: return
        val sample = sampledReading ?: return
        if (width != current.width && sample.point != null && sample.copy(point = null) == current) {
            readingToRestore = sample.copy(address = address)
        }
    }

    private fun frame() = FrameLayout.LayoutParams(layout[2], layout[3]).apply {
        leftMargin = layout[0]
        topMargin = layout[1]
    }

    private fun cover(active: Boolean, snapshot: Boolean) {
        if (!active) capturedCover = false
        if (active && snapshot && !capturedCover) {
            val view = web
            if (view != null && view.width in 1..2048 && view.height in 1..2048 &&
                view.width * view.height <= 2_500_000
            ) {
                val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
                view.draw(Canvas(bitmap))
                val argb = IntArray(view.width * view.height)
                bitmap.getPixels(argb, 0, view.width, 0, 0, view.width, view.height)
                bitmap.recycle()
                val bytes = ByteArray(argb.size * 4)
                argb.forEachIndexed { i, pixel ->
                    bytes[i * 4] = (pixel shr 16).toByte()
                    bytes[i * 4 + 1] = (pixel shr 8).toByte()
                    bytes[i * 4 + 2] = pixel.toByte()
                    bytes[i * 4 + 3] = (pixel ushr 24).toByte()
                }
                capturedCover = true
                emitCover(view.width, view.height, bytes)
            }
        }
        if (active == covered) return
        covered = active
        updateVisibility()
    }

    private fun updateVisibility() {
        val unavailable = status == "failed" || status == "missing" || status == "timeout"
        val visible = shown && !covered && !unavailable && layout[2] > 0 && layout[3] > 0
        if (!shown || unavailable) clearSelection()
        web?.visibility = if (visible) View.VISIBLE else View.GONE
    }

    private fun reload() {
        val document = localDocument
        if (document != null) {
            openLocal(document)
            return
        }
        val current = web
        val location = current?.url?.let(Uri::parse)
        val pending = loadAddress.takeUnless { status == "ready" }
        val address = pending ?: location ?: loadAddress ?: anchor ?: return
        if (current != null && status != "loading" && location == address && scope?.allows(address) == true) {
            loading(address)
            current.reload()
        } else {
            if (current != null) resetRenderer()
            loadPage(address)
        }
    }

    private fun resetRenderer() {
        discardWebView()
        generation++
        committedDocument = null
        clearSelection()
        painted = false
        clearFind()
        revisions.clear()
        focusRune()
    }

    private fun discardWebView() {
        handler.removeCallbacks(announceReading)
        restoringReading = null
        sampledReading = null
        startup.cancel()
        cancelReportRetry()
        cancelStartupTimeout()
        cancelLoadTimeout()
        closeDraftPort()
        val current = web
        web = null
        current?.let {
            (it.parent as? FrameLayout)?.removeView(it)
            it.destroy()
        }
    }

    fun clear() {
        discardWebView()
        scope = null
        anchor = null
        localDocument = null
        generation++
        shown = false
        // Rune owns the overlay, so a replacement page stays covered until Rune closes it.
        status = "empty"
        committedDocument = null
        loadAddress = null
        readingToRestore = null
        reportRetried = false
        clearSelection()
        clearFind()
        painted = false
        revisions.clear()
        eventPage()
    }

    fun key(event: KeyEvent): Boolean {
        if (!shown || covered || web?.hasFocus() != true || event.action != KeyEvent.ACTION_DOWN) return false
        val key = event.keyCode
        val ctrl = event.hasModifiers(KeyEvent.META_CTRL_ON)
        val ctrlShift = event.hasModifiers(KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON)
        val report = scope?.report?.startsWith("/reports/") == true
        if (reviewPrefix && ctrl && key == KeyEvent.KEYCODE_A) {
            focusRune()
            return false
        }
        val shortcut = when {
            event.hasNoModifiers() && key == KeyEvent.KEYCODE_ESCAPE -> "escape"
            ctrl && key == KeyEvent.KEYCODE_LEFT_BRACKET && reviewKeys -> "diff"
            ctrl && key == KeyEvent.KEYCODE_LEFT_BRACKET && web?.canGoBack() == true -> "back"
            ctrl && key == KeyEvent.KEYCODE_F -> "find"
            ctrl && key == KeyEvent.KEYCODE_R -> "reload"
            ctrl && key == KeyEvent.KEYCODE_W -> "close"
            ctrl && key == KeyEvent.KEYCODE_SLASH -> "shortcuts"
            (ctrl || ctrlShift) && key == KeyEvent.KEYCODE_P && reviewKeys -> "file"
            ctrlShift && (key == KeyEvent.KEYCODE_SPACE || key == KeyEvent.KEYCODE_P) -> "palette"
            ctrlShift && key == KeyEvent.KEYCODE_M && report -> "comment"
            ctrlShift && key == KeyEvent.KEYCODE_D && report -> "drafts"
            ctrlShift && key == KeyEvent.KEYCODE_O && report && reviewKeys -> "outline"
            ctrlShift && key == KeyEvent.KEYCODE_DPAD_DOWN && painted -> "nextComment"
            ctrlShift && key == KeyEvent.KEYCODE_DPAD_UP && painted -> "previousComment"
            ctrlShift && key == KeyEvent.KEYCODE_PAGE_DOWN -> "nextWorkspace"
            ctrlShift && key == KeyEvent.KEYCODE_B -> "command"
            ctrlShift && key == KeyEvent.KEYCODE_Y -> "today"
            ctrlShift && key == KeyEvent.KEYCODE_R -> "review"
            ctrlShift && key == KeyEvent.KEYCODE_E -> "epic"
            ctrlShift && key == KeyEvent.KEYCODE_K -> "finder"
            else -> return false
        }
        if (event.repeatCount == 0) {
            if (shortcut in listOf("find", "palette", "drafts", "outline", "file", "shortcuts", "finder")) focusRune()
            event("shortcut", shortcut)
        }
        return true
    }

    private fun loading(address: Uri? = null, restart: Boolean = true) {
        restoringReading = null
        sampledReading = null
        if (address != null) {
            loadAddress = address
            if (readingToRestore?.address != address.toString()) readingToRestore = null
        }
        if (restart) {
            cancelLoadTimeout()
            cancelReportRetry()
            reportRetried = false
        }
        committedDocument = null
        status = "loading"
        armLoadTimeout()
        clearFind()
        updateVisibility()
        eventPage()
    }

    private fun armLoadTimeout() {
        // A load can complete while stopped. Only an unfinished page gets a new
        // timeout when the Activity becomes visible again.
        if (!activityStarted || web == null || status != "loading" || committedDocument != null ||
            loadTimeout != null || reportRetryPending
        ) return
        val timeout = Runnable {
            resetRenderer()
            error("timeout")
        }
        loadTimeout = timeout
        handler.postDelayed(timeout, PAGE_LOAD_TIMEOUT_MS)
    }

    private fun armStartupTimeout() {
        if (!activityStarted || !startup.isWaiting || startupTimeout != null) return
        val timeout = Runnable { error("timeout") }
        startupTimeout = timeout
        handler.postDelayed(timeout, WEBVIEW_STARTUP_TIMEOUT_MS)
    }

    private fun cancelStartupTimeout() {
        startupTimeout?.let(handler::removeCallbacks)
        startupTimeout = null
    }

    private fun cancelLoadTimeout() {
        loadTimeout?.let(handler::removeCallbacks)
        loadTimeout = null
    }

    private fun failLoad(address: Uri, message: String, interrupted: Boolean) {
        val current = scope
        if (current?.publishedReport == true &&
            (status != "loading" || reportRetryPending || !matchesReportLoad(address.toString()))
        ) return
        if (interrupted && current?.publishedReport == true && !reportRetried) {
            reportRetryPending = true
            cancelLoadTimeout()
            web?.stopLoading()
            if (activityStarted) handler.postDelayed(reportRetry, REPORT_RETRY_DELAY_MS)
        } else {
            error(message)
        }
    }

    private fun retryReportLoad() {
        if (!activityStarted || !reportRetryPending) return
        val address = loadAddress ?: return
        cancelReportRetry()
        reportRetried = true
        loading(address, restart = false)
        val location = address.toString()
        render { view ->
            if (view.url == location) view.reload() else view.loadUrl(location)
        }
    }

    private fun cancelReportRetry() {
        handler.removeCallbacks(reportRetry)
        reportRetryPending = false
    }

    private fun matchesReportLoad(url: String): Boolean =
        scope?.publishedReport != true ||
            loadAddress?.toString()?.substringBefore('#') == url.substringBefore('#')

    private fun showsDocument(url: String): Boolean =
        (status == "loading" || status == "ready") && committedDocument == url.substringBefore('#')

    private fun acceptPage(view: WebView, url: String, finished: Boolean) {
        if (view !== web || status != "loading" || reportRetryPending ||
            !matchesReportLoad(url) || scope?.allows(Uri.parse(url)) != true
        ) return
        val document = url.substringBefore('#')
        val address = view.url?.takeIf { showsDocument(url) && it.substringBefore('#') == document }
            ?: loadAddress?.toString()?.takeIf { scope?.publishedReport == true && '#' !in url }
            ?: url
        cancelLoadTimeout()
        committedDocument = document
        // The readable report and its links can stay while assets load. DOM commands still wait for completion.
        if (finished) {
            status = "ready"
            restoreReading(view, address)
        }
        eventPage(address)
    }

    private fun error(message: String) {
        startup.cancel()
        cancelReportRetry()
        cancelStartupTimeout()
        cancelLoadTimeout()
        closeDraftPort()
        status = message
        clearFind()
        val hadFocus = web?.hasFocus() == true
        updateVisibility()
        if (hadFocus) focusRune()
        eventPage()
    }

    private fun currentReading(document: String): Reading? {
        val view = web ?: return null
        val revision = revisions[document] ?: return null
        return if (scope?.publishedReport == true && status == "ready" &&
            committedDocument == document && view.width > 0 && view.scrollY > 0
        ) Reading(document, revision, view.scrollY, view.width) else null
    }

    private fun readingPosition(document: String): JSONObject? {
        val current = currentReading(document) ?: return null
        return (sampledReading?.takeIf { it.copy(point = null) == current } ?: current).payload()
    }

    private fun eventPage(address: String? = currentPageAddress()) {
        val document = address?.substringBefore('#')
        // The Rust workspace saves the requested position even while this load is interrupted.
        val reading = readingToRestore?.takeIf { it.address == address }?.payload()
            ?: document?.let(::readingPosition)
        event("page", JSONObject().put("status", status).put("url", address)
            .put("title", web?.title).put("epoch", generation)
            .put("revision", document?.let(revisions::get)).put("reading", reading)
            .put("back", web?.canGoBack() == true)
            .put("subpage", address != null && scope?.report?.startsWith("/reports/") == true &&
                Uri.parse(address).path != anchor?.path))
    }

    private fun currentPageAddress(): String? =
        if (scope?.publishedReport == true && status != "ready") {
            loadAddress?.toString() ?: web?.url
        } else {
            web?.url ?: loadAddress?.toString()
        }

    private fun event(name: String, value: Any) {
        emit(JSONObject().put("event", name).put("data", value).toString())
    }

    companion object {
        private val REPORT_PATH = Regex("^(/reports/[0-9a-f]{48}/).+")
        private val LOCAL_DOCUMENT = Uri.parse("https://collie.invalid/local-document")
        private const val MAX_LOCAL_HTML = 4 * 1024 * 1024
        private const val WEBVIEW_STARTUP_TIMEOUT_MS = 30_000L
        private const val PAGE_LOAD_TIMEOUT_MS = 30_000L
        private const val REPORT_RETRY_DELAY_MS = 1_200L
        private const val READING_SETTLE_MS = 250L
        private const val REPORT_CONNECTION_INTERRUPTED = 503
        private const val COMMENT_SELECTION = 34198
        private const val REPORT_CONTENT_POLICY =
            "default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; " +
            "font-src 'self'; base-uri 'none'; form-action 'none'"

        private fun Uri.effectivePort() = if (port != -1) port else if (scheme == "https") 443 else 80
    }
}
