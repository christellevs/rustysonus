package dev.marielise.rustysonus

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager

/** Keeps the room going while the screen is off or another app is open. */
class RoomService : Service() {
    private var awake: PowerManager.WakeLock? = null
    private var wifi: WifiManager.WifiLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == LEAVE) {
            Core.ask("leave")
            stopSelf()
            return START_NOT_STICKY
        }
        getSystemService(NotificationManager::class.java).createNotificationChannel(NotificationChannel(CHANNEL, "While in a room", NotificationManager.IMPORTANCE_LOW))
        val note = notification(intent?.getStringExtra(TITLE) ?: "RustySonus")
        if (Build.VERSION.SDK_INT >= 30) {
            var type = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
            // Android refuses the microphone type without the permission.
            if (intent?.getBooleanExtra(MIC, false) == true) type = type or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
            startForeground(1, note, type)
        } else {
            startForeground(1, note)
        }
        hold()
        return START_NOT_STICKY
    }

    private fun hold() {
        if (awake == null) {
            awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "rustysonus:room").apply { acquire() }
        }
        if (wifi == null) {
            // WiFi power saving holds packets back for up to a tenth of a second.
            val mode = if (Build.VERSION.SDK_INT >= 29) WifiManager.WIFI_MODE_FULL_LOW_LATENCY else @Suppress("DEPRECATION") WifiManager.WIFI_MODE_FULL_HIGH_PERF
            wifi = applicationContext.getSystemService(WifiManager::class.java).createWifiLock(mode, "rustysonus:room").apply { acquire() }
        }
    }

    private fun notification(title: String): Notification {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val leave = PendingIntent.getService(this, 1, Intent(this, RoomService::class.java).setAction(LEAVE), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.bars)
            .setContentTitle(title)
            .setContentText("You are in the room")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Leave", leave).build())
            .build()
    }

    /** Swiped away from the recent apps. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        Core.ask("leave")
        stopSelf()
    }

    override fun onDestroy() {
        awake?.release()
        wifi?.release()
    }

    companion object {
        private const val CHANNEL = "room"
        private const val LEAVE = "leave"
        private const val TITLE = "title"
        private const val MIC = "mic"

        fun start(c: Context, title: String, mic: Boolean) {
            c.startForegroundService(Intent(c, RoomService::class.java).putExtra(TITLE, title).putExtra(MIC, mic))
        }

        fun stop(c: Context) {
            c.stopService(Intent(c, RoomService::class.java))
        }
    }
}
