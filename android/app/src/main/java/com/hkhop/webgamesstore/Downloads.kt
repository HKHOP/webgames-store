package com.hkhop.webgamesstore

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import java.lang.ref.WeakReference

/**
 * Keeps track of downloads running in the store backend.
 *
 * While at least one download (game install, extension update or store APK
 * update) is active, a foreground service keeps the process alive if the
 * store window goes to the background. If the user left the store while the
 * download was running, the store activity is closed automatically once the
 * last download finishes — unless the user reopened the store in the
 * meantime.
 */
object DownloadTracker {
  private val lock = Any()
  private var active = 0
  private var backgroundPending = false
  private var storeActivity: WeakReference<MainActivity>? = null

  fun attach(activity: MainActivity) {
    synchronized(lock) { storeActivity = WeakReference(activity) }
  }

  fun detach(activity: MainActivity) {
    synchronized(lock) {
      if (storeActivity?.get() === activity) storeActivity = null
    }
  }

  fun hasActive(): Boolean = synchronized(lock) { active > 0 }

  fun begin(context: Context) {
    val shouldStart: Boolean
    synchronized(lock) {
      active += 1
      shouldStart = active == 1
    }
    if (shouldStart) startService(context.applicationContext)
  }

  fun end(context: Context) {
    var activityToClose: MainActivity? = null
    var shouldStop = false
    synchronized(lock) {
      if (active > 0) active -= 1
      if (active == 0) {
        shouldStop = true
        if (backgroundPending) {
          backgroundPending = false
          activityToClose = storeActivity?.get()
        }
      }
    }
    if (shouldStop) stopService(context.applicationContext)
    val activity = activityToClose
    if (activity != null) {
      activity.runOnUiThread { activity.closeAfterBackgroundDownloads() }
    }
  }

  fun <T> track(context: Context, block: () -> T): T {
    begin(context)
    try {
      return block()
    } finally {
      end(context)
    }
  }

  /** The store window became visible again: cancel any pending auto-close. */
  fun onStoreVisible() {
    synchronized(lock) { backgroundPending = false }
  }

  /** The store window left the foreground while downloads are active. */
  fun onStoreHidden(activity: MainActivity) {
    synchronized(lock) {
      if (active > 0 && storeActivity?.get() === activity) {
        backgroundPending = true
      }
    }
  }

  /**
   * Back was pressed; hide the store window if downloads are still active and
   * arrange auto-close when they finish. Returns false when there is nothing
   * to keep running (the caller can finish the activity normally).
   */
  fun markBackgroundClosed(): Boolean {
    synchronized(lock) {
      if (active <= 0) return false
      backgroundPending = true
      return true
    }
  }

  /** The store task was dismissed from recents; nothing is left to update. */
  fun onStoreTaskRemoved() {
    synchronized(lock) {
      active = 0
      backgroundPending = false
      storeActivity = null
    }
  }

  private fun startService(context: Context) {
    try {
      val intent = Intent(context, DownloadService::class.java)
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
        context.startForegroundService(intent)
      } else {
        context.startService(intent)
      }
    } catch (_: Exception) {
      // Foreground-service start can be refused in edge cases; the download
      // still runs as long as the process is alive.
    }
  }

  private fun stopService(context: Context) {
    try {
      context.stopService(Intent(context, DownloadService::class.java))
    } catch (_: Exception) {}
  }
}

/** Ongoing notification + process priority while downloads run in the background. */
class DownloadService : Service() {
  override fun onCreate() {
    super.onCreate()
    val manager = getSystemService(NotificationManager::class.java)
    if (manager != null) {
      val channel =
          NotificationChannel(CHANNEL_ID, "Downloads", NotificationManager.IMPORTANCE_LOW).apply {
            description = "Game and update downloads running in the background"
            setShowBadge(false)
          }
      manager.createNotificationChannel(channel)
    }
    val openIntent =
        Intent(this, MainActivity::class.java).apply {
          flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
    val pending =
        PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    val notification =
        Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(getString(R.string.app_name))
            .setContentText("Downloading in the background…")
            .setOngoing(true)
            .setContentIntent(pending)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .build()
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      startForeground(
          NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
    } else {
      startForeground(NOTIFICATION_ID, notification)
    }
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int = START_NOT_STICKY

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onTaskRemoved(rootIntent: Intent?) {
    super.onTaskRemoved(rootIntent)
    // The store task was dismissed from recents, which also destroys the
    // WebView running the download bridge call; stop the keep-alive so no
    // stale foreground notification is left behind.
    DownloadTracker.onStoreTaskRemoved()
    stopSelf()
  }

  companion object {
    private const val CHANNEL_ID = "downloads"
    private const val NOTIFICATION_ID = 4211
  }
}
