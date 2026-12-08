package com.temidaradev.kopuz

import android.app.Activity
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.util.Log
import android.view.ViewGroup
import android.webkit.WebView
import android.widget.Toast

/**
 * Keeps a dying WebView renderer from taking the whole app (and playback) down.
 *
 * Every WebView in the process shares ONE renderer. When Android kills it (lmkd
 * under memory pressure, a WebView update, a crash) Chromium checks that EVERY
 * WebView's `WebViewClient.onRenderProcessGone` returned `true`; if even one did
 * not, it kills the whole app process ("kill (OOM or update) wasn't handled by
 * all associated webviews, killing application") — including the Media3
 * [PlaybackService] foreground service that is playing music.
 *
 * So every client in the app overrides `onRenderProcessGone`:
 *  - helper WebViews ([PotMinter], [YtRefresh], [YtLogin]) just discard the dead
 *    view ([discardHelperWebView]) and re-create it on next use;
 *  - the main UI WebView (wry's generated `RustWebViewClient`, patched by
 *    `android-src/patch_webview_client.py`) calls [onMainRendererGone].
 *
 * Recovery for the main UI WebView — why a process restart, and when:
 * the Dioxus UI cannot be re-attached to a fresh WebView in-process (the WebView
 * is created once by wry's native `create` and finishing/recreating the activity
 * tears the native runtime down — see MainActivity.onBackPressed — which kills
 * playback). The only real recovery is a fresh process. But restarting kills
 * [PlaybackService] too, so:
 *  - renderer dies while music is ACTIVE  -> keep the process (playback keeps
 *    running from the service; only the screen is blank). Tell the user once
 *    when the app is in front; restart as soon as playback goes idle
 *    ([onPlaybackMaybeIdle], called by PlaybackService) while the UI is visible.
 *  - renderer dies while nothing plays   -> restart right away if the UI is in
 *    front, otherwise on the next [onActivityStarted] (a background activity
 *    may not be allowed to launch anything).
 * The restart goes through [RestartActivity] (separate `:restart` process, so it
 * survives killing ours), and a 60 s guard stops a restart loop if the renderer
 * dies again immediately.
 *
 * All state is touched on the main thread only (WebViewClient callbacks, activity
 * lifecycle and Media3 listeners all run there).
 */
object RendererRecovery {
    private const val TAG = "RendererRecovery"
    private const val PREFS = "kopuz_prefs"
    private const val KEY_LAST_RESTART = "renderer_restart_at"
    private const val MIN_RESTART_GAP_MS = 60_000L
    // Playback state flickers around track changes; look again a moment later
    // before deciding that nothing is playing.
    private const val IDLE_RECHECK_MS = 2_500L

    private val main = Handler(Looper.getMainLooper())

    private var rendererGone = false
    private var toldUser = false
    private var visibleActivity: Activity? = null

    private val recheck = Runnable { evaluate("playback idle") }

    /** Main UI WebView's renderer died (called from the patched RustWebViewClient). */
    @JvmStatic
    fun onMainRendererGone(didCrash: Boolean) {
        main.post {
            Log.w(TAG, "main WebView renderer gone (crashed=$didCrash) — keeping process alive")
            rendererGone = true
            evaluate("renderer gone")
        }
    }

    /** MainActivity.onStart. */
    @JvmStatic
    fun onActivityStarted(activity: Activity) {
        visibleActivity = activity
        if (rendererGone) evaluate("activity started")
    }

    /** MainActivity.onStop. */
    @JvmStatic
    fun onActivityStopped(activity: Activity) {
        if (visibleActivity === activity) visibleActivity = null
    }

    /** PlaybackService: paused / ended / stopped / handover released. Cheap when the renderer is fine. */
    @JvmStatic
    fun onPlaybackMaybeIdle() {
        if (!rendererGone) return
        main.removeCallbacks(recheck)
        main.postDelayed(recheck, IDLE_RECHECK_MS)
    }

    /** A helper WebView (PotMinter / YtRefresh / YtLogin) lost its renderer: drop the dead view. */
    @JvmStatic
    fun discardHelperWebView(view: WebView) {
        try {
            (view.parent as? ViewGroup)?.removeView(view)
            view.destroy()
        } catch (e: Exception) {
            Log.w(TAG, "destroying dead helper WebView failed: $e")
        }
    }

    private fun evaluate(why: String) {
        if (!rendererGone) return
        // Not in front: nothing to show, and a background launch may be blocked.
        // onActivityStarted re-evaluates when the user comes back.
        val activity = visibleActivity ?: return
        if (PlaybackService.isActive()) {
            Log.i(TAG, "UI renderer gone but playback is active ($why) — deferring restart")
            if (!toldUser) {
                toldUser = true
                Toast.makeText(
                    activity,
                    "The screen crashed. Music keeps playing; pause it to reload the app.",
                    Toast.LENGTH_LONG,
                ).show()
            }
            return
        }
        restart(activity, why)
    }

    private fun restart(activity: Activity, why: String) {
        val prefs = activity.getSharedPreferences(PREFS, Activity.MODE_PRIVATE)
        val now = System.currentTimeMillis()
        val last = prefs.getLong(KEY_LAST_RESTART, 0L)
        if (now - last in 0 until MIN_RESTART_GAP_MS) {
            // The renderer died again right after a restart: don't loop.
            Log.e(TAG, "renderer died again within ${MIN_RESTART_GAP_MS / 1000}s of a restart — not restarting")
            Toast.makeText(
                activity,
                "The screen keeps crashing. Please restart the app.",
                Toast.LENGTH_LONG,
            ).show()
            rendererGone = false
            return
        }
        // commit(), not apply(): we kill the process right below.
        prefs.edit().putLong(KEY_LAST_RESTART, now).commit()

        val launch = activity.packageManager.getLaunchIntentForPackage(activity.packageName)
        if (launch == null) {
            Log.e(TAG, "no launch intent — cannot restart")
            return
        }
        launch.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        Log.w(TAG, "restarting app process to recover the UI ($why)")
        try {
            val restart = Intent(activity, RestartActivity::class.java)
                .putExtra(RestartActivity.EXTRA_LAUNCH, launch)
            activity.startActivity(restart)
        } catch (e: Exception) {
            Log.e(TAG, "could not start RestartActivity: $e")
            return
        }
        // The :restart process launches the app again; take this one (and with it
        // the dead WebView) down right away.
        Process.killProcess(Process.myPid())
    }
}
