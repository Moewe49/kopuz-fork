package com.temidaradev.kopuz

import android.annotation.TargetApi
import android.app.Dialog
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient

/**
 * In-app YouTube/Google sign-in for Android.
 *
 * Desktop drives a real browser over CDP to mint + refresh the rotating YT
 * cookies; a phone has no such browser, so we host a WebView ourselves, let the
 * user sign in, and read the resulting cookies straight out of Android's
 * CookieManager. Those cookies feed the exact same `persist_yt_session` path the
 * desktop browser-login uses, and the in-app HTTP keepalive then keeps them warm.
 *
 * Gotcha handled here: Google refuses sign-in inside an *embedded* WebView
 * ("this browser or app may not be secure") when it detects the `; wv` WebView
 * UA marker or a UA that contradicts the WebView's Client Hints. We use the
 * WebView's own UA without the WebView markers (see [signInUserAgent]); the
 * cookies we capture are the same ones the app's YT backend needs.
 */
object YtLogin {
    private const val TAG = "YtLogin"

    // Implemented in Rust (player::systemint::android). Empty string = cancelled.
    @JvmStatic external fun nativeOnYtCookies(cookies: String)

    @Volatile private var finished = false

    /** True while the sign-in dialog is open; it owns the global cookie jar then. */
    @Volatile var active = false
        private set

    private const val DESKTOP_UA =
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 " +
            "(KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36"
    private const val SIGNIN_URL =
        "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmusic.youtube.com%2F"

    /**
     * [fresh]: start from a signed-out Google WebView. The cookie jar is global
     * and shared by all profiles, so it is emptied first (and put back if the user
     * cancels) — otherwise Google would sign in as whichever profile logged in last.
     */
    /**
     * The WebView's own UA minus the WebView markers (`; wv`, `Version/4.0`).
     * A fixed desktop string contradicts the Client Hints the WebView sends
     * (Android, mobile, its real Chromium version), and Google rejects that
     * mismatch as "this browser or app may not be secure". Falls back to the
     * fixed string if the default UA cannot be read.
     */
    private fun signInUserAgent(context: Context): String = try {
        android.webkit.WebSettings.getDefaultUserAgent(context)
            .replace("; wv", "")
            .replace(" Version/4.0", "")
            .takeIf { it.contains("Chrome/") } ?: DESKTOP_UA
    } catch (e: Exception) {
        Log.w(TAG, "default user agent unavailable: ${e.message}")
        DESKTOP_UA
    }

    @JvmStatic
    fun start(context: Context, fresh: Boolean) {
        Handler(Looper.getMainLooper()).post { showDialog(context, fresh) }
    }

    private fun showDialog(context: Context, fresh: Boolean) {
        finished = false
        active = true

        val web = WebView(context)
        web.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            userAgentString = signInUserAgent(context)
        }

        val cookies = CookieManager.getInstance()
        cookies.setAcceptCookie(true)
        cookies.setAcceptThirdPartyCookies(web, true)
        // What the jar held before a fresh sign-in wiped it, for a cancel.
        val previousJar = if (fresh) (cookies.getCookie("https://music.youtube.com") ?: "") else ""

        val dialog = Dialog(context, android.R.style.Theme_Black_NoTitleBar_Fullscreen)
        dialog.setContentView(
            web,
            ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            ),
        )
        dialog.setCancelable(true)
        dialog.setOnDismissListener {
            active = false
            // Defer: dismiss() can run from inside the WebViewClient callbacks below
            // (onPageFinished / onRenderProcessGone); destroying the WebView from its
            // own callback is unsafe, so let the callback return first.
            Handler(Looper.getMainLooper()).post { web.destroy() }
            // If the user backed out before we captured a session, report a cancel
            // so the Rust side stops waiting.
            if (!finished) {
                finished = true
                nativeOnYtCookies("")
                // Nothing captured: give the jar back to the profile that owned it.
                if (fresh) YtSession.restoreAndRefresh(context, previousJar)
            }
        }

        web.webViewClient = object : WebViewClient() {
            // Shared renderer died: returning true keeps the app (and playback) alive.
            // The sign-in page is dead too, so close the dialog; the dismiss listener
            // destroys the view and reports a cancel to Rust.
            @TargetApi(Build.VERSION_CODES.O)
            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                Log.w(TAG, "renderer gone (crashed=${detail.didCrash()}) — closing sign-in")
                dialog.dismiss()
                return true
            }

            override fun onPageFinished(view: WebView, url: String) {
                if (finished) return
                cookies.flush()
                val jar = cookies.getCookie("https://music.youtube.com") ?: ""
                // We're signed in once the persistent YT auth cookie is present.
                // (__Secure-3PSID is the youtube.com session cookie; __Secure-3PAPISID
                // is what the app hashes for SAPISIDHASH auth.)
                val signedIn = url.contains("music.youtube.com") &&
                    jar.contains("__Secure-3PSID") &&
                    jar.contains("__Secure-3PAPISID")
                if (signedIn) {
                    finished = true
                    nativeOnYtCookies(jar)
                    dialog.dismiss()
                }
            }
        }

        dialog.show()
        if (fresh) {
            cookies.removeAllCookies { _ ->
                WebStorage.getInstance().deleteAllData()
                web.loadUrl(SIGNIN_URL)
            }
        } else {
            web.loadUrl(SIGNIN_URL)
        }
    }
}
