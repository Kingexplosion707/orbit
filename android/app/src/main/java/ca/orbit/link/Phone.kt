package ca.orbit.link

import android.Manifest.permission as P
import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentUris
import android.content.ContentValues
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.RingtoneManager
import android.net.Uri
import android.os.BatteryManager
import android.os.Bundle
import android.os.Environment
import android.provider.CallLog
import android.provider.ContactsContract
import android.provider.MediaStore
import android.provider.Telephony
import android.telecom.TelecomManager
import android.telephony.SmsManager
import android.util.Base64
import android.util.Size
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File

/** Answers the PC's requests with this phone's data. */
@SuppressLint("MissingPermission")
object Phone {
    private val ctx get() = Core.ctx
    private val db get() = ctx.contentResolver
    private val names = HashMap<String, String>()
    private var ringer: MediaPlayer? = null

    fun can(p: String) = ctx.checkSelfPermission(p) == PackageManager.PERMISSION_GRANTED

    fun battery(i: Intent): Pair<Int, Boolean> {
        val level = i.getIntExtra(BatteryManager.EXTRA_LEVEL, 0) * 100 / i.getIntExtra(BatteryManager.EXTRA_SCALE, 100).coerceAtLeast(1)
        return level to (i.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0)
    }
    fun sendBattery(i: Intent) = battery(i).let { (l, c) -> Core.send("Status") { put("battery", l).put("charging", c) } }

    fun hello() {
        ctx.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))?.let(::sendBattery)
    }

    fun name(number: String): String {
        if (number.isBlank() || !can(P.READ_CONTACTS)) return ""
        return synchronized(names) {
            names.getOrPut(number) {
                val u = Uri.withAppendedPath(ContactsContract.PhoneLookup.CONTENT_FILTER_URI, Uri.encode(number))
                runCatching { db.query(u, arrayOf(ContactsContract.PhoneLookup.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null } }.getOrNull() ?: ""
            }
        }
    }

    private fun need(p: String, what: String): Boolean {
        if (can(p)) return true
        Core.send("Error") { put("text", "Open Orbit on the phone and allow $what") }
        return false
    }

    private fun page(limit: Int, offset: Int, sort: String) = Bundle().apply {
        putInt(android.content.ContentResolver.QUERY_ARG_LIMIT, limit)
        putInt(android.content.ContentResolver.QUERY_ARG_OFFSET, offset)
        putString(android.content.ContentResolver.QUERY_ARG_SQL_SORT_ORDER, sort)
    }

    fun handle(m: JSONObject) {
        when (m.getString("t")) {
            "GetThreads" -> threads()
            "GetTexts" -> texts(m.getString("thread"))
            "SendText" -> sendText(m.getString("address"), m.getString("body"))
            "GetContacts" -> contacts()
            "GetCalls" -> calls()
            "Dial" -> if (need(P.CALL_PHONE, "phone calls")) ctx.getSystemService(TelecomManager::class.java).placeCall(Uri.fromParts("tel", m.getString("number"), null), Bundle())
            "Answer" -> if (need(P.ANSWER_PHONE_CALLS, "phone calls")) @Suppress("DEPRECATION") ctx.getSystemService(TelecomManager::class.java).acceptRingingCall()
            "Hangup" -> if (need(P.ANSWER_PHONE_CALLS, "phone calls")) @Suppress("DEPRECATION") ctx.getSystemService(TelecomManager::class.java).endCall()
            "GetPhotos" -> photos(m.getInt("offset"))
            "GetThumb" -> thumb(m.getString("id"))
            "GetPhoto" -> m.getString("id").toLongOrNull()?.let { Core.sendUri(ContentUris.withAppendedId(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, it)) }
            "Clip" -> {
                val t = m.getString("text")
                Core.lastPcText = t
                Core.main.post { ctx.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("From PC", t)) }
            }
            "Ring" -> Core.main.post { ring(m.getBoolean("on")) }
            "Act" -> Listener.act(m.getString("key"), m.getInt("index"), m.optString("reply"))
            "Dismiss" -> Listener.dismiss(m.getString("key"))
            "MediaCmd" -> Listener.media(m.getString("cmd"))
        }
    }

    private fun threads() {
        if (!need(P.READ_SMS, "SMS")) return
        val seen = LinkedHashMap<Long, JSONObject>()
        val cols = arrayOf("thread_id", "address", "body", "date", "read", "type")
        db.query(Telephony.Sms.CONTENT_URI, cols, page(3000, 0, "date DESC"), null)?.use { c ->
            while (c.moveToNext() && seen.size < 150) {
                val t = c.getLong(0)
                if (t in seen) continue
                val a = c.getString(1) ?: ""
                seen[t] = JSONObject().put("id", t.toString()).put("address", a).put("name", name(a)).put("snippet", (c.getString(2) ?: "").take(120))
                    .put("time", c.getLong(3)).put("unread", c.getInt(4) == 0 && c.getInt(5) == 1)
            }
        }
        Core.send("Threads") { put("items", JSONArray(seen.values)) }
    }

    private fun texts(thread: String) {
        if (!need(P.READ_SMS, "SMS")) return
        // A thread id, or a number picked from contacts.
        val id = thread.toLongOrNull()?.takeIf { thread.length < 7 } ?: Telephony.Threads.getOrCreateThreadId(ctx, thread)
        val out = ArrayList<JSONObject>()
        val q = page(200, 0, "date DESC").apply {
            putString(android.content.ContentResolver.QUERY_ARG_SQL_SELECTION, "thread_id=?")
            putStringArray(android.content.ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, arrayOf(id.toString()))
        }
        db.query(Telephony.Sms.CONTENT_URI, arrayOf("_id", "type", "body", "date"), q, null)?.use { c ->
            while (c.moveToNext() && out.size < 200) out += JSONObject().put("id", c.getString(0)).put("me", c.getInt(1) != 1).put("body", c.getString(2) ?: "").put("time", c.getLong(3))
        }
        Core.send("Texts") { put("thread", thread).put("items", JSONArray(out.asReversed())) }
    }

    private fun sendText(to: String, body: String) {
        if (!need(P.SEND_SMS, "SMS")) return
        @Suppress("DEPRECATION")
        val sms = if (android.os.Build.VERSION.SDK_INT >= 31) ctx.getSystemService(SmsManager::class.java) else SmsManager.getDefault()
        runCatching { sms.sendMultipartTextMessage(to, null, sms.divideMessage(body), null, null) }
            .onFailure { Core.send("Error") { put("text", "The phone could not send that text") } }
    }

    private fun contacts() {
        if (!need(P.READ_CONTACTS, "contacts")) return
        val a = JSONArray()
        val k = ContactsContract.CommonDataKinds.Phone.CONTENT_URI
        db.query(k, arrayOf("display_name", "data1"), null, null, "display_name COLLATE NOCASE")?.use { c ->
            val seen = HashSet<String>()
            while (c.moveToNext() && a.length() < 8000) {
                val (n, t) = (c.getString(0) ?: "") to (c.getString(1) ?: continue)
                if (seen.add(n + t.filter(Char::isDigit))) a.put(JSONObject().put("name", n).put("number", t))
            }
        }
        Core.send("Contacts") { put("items", a) }
    }

    private fun calls() {
        if (!need(P.READ_CALL_LOG, "the call log")) return
        val a = JSONArray()
        db.query(CallLog.Calls.CONTENT_URI, arrayOf("name", "number", "date", "duration", "type"), page(100, 0, "date DESC"), null)?.use { c ->
            while (c.moveToNext() && a.length() < 100) {
                val kind = when (c.getInt(4)) { CallLog.Calls.OUTGOING_TYPE -> "out"; CallLog.Calls.INCOMING_TYPE -> "in"; else -> "missed" }
                val n = c.getString(1) ?: ""
                a.put(JSONObject().put("name", c.getString(0) ?: name(n)).put("number", n).put("time", c.getLong(2)).put("secs", c.getLong(3)).put("kind", kind))
            }
        }
        Core.send("Calls") { put("items", a) }
    }

    private fun photos(offset: Int) {
        val ok = if (android.os.Build.VERSION.SDK_INT >= 33) can(P.READ_MEDIA_IMAGES) || (android.os.Build.VERSION.SDK_INT >= 34 && can(P.READ_MEDIA_VISUAL_USER_SELECTED)) else can(P.READ_EXTERNAL_STORAGE)
        if (!ok) Core.send("Error") { put("text", "Open Orbit on the phone and allow photos") }
        val a = JSONArray()
        if (ok) db.query(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, arrayOf("_id", "_display_name", "date_added"), page(60, offset, "date_added DESC, _id DESC"), null)?.use { c ->
            while (c.moveToNext() && a.length() < 60) a.put(JSONObject().put("id", c.getString(0)).put("name", c.getString(1) ?: "photo").put("time", c.getLong(2) * 1000))
        }
        Core.send("Photos") { put("items", a).put("offset", offset) }
    }

    private fun thumb(id: String) {
        val u = ContentUris.withAppendedId(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, id.toLongOrNull() ?: return)
        val b = runCatching { db.loadThumbnail(u, Size(300, 300), null) }.getOrNull() ?: return
        val o = ByteArrayOutputStream()
        b.compress(Bitmap.CompressFormat.JPEG, 78, o)
        Core.send("Thumb") { put("id", id).put("jpg", Base64.encodeToString(o.toByteArray(), Base64.NO_WRAP)) }
    }

    /** Moves a received file into the shared Downloads folder. */
    fun keep(f: File, name: String) {
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"
        val v = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, name)
            put(MediaStore.Downloads.MIME_TYPE, mime)
            put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/Orbit")
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val u = db.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, v) ?: error("no row")
        try {
            db.openOutputStream(u)!!.use { o -> f.inputStream().use { it.copyTo(o) } }
            db.update(u, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
        } catch (e: Exception) {
            db.delete(u, null, null)
            throw e
        } finally { f.delete() }
    }

    fun ring(on: Boolean) {
        ringer?.run { runCatching { stop() }; release() }
        ringer = null
        if (!on) return
        val tone = RingtoneManager.getActualDefaultRingtoneUri(ctx, RingtoneManager.TYPE_RINGTONE) ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)
        // The alarm channel sounds even when the phone is on silent.
        val am = ctx.getSystemService(AudioManager::class.java)
        runCatching { am.setStreamVolume(AudioManager.STREAM_ALARM, am.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0) }
        ringer = runCatching {
            MediaPlayer().apply {
                setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).build())
                setDataSource(ctx, tone)
                isLooping = true
                prepare()
                start()
            }
        }.getOrNull()
        val mine = ringer
        Core.main.postDelayed({ if (ringer === mine) ring(false) }, 60_000)
    }
}
