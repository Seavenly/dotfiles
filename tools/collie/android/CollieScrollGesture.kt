package dev.collie.prototype

import android.view.MotionEvent
import android.view.VelocityTracker
import android.os.SystemClock
import kotlin.math.abs

internal class CollieScrollGesture(
    private val release: (Float, Float, Float, Float, Float) -> Unit,
    private val reportSample: (Int, Long, Float) -> Unit,
) {
    private var tracker: VelocityTracker? = null
    private var startX = 0f
    private var startY = 0f
    private var recentY = 0f
    private var movedAt = 0L
    private var traceUntil = 0L

    fun trace(enabled: Boolean) {
        traceUntil = if (enabled) SystemClock.uptimeMillis() + 15_000L else 0L
    }

    fun reset() {
        tracker?.recycle()
        tracker = null
    }

    private fun sample(y: Float, time: Long) {
        if (abs(y - recentY) >= 1f) {
            recentY = y
            movedAt = time
        }
    }

    fun observe(event: MotionEvent) {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) {
            startX = event.x
            startY = event.y
        }
        if (traceUntil > 0L && SystemClock.uptimeMillis() < traceUntil) {
            for (index in 0 until event.historySize) {
                reportSample(MotionEvent.ACTION_MOVE,
                    event.getHistoricalEventTime(index) - event.downTime,
                    event.getHistoricalY(index) - startY)
            }
            reportSample(event.actionMasked, event.eventTime - event.downTime, event.y - startY)
        }
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                reset()
                if (event.getToolType(0) != MotionEvent.TOOL_TYPE_FINGER) return
                recentY = startY
                movedAt = event.eventTime
                tracker = VelocityTracker.obtain().also { it.addMovement(event) }
            }
            MotionEvent.ACTION_MOVE -> {
                val tracking = tracker ?: return
                for (index in 0 until event.historySize) {
                    sample(event.getHistoricalY(index), event.getHistoricalEventTime(index))
                }
                sample(event.y, event.eventTime)
                tracking.addMovement(event)
            }
            MotionEvent.ACTION_UP -> {
                val tracking = tracker ?: return
                val moving = event.eventTime - movedAt <= 90L
                tracking.addMovement(event)
                tracking.computeCurrentVelocity(1000)
                val velocity = if (moving) tracking.getYVelocity(event.getPointerId(0)) else 0f
                release(startX, startY, event.x, event.y, velocity)
                reset()
            }
            MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> reset()
        }
    }
}
