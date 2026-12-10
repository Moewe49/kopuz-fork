package com.temidaradev.kopuz

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.datasource.ResolvingDataSource
import androidx.media3.datasource.TransferListener
import androidx.media3.datasource.cache.CacheDataSource
import androidx.media3.datasource.cache.CacheWriter
import androidx.media3.datasource.cache.LeastRecentlyUsedCacheEvictor
import androidx.media3.datasource.cache.SimpleCache
import androidx.media3.database.StandaloneDatabaseProvider
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import androidx.media3.session.MediaStyleNotificationHelper
import org.json.JSONArray
import java.io.File
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Native Android playback via Media3 ExoPlayer inside a MediaSessionService.
 *
 * Kopuz drives the queue + resolves stream URLs in Rust, but the ACTUAL playback
 * must live in a MediaSessionService so it survives the app being backgrounded —
 * the wry/Dioxus event loop (and the old cpal-driven auto-advance) is suspended by
 * Android when the Activity is Stopped. ExoPlayer + MediaSessionService natively
 * handle background playback, gapless auto-advance, next/prev, the media
 * notification/lock-screen, audio focus and becoming-noisy — none of which depend
 * on the UI loop. See docs/android-exoplayer-background-playback-plan.md.
 *
 * Rust → Kotlin: the `cmd*` static methods (called over JNI).
 * Kotlin → Rust: the `native*` external methods (Player.Listener forwards events).
 */
class PlaybackService : MediaSessionService() {

    private var mediaSession: MediaSession? = null

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
        val player = ExoPlayer.Builder(this)
            // USAGE_MEDIA + focus handling → Samsung stops "AudioHardening"-muting us,
            // and calls/other media duck/pause us correctly.
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(C.USAGE_MEDIA)
                    .setContentType(C.AUDIO_CONTENT_TYPE_MUSIC)
                    .build(),
                /* handleAudioFocus = */ true
            )
            .setHandleAudioBecomingNoisy(true)
            // Start playing again quickly after a seek.
            //
            // Media3's defaults are written for video: 2500ms of buffer before
            // playback starts, and 5000ms before it RESUMES after a rebuffer.
            // A seek empties the buffer, so it counts as a rebuffer — which is
            // why skipping forward sat silent for five to six seconds. Measured
            // on device, the decoder was back in RUNNING four milliseconds after
            // the seek; the rest was ExoPlayer deliberately waiting.
            //
            // Opus at ~150 kbps needs a fraction of what a video stream does, so
            // these come down to something a listener won't sit through
            // (500 ms of Opus is ~10 KB; the head cache + prefetch below take
            // the connect cost out of upcoming items, so the wait is only
            // this buffer). The min/max stay large: a deep buffer is what carries playback through
            // Doze and a screen that has been off for a while.
            .setLoadControl(
                DefaultLoadControl.Builder()
                    .setBufferDurationsMs(
                        DefaultLoadControl.DEFAULT_MIN_BUFFER_MS,
                        DefaultLoadControl.DEFAULT_MAX_BUFFER_MS,
                        /* bufferForPlaybackMs = */ 500,
                        /* bufferForPlaybackAfterRebufferMs = */ 1_500,
                    )
                    .build()
            )
            // Hold a partial CPU wake lock + WiFi lock WHILE PLAYING so Doze
            // (screen off for a while) can't throttle the network/CPU — without
            // this, streaming + the look-ahead refills stalled after the screen
            // slept and playback stopped after a few songs. Needs WAKE_LOCK
            // (declared in the manifest).
            .setWakeMode(C.WAKE_MODE_NETWORK)
            .setMediaSourceFactory(DefaultMediaSourceFactory(cachingDataSourceFactory(this)))
            .build()

        player.addListener(object : Player.Listener {
            override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
                applyVolume(player)
                safeNative { nativeOnTransition(mediaItem?.mediaId ?: "", player.currentMediaItemIndex, reason) }
                refreshNotification()
            }

            override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                // Any pause (notification, lock screen, headset, focus loss, sleep
                // timer) ends the intent to play → nothing to bridge any more.
                if (!playWhenReady) {
                    releaseBridge()
                    RendererRecovery.onPlaybackMaybeIdle()
                }
                // The end-of-track sleep timer paused us at the end of an item:
                // one-shot, so the next track plays normally once resumed.
                if (reason == Player.PLAY_WHEN_READY_CHANGE_REASON_END_OF_MEDIA_ITEM) {
                    player.setPauseAtEndOfMediaItems(false)
                }
            }

            override fun onIsPlayingChanged(isPlaying: Boolean) {
                // Audio is flowing again → ExoPlayer's own wake lock is back; drop the bridge.
                if (isPlaying) releaseBridge()
                safeNative { nativeOnState(isPlaying, player.currentPosition, knownDuration(player)) }
                // Tick only while playing; this final push above carries the paused position.
                positionTicker.removeCallbacks(positionTick)
                if (isPlaying) positionTicker.postDelayed(positionTick, POSITION_TICK_MS)
                refreshNotification()
            }

            override fun onPlaybackStateChanged(state: Int) {
                // An EMPTY playlist "ending" is our own cmdClear (Rust stops the old
                // track before it resolves the new one), never a song finishing.
                // That ENDED reached the engine after the new track was already
                // playing, and the engine read it as the end of the new one-track
                // queue → autoradio replaced the song the user had just picked.
                if (state == Player.STATE_ENDED && player.mediaItemCount > 0) {
                    // Hold the CPU BEFORE handing over to Rust: the engine now
                    // seeds autoradio / recovers the window over the network.
                    holdBridge("ended")
                    safeNative { nativeOnEnded() }
                }
                if (state == Player.STATE_ENDED || state == Player.STATE_IDLE) {
                    RendererRecovery.onPlaybackMaybeIdle()
                }
                refreshNotification()
            }

            override fun onPlayerError(error: PlaybackException) {
                // The player is IDLE now (no wake lock) while Rust re-resolves or skips.
                holdBridge("error ${error.errorCode}")
                safeNative { nativeOnError(player.currentMediaItem?.mediaId ?: "", error.errorCode) }
            }
        })

        mediaSession = MediaSession.Builder(this, player).build()
        INSTANCE = this
        // Apply anything queued before the service finished starting.
        pending?.let { it(player) }
        pending = null

        // The position ticker (see positionTick) is started from onIsPlayingChanged(true).
    }

    // The Rust JNI callbacks (nativeOn*) only exist when the app process loaded
    // the native lib. Android can restart THIS foreground service standalone
    // (after killing the process) WITHOUT the Activity that loads the lib, so a
    // nativeOn* call then throws UnsatisfiedLinkError and used to CRASH the
    // service in a loop (the "playback stops / app restarts"). Guard every
    // native call; on the first failure the service is orphaned (no Rust to
    // drive it) → shut it down cleanly rather than crash-loop.
    @Volatile private var nativeBroken = false
    private inline fun safeNative(block: () -> Unit) {
        if (nativeBroken) return
        try {
            block()
        } catch (e: UnsatisfiedLinkError) {
            nativeBroken = true
            try { positionTicker.removeCallbacks(positionTick) } catch (_: Exception) {}
            try { stopSelf() } catch (_: Exception) {}
        }
    }

    // --- Bridge wake lock -------------------------------------------------
    // ExoPlayer's WAKE_MODE_NETWORK holds the CPU + WiFi only while READY/
    // BUFFERING with playWhenReady (Media3 ExoPlayerImpl.updateWakeAndWifiLock):
    // on STATE_ENDED / STATE_IDLE (error, cleared timeline) both are released
    // at once. Those are exactly the moments the Rust engine has network work
    // to do before audio can resume — seed the end-of-queue autoradio, refill
    // an under-filled window, re-resolve a dead URL. A foreground service does
    // NOT keep the CPU awake, so with the screen off the device suspended
    // mid-handover and the next song only started once the user woke the
    // phone. This short, time-bounded lock bridges that gap; it is dropped as
    // soon as audio flows again (ExoPlayer's own lock takes over), on a user
    // pause/stop, or after BRIDGE_TIMEOUT_MS at the latest.
    private var bridgeWake: PowerManager.WakeLock? = null
    private var bridgeWifi: WifiManager.WifiLock? = null
    private val bridgeTimeout = Runnable {
        releaseBridge()
        RendererRecovery.onPlaybackMaybeIdle()
    }

    private fun holdBridge(reason: String) {
        try {
            val wake = bridgeWake ?: getSystemService(PowerManager::class.java)
                ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "kopuz:handover")
                ?.also { it.setReferenceCounted(false); bridgeWake = it }
            // acquire(timeout) re-arms the timeout on every call (not ref-counted).
            wake?.acquire(BRIDGE_TIMEOUT_MS)
            @Suppress("DEPRECATION") // same mode ExoPlayer's WifiLockManager uses
            val wifi = bridgeWifi ?: (applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager)
                ?.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "kopuz:handover")
                ?.also { it.setReferenceCounted(false); bridgeWifi = it }
            wifi?.acquire()
            positionTicker.removeCallbacks(bridgeTimeout)
            positionTicker.postDelayed(bridgeTimeout, BRIDGE_TIMEOUT_MS)
            Log.i(TAG, "handover lock held ($reason)")
        } catch (e: Exception) {
            Log.w(TAG, "handover lock failed: $e")
        }
    }

    private fun releaseBridge() {
        positionTicker.removeCallbacks(bridgeTimeout)
        val held = bridgeWake?.isHeld == true || bridgeWifi?.isHeld == true
        try { bridgeWake?.let { if (it.isHeld) it.release() } } catch (_: Exception) {}
        try { bridgeWifi?.let { if (it.isHeld) it.release() } } catch (_: Exception) {}
        if (held) Log.i(TAG, "handover lock released")
    }

    private val positionTicker = Handler(Looper.getMainLooper())
    private val positionTick = object : Runnable {
        override fun run() {
            mediaSession?.player?.let {
                safeNative { nativeOnState(it.isPlaying, it.currentPosition, knownDuration(it)) }
            }
            // Reschedule only while playing so a paused player doesn't wake Rust over JNI.
            if (mediaSession?.player?.isPlaying == true) positionTicker.postDelayed(this, POSITION_TICK_MS)
        }
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? =
        mediaSession

    // CRITICAL for background playback: this app drives ExoPlayer directly (no
    // MediaController connects), so Media3's automatic foreground promotion
    // never triggered — the process stayed CACHED and Samsung froze it after a
    // few songs (engine thread suspended → look-ahead stopped refilling →
    // playback died). We foreground the service OURSELVES, immediately, so the
    // OS keeps the process (and the native engine thread) alive in the
    // background. startForeground here also satisfies the 5s deadline of
    // startForegroundService BEFORE ExoPlayer buffers the network URL.
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        goForeground()
        super.onStartCommand(intent, flags, startId)
        // NOT sticky: playback is driven by the Rust engine in the app process.
        // A standalone service restart (after the OS kills the process) has no
        // Rust — it can't refill/advance and its native callbacks would crash.
        // Let it stay dead; reopening the app relaunches everything cleanly.
        return START_NOT_STICKY
    }

    private fun goForeground() {
        try {
            ServiceCompat.startForeground(
                this,
                NOTIF_ID,
                buildNotification(),
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q)
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                else 0,
            )
        } catch (e: Exception) {
            e.printStackTrace()
        }
    }

    /** Re-post the notification so its title/state track the current song. */
    private fun refreshNotification() {
        if (INSTANCE == null) return
        try {
            val mgr = getSystemService(NotificationManager::class.java)
            mgr?.notify(NOTIF_ID, buildNotification())
        } catch (_: Exception) {}
    }

    private fun buildNotification(): android.app.Notification {
        val meta = mediaSession?.player?.mediaMetadata
        val open = packageManager.getLaunchIntentForPackage(packageName)?.let {
            PendingIntent.getActivity(
                this, 0, it,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        }
        val b = NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentTitle(meta?.title ?: "Kopuz")
            .setContentText(meta?.artist ?: "")
            .setOngoing(true)
            .setContentIntent(open)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
        mediaSession?.let { b.setStyle(MediaStyleNotificationHelper.MediaStyle(it)) }
        return b.build()
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val ch = NotificationChannel(
                CHANNEL_ID,
                "Playback",
                NotificationManager.IMPORTANCE_LOW,
            ).apply { setShowBadge(false) }
            getSystemService(NotificationManager::class.java)?.createNotificationChannel(ch)
        }
    }

    // Keep playing when the task is swiped away (a real music app doesn't stop).
    override fun onTaskRemoved(rootIntent: Intent?) {
        // no-op: don't stopSelf; playback continues via the foreground service.
    }

    override fun onDestroy() {
        positionTicker.removeCallbacks(positionTick)
        releaseBridge()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        mediaSession?.run {
            player.release()
            release()
        }
        mediaSession = null
        cancelPrefetch()
        if (INSTANCE === this) INSTANCE = null
        RendererRecovery.onPlaybackMaybeIdle()
        super.onDestroy()
    }

    companion object {
        @Volatile private var INSTANCE: PlaybackService? = null
        // A command that arrived before onCreate finished; replayed once the player exists.
        @Volatile private var pending: ((Player) -> Unit)? = null
        private val main = Handler(Looper.getMainLooper())
        private const val POSITION_TICK_MS = 500L
        private const val TAG = "KopuzPlayback"
        // Upper bound for one handover (autoradio fetch + stream resolve take a
        // few seconds; this leaves room for a slow mobile network). Far below
        // the 2h "excessive wake lock" threshold of Android vitals.
        private const val BRIDGE_TIMEOUT_MS = 60_000L
        private const val NOTIF_ID = 1001
        private const val CHANNEL_ID = "kopuz_playback"
        // ReplayGain factor (<= 1, attenuation only) travels in each item's metadata extras.
        private const val GAIN_EXTRA = "kopuz_replay_gain"
        // The user's volume, kept apart from the per-track ReplayGain factor.
        @Volatile private var userVolume = 1f

        /** Effective player volume = user volume x the current item's ReplayGain factor. */
        private fun applyVolume(p: Player) {
            val gain = p.currentMediaItem?.mediaMetadata?.extras?.getFloat(GAIN_EXTRA, 1f) ?: 1f
            p.volume = (userVolume * gain).coerceIn(0f, 1f)
        }

        // --- Rust → Kotlin commands (called over JNI) ----------------------

        /** Start the service (if needed) and play `itemsJson` from `startIndex`/`positionMs`. */
        @JvmStatic
        fun cmdPlay(context: Context, itemsJson: String, startIndex: Int, positionMs: Long) {
            val items = parseItems(itemsJson)
            ensureStarted(context)
            onPlayer { p ->
                p.setMediaItems(items, startIndex, positionMs.coerceAtLeast(0))
                p.prepare()
                p.playWhenReady = true
                prefetchUpcoming(p)
            }
        }

        /** Append freshly-resolved look-ahead items to the end of the playlist. The
         *  engine only ever sends NEW tracks (it tracks how far it has resolved), so
         *  a plain append keeps the rolling window without disturbing played items. */
        @JvmStatic
        fun cmdSetUpcoming(itemsJson: String) {
            val items = parseItems(itemsJson)
            if (items.isEmpty()) return
            onPlayer { p ->
                p.addMediaItems(items)
                prefetchUpcoming(p)
            }
        }

        /** Replace everything AFTER the currently-playing item with `itemsJson`
         *  (used when shuffle is toggled). The current item is untouched, so it
         *  keeps playing with no re-buffer; only the upcoming tail changes. An
         *  empty list just trims the stale upcoming items. */
        @JvmStatic
        fun cmdReplaceUpcoming(itemsJson: String) {
            val items = parseItems(itemsJson)
            onPlayer { p ->
                val from = p.currentMediaItemIndex + 1
                if (from in 1 until p.mediaItemCount) {
                    p.removeMediaItems(from, p.mediaItemCount)
                }
                if (items.isNotEmpty()) p.addMediaItems(items)
                prefetchUpcoming(p)
            }
        }

        /** Drop the upcoming items whose mediaId (= Rust queue index) is
         *  >= minMediaId. Upcoming items are appended in ascending index order,
         *  so everything from the first such item on goes; the current item and
         *  the ones before it keep playing / stay buffered. */
        @JvmStatic
        fun cmdTrimUpcomingFrom(minMediaId: Int) = onPlayer { p ->
            val start = p.currentMediaItemIndex + 1
            var cut = -1
            for (i in start until p.mediaItemCount) {
                val id = p.getMediaItemAt(i).mediaId.toIntOrNull() ?: continue
                if (id >= minMediaId) {
                    cut = i
                    break
                }
            }
            if (cut >= 0) p.removeMediaItems(cut, p.mediaItemCount)
        }

        /** Clear the current timeline so the OLD song stops instantly (position
         *  0, not playing) while the new track is being resolved — otherwise the
         *  previous song kept playing for the multi-second resolve and the timer
         *  didn't reset. cmdPlay repopulates it once resolved. */
        @JvmStatic fun cmdClear() = onPlayer {
            // The timeline is empty (IDLE, no ExoPlayer wake lock) until Rust
            // has resolved the new track and calls cmdPlay — keep the CPU up.
            INSTANCE?.holdBridge("clear")
            cancelPrefetch()
            it.clearMediaItems()
        }

        @JvmStatic fun cmdPause() = onPlayer {
            INSTANCE?.releaseBridge()
            it.playWhenReady = false
        }
        @JvmStatic fun cmdResume() = onPlayer { it.playWhenReady = true }
        /** End-of-track sleep timer: pause when the current item finishes (media3
         *  ExoPlayer.setPauseAtEndOfMediaItems). A manual skip does not trigger it. */
        @JvmStatic fun cmdSetPauseAtEnd(enabled: Boolean) =
            onPlayer { (it as? ExoPlayer)?.setPauseAtEndOfMediaItems(enabled) }
        @JvmStatic fun cmdNext() = onPlayer { if (it.hasNextMediaItem()) it.seekToNextMediaItem() }
        @JvmStatic fun cmdPrev() = onPlayer { it.seekToPreviousMediaItem() }
        @JvmStatic fun cmdSeek(positionMs: Long) = onPlayer { it.seekTo(positionMs) }
        @JvmStatic fun cmdSetVolume(volume: Float) = onPlayer {
            userVolume = volume.coerceIn(0f, 1f)
            applyVolume(it)
        }

        @JvmStatic
        fun cmdStop(context: Context) {
            onPlayer {
                INSTANCE?.releaseBridge()
                cancelPrefetch()
                it.stop()
            }
            try {
                context.stopService(Intent(context, PlaybackService::class.java))
            } catch (_: Exception) {}
        }

        /**
         * True while the user's intent to play is being served: audio buffering/
         * playing, or the short ended/error handover to Rust (bridge lock held).
         * False when paused, stopped or the service is gone. Main thread only
         * (the player lives there); from any other thread it errs on "active" so
         * callers never kill a playing app. Used by [RendererRecovery] to decide
         * whether restarting the app process would cut off music.
         */
        @JvmStatic
        fun isActive(): Boolean {
            val svc = INSTANCE ?: return false
            val p = svc.mediaSession?.player ?: return false
            if (Looper.myLooper() != Looper.getMainLooper()) return true
            if (!p.playWhenReady) return false
            val state = p.playbackState
            return state == Player.STATE_READY ||
                state == Player.STATE_BUFFERING ||
                svc.bridgeWake?.isHeld == true
        }

        /** Current playback position in ms (or -1 if no player). Polled by Rust for the UI. */
        @JvmStatic
        fun cmdPosition(): Long =
            INSTANCE?.mediaSession?.player?.let {
                if (Looper.myLooper() == Looper.getMainLooper()) it.currentPosition else -1L
            } ?: -1L

        // --- Kotlin → Rust callbacks (implemented in Rust via JNI) ---------

        @JvmStatic external fun nativeOnTransition(mediaId: String, index: Int, reason: Int)
        @JvmStatic external fun nativeOnState(isPlaying: Boolean, positionMs: Long, durationMs: Long)
        @JvmStatic external fun nativeOnEnded()
        @JvmStatic external fun nativeOnError(mediaId: String, errorCode: Int)

        /** Real media duration once ExoPlayer knows it, else 0. Track metadata
         *  often lacks a duration (e.g. YT search results), so this feeds the
         *  Rust side the authoritative value for the progress bar + seek max. */
        private fun knownDuration(p: Player): Long =
            p.duration.let { if (it == C.TIME_UNSET || it < 0) 0L else it }

        // --- helpers -------------------------------------------------------

        /**
         * Data sources for ExoPlayer that always send a Range header to googlevideo.
         *
         * googlevideo throttles any request WITHOUT a Range header to roughly the
         * stream's own bitrate. Measured 2026-12-09 on one VISIONOS URL (itag 251,
         * 161 kbps): no Range header 32 kB/s, "Range: bytes=0-" 9.9 MB/s. ExoPlayer
         * leaves the header out when it reads from position 0 with no length, so
         * every track started throttled and played at the edge of its download:
         * the spinner came back every few seconds. A seek or a retry sends a Range
         * header, which is why it sometimes recovered on its own.
         *
         * Only googlevideo hosts are touched; radio/Icecast servers may not like ranges.
         */
        @androidx.annotation.OptIn(markerClass = [UnstableApi::class])
        private fun rangedDataSourceFactory(context: Context): DataSource.Factory {
            val upstream = DefaultDataSource.Factory(context, DefaultHttpDataSource.Factory())
            return ResolvingDataSource.Factory(upstream) { spec -> withOpenRange(spec) }
        }

        @androidx.annotation.OptIn(markerClass = [UnstableApi::class])
        private fun withOpenRange(spec: DataSpec): DataSpec {
            val host = spec.uri.host ?: return spec
            val isGoogleVideo = host == "googlevideo.com" || host.endsWith(".googlevideo.com")
            val needsRange = spec.position == 0L && spec.length == C.LENGTH_UNSET.toLong()
            if (!isGoogleVideo || !needsRange || spec.httpRequestHeaders.containsKey("Range")) {
                return spec
            }
            return spec.withAdditionalHeaders(mapOf("Range" to "bytes=0-"))
        }

        // --- Head cache + prefetch -----------------------------------------
        // googlevideo URLs expire and change per resolve, so cached bytes are
        // filed under the item's customCacheKey ("yt:<videoId>:<itag>") instead
        // of the URL. Only items WITH a key are cached (see KeyRoutingDataSource);
        // radio and local files bypass the cache entirely.
        private const val HEAD_CACHE_BYTES = 64L * 1024 * 1024
        private const val HEAD_PREFETCH_BYTES = 256L * 1024
        private const val PREFETCH_COUNT = 3
        private val cacheLock = Any()
        private var headCache: SimpleCache? = null
        private var headCacheFactoryInstance: CacheDataSource.Factory? = null

        /** One process-wide cache factory; SimpleCache must exist once per directory. */
        @androidx.annotation.OptIn(markerClass = [UnstableApi::class])
        private fun headCacheFactory(context: Context): CacheDataSource.Factory =
            synchronized(cacheLock) {
                headCacheFactoryInstance ?: run {
                    val app = context.applicationContext
                    val cache = headCache ?: SimpleCache(
                        File(app.cacheDir, "exo-head"),
                        LeastRecentlyUsedCacheEvictor(HEAD_CACHE_BYTES),
                        StandaloneDatabaseProvider(app),
                    ).also { headCache = it }
                    CacheDataSource.Factory()
                        .setCache(cache)
                        .setUpstreamDataSourceFactory(rangedDataSourceFactory(app))
                        .setFlags(CacheDataSource.FLAG_IGNORE_CACHE_ON_ERROR)
                        .also { headCacheFactoryInstance = it }
                }
            }

        /** Player data source: cached for items with a cache key, plain upstream otherwise. */
        @androidx.annotation.OptIn(markerClass = [UnstableApi::class])
        private fun cachingDataSourceFactory(context: Context): DataSource.Factory {
            val cached = headCacheFactory(context)
            val plain = rangedDataSourceFactory(context)
            return DataSource.Factory {
                KeyRoutingDataSource(cached.createDataSource(), plain.createDataSource())
            }
        }

        private class PrefetchTask(val key: String, val uri: Uri) {
            @Volatile var cancelled = false
            @Volatile var writer: CacheWriter? = null
        }

        private val prefetchTasks = ArrayList<PrefetchTask>()
        private val prefetchExecutor: ExecutorService by lazy {
            Executors.newSingleThreadExecutor { r ->
                Thread(r, "kopuz-prefetch").apply { isDaemon = true }
            }
        }

        /** Warm the cache with the first bytes of the next few keyed upcoming items. Main thread. */
        private fun prefetchUpcoming(p: Player) {
            val svc = INSTANCE ?: return
            var queued = 0
            var i = p.currentMediaItemIndex + 1
            while (i < p.mediaItemCount && queued < PREFETCH_COUNT) {
                val cfg = p.getMediaItemAt(i).localConfiguration
                val key = cfg?.customCacheKey
                if (cfg != null && !key.isNullOrEmpty()) {
                    enqueuePrefetch(svc.applicationContext, key, cfg.uri)
                    queued++
                }
                i++
            }
        }

        private fun enqueuePrefetch(context: Context, key: String, uri: Uri) {
            val task = PrefetchTask(key, uri)
            synchronized(prefetchTasks) {
                if (prefetchTasks.any { it.key == key }) return
                prefetchTasks.add(task)
            }
            try {
                prefetchExecutor.execute { runPrefetch(context, task) }
            } catch (e: Exception) {
                Log.w(TAG, "prefetch enqueue failed: $e")
                synchronized(prefetchTasks) { prefetchTasks.remove(task) }
            }
        }

        @androidx.annotation.OptIn(markerClass = [UnstableApi::class])
        private fun runPrefetch(context: Context, task: PrefetchTask) {
            var ok = false
            try {
                if (task.cancelled) return
                val spec = DataSpec.Builder()
                    .setUri(task.uri)
                    .setPosition(0)
                    .setLength(HEAD_PREFETCH_BYTES)
                    .setKey(task.key)
                    .build()
                val writer = CacheWriter(
                    headCacheFactory(context).createDataSource(),
                    spec,
                    /* temporaryBuffer = */ null,
                    /* progressListener = */ null,
                )
                task.writer = writer
                if (task.cancelled) return
                writer.cache()
                ok = true
            } catch (e: Exception) {
                if (!task.cancelled) Log.w(TAG, "prefetch failed for ${task.key}: $e")
            } finally {
                // Finished keys stay queued (no repeat); failed/cancelled ones may retry.
                if (!ok) synchronized(prefetchTasks) { prefetchTasks.remove(task) }
            }
        }

        /** Cancel queued and in-flight prefetches (clear/stop/destroy). Never blocks. */
        private fun cancelPrefetch() {
            val snapshot = synchronized(prefetchTasks) {
                ArrayList(prefetchTasks).also { prefetchTasks.clear() }
            }
            for (t in snapshot) {
                t.cancelled = true
                try { t.writer?.cancel() } catch (e: Exception) { Log.w(TAG, "prefetch cancel: $e") }
            }
        }

        private fun ensureStarted(context: Context) {
            if (INSTANCE != null) return
            val intent = Intent(context, PlaybackService::class.java)
            try {
                // startForegroundService (NOT plain startService): the service's
                // onStartCommand calls startForeground() IMMEDIATELY (before
                // ExoPlayer buffers the network URL), so it satisfies the 5s
                // deadline AND the process becomes a real foreground service.
                // Plain startService left it CACHED → Samsung froze it after a
                // few songs and playback died. First play is always from the
                // foregrounded app, so starting the FGS is allowed.
                androidx.core.content.ContextCompat.startForegroundService(context, intent)
            } catch (e: Exception) {
                e.printStackTrace()
            }
        }

        /** Run `block` on the ExoPlayer on the main thread; queue it if the service isn't up yet. */
        private fun onPlayer(block: (Player) -> Unit) {
            val inst = INSTANCE
            if (inst == null) {
                // Chain onto any existing pending command so none are lost.
                val prev = pending
                pending = { p -> prev?.invoke(p); block(p) }
                return
            }
            main.post {
                inst.mediaSession?.player?.let(block)
            }
        }

        private fun parseItems(json: String): List<MediaItem> {
            val out = ArrayList<MediaItem>()
            try {
                val arr = JSONArray(json)
                for (i in 0 until arr.length()) {
                    val o = arr.getJSONObject(i)
                    val url = o.optString("url")
                    if (url.isEmpty()) continue
                    val metaBuilder = MediaMetadata.Builder()
                        .setTitle(o.optString("title"))
                        .setArtist(o.optString("artist"))
                        .setAlbumTitle(o.optString("album"))
                    val art = o.optString("artworkUrl")
                    if (art.isNotEmpty()) metaBuilder.setArtworkUri(Uri.parse(art))
                    if (o.has("gain")) {
                        val gain = o.optDouble("gain", 1.0).toFloat()
                        if (gain.isFinite() && gain in 0f..1f) {
                            metaBuilder.setExtras(Bundle().apply { putFloat(GAIN_EXTRA, gain) })
                        }
                    }
                    val dur = o.optLong("durationMs", 0L)
                    val itemBuilder = MediaItem.Builder()
                        .setMediaId(o.optString("mediaId"))
                        .setUri(url)
                        .setMediaMetadata(metaBuilder.build())
                    val cacheKey = o.optString("cacheKey")
                    if (cacheKey.isNotEmpty()) itemBuilder.setCustomCacheKey(cacheKey)
                    out.add(itemBuilder.build())
                    // dur is carried in metadata by ExoPlayer once loaded; kept in JSON for Rust.
                    if (dur < 0) { /* placeholder to keep dur referenced */ }
                }
            } catch (e: Exception) {
                e.printStackTrace()
            }
            return out
        }
    }
}

/**
 * Sends specs that carry a cache key (DataSpec.key, set by ExoPlayer from
 * MediaItem.customCacheKey) through the cache and everything else straight to
 * the plain upstream, so radio streams and local files are never written to disk.
 */
@androidx.annotation.OptIn(markerClass = [UnstableApi::class])
private class KeyRoutingDataSource(
    private val cached: DataSource,
    private val plain: DataSource,
) : DataSource {
    private var active: DataSource? = null

    override fun addTransferListener(transferListener: TransferListener) {
        cached.addTransferListener(transferListener)
        plain.addTransferListener(transferListener)
    }

    override fun open(dataSpec: DataSpec): Long {
        val ds = if (dataSpec.key.isNullOrEmpty()) plain else cached
        active = ds
        return ds.open(dataSpec)
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int =
        active?.read(buffer, offset, length) ?: C.RESULT_END_OF_INPUT

    override fun getUri(): Uri? = active?.uri

    override fun getResponseHeaders(): Map<String, List<String>> =
        active?.responseHeaders ?: emptyMap()

    override fun close() {
        try {
            active?.close()
        } finally {
            active = null
        }
    }
}
