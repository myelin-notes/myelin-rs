package com.github.wintersteve25.mobl

import android.annotation.SuppressLint
import android.graphics.Canvas
import android.graphics.Path
import android.graphics.Region
import android.util.Base64
import android.view.MotionEvent
import android.view.ViewGroup
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import org.json.JSONObject
import kotlin.math.roundToInt

// Wry replaces the activity's content view. Keep the Vulkan surface and host each result above it.
internal object OutputViews {
    private class Item(val page: String, var layout: JSONObject? = null, var host: Host? = null)
    private val items = mutableMapOf<Int, Item>()

    fun command(activity: MoblActivity, args: JSONObject): String? {
        val id = args.getInt("id")
        when {
            args.has("page") -> {
                val item = Item(args.getString("page"))
                item.host = Host(activity, id, item.page)
                items[id] = item
            }
            args.optBoolean("drop") -> items.remove(id)?.host?.dispose()
            else -> {
                val item = items[id] ?: return null
                item.layout = args.takeIf { it.has("bounds") }
                item.host?.place(item.layout)
            }
        }
        return "ok"
    }

    fun attach(activity: MoblActivity) {
        for ((id, item) in items) {
            item.host?.dispose()
            item.host = Host(activity, id, item.page).also { it.place(item.layout) }
        }
    }

    fun detach(activity: MoblActivity) {
        for (item in items.values) {
            if (item.host?.context === activity) {
                item.host?.dispose()
                item.host = null
            }
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    private class Host(activity: MoblActivity, id: Int, page: String) : FrameLayout(activity) {
        private val web = WebView(activity)
        private val mask = Path()
        private val region = Region()

        init {
            visibility = INVISIBLE
            web.settings.apply {
                javaScriptEnabled = true
                allowFileAccess = false
                allowContentAccess = false
                setSupportMultipleWindows(true)
            }
            web.webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = true
            }
            web.webChromeClient = object : WebChromeClient() {
                override fun onReceivedTitle(view: WebView, title: String?) {
                    if (title != null && title.startsWith("height:")) {
                        title.substring(7).toIntOrNull()?.let { MoblBridge.outputHeight(id, it) }
                    }
                }
            }
            web.pivotX = 0f
            web.pivotY = 0f
            addView(web)
            activity.addContentView(this, LayoutParams(1, 1))
            web.loadData(Base64.encodeToString(page.toByteArray(), Base64.NO_WRAP), "text/html", "base64")
        }

        fun place(layout: JSONObject?) {
            if (layout == null) {
                visibility = INVISIBLE
                return
            }
            val bounds = layout.getJSONArray("bounds")
            val scale = layout.getDouble("scale").toFloat()
            val zoom = layout.getDouble("zoom").toFloat()
            val clip = layout.getInt("clip") * scale
            fun px(v: Int) = (v * scale).roundToInt()
            val w = px(bounds.getInt(2))
            val h = px(bounds.getInt(3))
            translationX = px(bounds.getInt(0)).toFloat()
            translationY = px(bounds.getInt(1)).toFloat()
            layoutParams = LayoutParams(w, h)
            web.layoutParams = LayoutParams((w / zoom).roundToInt(), (h / zoom + clip).roundToInt())
            web.scaleX = zoom
            web.scaleY = zoom
            web.translationY = -clip * zoom
            mask.reset()
            val parts = layout.getJSONArray("mask")
            for (i in 0 until parts.length()) {
                val r = parts.getJSONArray(i)
                val x = r.getInt(0)
                val y = r.getInt(1)
                mask.addRect(x * scale, y * scale, (x + r.getInt(2)) * scale,
                    (y + r.getInt(3)) * scale, Path.Direction.CW)
            }
            region.setPath(mask, Region(0, 0, w, h))
            visibility = VISIBLE
            invalidate()
        }

        override fun dispatchDraw(canvas: Canvas) {
            val saved = canvas.save()
            if (!mask.isEmpty) canvas.clipPath(mask)
            super.dispatchDraw(canvas)
            canvas.restoreToCount(saved)
        }

        override fun dispatchTouchEvent(event: MotionEvent): Boolean {
            if (event.actionMasked == MotionEvent.ACTION_DOWN && !mask.isEmpty &&
                !region.contains(event.x.toInt(), event.y.toInt())) return false
            return super.dispatchTouchEvent(event)
        }

        fun dispose() {
            (parent as? ViewGroup)?.removeView(this)
            removeView(web)
            web.destroy()
        }
    }
}
