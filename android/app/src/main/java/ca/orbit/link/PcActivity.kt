package ca.orbit.link

import android.annotation.SuppressLint
import android.app.Activity
import android.net.http.SslError
import android.os.Bundle
import android.webkit.CookieManager
import android.webkit.SslErrorHandler
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import java.security.MessageDigest

/** The PC's remote and screen page, with the same pinned certificate as the link. */
class PcActivity : Activity() {
    private lateinit var web: WebView

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(b: Bundle?) {
        super.onCreate(b)
        val base = "https://${Core.host}:${Core.port}"
        web = WebView(this).apply {
            setBackgroundColor(Ui.BG)
            fitsSystemWindows = true
            settings.javaScriptEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            webViewClient = object : WebViewClient() {
                override fun onReceivedSslError(v: WebView, h: SslErrorHandler, e: SslError) {
                    val cert = if (android.os.Build.VERSION.SDK_INT >= 29) e.certificate.x509Certificate else null
                    val fp = cert?.let { c -> MessageDigest.getInstance("SHA-256").digest(c.encoded).joinToString("") { "%02x".format(it) } }
                    if (fp != null && fp == Core.fingerprint) h.proceed() else h.cancel()
                }
                override fun shouldOverrideUrlLoading(v: WebView, r: WebResourceRequest) = !r.url.toString().startsWith("$base/")
            }
        }
        setContentView(web)
        window.addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        CookieManager.getInstance().run {
            setCookie(base, "orbit=${Core.id}.${Core.token}; Path=/; Secure; HttpOnly; SameSite=Strict") { web.loadUrl("$base/") }
        }
    }

    override fun onDestroy() {
        CookieManager.getInstance().removeAllCookies(null)
        web.destroy()
        super.onDestroy()
    }
}
