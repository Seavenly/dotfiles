package dev.collie.prototype

import java.util.concurrent.CancellationException

// Each check or download owns its own cancellation flag. A later retry
// cannot revive an earlier transfer or accept its installer session.
internal class UpdateAttempt {
    @Volatile var cancelled = false
        private set

    fun cancel() { cancelled = true }

    fun checkActive() {
        if (cancelled) throw CancellationException()
    }

    // Run on the UI thread, serialized with cancellation and Activity teardown.
    fun <T> complete(result: Result<T>, discard: (T) -> Unit, deliver: (Result<T>) -> Unit) {
        if (cancelled) result.onSuccess(discard) else deliver(result)
    }
}
