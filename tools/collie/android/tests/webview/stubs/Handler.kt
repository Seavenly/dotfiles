package android.os

class Looper

class Handler(@Suppress("UNUSED_PARAMETER") looper: Looper) {
    fun postDelayed(callback: Runnable, delay: Long): Boolean {
        tasks.add(now + delay to callback)
        return true
    }

    fun removeCallbacks(callback: Runnable) {
        tasks.removeAll { (_, queued) -> queued === callback }
    }

    companion object {
        private var now = 0L
        private val tasks = mutableListOf<Pair<Long, Runnable>>()

        @JvmStatic
        fun advanceBy(milliseconds: Long) {
            val end = now + milliseconds
            while (true) {
                val next = tasks.minByOrNull { it.first }?.takeIf { it.first <= end } ?: break
                tasks.remove(next)
                now = next.first
                next.second.run()
            }
            now = end
        }
    }
}
