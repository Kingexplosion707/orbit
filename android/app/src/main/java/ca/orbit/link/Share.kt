package ca.orbit.link

import android.app.Activity
import android.app.PendingIntent
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.service.quicksettings.TileService
import android.widget.Toast

private fun Activity.say(t: String) = Toast.makeText(applicationContext, t, Toast.LENGTH_SHORT).show()

/** "Send to PC" in the share sheet. */
class ShareActivity : Activity() {
    @Suppress("DEPRECATION")
    override fun onCreate(b: Bundle?) {
        super.onCreate(b)
        val files: List<Uri> = if (intent.action == Intent.ACTION_SEND_MULTIPLE) intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM) ?: emptyList()
        else listOfNotNull(intent.getParcelableExtra(Intent.EXTRA_STREAM))
        val text = intent.getStringExtra(Intent.EXTRA_TEXT)
        when {
            !Core.paired -> { say("Pair with your PC first"); startActivity(Intent(this, MainActivity::class.java)) }
            files.isNotEmpty() -> {
                if (!Core.connected) LinkService.start(this)
                // Never hand out our own private files if another app names them.
                val ok = files.filter { it.scheme == "content" && it.authority?.startsWith(packageName) != true }.count(Core::sendUri)
                say(if (ok == 0) "Could not read that file" else if (Core.connected) "Sending to ${Core.pc}" else "Will send when ${Core.pc} is reachable")
            }
            text != null && Core.connected -> { Core.send("Clip") { put("text", text) }; say("On ${Core.pc}'s clipboard") }
            else -> say("${Core.pc} is not connected")
        }
        finish()
    }
}

/** Android only lets the app in front read the clipboard, so this appears for a moment. */
class ClipActivity : Activity() {
    private var done = false
    override fun onWindowFocusChanged(focus: Boolean) {
        if (!focus || done) return
        done = true
        val t = getSystemService(ClipboardManager::class.java).primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this)?.toString()
        when {
            t.isNullOrEmpty() -> say("The clipboard is empty")
            !Core.connected -> say("The PC is not connected")
            else -> { Core.send("Clip") { put("text", t) }; say("On ${Core.pc}'s clipboard") }
        }
        finish()
    }
}

class ClipTile : TileService() {
    @Suppress("DEPRECATION")
    override fun onClick() {
        val i = Intent(this, ClipActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= 34) startActivityAndCollapse(PendingIntent.getActivity(this, 2, i, PendingIntent.FLAG_IMMUTABLE)) else startActivityAndCollapse(i)
    }
}
