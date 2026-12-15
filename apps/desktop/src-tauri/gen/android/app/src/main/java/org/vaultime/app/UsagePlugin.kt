// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

package org.vaultime.app

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.util.Base64
import android.webkit.WebView
import androidx.core.content.IntentCompat
import androidx.core.content.PackageManagerCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.ByteArrayOutputStream
import java.util.concurrent.Executors

@InvokeArg
class EventsArgs {
  var fromMs: Long = 0
  var toMs: Long = 0
  var packages: Array<String> = arrayOf()
}

@InvokeArg
class IconArgs {
  var packageName: String = ""
  var sizePx: Int = 0
}

/**
 * What the core asks of Android about play: usage access, the usage
 * history, the apps that can be games and their icons.
 */
@TauriPlugin
class UsagePlugin(private val activity: Activity) : Plugin(activity) {
  // Commands come in on the UI thread, which ten days of history or a
  // hundred launcher apps would hold up.
  private val background = Executors.newSingleThreadExecutor()

  override fun load(webView: WebView) {
    UsageJournalWorker.schedule(activity.applicationContext)
    PhoneSyncWorker.schedule(activity.applicationContext)
    PhoneSyncWorker.watchClosing(activity.applicationContext)
    // A start the log missed, as after Vaultime was stopped, or a set it
    // did not hear.
    ClockNotes.note(activity.applicationContext, ClockLog.Heard.LOOK)
  }

  /** Runs `work` off the UI thread and answers the core even when it fails. */
  private fun inBackground(invoke: Invoke, work: () -> Unit) {
    background.execute {
      try {
        work()
      } catch (error: Exception) {
        invoke.reject(error.message ?: error.javaClass.name)
      }
    }
  }

  @Command
  fun access(invoke: Invoke) {
    invoke.resolve(JSObject().put("granted", UsageHistory.hasAccess(activity)))
  }

  /** Opens the page of Android's settings where usage access is given. */
  @Command
  fun openAccessSettings(invoke: Invoke) {
    val ofThisApp = Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS, Uri.parse("package:${activity.packageName}"))
    try {
      activity.startActivity(ofThisApp)
    } catch (_: ActivityNotFoundException) {
      // Some phones only open the list of every app.
      activity.startActivity(Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS))
    }
    invoke.resolve()
  }

  /**
   * Opens App info of Vaultime, whose menu allows the restricted settings
   * that Android 15 and later hold back from an app installed from a file,
   * usage access among them.
   */
  @Command
  fun openAppInfo(invoke: Invoke) {
    activity.startActivity(
      Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${activity.packageName}")),
    )
    invoke.resolve()
  }

  /**
   * The id Android gives every app of Vaultime's signer for this user on this
   * phone, which stays when Vaultime is installed again. The core keeps only
   * a keyed hash of it.
   */
  @Command
  fun appId(invoke: Invoke) {
    val id = Settings.Secure.getString(activity.contentResolver, Settings.Secure.ANDROID_ID)
    val answer = JSObject()
    // A phone that gives none leaves it out.
    id?.let { answer.put("id", it) }
    invoke.resolve(answer)
  }

  /**
   * Which start of the phone this is, by Android's count of them, with the
   * wall clock and the time since that start read together, so the core
   * can follow a clock set between two reads.
   */
  @Command
  fun clock(invoke: Invoke) {
    val clocks = JSObject()
      .put("wallMs", System.currentTimeMillis())
      .put("sinceBootMs", SystemClock.elapsedRealtime())
    // A phone that keeps no count leaves it out, and the core follows nothing.
    UsageHistory.bootCount(activity)?.let { clocks.put("boot", it) }
    invoke.resolve(clocks)
  }

  /** Notes the phone's clock in the clock log, where the core found it missing. */
  @Command
  fun noteClock(invoke: Invoke) {
    ClockNotes.note(activity.applicationContext, ClockLog.Heard.LOOK)
    invoke.resolve()
  }

  /**
   * Whether Android pauses Vaultime once it stays unopened for a few months,
   * which stops the daily copy of the usage history. An answer that does not
   * come in time fails the call, so it never holds a thread of the core.
   */
  @Command
  fun pausesWhenUnused(invoke: Invoke) = inBackground(invoke) {
    val pauses = PauseCheck.pauses(Build.VERSION.SDK_INT, PAUSE_CHECK_TIMEOUT_MS) {
      PackageManagerCompat.getUnusedAppRestrictionsStatus(activity)
    }
    invoke.resolve(JSObject().put("pauses", pauses))
  }

  /** Opens the switch that lets Android pause Vaultime, or Vaultime's page where a phone lacks it. */
  @Command
  fun openPauseSettings(invoke: Invoke) {
    try {
      activity.startActivity(IntentCompat.createManageUnusedAppRestrictionsIntent(activity, activity.packageName))
    } catch (_: RuntimeException) {
      // Thrown where the feature is missing or no settings page takes the intent.
      activity.startActivity(
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${activity.packageName}")),
      )
    }
    invoke.resolve()
  }

  @Command
  fun events(invoke: Invoke) {
    val args = invoke.parseArgs(EventsArgs::class.java)
    inBackground(invoke) {
      val events = JSArray()
      UsageHistory.read(activity, args.fromMs, args.toMs, args.packages.toSet()).forEach { events.put(it) }
      invoke.resolve(JSObject().put("events", events))
    }
  }

  /** The apps the launcher shows, with whether they call themselves a game. */
  @Command
  fun apps(invoke: Invoke) = inBackground(invoke) {
    val manager = activity.packageManager
    val launcher = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
    val apps = JSArray()
    val seen = mutableSetOf<String>()
    val found = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
      manager.queryIntentActivities(launcher, PackageManager.ResolveInfoFlags.of(0))
    } else {
      @Suppress("DEPRECATION")
      manager.queryIntentActivities(launcher, 0)
    }
    for (info in found) {
      val app = info.activityInfo.applicationInfo
      if (app.packageName == activity.packageName || !seen.add(app.packageName)) {
        continue
      }
      apps.put(
        JSObject()
          .put("package", app.packageName)
          .put("label", info.loadLabel(manager).toString())
          .put("game", isGame(app)),
      )
    }
    invoke.resolve(JSObject().put("apps", apps))
  }

  /** An app's icon as a square PNG, base64. */
  @Command
  fun icon(invoke: Invoke) {
    val args = invoke.parseArgs(IconArgs::class.java)
    inBackground(invoke) { drawIcon(invoke, args) }
  }

  private fun drawIcon(invoke: Invoke, args: IconArgs) {
    val drawable = try {
      activity.packageManager.getApplicationIcon(args.packageName)
    } catch (_: PackageManager.NameNotFoundException) {
      invoke.reject("no app ${args.packageName}")
      return
    }
    val size = args.sizePx
    val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
    drawable.setBounds(0, 0, size, size)
    drawable.draw(Canvas(bitmap))
    val png = ByteArrayOutputStream()
    bitmap.compress(Bitmap.CompressFormat.PNG, PNG_QUALITY, png)
    invoke.resolve(JSObject().put("png", Base64.encodeToString(png.toByteArray(), Base64.NO_WRAP)))
  }

  @Suppress("DEPRECATION")
  private fun isGame(app: ApplicationInfo): Boolean =
    app.category == ApplicationInfo.CATEGORY_GAME || (app.flags and ApplicationInfo.FLAG_IS_GAME) != 0

  private companion object {
    // How long the check whether Android pauses Vaultime waits for androidx,
    // which answers at once from Android 12 on.
    const val PAUSE_CHECK_TIMEOUT_MS = 5_000L
  }
}
