package com.ajustor.listeningunicorns

import android.app.Activity
import android.os.Bundle
import android.webkit.CookieManager
import android.webkit.WebView
import android.webkit.WebViewClient

/**
 * Bandcamp login in a WebView: once the `identity` cookie shows up, it goes to
 * the app and the page closes. The cookie is never logged, and the WebView
 * session does not outlive this screen.
 */
class BandcampLoginActivity : Activity() {
    private lateinit var web: WebView
    private var sent = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val cookies = CookieManager.getInstance()
        cookies.setAcceptCookie(true)
        web = WebView(this)
        web.settings.javaScriptEnabled = true
        web.settings.domStorageEnabled = true
        cookies.setAcceptThirdPartyCookies(web, true)
        web.webViewClient = object : WebViewClient() {
            override fun onPageFinished(view: WebView, url: String?) {
                if (sent) return
                val identity = identityOf(CookieManager.getInstance().getCookie(SITE))
                if (identity != null) {
                    sent = true
                    nativeBandcampCookie(identity)
                    finish()
                }
            }
        }
        setContentView(web)
        web.loadUrl("$SITE/login")
    }

    override fun finish() {
        // Nothing of the WebView session stays: the app keeps only its secret.
        CookieManager.getInstance().removeAllCookies(null)
        CookieManager.getInstance().flush()
        super.finish()
    }

    override fun onDestroy() {
        if (::web.isInitialized) web.destroy()
        super.onDestroy()
    }

    companion object {
        private const val SITE = "https://bandcamp.com"

        /** The value of `identity` in a cookie header, if any. */
        private fun identityOf(header: String?): String? =
            header?.split(';')
                ?.map { it.trim() }
                ?.firstOrNull { it.startsWith("identity=") }
                ?.removePrefix("identity=")
                ?.takeIf { it.isNotEmpty() }

        @JvmStatic
        external fun nativeBandcampCookie(value: String)
    }
}
