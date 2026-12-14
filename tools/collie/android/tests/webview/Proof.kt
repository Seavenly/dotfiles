package dev.collie.prototype

import android.app.Activity
import android.net.Uri
import android.view.KeyEvent
import android.webkit.WebView
import org.json.JSONObject

private fun readyStartup() = WebViewStartup { complete -> complete(true) }

fun main() {
    verifyPendingRenderer()
    verifyStartupTimeout()
    verifyPublishedReadingPosition()
    verifyVisitReportSection()
    verifyFindPosition()
    verifySelectionFromPageActions()
    verifyPageActionsCover()
    val type = CollieWebView::class.java
    val scopeType = type.declaredClasses.first { it.simpleName == "Scope" }
    val newScope = scopeType.getDeclaredConstructor(Uri::class.java, String::class.java).apply { isAccessible = true }
    val load = type.getDeclaredMethod("loading", Uri::class.java, java.lang.Boolean.TYPE).apply { isAccessible = true }
    val failLoad = type.getDeclaredMethod("failLoad", Uri::class.java, String::class.java, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    val setStarted = type.getMethod("setActivityStarted", java.lang.Boolean.TYPE)
    val advanceClock = android.os.Handler::class.java.getMethod("advanceBy", java.lang.Long.TYPE)
    val report = "/reports/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
    val address = Uri.parse("http://127.0.0.1:9011/${report.trimStart('/')}notes.html#section")
    val fetched = Uri.parse(address.toString().substringBefore('#'))
    val original = Uri.parse("http://127.0.0.1:9011/${report.trimStart('/')}index.html")

    fun run(
        started: Boolean,
        reported: Boolean,
        errorAddress: Uri,
        transient: Boolean,
        message: String = "failed",
        previous: Uri = address,
        twice: Boolean = false,
        pauseBeforeRetry: Boolean = false,
    ): Pair<Int, String> {
        val activity = Activity()
        val panel = CollieWebView(activity, {}, { _, _, _ -> }, {}, started, readyStartup())
        fun put(name: String, value: Any?) {
            type.getDeclaredField(name).apply { isAccessible = true }.set(panel, value)
        }
        val page = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
        val reloads = WebView::class.java.getMethod("getReloads")
        WebView::class.java.getMethod("setUrl", String::class.java).invoke(page, previous.toString())
        put("web", page)
        put("anchor", original)
        put("scope", newScope.newInstance(original, report.takeIf { reported }))
        load.invoke(panel, address, true)
        failLoad.invoke(panel, errorAddress, message, transient)
        val statusField = type.getDeclaredField("status").apply { isAccessible = true }
        if (started) {
            check(reloads.invoke(page) == 0) { "A foreground interruption retried without giving HQ time to recover" }
            if (reported && transient && errorAddress == fetched) {
                val accept = type.getDeclaredMethod("acceptPage", WebView::class.java, String::class.java, java.lang.Boolean.TYPE)
                    .apply { isAccessible = true }
                accept.invoke(panel, page, fetched.toString(), true)
                check(statusField.get(panel) == "loading") { "The interruption page became a ready report" }
            }
            if (pauseBeforeRetry) setStarted.invoke(panel, false)
            advanceClock.invoke(null, 1_500L)
            if (pauseBeforeRetry) {
                check(reloads.invoke(page) == 0) { "The pending report retried while the Activity was stopped" }
            }
            if (twice) {
                failLoad.invoke(panel, errorAddress, message, transient)
                advanceClock.invoke(null, 1_500L)
            }
        }
        setStarted.invoke(panel, true)
        val count = reloads.invoke(page) as Int
        val status = statusField.get(panel) as String
        check(type.getDeclaredField("web").apply { isAccessible = true }.get(panel) === page)
        check(page.url == (if (count == 1) address else previous).toString()) { "Resuming changed the report page or its fragment" }
        setStarted.invoke(panel, false)
        return count to status
    }

    val requestType = android.webkit.WebResourceRequest::class.java
    fun request(url: Uri, main: Boolean = true, redirect: Boolean = false): android.webkit.WebResourceRequest =
        java.lang.reflect.Proxy.newProxyInstance(requestType.classLoader, arrayOf(requestType)) { _, method, _ ->
            when (method.name) {
                "getUrl" -> url
                "isForMainFrame" -> main
                "isRedirect" -> redirect
                "hasGesture" -> !redirect
                else -> error("Unexpected request call: ${method.name}")
            }
        } as android.webkit.WebResourceRequest

    val life = Activity()
    val browser = CollieWebView(life, {}, { _, _, _ -> }, {}, true, readyStartup())
    val browserPage = WebView::class.java.getConstructor(Activity::class.java).newInstance(life)
    val browserAddress = Uri.parse("http://site.example/index.html")
    fun field(name: String) = type.getDeclaredField(name).apply { isAccessible = true }
    field("web").set(browser, browserPage)
    field("anchor").set(browser, browserAddress)
    field("scope").set(browser, newScope.newInstance(browserAddress, null))
    load.invoke(browser, browserAddress, true)
    val handlerType = Class.forName(type.name + "\$createWebView\$2")
    val handler = handlerType.getDeclaredConstructor(type).apply { isAccessible = true }.newInstance(browser)
    val navigate = handlerType.getMethod("shouldOverrideUrlLoading", WebView::class.java, requestType)
        .apply { isAccessible = true }
    fun blocked(url: String, redirect: Boolean = false, main: Boolean = true): Boolean =
        navigate.invoke(handler, browserPage, request(Uri.parse(url), main, redirect)) as Boolean
    check(!blocked("http://site.example/other.html", redirect = true))
    check(blocked("http://other.example/subframe.html", redirect = true, main = false))
    check(field("status").get(browser) == "loading")
    check(blocked("http://other.example/index.html", redirect = true))
    check(field("status").get(browser) == "failed") { "A blocked Browser redirect left the page spinning" }
    field("status").set(browser, "ready")
    check(blocked("http://other.example/index.html"))
    check(field("status").get(browser) == "ready") { "A disallowed link cleared the current page" }
    val httpError = handlerType.getMethod("onReceivedHttpError", WebView::class.java, requestType, android.webkit.WebResourceResponse::class.java)
        .apply { isAccessible = true }
    val gone = android.webkit.WebResourceResponse("text/html", "UTF-8", 410, "Gone", emptyMap(), java.io.ByteArrayInputStream(byteArrayOf()))
    httpError.invoke(handler, browserPage, request(browserAddress), gone)
    check(field("status").get(browser) == "missing")
    println("PASS same-origin redirects continue, blocked redirects fail promptly, and ready pages survive blocked links")


    val messages = mutableListOf<String>()
    val restored = CollieWebView(life, { messages.add(it) }, { _, _, _ -> }, {}, true, readyStartup())
    val reportPage = WebView::class.java.getConstructor(Activity::class.java).newInstance(life)
    reportPage.javaClass.getMethod("setUrl", String::class.java).invoke(reportPage, original.toString())
    field("web").set(restored, reportPage)
    field("anchor").set(restored, original)
    field("scope").set(restored, newScope.newInstance(original, report))
    val reportHandler = handlerType.getDeclaredConstructor(type).apply { isAccessible = true }.newInstance(restored)
    val widget = Uri.parse(original.toString().replace("index.html", "meter.interactive.html"))
    check(navigate.invoke(reportHandler, reportPage, request(widget, main = false)) == false)
    check(navigate.invoke(reportHandler, reportPage, request(widget)) == true)
    check(navigate.invoke(reportHandler, reportPage, request(address, main = false)) == true)
    val otherReport = Uri.parse(widget.toString().replace("aaaaaaaa", "bbbbbbbb"))
    check(navigate.invoke(reportHandler, reportPage, request(otherReport, main = false)) == true)
    println("PASS interactive frames stay inside the selected report and cannot replace its page")
    val pageStarted = handlerType.getMethod("onPageStarted", WebView::class.java, String::class.java, android.graphics.Bitmap::class.java)
        .apply { isAccessible = true }
    val pageCommitted = handlerType.getMethod("onPageCommitVisible", WebView::class.java, String::class.java)
        .apply { isAccessible = true }
    val pageFinished = handlerType.getMethod("onPageFinished", WebView::class.java, String::class.java)
        .apply { isAccessible = true }
    load.invoke(restored, original, true)
    load.invoke(restored, address, true)
    pageStarted.invoke(reportHandler, reportPage, original.toString(), null)
    check((field("loadAddress").get(restored) as Uri).toString() == address.toString()) { "The overview stole the restored page's load" }
    pageFinished.invoke(reportHandler, reportPage, original.toString())
    check(field("status").get(restored) == "loading") { "The overview completed the subpage's load early" }
    httpError.invoke(reportHandler, reportPage, request(original), gone)
    check(field("status").get(restored) == "loading") { "An old overview error hid the restored subpage" }
    pageCommitted.invoke(reportHandler, reportPage, original.toString())
    check(field("status").get(restored) == "loading") { "An old overview made the restored subpage ready" }
    pageStarted.invoke(reportHandler, reportPage, fetched.toString(), null)
    check((field("loadAddress").get(restored) as Uri).toString() == address.toString()) { "The callback removed the requested fragment" }
    pageCommitted.invoke(reportHandler, reportPage, fetched.toString())
    check(field("loadTimeout").get(restored) == null) { "The watchdog can still destroy the committed report" }
    check(field("status").get(restored) == "loading") { "Report DOM actions started before the page finished" }
    check(messages.last().contains("url=$address")) { "The commit lost the requested report fragment" }
    setStarted.invoke(restored, false)
    setStarted.invoke(restored, true)
    check(field("loadTimeout").get(restored) == null) { "Resuming restarted the watchdog on a committed page" }
    val fragment = "collie-review?file=src%2Fa%20small%20b.txt&line=3"
    val patch = Uri.parse("$fetched#$fragment")
    field("shown").set(restored, true)
    check(navigate.invoke(reportHandler, reportPage, request(patch)) == true)
    check(messages.last().endsWith("data=$fragment}")) { "The visible report link waited for its remaining assets" }
    pageFinished.invoke(reportHandler, reportPage, address.toString())
    check(field("status").get(restored) == "ready")
    check(messages.last().contains("url=$address")) { "The bridge published the previous page's URL: ${messages.last()}" }
    httpError.invoke(reportHandler, reportPage, request(original), gone)
    check(field("status").get(restored) == "ready") { "A stale error changed a ready report" }
    val visitHistory = handlerType.getMethod("doUpdateVisitedHistory", WebView::class.java, String::class.java, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    val script = reportPage.javaClass.getMethod("getLastScript")
    field("shown").set(restored, true)
    check(navigate.invoke(reportHandler, reportPage, request(patch)) == true)
    check(messages.last().endsWith("data=$fragment}")) { "The bridge lost the encoded Review route" }
    val beforeHistory = messages.size
    visitHistory.invoke(reportHandler, reportPage, patch.toString(), false)
    val historyEvents = messages.drop(beforeHistory)
    check(historyEvents.size == 2 && historyEvents[0].contains("event=reading") &&
        historyEvents[1].endsWith("data=$fragment}")
    ) {
        "A same-document Review route was not dispatched"
    }
    check((script.invoke(reportPage) as? String)?.contains("history.replaceState") == true)

    field("covered").set(restored, true)
    val visibleEvents = messages.size
    check(navigate.invoke(reportHandler, reportPage, request(patch)) == true) {
        "A late Review link changed Browser history under an open overlay"
    }
    reportPage.javaClass.getMethod("setLastScript", String::class.java).invoke(reportPage, null)
    visitHistory.invoke(reportHandler, reportPage, patch.toString(), false)
    check(messages.size == visibleEvents) { "The covered report published an internal Review fragment" }
    check((script.invoke(reportPage) as? String)?.contains("history.replaceState") == true) {
        "An internal Review fragment survived the overlay in Browser history"
    }
    field("covered").set(restored, false)
    println("PASS report Review links preserve encoded targets and remove internal fragments from covered pages")
    val link = Uri.parse(address.toString().substringBefore("notes.html") + "details.html")
    check(navigate.invoke(reportHandler, reportPage, request(link)) == false)
    check((field("loadAddress").get(restored) as Uri).toString() == link.toString()) { "A normal report link did not start a new load" }
    pageCommitted.invoke(reportHandler, reportPage, link.toString())
    check(field("loadTimeout").get(restored) == null)
    httpError.invoke(reportHandler, reportPage, request(link), gone)
    check(field("status").get(restored) == "missing") { "The current page's error was ignored" }
    pageCommitted.invoke(reportHandler, reportPage, link.toString())
    check(field("status").get(restored) == "missing") { "The missing report's error document became ready" }
    println("PASS committed reports keep working links before assets finish and preserve their exact page and errors")

    check(run(false, true, fetched, true) == 1 to "loading") { "An interrupted background report did not retry on return" }
    check(run(false, true, fetched, true, previous = original) == 1 to "loading")
    check(run(true, true, fetched, true) == 1 to "loading") { "An interrupted foreground report did not retry" }
    check(run(true, true, fetched, true, twice = true) == 1 to "failed")
    check(run(true, true, fetched, true, pauseBeforeRetry = true) == 1 to "loading")
    check(run(true, false, fetched, true) == 0 to "failed")
    check(run(false, false, fetched, true) == 0 to "failed")
    check(run(false, true, original, true) == 0 to "loading")
    check(run(false, true, fetched, false, "missing") == 0 to "missing")

    val server = com.sun.net.httpserver.HttpServer.create(java.net.InetSocketAddress("127.0.0.1", 0), 0)
    var documentType = "Text/HTML; charset=utf-8"
    var revision: String? = "rev-1"
    server.createContext("/") { request ->
        val status = request.requestURI.path.substringAfterLast('/').toIntOrNull()
        if (status != null) {
            request.sendResponseHeaders(status, -1)
        } else {
            request.responseHeaders.set("Content-Type", documentType)
            revision?.let { request.responseHeaders.set("ETag", it) }
            val body = "<main>Collie report</main>".toByteArray()
            request.sendResponseHeaders(200, body.size.toLong())
            request.responseBody.write(body)
        }
        request.close()
    }
    server.start()
    val endpoint = "http://127.0.0.1:${server.address.port}$report"
    val panel = CollieWebView(Activity(), {}, { _, _, _ -> }, {}, false, readyStartup())
    val fetch = type.getDeclaredMethod("fetchReport", requestType, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    fun responseAt(which: String, main: Boolean = true): android.webkit.WebResourceResponse {
        val request = java.lang.reflect.Proxy.newProxyInstance(requestType.classLoader, arrayOf(requestType)) { _, method, _ ->
            when (method.name) {
                "getUrl" -> Uri.parse(endpoint + which)
                "isForMainFrame" -> main
                else -> error("Unexpected request call: ${method.name}")
            }
        }
        val response = fetch.invoke(panel, request, which.endsWith(".interactive.html")) as android.webkit.WebResourceResponse
        response.data.use { it.readBytes() }
        return response
    }
    fun statusAt(which: String, main: Boolean = true) = responseAt(which, main).statusCode
    try {
        check(statusAt("404") == 404)
        check(statusAt("401") == 502)
        check(statusAt("502") == 503)
        check(statusAt("504") == 503)
        check(statusAt("410") == 410) { "A retired report was not identified as gone" }
        check(statusAt("index.html") == 200) { "A valid HTML document was rejected" }
        val frame = responseAt("meter.interactive.html", main = false)
        val framePolicy = frame.responseHeaders.getValue("Content-Security-Policy")
        check(frame.statusCode == 200 && "sandbox allow-scripts" in framePolicy &&
            "allow-same-origin" !in framePolicy && "script-src 'unsafe-inline'" in framePolicy)
        val pagePolicy = responseAt("index.html").responseHeaders.getValue("Content-Security-Policy")
        check("frame-src 'self'" in pagePolicy && "script-src" !in pagePolicy)
        val revisions = type.getDeclaredField("revisions").apply { isAccessible = true }.get(panel) as Map<*, *>
        check(revisions[endpoint + "index.html"] == "rev-1")
        revision = null
        check(statusAt("index.html") == 200)
        check(revisions[endpoint + "index.html"] == null) { "The new page reused a stale revision" }
        documentType = "text/css"
        check(statusAt("meter.interactive.html", main = false) != 200)
        check(statusAt("notes.html") != 200) { "A stylesheet was loaded as a report page" }
        check(statusAt("repo.css", main = false) == 200) { "The report lost its stylesheet" }
    } finally {
        server.stop(0)
    }
    check(statusAt("404") == 503) { "A refused loopback connection must be treated as a report interruption" }
    println("PASS transport failures trigger one scoped retry, with history and permanent-error handling preserved")
    verifyCoverAcrossPageReplacement()
    verifyWorkspaceKeys()
}

private fun verifyPublishedReadingPosition() {
    val activity = Activity()
    val events = mutableListOf<String>()
    val browser = CollieWebView(activity, events::add, { _, _, _ -> }, {}, true, readyStartup())
    val type = browser.javaClass
    fun field(name: String) = type.getDeclaredField(name).apply { isAccessible = true }
    val prefix = "/reports/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
    val address = "http://127.0.0.1:9011${prefix}notes.html"
    val uri = Uri.parse(address)
    val scope = type.declaredClasses.first { it.simpleName == "Scope" }
        .getDeclaredConstructor(Uri::class.java, String::class.java).apply { isAccessible = true }
    val page = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    WebView::class.java.getMethod("setUrl", String::class.java).invoke(page, address)
    WebView::class.java.getMethod("setScrollY", java.lang.Integer.TYPE).invoke(page, 984)
    WebView::class.java.getMethod("setWidth", java.lang.Integer.TYPE).invoke(page, 420)
    field("anchor").set(browser, uri)
    field("scope").set(browser, scope.newInstance(uri, prefix))
    field("web").set(browser, page)
    field("status").set(browser, "ready")
    field("shown").set(browser, true)
    field("committedDocument").set(browser, address)
    @Suppress("UNCHECKED_CAST")
    val revisions = field("revisions").get(browser) as MutableMap<String, String>
    revisions[address] = "fixture-revision"
    browser.setActivityStarted(false)
    fun hasReading(message: String) = message.contains(address) &&
        message.contains("reading={offset=984, width=420")
    check(events.any(::hasReading)) {
        "Stopping the Activity lost the published report's reading position"
    }
    val visit = type.getDeclaredMethod("visit", String::class.java, JSONObject::class.java)
        .apply { isAccessible = true }
    val accept = type.getDeclaredMethod("acceptPage", WebView::class.java, String::class.java, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    val reading = JSONObject().put("offset", 984).put("width", 420).put("revision", "fixture-revision")
    val scroll = WebView::class.java.getMethod("setScrollY", java.lang.Integer.TYPE)
    val offset = WebView::class.java.getMethod("getScrollY")
    scroll.invoke(page, 0)
    field("status").set(browser, "loading")
    field("committedDocument").set(browser, null)
    field("loadAddress").set(browser, uri)
    browser.setActivityStarted(true)
    events.clear()
    visit.invoke(browser, "notes.html", reading)
    check(events.any { it.contains("status=loading") && hasReading(it) }) {
        "Starting the exact report again dropped its saved offset before loading completed"
    }
    check(offset.invoke(page) == 0) { "The saved offset was applied before the document loaded" }
    val fail = type.getDeclaredMethod("failLoad", Uri::class.java, String::class.java, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    fail.invoke(browser, uri, "failed", true)
    browser.setActivityStarted(false)
    events.clear()
    browser.setActivityStarted(true)
    check(events.any { it.contains("status=loading") && hasReading(it) }) {
        "The report retry lost its pending reading position"
    }
    accept.invoke(browser, page, address, true)
    check(offset.invoke(page) == 984) { "The matching report did not restore its saved offset" }
    scroll.invoke(page, 0)
    revisions[address] = "updated-revision"
    visit.invoke(browser, "notes.html", reading)
    check(offset.invoke(page) == 0) { "The saved offset was applied to a newer revision" }
    revisions[address] = "fixture-revision"
    WebView::class.java.getMethod("setWidth", java.lang.Integer.TYPE).invoke(page, 580)
    visit.invoke(browser, "notes.html", reading)
    check(offset.invoke(page) == 0) { "The saved offset was applied after the report reflowed" }
    val readingPoint = JSONObject().put("path", listOf(1, 0)).put("offset", 12)
    reading.put("point", readingPoint)
    field("reportScript").set(browser, "return true;")
    val getScript = WebView::class.java.getMethod("getLastScript")
    revisions[address] = "changed-after-bookmark"
    visit.invoke(browser, "notes.html", reading)
    check(getScript.invoke(page) == null) { "A changed report received the saved reading point" }
    revisions[address] = "fixture-revision"
    events.clear()
    visit.invoke(browser, "notes.html", reading)
    check((getScript.invoke(page) as? String)?.contains("reveal-reading-point") == true) {
        "The reflowed report did not try to restore its saved reading point"
    }
    check(events.any(::hasReading)) { "The pending reflow restore replaced the saved point too early" }
    scroll.invoke(page, 740)
    WebView::class.java.getMethod("completeScript", String::class.java).invoke(page, "true")
    check(events.any { it.contains("reading={offset=740, width=580") }) {
        "The reflowed report did not publish its updated offset"
    }
    val width = WebView::class.java.getMethod("setWidth", java.lang.Integer.TYPE)
    val reloads = WebView::class.java.getMethod("getReloads")
    val beforeReturn = reloads.invoke(page)
    width.invoke(page, 420)
    scroll.invoke(page, 24)
    field("shown").set(browser, false)
    val resumeParked = type.getDeclaredMethod("restoreCurrentReading", JSONObject::class.java)
        .apply { isAccessible = true }
    resumeParked.invoke(browser, reading)
    check(offset.invoke(page) == 24) {
        "Returning from Review restored the old offset before the parked report was laid out"
    }
    field("layout").set(browser, intArrayOf(0, 0, 580, 500))
    field("shown").set(browser, true)
    val restoreAfterLayout = type.getDeclaredMethod("restoreAfterLayout", WebView::class.java)
        .apply { isAccessible = true }
    restoreAfterLayout.invoke(browser, page)
    check(offset.invoke(page) == 24) {
        "Returning from Review restored the offset before the new width was measured"
    }
    width.invoke(page, 580)
    events.clear()
    restoreAfterLayout.invoke(browser, page)
    check(events.any(::hasReading)) { "The parked report lost the saved point when it was shown again" }
    scroll.invoke(page, 744)
    WebView::class.java.getMethod("completeScript", String::class.java).invoke(page, "true")
    check(events.any { it.contains("reading={offset=744, width=580") }) {
        "Back from Review did not restore and publish the report at its measured width"
    }
    check(reloads.invoke(page) == beforeReturn) {
        "The parked report should restore without a second navigation"
    }
    val place = type.getDeclaredMethod("place", JSONObject::class.java).apply { isAccessible = true }
    fun placeAt(viewportWidth: Int) {
        place.invoke(browser, JSONObject().put("x", 0).put("y", 0).put("width", viewportWidth).put("height", 500))
    }
    events.clear()
    placeAt(420)
    check(offset.invoke(page) == 744) { "The live report moved before the new layout was measured" }
    width.invoke(page, 420)
    scroll.invoke(page, 280)
    restoreAfterLayout.invoke(browser, page)
    check(events.any { it.contains("reading={offset=744, width=580") }) {
        "Resizing an open report dropped its previous reading point before reflow"
    }
    scroll.invoke(page, 690)
    WebView::class.java.getMethod("completeScript", String::class.java).invoke(page, "true")
    check(events.any { it.contains("reading={offset=690, width=420") }) {
        "The open report did not publish its restored place after reflow"
    }
    placeAt(640)
    width.invoke(page, 640)
    scroll.invoke(page, 240)
    restoreAfterLayout.invoke(browser, page)
    placeAt(500)
    width.invoke(page, 500)
    restoreAfterLayout.invoke(browser, page)
    events.clear()
    WebView::class.java.getMethod("completeScript", String::class.java).invoke(page, "true")
    check(events.any { it.contains("reading={offset=690, width=420") }) {
        "An intermediate width consumed the reading point before the final layout"
    }
    scroll.invoke(page, 560)
    WebView::class.java.getMethod("completeScript", String::class.java).invoke(page, "true")
    check(events.any { it.contains("reading={offset=560, width=500") }) {
        "Changing width during a restore lost the final reading point"
    }
    scroll.invoke(page, 900)
    placeAt(615)
    check(field("readingToRestore").get(browser) == null) {
        "Resizing scheduled an old reading point after the user scrolled again"
    }
    width.invoke(page, 615)
    visit.invoke(browser, "notes.html", reading)
    check(field("readingToRestore").get(browser) != null) {
        "The fixture needs an in-flight reading restore on the old heading"
    }
    val nextHeading = "$address#next-heading"
    WebView::class.java.getMethod("setUrl", String::class.java).invoke(page, nextHeading)
    val restoreReading = type.getDeclaredMethod("restoreReading", WebView::class.java, String::class.java)
        .apply { isAccessible = true }
    restoreReading.invoke(browser, page, nextHeading)
    check(field("readingToRestore").get(browser) == null) {
        "Going to another heading left a stale reading restore pending"
    }
    check(reloads.invoke(page) == beforeReturn) { "Resizing a report forced a reload" }
    println("PASS published reading position handles stopping, retries, revisions, and live reflow")
}

private fun verifyPendingRenderer() {
    val activity = Activity()
    val attempts = mutableListOf<(Boolean) -> Unit>()
    val surface = CollieWebView(activity, {}, { _, _, _ -> }, {}, true, WebViewStartup { attempts.add(it) })
    val type = surface.javaClass
    fun field(name: String) = type.getDeclaredField(name).apply { isAccessible = true }
    val open = type.getDeclaredMethod("open", String::class.java, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    val reload = type.getDeclaredMethod("reload").apply { isAccessible = true }
    val base = "http://127.0.0.1:9011/reports/${"a".repeat(48)}/"
    check(runCatching { open.invoke(surface, base + "index.html", true) }.isSuccess) {
        "Opening a report tried to construct a WebView before the provider finished starting"
    }
    check(attempts.size == 1 && field("web").get(surface) == null)
    check(field("loadTimeout").get(surface) == null) { "The report watchdog ran during provider startup" }
    open.invoke(surface, base + "appendix.html", true)
    check(attempts.size == 1) { "Replacing the report started a second provider" }

    // A provider failure reaches only the replacement. Retry can start the provider again.
    attempts.single()(false)
    check(field("status").get(surface) == "failed")
    reload.invoke(surface)
    check(attempts.size == 2)
    val view = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    field("web").set(surface, view)
    attempts[0](true)
    check(view.url == null) { "A stale provider callback consumed the retry" }
    attempts[1](true)
    check(view.url == base + "appendix.html") { "Provider startup opened a stale report" }
    check(field("loadTimeout").get(surface) != null) { "The page watchdog did not start with navigation" }
    surface.setActivityStarted(false)

    var canceledResult: ((Boolean) -> Unit)? = null
    val canceled = CollieWebView(activity, {}, { _, _, _ -> }, {}, true, WebViewStartup { canceledResult = it })
    open.invoke(canceled, base + "index.html", true)
    canceled.clear()
    checkNotNull(canceledResult)(true)
    check(field("web").get(canceled) == null && field("status").get(canceled) == "empty") {
        "A provider callback reopened the cleared Browser"
    }
    println("PASS Browser startup defers the renderer, keeps the latest report, and respects retry and clear")
}

private fun verifyStartupTimeout() {
    val activity = Activity()
    val attempts = mutableListOf<(Boolean) -> Unit>()
    val events = mutableListOf<String>()
    val surface = CollieWebView(activity, events::add, { _, _, _ -> }, {}, true, WebViewStartup { attempts.add(it) })
    val type = surface.javaClass
    fun field(name: String) = type.getDeclaredField(name).apply { isAccessible = true }
    val open = type.getDeclaredMethod("open", String::class.java, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    val reload = type.getDeclaredMethod("reload").apply { isAccessible = true }
    val visit = type.getDeclaredMethod("visit", String::class.java, JSONObject::class.java)
        .apply { isAccessible = true }
    val base = "http://127.0.0.1:9011/reports/${"a".repeat(48)}/"
    val address = base + "notes.html#parser-%C3%A9"
    val advance = android.os.Handler::class.java.getMethod("advanceBy", java.lang.Long.TYPE)
    open.invoke(surface, base + "index.html", true)
    visit.invoke(surface, "notes.html#parser-%C3%A9", null)
    surface.setActivityStarted(false)
    advance.invoke(null, 60_000L)
    check(events.last().contains("status=loading")) { "Startup timed out while the Activity was stopped" }
    surface.setActivityStarted(true)
    advance.invoke(null, 30_000L)
    check(events.last().contains("status=timeout")) { "A stalled WebView provider left the report on Loading page" }
    check(events.last().contains("url=$address")) { "The timeout lost the exact report location" }

    reload.invoke(surface)
    check(attempts.size == 1) { "Retry started a second WebView provider while the first was still starting" }
    val view = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    field("web").set(surface, view)
    attempts.single()(true)
    check(view.url == address) { "Retry loaded a different report location" }
    surface.setActivityStarted(false)
    println("PASS a stalled WebView startup times out in the foreground and retries the exact report")
}

private fun verifyVisitReportSection() {
    val activity = Activity()
    val surface = CollieWebView(activity, {}, { _, _, _ -> }, {}, true, readyStartup())
    val page = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    val type = surface.javaClass
    fun field(key: String) = type.getDeclaredField(key).apply { isAccessible = true }
    val root = "/reports/" + "a".repeat(48) + "/"
    val address = "http://127.0.0.1:9011${root}index.html"
    val uri = Uri.parse(address)
    val scope = type.declaredClasses.first { it.simpleName == "Scope" }
        .getDeclaredConstructor(Uri::class.java, String::class.java).apply { isAccessible = true }
    field("anchor").set(surface, uri)
    field("scope").set(surface, scope.newInstance(uri, root))
    field("web").set(surface, page)
    field("committedDocument").set(surface, address)
    field("status").set(surface, "ready")
    page.javaClass.getMethod("setUrl", String::class.java).invoke(page, address)
    val visit = type.getDeclaredMethod("visit", String::class.java, JSONObject::class.java)
        .apply { isAccessible = true }
    val generation = field("generation").get(surface)
    visit.invoke(surface, "index.html#parser-%C3%A9", null)
    check(page.url == "$address#parser-%C3%A9") { "Opening a section lost its encoded heading" }
    check(field("status").get(surface) == "ready" && field("generation").get(surface) == generation) {
        "A fragment in the loaded report started a new document load"
    }
    println("PASS opening a section reuses the loaded report and preserves its encoded heading")
}

private fun verifyFindPosition() {
    val activity = Activity()
    val events = mutableListOf<String>()
    val surface = CollieWebView(activity, events::add, { _, _, _ -> }, {}, true, readyStartup())
    val page = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    val type = surface.javaClass
    fun put(key: String, value: Any) = type.getDeclaredField(key).apply { isAccessible = true }.set(surface, value)
    put("web", page)
    put("status", "ready")
    val result = type.getDeclaredMethod(
        "publishFindResult", WebView::class.java, Integer.TYPE, Integer.TYPE, java.lang.Boolean.TYPE,
    ).apply { isAccessible = true }
    val find = type.getDeclaredMethod("find", String::class.java, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    fun query(value: String) = find.invoke(surface, value, false)
    query("update")
    val count = events.size
    result.invoke(surface, page, 0, 2, false)
    check(events.size == count) { "A partial count replaced the final Find status" }
    result.invoke(surface, page, 0, 4, true)
    fun matches(active: Int, total: Int) {
        check(events.last().contains("event=find, data={query=update, active=$active, total=$total}")) {
            "Find omitted the match position: ${events.last()}"
        }
    }
    matches(1, 4)
    query("update")
    result.invoke(surface, page, 1, 4, true)
    matches(2, 4)
    query("no match")
    result.invoke(surface, page, -1, 0, true)
    check(events.last().contains("event=find, data={query=no match, active=0, total=0}"))
    query("")
    val cleared = events.size
    result.invoke(surface, page, 0, 4, true)
    check(events.size == cleared) { "A cleared search reported a match" }
    println("PASS Browser Find reports the active match and total, and clears outdated results")
}

private fun verifyCoverAcrossPageReplacement() {
    val activity = Activity()
    val surface = CollieWebView(activity, {}, { _, _, _ -> }, {}, true, readyStartup())
    val type = surface.javaClass
    fun field(name: String) = type.getDeclaredField(name).apply { isAccessible = true }
    val cover = type.getDeclaredMethod("cover", java.lang.Boolean.TYPE, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    val visibility = type.getDeclaredMethod("updateVisibility").apply { isAccessible = true }
    cover.invoke(surface, true, true)

    // Both report and local document loading clear the old page before installing its replacement.
    surface.clear()
    val replacement = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    field("web").set(surface, replacement)
    field("shown").set(surface, true)
    field("status").set(surface, "ready")
    field("layout").set(surface, intArrayOf(0, 0, 390, 600))
    val getVisibility = replacement.javaClass.getMethod("getVisibility")
    visibility.invoke(surface)
    check(getVisibility.invoke(replacement) == android.view.View.GONE) {
        "Replacing the page exposed it under an open overlay"
    }
    cover.invoke(surface, false, false)
    check(getVisibility.invoke(replacement) == android.view.View.VISIBLE) {
        "Closing the overlay did not restore the replacement page"
    }
    println("PASS a replacement Browser page remains covered until Rune closes the overlay")
}

private fun verifySelectionFromPageActions() {
    val activity = Activity()
    val events = mutableListOf<String>()
    val surface = CollieWebView(activity, { events.add(it) }, { _, _, _ -> }, {}, true, readyStartup())
    val type = surface.javaClass
    fun put(name: String, value: Any) = type.getDeclaredField(name).apply { isAccessible = true }
        .set(surface, value)
    val prefix = "/reports/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
    val address = Uri.parse("http://127.0.0.1:9011${prefix}notes.html")
    val scope = type.declaredClasses.first { it.simpleName == "Scope" }
        .getDeclaredConstructor(Uri::class.java, String::class.java).apply { isAccessible = true }
    val page = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    page.javaClass.getMethod("setUrl", String::class.java).invoke(page, address.toString())
    put("scope", scope.newInstance(address, prefix))
    put("web", page)
    put("shown", true)
    put("status", "ready")
    put("reportScript", "return null;")
    put("focusSelection", "excerpt retained when the page lost focus")
    val cover = type.getDeclaredMethod("cover", java.lang.Boolean.TYPE, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    val request = type.getDeclaredMethod("captureSelection").apply { isAccessible = true }
    val finish = page.javaClass.getMethod("completeScript", String::class.java)
    fun capture() = request.invoke(surface)
    cover.invoke(surface, true, false)
    capture()
    finish.invoke(page, "null")
    check(events.last().contains("event=selection, data=excerpt retained when the page lost focus")) {
        "Comment from Page actions lost the selected excerpt"
    }
    capture()
    finish.invoke(page, "null")
    check(events.last().contains("event=selection, data=null")) {
        "A second request reused the previous selection"
    }
    val selectionEvents = events.count { it.contains("event=selection") }
    capture()
    val loading = type.getDeclaredMethod("loading", Uri::class.java, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    val replacement = Uri.parse("http://127.0.0.1:9011${prefix}index.html")
    loading.invoke(surface, replacement, true)
    page.javaClass.getMethod("setUrl", String::class.java).invoke(page, replacement.toString())
    finish.invoke(page, "\"outdated excerpt\"")
    check(events.count { it.contains("event=selection") } == selectionEvents) {
        "Navigating to another page published its previous selection"
    }
    println("PASS Page actions can capture the selected excerpt without reusing a stale selection")
}

private fun verifyPageActionsCover() {
    val activity = Activity()
    val snapshots = mutableListOf<Int>()
    val surface = CollieWebView(activity, {}, { _, _, pixels -> snapshots.add(pixels.size) }, {}, true, readyStartup())
    val type = surface.javaClass
    fun put(name: String, value: Any) = type.getDeclaredField(name).apply { isAccessible = true }
        .set(surface, value)
    val page = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    page.javaClass.getMethod("setWidth", Integer.TYPE).invoke(page, 120)
    page.javaClass.getMethod("setHeight", Integer.TYPE).invoke(page, 180)
    put("web", page)
    put("shown", true)
    put("status", "ready")
    put("layout", intArrayOf(0, 0, 120, 180))
    val cover = type.getDeclaredMethod("cover", java.lang.Boolean.TYPE, java.lang.Boolean.TYPE)
        .apply { isAccessible = true }
    fun setCover(active: Boolean, snapshot: Boolean) = cover.invoke(surface, active, snapshot)
    fun visibility() = page.javaClass.getMethod("getVisibility").invoke(page)
    setCover(true, false)
    check(visibility() == android.view.View.GONE && snapshots.isEmpty()) {
        "Replacing the page with Page actions should hide it without taking a snapshot"
    }
    setCover(true, true)
    check(visibility() == android.view.View.GONE && snapshots == listOf(120 * 180 * 4)) {
        "Moving from Page actions to a dialog should create the still behind the dialog"
    }
    setCover(true, true)
    check(snapshots.size == 1) { "An unchanged dialog cover took another snapshot" }
    setCover(false, false)
    check(visibility() == android.view.View.VISIBLE)
    setCover(true, true)
    check(snapshots.size == 2) { "A new dialog after uncovering needs a fresh snapshot" }
    println("PASS replacing the Browser avoids a still and a subsequent dialog captures one")
}

private fun verifyWorkspaceKeys() {
    val activity = Activity()
    val events = mutableListOf<String>()
    var focusHandoffs = 0
    val keyboard = CollieWebView(activity, { events.add(it) }, { _, _, _ -> }, { focusHandoffs++ }, true, readyStartup())
    val page = WebView::class.java.getConstructor(Activity::class.java).newInstance(activity)
    page.javaClass.getMethod("setFocused", java.lang.Boolean.TYPE).invoke(page, true)
    fun put(key: String, value: Any) {
        keyboard.javaClass.getDeclaredField(key).apply { isAccessible = true }.set(keyboard, value)
    }
    put("web", page)
    put("shown", true)
    put("status", "ready")
    val makeKey = KeyEvent::class.java.getConstructor(Integer.TYPE, Integer.TYPE, Integer.TYPE, Integer.TYPE)
    val chord = KeyEvent.META_CTRL_ON or KeyEvent.META_SHIFT_ON
    fun key(code: Int, mods: Int = chord, repeat: Int = 0, action: Int = KeyEvent.ACTION_DOWN) =
        keyboard.key(makeKey.newInstance(action, code, mods, repeat))

    for ((code, expected) in listOf(
        KeyEvent.KEYCODE_B to "command",
        KeyEvent.KEYCODE_Y to "today",
        KeyEvent.KEYCODE_R to "review",
        KeyEvent.KEYCODE_E to "epic",
        KeyEvent.KEYCODE_K to "finder",
    )) {
        val previous = events.size
        check(key(code)) { "The focused Browser dropped the ${expected} shortcut" }
        check(events.size == previous + 1 && events.last().endsWith("data=${expected}}")) { events }
    }
    check(focusHandoffs == 1)
    val count = events.size
    check(key(KeyEvent.KEYCODE_E, repeat = 3))
    check(!key(KeyEvent.KEYCODE_E, action = KeyEvent.ACTION_UP))
    check(!key(KeyEvent.KEYCODE_E, mods = KeyEvent.META_CTRL_ON))
    put("covered", true)
    check(!key(KeyEvent.KEYCODE_E))
    check(events.size == count)
    println("PASS focused Browser uses shared workspace keys and yields to an open overlay")
}
