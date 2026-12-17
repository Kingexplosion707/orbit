package ca.orbit.link

import android.app.Notification
import android.app.RemoteInput
import android.content.ComponentName
import android.content.Intent
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Bundle
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import org.json.JSONArray
import org.json.JSONObject

/** Mirrors notifications and what is playing. */
class Listener : NotificationListenerService() {
    companion object {
        private var live: Listener? = null
        fun resend() { live?.run { all(); playing() } }
        fun act(key: String, index: Int, reply: String) { live?.doAct(key, index, reply) }
        fun dismiss(key: String) { runCatching { live?.cancelNotification(key) } }
        fun media(cmd: String) {
            val t = live?.player?.transportControls ?: return
            when (cmd) {
                "next" -> t.skipToNext()
                "prev" -> t.skipToPrevious()
                "play" -> if (live?.player?.playbackState?.state == PlaybackState.STATE_PLAYING) t.pause() else t.play()
            }
        }
    }

    private var player: MediaController? = null
    private val cb = object : MediaController.Callback() {
        override fun onPlaybackStateChanged(s: PlaybackState?) = playing()
        override fun onMetadataChanged(m: MediaMetadata?) = playing()
        override fun onSessionDestroyed() = playing()
    }
    private val sessions = MediaSessionManager.OnActiveSessionsChangedListener { pick(it ?: emptyList()) }
    private val sent = HashMap<String, Int>()
    private var lastMedia = ""

    override fun onListenerConnected() {
        live = this
        val m = getSystemService(MediaSessionManager::class.java)
        val me = ComponentName(this, Listener::class.java)
        runCatching { m.addOnActiveSessionsChangedListener(sessions, me, Core.main); pick(m.getActiveSessions(me)) }
        resend()
        if (Core.paired && !Core.connected) LinkService.start(this)
    }

    override fun onListenerDisconnected() {
        runCatching { getSystemService(MediaSessionManager::class.java).removeOnActiveSessionsChangedListener(sessions) }
        player?.unregisterCallback(cb)
        player = null
        live = null
    }

    private fun pick(l: List<MediaController>) {
        player?.unregisterCallback(cb)
        player = l.firstOrNull { it.playbackState?.state == PlaybackState.STATE_PLAYING } ?: l.firstOrNull()
        player?.registerCallback(cb, Core.main)
        playing()
    }

    private fun app(pkg: String) = runCatching { packageManager.getApplicationLabel(packageManager.getApplicationInfo(pkg, 0)).toString() }.getOrDefault(pkg.substringAfterLast('.'))

    private fun playing() {
        val p = player
        val m = p?.metadata
        val title = m?.getString(MediaMetadata.METADATA_KEY_TITLE)
        val now: Any = if (title.isNullOrEmpty()) JSONObject.NULL else JSONObject().put("title", title)
            .put("artist", m.getString(MediaMetadata.METADATA_KEY_ARTIST) ?: "").put("app", app(p.packageName)).put("playing", p.playbackState?.state == PlaybackState.STATE_PLAYING)
        if (Core.connected && now.toString() == lastMedia) return
        lastMedia = now.toString()
        Core.send("Media") { put("now", now) }
    }

    private fun all() {
        lastMedia = ""
        sent.clear()
        runCatching { activeNotifications }.getOrNull()?.sortedBy { it.postTime }?.forEach { post(it, true) }
    }

    override fun onNotificationPosted(s: StatusBarNotification) = post(s, false)

    override fun onNotificationRemoved(s: StatusBarNotification) {
        if (sent.remove(s.key) != null) Core.send("NotifGone") { put("key", s.key) }
    }

    private fun post(s: StatusBarNotification, old: Boolean) {
        val n = s.notification
        if (!Core.connected || s.packageName == packageName) return
        val skip = Notification.FLAG_ONGOING_EVENT or Notification.FLAG_FOREGROUND_SERVICE or Notification.FLAG_GROUP_SUMMARY or Notification.FLAG_LOCAL_ONLY
        if (n.flags and skip != 0 || n.category == Notification.CATEGORY_TRANSPORT || n.category == Notification.CATEGORY_CALL) return
        val x = n.extras
        val title = (x.getCharSequence(Notification.EXTRA_CONVERSATION_TITLE) ?: x.getCharSequence(Notification.EXTRA_TITLE))?.toString() ?: ""
        val text = (x.getCharSequence(Notification.EXTRA_BIG_TEXT)?.takeIf { it.isNotBlank() } ?: x.getCharSequence(Notification.EXTRA_TEXT))?.toString()?.take(2000) ?: ""
        if (title.isEmpty() && text.isEmpty()) return
        val hash = (title + "\n" + text).hashCode()
        if (sent.put(s.key, hash) == hash) return
        val r = Ranking().takeIf { runCatching { currentRanking.getRanking(s.key, it) }.getOrDefault(false) }
        val quiet = old || (r != null && (r.importance < android.app.NotificationManager.IMPORTANCE_DEFAULT || !r.matchesInterruptionFilter()))
        val acts = JSONArray()
        n.actions?.forEach { acts.put(JSONObject().put("title", it.title?.toString() ?: "").put("reply", it.remoteInputs?.any { i -> i.allowFreeFormInput } == true)) }
        Core.send("Notif") {
            put("key", s.key).put("app", app(s.packageName)).put("pkg", s.packageName).put("title", title).put("text", text)
            put("time", s.postTime).put("actions", acts).put("silent", quiet)
        }
    }

    private fun doAct(key: String, index: Int, reply: String) {
        val a = runCatching { getActiveNotifications(arrayOf(key)) }.getOrNull()?.firstOrNull()?.notification?.actions?.getOrNull(index) ?: return
        val i = Intent()
        a.remoteInputs?.takeIf { reply.isNotEmpty() }?.let { inputs ->
            RemoteInput.addResultsToIntent(inputs, i, Bundle().apply { inputs.forEach { putCharSequence(it.resultKey, reply) } })
        }
        runCatching { a.actionIntent.send(this, 0, i) }
    }
}
