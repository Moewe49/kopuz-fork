package com.temidaradev.kopuz

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.webkit.CookieManager

/**
 * Per-profile handling of Android's process-global WebView cookie jar.
 *
 * [CookieManager] holds ONE jar for the whole app, but every kopuz profile has its
 * own YouTube account. [YtLogin] (fresh sign-in) and [YtRefresh] (keepalive) both
 * read that jar, so it must never keep another profile's login around. This object
 * swaps the jar's content for a given cookie header ("" = just empty it).
 *
 * Only the cookies the app itself stored are available (the `music.youtube.com`
 * view of the jar), so they are restored as `.youtube.com` cookies; whether Google
 * keeps rotating such a restored session is device-tested (fallback: re-login).
 */
object YtSession {
    private const val TAG = "YtSession"
    private const val ORIGIN = "https://music.youtube.com"
    // Chromium caps cookie lifetime at 400 days; without it a restored cookie
    // would be a session cookie and vanish when the app process dies.
    private const val MAX_AGE_S = 34560000L

    private val main = Handler(Looper.getMainLooper())

    /**
     * Replace the jar with [cookieHeader] ("name=value; name2=value2") and then
     * run [onDone] on the main thread. An empty header only clears the jar.
     */
    fun replaceJar(cookieHeader: String, onDone: () -> Unit = {}) {
        main.post {
            val cm = CookieManager.getInstance()
            cm.removeAllCookies { _ ->
                for (part in cookieHeader.split(";")) {
                    val pair = part.trim()
                    val eq = pair.indexOf('=')
                    if (eq <= 0) continue
                    cm.setCookie(ORIGIN, cookieLine(pair.substring(0, eq), pair))
                }
                cm.flush()
                Log.i(TAG, "jar replaced (${cookieHeader.length} chars)")
                onDone()
            }
        }
    }

    // `__Host-` cookies must stay host-only (no Domain); everything else is a
    // youtube.com-wide cookie like the original.
    private fun cookieLine(name: String, pair: String): String =
        if (name.startsWith("__Host-")) {
            "$pair; Path=/; Secure; Max-Age=$MAX_AGE_S"
        } else {
            "$pair; Domain=.youtube.com; Path=/; Secure; SameSite=None; Max-Age=$MAX_AGE_S"
        }

    /**
     * Called from Rust when the jar was found to hold another profile's login:
     * put the active profile's own cookies back (or empty the jar), then make the
     * keepalive WebView re-pull. Skipped while a sign-in dialog is open — that
     * dialog owns the jar until it closes.
     */
    @JvmStatic
    fun restoreAndRefresh(context: Context, cookieHeader: String) {
        main.post {
            if (YtLogin.active) {
                Log.i(TAG, "sign-in dialog open — not touching the jar")
                return@post
            }
            replaceJar(cookieHeader) { YtRefresh.start(context) }
        }
    }
}
