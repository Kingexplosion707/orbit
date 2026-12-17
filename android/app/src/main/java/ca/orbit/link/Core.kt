package ca.orbit.link

import android.app.Application
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.Executors

interface Sink { fun event(json: String) }

/** The Rust core: pinned TLS, pairing, reconnecting and file streams. */
object Native {
    init { System.loadLibrary("orbit_core") }
    @JvmStatic external fun start(config: String, sink: Sink)
    @JvmStatic external fun stop()
    @JvmStatic external fun wake()
    @JvmStatic external fun send(msg: String)
    @JvmStatic external fun sendFile(fd: Int, name: String, size: Long)
}

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        Core.ctx = this
    }
}

/** What the rest of the app shares: pairing, connection state, sending. */
object Core : Sink {
    lateinit var ctx: Context
    val main = Handler(Looper.getMainLooper())
    val work = Executors.newSingleThreadExecutor()
    private val prefs by lazy { ctx.getSharedPreferences("orbit", Context.MODE_PRIVATE) }

    @Volatile var connected = false; private set
    @Volatile var status = ""; private set
    @Volatile var transfer = ""; private set
    @Volatile var lastPcText = ""
    var onChange: (() -> Unit)? = null

    val pc get() = prefs.getString("pc", "") ?: ""
    val paired get() = prefs.getString("token", "")!!.isNotEmpty()
    val fingerprint get() = prefs.getString("fp", "") ?: ""
    val token get() = prefs.getString("token", "") ?: ""
    val id: String get() = prefs.getString("id", null) ?: "android-${UUID.randomUUID()}".also { prefs.edit().putString("id", it).apply() }
    val host get() = JSONArray(prefs.getString("hosts", "[]")).optString(0)
    val port get() = prefs.getInt("port", 47810)

    /** Reads an orbit://pair link. Returns false if it isn't one. */
    fun pair(u: Uri?): Boolean {
        if (u?.scheme != "orbit" || u.host != "pair") return false
        val hosts = u.getQueryParameter("h")?.split(",")?.filter { it.isNotBlank() } ?: return false
        val fp = u.getQueryParameter("f")?.takeIf { Regex("[0-9a-f]{64}").matches(it) } ?: return false
        val code = u.getQueryParameter("c") ?: return false
        val port = u.getQueryParameter("p")?.toIntOrNull()?.takeIf { it in 1..65535 } ?: return false
        prefs.edit().putString("hosts", JSONArray(hosts).toString()).putString("fp", fp).putInt("port", port).putString("token", "").putString("pc", "").apply()
        status = "Connecting"
        LinkService.start(ctx, code)
        changed()
        return true
    }

    fun forget() {
        Native.stop()
        prefs.edit().remove("token").remove("pc").remove("hosts").remove("fp").apply()
        connected = false
        status = ""
        ctx.stopService(android.content.Intent(ctx, LinkService::class.java))
        changed()
    }

    fun connect(code: String = "") {
        val name = Settings.Global.getString(ctx.contentResolver, "device_name") ?: Build.MODEL
        val c = JSONObject().put("hosts", JSONArray(prefs.getString("hosts", "[]"))).put("port", port).put("fingerprint", fingerprint)
            .put("token", token).put("pair", code).put("id", id).put("name", name).put("model", Build.MODEL)
            .put("dir", File(ctx.cacheDir, "in").path)
        Native.start(c.toString(), this)
    }

    fun send(type: String, fill: JSONObject.() -> Unit = {}) {
        if (connected) Native.send(JSONObject().put("t", type).apply(fill).toString())
    }

    fun sendUri(u: Uri): Boolean = try {
        var name = "file"
        ctx.contentResolver.query(u, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) name = it.getString(0) ?: name }
        val fd = ctx.contentResolver.openFileDescriptor(u, "r")!!
        var size = fd.statSize
        if (size >= 0) {
            Native.sendFile(fd.detachFd(), name, size)
        } else {
            // A stream without a length, such as a cloud file: copy it first.
            fd.close()
            val tmp = File.createTempFile("out", null, ctx.cacheDir)
            ctx.contentResolver.openInputStream(u)!!.use { i -> tmp.outputStream().use { i.copyTo(it) } }
            size = tmp.length()
            val f = android.os.ParcelFileDescriptor.open(tmp, android.os.ParcelFileDescriptor.MODE_READ_ONLY)
            tmp.delete() // The open descriptor keeps the data.
            Native.sendFile(f.detachFd(), name, size)
        }
        true
    } catch (e: Exception) { false }

    private fun changed() { main.post { onChange?.invoke(); LinkService.refresh() } }

    override fun event(json: String) {
        val e = JSONObject(json)
        when (e.getString("ev")) {
            "up" -> {
                prefs.edit().putString("token", e.getString("token")).putString("pc", e.getString("pc")).putString("hosts", e.getJSONArray("hosts").toString()).apply()
                connected = true
                status = "Connected"
                changed()
                main.post { Phone.hello(); Listener.resend() }
            }
            "down" -> {
                connected = false
                status = if (paired) "Looking for ${pc.ifEmpty { "your PC" }}" else "Can't reach the PC. Check that both are on the same Wi-Fi and that Windows Firewall allows Orbit."
                transfer = ""
                changed()
            }
            "denied" -> {
                connected = false
                prefs.edit().remove("token").apply()
                status = e.getString("reason")
                changed()
            }
            "msg" -> { val m = e.getJSONObject("msg"); work.execute { runCatching { Phone.handle(m) } } }
            "progress" -> {
                transfer = "${if (e.getBoolean("in")) "Receiving" else "Sending"} ${e.getString("name")}, ${e.getLong("done") * 100 / e.getLong("size").coerceAtLeast(1)}%"
                changed()
            }
            "file" -> work.execute {
                val ok = runCatching { Phone.keep(File(e.getString("path")), e.getString("name")) }.isSuccess
                transfer = if (ok) "${e.getString("name")} is in Downloads" else "Could not save ${e.getString("name")}"
                changed()
            }
            "sent" -> { transfer = "${e.getString("name")} sent"; changed() }
            "failed" -> { transfer = "${e.getString("name")} did not finish"; changed() }
        }
    }
}
