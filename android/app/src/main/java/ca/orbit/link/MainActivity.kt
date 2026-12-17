package ca.orbit.link

import android.Manifest.permission as P
import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.content.res.ColorStateList
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

object Ui {
    val BG = Color.parseColor("#161B26")
    val CARD = Color.parseColor("#202736")
    val INK = Color.parseColor("#F4EFE6")
    val DIM = Color.parseColor("#A3ADC0")
    val HOT = Color.parseColor("#FF8A4C")
    fun dp(c: Context, n: Int) = (n * c.resources.displayMetrics.density).toInt()
    fun text(c: Context, t: String, size: Float, color: Int = INK, bold: Boolean = false) = TextView(c).apply {
        text = t; textSize = size; setTextColor(color); if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        setLineSpacing(0f, 1.12f)
    }
    fun box(c: Context, color: Int, r: Int = 16) = GradientDrawable().apply { setColor(color); cornerRadius = dp(c, r).toFloat() }
    fun button(c: Context, t: String, hot: Boolean = false, go: () -> Unit) = Button(c).apply {
        text = t; isAllCaps = false; textSize = 16f; stateListAnimator = null; minHeight = dp(c, 52)
        setTextColor(if (hot) Color.parseColor("#22130A") else INK)
        background = RippleDrawable(ColorStateList.valueOf(0x33FFFFFF), box(c, if (hot) HOT else Color.parseColor("#2C3548"), 14), null)
        setOnClickListener { go() }
    }
}

class MainActivity : Activity() {
    private lateinit var list: LinearLayout

    @SuppressLint("InlinedApi")
    private val perms = buildList {
        addAll(listOf(P.READ_SMS, P.SEND_SMS, P.READ_CONTACTS, P.READ_CALL_LOG, P.READ_PHONE_STATE, P.CALL_PHONE, P.ANSWER_PHONE_CALLS))
        if (Build.VERSION.SDK_INT >= 33) addAll(listOf(P.POST_NOTIFICATIONS, P.READ_MEDIA_IMAGES)) else add(P.READ_EXTERNAL_STORAGE)
    }

    override fun onCreate(b: Bundle?) {
        super.onCreate(b)
        list = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; val p = Ui.dp(context, 22); setPadding(p, p, p, p) }
        setContentView(ScrollView(this).apply { setBackgroundColor(Ui.BG); fitsSystemWindows = true; isFillViewport = true; addView(list) })
        if (b == null) link(intent)
    }

    override fun onNewIntent(i: Intent) { super.onNewIntent(i); link(i) }

    /** Another app or a web page can open a pairing link, so ask first. */
    private fun link(i: Intent?) {
        val u = i?.data ?: return
        i.data = null
        AlertDialog.Builder(this).setTitle("Pair with this PC?").setMessage("It will be able to read this phone's notifications, texts and photos. Only continue if you just opened this code on your own PC.")
            .setPositiveButton("Pair") { _, _ -> Core.pair(u) }.setNegativeButton("Cancel", null).show()
    }

    override fun onResume() { super.onResume(); Core.onChange = ::draw; if (Core.paired) LinkService.start(this); draw() }
    override fun onPause() { super.onPause(); Core.onChange = null }
    override fun onRequestPermissionsResult(c: Int, p: Array<String>, r: IntArray) { draw(); if (Core.paired) LinkService.start(this) }

    private fun add(v: View, top: Int = 12) = list.addView(v, LinearLayout.LayoutParams(-1, -2).apply { topMargin = Ui.dp(this@MainActivity, top) })
    private fun card(vararg v: View) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL; background = Ui.box(context, Ui.CARD, 18)
        val p = Ui.dp(context, 18); setPadding(p, p, p, p)
        v.forEachIndexed { i, x -> addView(x, LinearLayout.LayoutParams(-1, -2).apply { if (i > 0) topMargin = Ui.dp(context, 8) }) }
    }
    private fun t(s: String, size: Float = 15f, c: Int = Ui.INK, b: Boolean = false) = Ui.text(this, s, size, c, b)

    private fun draw() {
        list.removeAllViews()
        add(ImageView(this).apply { setImageResource(R.drawable.logo); scaleType = ImageView.ScaleType.FIT_CENTER; layoutParams = LinearLayout.LayoutParams(-1, 0) ; minimumHeight = Ui.dp(context, 150) }, 0)
        if (!Core.paired) {
            add(t("Link this phone to your PC", 25f, b = true).apply { gravity = Gravity.CENTER }, 0)
            add(t("On the PC, open Orbit and choose Add a phone.", c = Ui.DIM).apply { gravity = Gravity.CENTER }, 6)
            if (Core.status.isNotEmpty()) add(card(t(Core.status)))
            add(Ui.button(this, "Scan", true) { startActivity(Intent(this, ScanActivity::class.java)) }, 24)
            return
        }
        add(t(if (Core.connected) "Linked to ${Core.pc}" else Core.status.ifEmpty { "Connecting" }, 25f, b = true).apply { gravity = Gravity.CENTER }, 0)
        if (Core.transfer.isNotEmpty()) add(t(Core.transfer, c = Ui.DIM).apply { gravity = Gravity.CENTER }, 6)

        val missing = perms.filter { checkSelfPermission(it) != android.content.pm.PackageManager.PERMISSION_GRANTED }
        val listening = Settings.Secure.getString(contentResolver, "enabled_notification_listeners")?.contains(ComponentName(this, Listener::class.java).flattenToString()) == true
        if (missing.isNotEmpty()) add(card(t("Texts, calls and photos", 17f, b = true), t("Allow these so the PC can show them. Anything you refuse just stays off.", c = Ui.DIM), Ui.button(this, "Allow", true) { requestPermissions(missing.toTypedArray(), 1) }))
        if (!listening) add(card(t("Notifications", 17f, b = true), t("Turn on Orbit in the next screen. If Android blocks it, open App info for Orbit, tap the three dots and choose Allow restricted settings.", c = Ui.DIM), Ui.button(this, "Open settings", true) { startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)) }))
        if (!getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(packageName))
            add(card(t("Stay linked in the background", 17f, b = true), t("Set Orbit's battery use to Unrestricted, or Android may drop the link while the screen is off.", c = Ui.DIM), Ui.button(this, "Open app info") { startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:$packageName"))) }))

        add(Ui.button(this, "Send files", true) { startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*").addCategory(Intent.CATEGORY_OPENABLE).putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), 2) }, 22)
        add(Ui.button(this, "Send clipboard") { startActivity(Intent(this, ClipActivity::class.java)) }, 10)
        add(Ui.button(this, "Remote and PC screen") { if (Core.connected) startActivity(Intent(this, PcActivity::class.java)) }.apply { isEnabled = Core.connected; alpha = if (isEnabled) 1f else .5f }, 10)
        add(Ui.button(this, "Unpair") {
            AlertDialog.Builder(this).setTitle("Unpair from ${Core.pc}?").setPositiveButton("Unpair") { _, _ -> Core.forget() }.setNegativeButton("Cancel", null).show()
        }.apply { background = null; setTextColor(Ui.DIM) }, 22)
    }

    @Deprecated("Enough for one picker")
    override fun onActivityResult(q: Int, r: Int, d: Intent?) {
        if (q != 2 || d == null) return
        val c = d.clipData
        val all = if (c != null) (0 until c.itemCount).map { c.getItemAt(it).uri } else listOfNotNull(d.data)
        Core.work.execute { all.forEach(Core::sendUri) }
    }
}
