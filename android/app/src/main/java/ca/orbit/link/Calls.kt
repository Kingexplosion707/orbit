package ca.orbit.link

import android.Manifest
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.telephony.TelephonyManager

/** Reports ringing, answered and ended calls. */
object Calls : BroadcastReceiver() {
    private var on: Context? = null

    fun watch(c: Context) {
        if (on != null || !Phone.can(Manifest.permission.READ_PHONE_STATE)) return
        c.registerReceiver(this, IntentFilter(TelephonyManager.ACTION_PHONE_STATE_CHANGED))
        on = c
    }
    fun stop() { on?.let { runCatching { it.unregisterReceiver(this) } }; on = null }

    override fun onReceive(c: Context, i: Intent) {
        val state = when (i.getStringExtra(TelephonyManager.EXTRA_STATE)) {
            TelephonyManager.EXTRA_STATE_RINGING -> "ringing"
            TelephonyManager.EXTRA_STATE_OFFHOOK -> "active"
            else -> "idle"
        }
        @Suppress("DEPRECATION") val number = i.getStringExtra(TelephonyManager.EXTRA_INCOMING_NUMBER)
        // Android sends this twice; the first copy lacks the number.
        if (number == null && state == "ringing" && Phone.can(Manifest.permission.READ_CALL_LOG)) return
        Core.work.execute { Core.send("Call") { put("state", state).put("number", number ?: "").put("name", Phone.name(number ?: "")) } }
    }
}
