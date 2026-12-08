package com.temidaradev.kopuz

import android.app.Activity
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.Process
import android.util.Log

/**
 * Relaunches the app after [RendererRecovery] killed the main process.
 *
 * Declared in the manifest with `android:process=":restart"` so it lives in its
 * own process: it is started by the main process just before that dies, and then
 * starts the real launcher intent (new task, old task cleared) from a process
 * that is still alive and visible — the same trick as JakeWharton's ProcessPhoenix.
 * It shows nothing (translucent theme) and ends itself immediately.
 */
class RestartActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val launch: Intent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(EXTRA_LAUNCH, Intent::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra<Intent>(EXTRA_LAUNCH)
        }
        if (launch != null) {
            try {
                startActivity(launch)
            } catch (e: Exception) {
                Log.e("RestartActivity", "relaunch failed: $e")
            }
        }
        finish()
        // Nothing left to do in this helper process.
        Process.killProcess(Process.myPid())
    }

    companion object {
        const val EXTRA_LAUNCH = "kopuz_launch_intent"
    }
}
