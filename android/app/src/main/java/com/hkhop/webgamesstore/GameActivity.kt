package com.hkhop.webgamesstore

import android.app.Activity
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Bundle
import android.webkit.WebView
import android.widget.Toast
import org.json.JSONObject
import java.io.File

/**
 * Tracks games currently open in a [GameActivity] so the store's
 * `running_games` command stays truthful without persisted state.
 */
object RunningGames {
  private val activities = HashMap<String, Activity>()

  @Synchronized
  fun add(gameId: String, activity: Activity) {
    activities[gameId] = activity
  }

  @Synchronized
  fun remove(gameId: String, activity: Activity) {
    if (activities[gameId] === activity) activities.remove(gameId)
  }

  @Synchronized fun ids(): List<String> = activities.keys.toList()

  @Synchronized
  fun close(gameId: String) {
    activities[gameId]?.finish()
  }
}

/**
 * Home-screen presence for installed games: Android lets apps pin shortcuts
 * to the launcher, so installing a game also pins a shortcut that opens it
 * straight into its own [GameActivity] (its own task, icon and label) with
 * no store chrome in between — the Android equivalent of a desktop shortcut.
 */
object LauncherShortcuts {
  fun shortcutId(gameId: String): String = "game-$gameId"

  fun pin(activity: Activity, game: JSONObject, gameDir: File) {
    if (Build.VERSION.SDK_INT < 26) return
    val manager = activity.getSystemService(ShortcutManager::class.java) ?: return
    if (!manager.isRequestPinShortcutSupported) return
    val intent =
        GameActivity.intent(activity, game).addFlags(
            Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
    val builder =
        ShortcutInfo.Builder(activity, shortcutId(game.optString("id")))
            .setShortLabel(game.optString("name").ifEmpty { "Game" })
            .setIntent(intent)
    shortcutIcon(activity, gameDir)?.let { builder.setIcon(it) }
    val callback =
        PendingIntent.getBroadcast(
            activity,
            game.optString("id").hashCode(),
            Intent(activity, ShortcutPinReceiver::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    try {
      manager.requestPinShortcut(builder.build(), callback.intentSender)
    } catch (_: Exception) {
      // Pinning is best-effort (some launchers decline); Play still works.
    }
  }

  fun remove(context: android.content.Context, gameId: String) {
    if (Build.VERSION.SDK_INT < 26) return
    val manager = context.getSystemService(ShortcutManager::class.java) ?: return
    try {
      // Only dynamic shortcuts can be removed by the app; launcher-pinned
      // ones belong to the launcher, and their intent lands in GameActivity,
      // which reports the missing install instead of launching anything.
      manager.removeDynamicShortcuts(listOf(shortcutId(gameId)))
    } catch (_: Exception) {}
  }

  private fun shortcutIcon(context: android.content.Context, gameDir: File): Icon? {
    val iconFile = File(gameDir, "icon.png")
    val bitmap: Bitmap? =
        if (iconFile.isFile) {
          try {
            BitmapFactory.decodeFile(iconFile.path)
          } catch (_: Exception) {
            null
          }
        } else {
          null
        }
    val source =
        bitmap
            ?: try {
              val drawable = context.packageManager.getApplicationIcon(context.packageName)
              val b = Bitmap.createBitmap(192, 192, Bitmap.Config.ARGB_8888)
              val canvas = Canvas(b)
              drawable.setBounds(0, 0, 192, 192)
              drawable.draw(canvas)
              b
            } catch (_: Exception) {
              null
            }
    if (source == null) return null
    val scaled =
        if (source.width == 192 && source.height == 192) {
          source
        } else {
          Bitmap.createScaledBitmap(source, 192, 192, true)
        }
    return Icon.createWithBitmap(scaled)
  }
}

/** Receives the launcher's pinned-shortcut confirmation broadcast. */
class ShortcutPinReceiver : android.content.BroadcastReceiver() {
  override fun onReceive(context: android.content.Context, intent: Intent) {}
}

/**
 * A single installed game running as its own app: opened from the store's
 * Play button or from its home-screen shortcut, in its own task, with the
 * game's catalog extensions injected (see [ExtensionRuntime]).
 */
class GameActivity : Activity() {
  private var gameId: String = ""
  private var webView: WebView? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    gameId = intent.getStringExtra(EXTRA_GAME_ID).orEmpty()
    val url = intent.getStringExtra(EXTRA_URL).orEmpty()
    val name = intent.getStringExtra(EXTRA_NAME).orEmpty()
    val folder = intent.getStringExtra(EXTRA_FOLDER).orEmpty()
    if (name.isNotEmpty()) title = name

    val backend = StoreBackend(this)
    if (gameId.isEmpty() || !backend.isInstalled(gameId)) {
      Toast.makeText(this, "This game is no longer installed.", Toast.LENGTH_LONG).show()
      finish()
      return
    }
    // Resolve the URL from the installed record, not the (stale) shortcut.
    val installed = backend.findInstalled(gameId)
    val target = installed?.optString("url")?.takeIf { it.isNotEmpty() } ?: url
    val gameDir =
        if (folder.isNotEmpty()) {
          File(backend.gamesDir, folder)
        } else {
          File(backend.gamesDir, installed?.optString("folder") ?: "")
        }
    val extensions = installed?.optJSONArray("extensions")

    val web = GameView.create(this, target, ExtensionRuntime.load(gameDir, extensions))
    webView = web

    // No close cross: the game is its own app now, so it owns the whole
    // screen. Leaving it is the system Back button (or switching apps).
    setContentView(web)
    RunningGames.add(gameId, this)
  }

  @Deprecated("Deprecated in Java")
  override fun onBackPressed() {
    val web = webView
    if (web != null && web.canGoBack()) {
      web.goBack()
    } else {
      super.onBackPressed()
    }
  }

  override fun onDestroy() {
    RunningGames.remove(gameId, this)
    webView?.destroy()
    webView = null
    super.onDestroy()
  }

  companion object {
    const val EXTRA_GAME_ID = "gameId"
    const val EXTRA_URL = "url"
    const val EXTRA_NAME = "name"
    const val EXTRA_FOLDER = "folder"

    fun intent(context: android.content.Context, game: JSONObject): Intent =
        Intent(context, GameActivity::class.java).apply {
          putExtra(EXTRA_GAME_ID, game.optString("id"))
          putExtra(EXTRA_URL, game.optString("url"))
          putExtra(EXTRA_NAME, game.optString("name"))
          putExtra(EXTRA_FOLDER, game.optString("folder"))
        }
  }
}
