package ca.orbit.link

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.database.ContentObserver
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.BatteryManager
import android.provider.Telephony

/** Keeps the link alive in the background and watches what the PC wants to know. */
class LinkService : Service() {
    companion object {
        private var live: LinkService? = null
        fun start(c: Context, code: String = "") {
            runCatching { c.startForegroundService(Intent(c, LinkService::class.java).putExtra("code", code)) }
        }
        fun refresh() { live?.run { getSystemService(NotificationManager::class.java).notify(1, note()) } }
    }

    private val net = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(n: Network) = Native.wake()
    }
    private val battery = object : BroadcastReceiver() {
        private var last = -1 to false
        override fun onReceive(c: Context, i: Intent) {
            val now = Phone.battery(i)
            if (now != last) { last = now; Phone.sendBattery(i) }
        }
    }
    private val texts = object : ContentObserver(Core.main) {
        private val tell = Runnable { Core.send("TextsChanged") }
        override fun onChange(self: Boolean) { Core.main.removeCallbacks(tell); Core.main.postDelayed(tell, 500) }
    }
    private var watchingTexts = false

    override fun onBind(i: Intent?) = null

    override fun onCreate() {
        live = this
        getSystemService(NotificationManager::class.java).createNotificationChannel(NotificationChannel("link", "PC link", NotificationManager.IMPORTANCE_MIN))
        startForeground(1, note(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        val wifi = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI).removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET).build()
        getSystemService(ConnectivityManager::class.java).registerNetworkCallback(wifi, net)
        registerReceiver(battery, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
    }

    override fun onStartCommand(i: Intent?, flags: Int, id: Int): Int {
        val code = i?.getStringExtra("code") ?: ""
        if (!Core.paired && code.isEmpty()) { stopSelf(); return START_NOT_STICKY }
        if (!watchingTexts && Phone.can(android.Manifest.permission.READ_SMS)) {
            contentResolver.registerContentObserver(Telephony.Sms.CONTENT_URI, true, texts)
            watchingTexts = true
        }
        Calls.watch(this)
        if (code.isNotEmpty() || !Core.connected) Core.connect(code)
        return START_STICKY
    }

    override fun onDestroy() {
        live = null
        runCatching { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(net) }
        runCatching { unregisterReceiver(battery) }
        contentResolver.unregisterContentObserver(texts)
        Calls.stop()
        Native.stop()
    }

    private fun note(): Notification = Notification.Builder(this, "link").setSmallIcon(R.drawable.mark)
        .setContentTitle(if (Core.connected) "Linked to ${Core.pc}" else Core.status.ifEmpty { "Orbit" })
        .setContentText(Core.transfer.ifEmpty { null })
        .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
        .addAction(Notification.Action.Builder(null, "Clipboard to PC", PendingIntent.getActivity(this, 1, Intent(this, ClipActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE)).build())
        .setOngoing(true).setShowWhen(false).build()
}

class Boot : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) {
        if (i.action in listOf(Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED) && Core.paired) LinkService.start(c)
    }
}
