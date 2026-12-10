package dev.collie.prototype

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.os.IBinder

/** Retains the shared Collie alert connection while Android keeps the task in Recents. */
class CollieAlertService : Service() {
    override fun onCreate() {
        super.onCreate()
        System.loadLibrary("collie")
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val attached = attachCollieAlertService()
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "Background connection", NotificationManager.IMPORTANCE_LOW)
                .apply { setShowBadge(false) },
        )
        val open = PendingIntent.getActivity(
            this, 0,
            Intent(this, CollieActivity::class.java)
                .setAction(Intent.ACTION_MAIN)
                .addCategory(Intent.CATEGORY_LAUNCHER)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(CollieNotificationDelivery.smallIcon(this))
            .setContentTitle("Listening for agent completions")
            .setContentText("Open Collie to manage Phone alerts.")
            .setContentIntent(open)
            .setOngoing(true)
            .setShowWhen(false)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .build()
        try {
            startForeground(NOTIFICATION_ID, notification)
        } catch (_: SecurityException) {
            if (attached) detachCollieAlertService()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (attached) {
            current = this
        } else {
            stopSelf(startId)
        }
        return START_NOT_STICKY
    }

    fun dispatchCollieBackgroundAlert(raw: String) {
        CollieNotificationDelivery.enqueue(applicationContext, raw)
    }

    override fun onDestroy() {
        if (current === this) current = null
        detachCollieAlertService()
        super.onDestroy()
    }

    private external fun attachCollieAlertService(): Boolean
    private external fun detachCollieAlertService()

    companion object {
        private const val CHANNEL = "collie-background"
        private const val NOTIFICATION_ID = 3147
        private var current: CollieAlertService? = null
        internal val running: Boolean get() = current != null
    }
}
