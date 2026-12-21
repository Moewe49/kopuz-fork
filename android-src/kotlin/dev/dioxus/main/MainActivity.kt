package dev.dioxus.main

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.graphics.Color
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import com.temidaradev.kopuz.MediaReceiver
import com.temidaradev.kopuz.MediaSessionHelper
import com.temidaradev.kopuz.PlaybackService
import com.temidaradev.kopuz.RendererRecovery
import com.temidaradev.kopuz.YtRefresh

typealias BuildConfig = com.temidaradev.kopuz.BuildConfig

class MainActivity : WryActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        instance = this
        enableEdgeToEdge()
        // Playback + its notification now run through the Media3 PlaybackService;
        // the legacy MediaSessionHelper session is intentionally not created (a
        // second active MediaSession competes for the media notification).
        // MediaSessionHelper.init(this)
        requestNotificationPermission()
        requestBatteryOptimizationExemption(savedInstanceState)
    }

    // Draw under the status/navigation bars and make them transparent so the app's
    // dark background extends edge-to-edge instead of the system's gray bar. The web
    // UI already pads with env(safe-area-inset-*), so content stays clear of the bars.
    private fun enableEdgeToEdge() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.statusBarColor = Color.TRANSPARENT
        // Tint the nav bar to the player-bar colour (#121212) instead of transparent.
        // The WebView is inset above the nav bar (no viewport-fit=cover → env()=0), so
        // a transparent nav bar showed the black window background as a strip below the
        // player bar. Matching it to the bar makes them merge — no black gap.
        window.navigationBarColor = Color.parseColor("#121212")
        // Stop the system painting a translucent gray contrast scrim behind the bars,
        // so the dark UI runs truly edge-to-edge and merges with the in-app header.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isStatusBarContrastEnforced = false
            window.isNavigationBarContrastEnforced = false
        }
        WindowCompat.getInsetsController(window, window.decorView).apply {
            // Dark UI → light (white) status/nav icons.
            isAppearanceLightStatusBars = false
            isAppearanceLightNavigationBars = false
        }
    }

    // Forward hardware/gesture back to Rust, which pops the in-app router or, at the
    // root, backgrounds the app. Deliberately NOT calling super: letting the OS finish
    // the activity would tear down the native runtime and kill playback.
    @Deprecated("Routed to the in-app router instead of finishing the activity.")
    @Suppress("OVERRIDE_DEPRECATION", "DEPRECATION")
    override fun onBackPressed() {
        MediaReceiver.nativeOnAction("back")
    }

    // Tell Rust whether the UI is live. Android suspends the Dioxus executor
    // (and the WebView decipher solver running on it) while the activity is
    // stopped; knowing that, stream resolves skip the solver instead of
    // waiting 5-25 s on it for every background track.
    override fun onStart() {
        super.onStart()
        MediaReceiver.nativeOnAction("ui_visible")
        PlaybackService.onUiVisible(true)
        YtRefresh.onUiVisible(true)
        // If the WebView renderer died while we were away, this decides between
        // restarting the process and (while music plays) keeping it alive.
        RendererRecovery.onActivityStarted(this)
    }

    override fun onStop() {
        MediaReceiver.nativeOnAction("ui_hidden")
        PlaybackService.onUiVisible(false)
        YtRefresh.onUiVisible(false)
        RendererRecovery.onActivityStopped(this)
        super.onStop()
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    companion object {
        private const val PREF_BATTERY_ASKED = "battery_opt_asked"

        @Volatile
        private var instance: MainActivity? = null

        // Called from Rust (systemint::move_task_to_back) when back is pressed at the
        // root route. Marshals onto the UI thread because moveTaskToBack touches the
        // activity from a JNI/worker thread otherwise.
        @JvmStatic
        fun moveToBack() {
            val act = instance ?: return
            act.runOnUiThread { act.moveTaskToBack(true) }
        }
    }

    private fun requestNotificationPermission() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED
            ) {
                ActivityCompat.requestPermissions(
                    this,
                    arrayOf(Manifest.permission.POST_NOTIFICATIONS),
                    1001
                )
            }
        }
    }

    // Ask at most once: a recreated activity (savedInstanceState != null), an app that
    // is already exempt, or a user who has already seen the prompt all skip it.
    private fun requestBatteryOptimizationExemption(savedInstanceState: Bundle?) {
        if (savedInstanceState != null) return
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.M) return
        val prefs = getSharedPreferences("kopuz_prefs", MODE_PRIVATE)
        if (prefs.getBoolean(PREF_BATTERY_ASKED, false)) return
        val pm = getSystemService(POWER_SERVICE) as PowerManager
        if (pm.isIgnoringBatteryOptimizations(packageName)) return
        prefs.edit().putBoolean(PREF_BATTERY_ASKED, true).apply()
        try {
            val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
                data = Uri.parse("package:$packageName")
            }
            startActivity(intent)
        } catch (_: Exception) {}
    }
}
