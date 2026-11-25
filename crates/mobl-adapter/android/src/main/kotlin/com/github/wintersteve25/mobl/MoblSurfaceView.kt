package com.github.wintersteve25.mobl

import android.app.Activity
import android.content.Context
import android.content.res.Configuration
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsAnimationCompat
import androidx.core.view.WindowInsetsCompat

/** The gpui window's surface. Forwards its lifecycle to Rust. */
class MoblSurfaceView(context: Context) : SurfaceView(context), SurfaceHolder.Callback {
    private var density = resources.displayMetrics.density

    private val imm = context.getSystemService(InputMethodManager::class.java)

    init {
        holder.addCallback(this)
        isFocusable = true
        isFocusableInTouchMode = true
        ViewCompat.setOnApplyWindowInsetsListener(this) { _, insets ->
            sendInsets(insets)
            insets
        }
        // Without this, IME insets are only reported at rest. The callback's `insets` are interpolated.
        ViewCompat.setWindowInsetsAnimationCallback(
            this,
            object : WindowInsetsAnimationCompat.Callback(DISPATCH_MODE_STOP) {
                override fun onProgress(
                    insets: WindowInsetsCompat,
                    runningAnimations: List<WindowInsetsAnimationCompat>,
                ): WindowInsetsCompat {
                    sendInsets(insets)
                    return insets
                }

                override fun onEnd(animation: WindowInsetsAnimationCompat) {
                    ViewCompat.getRootWindowInsets(this@MoblSurfaceView)?.let { sendInsets(it) }
                }
            },
        )
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        MoblBridge.view = this
    }

    override fun onDetachedFromWindow() {
        if (MoblBridge.view === this) MoblBridge.view = null
        super.onDetachedFromWindow()
    }

    private fun sendInsets(insets: WindowInsetsCompat) {
        fun px(i: Insets) = intArrayOf(i.left, i.top, i.right, i.bottom)
        MoblBridge.insets(
            px(insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())),
            px(insets.getInsets(WindowInsetsCompat.Type.ime())),
            resources.displayMetrics.density,
        )
    }

    // The IME gets a connection only while a gpui text field has focus.
    override fun onCheckIsTextEditor() = MoblBridge.editing

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
        if (!MoblBridge.editing) return null
        outAttrs.inputType = MoblBridge.inputType
        outAttrs.imeOptions = MoblBridge.imeOptions
        MoblBridge.textState()?.let {
            outAttrs.initialSelStart = it[0]
            outAttrs.initialSelEnd = it[1]
        }
        return MoblInputConnection(this)
    }

    // Posted: these run from inside gpui's frame, and the IME calls straight back into gpui's text field.
    fun setKeyboardShown(shown: Boolean) {
        post {
            val controller = WindowCompat.getInsetsController((context as Activity).window, this)
            if (shown) {
                requestFocus()
                imm.restartInput(this)
                controller.show(WindowInsetsCompat.Type.ime())
            } else {
                controller.hide(WindowInsetsCompat.Type.ime())
                imm.restartInput(this)
            }
        }
    }

    fun restartInput() {
        post { if (MoblBridge.editing) imm.restartInput(this) }
    }

    fun updateSelection() {
        post {
            val s = MoblBridge.textState() ?: return@post
            imm.updateSelection(this, s[0], s[1], s[2], s[3])
        }
    }

    override fun surfaceCreated(holder: SurfaceHolder) = MoblBridge.surfaceCreated(holder.surface)

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        if (!MoblBridge.surfaceChanged(width, height, resources.displayMetrics.density)) {
            // Posted: the view hierarchy must not be replaced from inside its own surface callback.
            post { (context as MoblActivity).showUnsupported() }
        }
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) = MoblBridge.surfaceDestroyed()

    // `density` is in the Activity's configChanges, and a density-only change keeps the surface
    // size, so no surfaceChanged follows: report the new density here.
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        val old = density
        density = resources.displayMetrics.density
        if (density != old && holder.surface.isValid) {
            MoblBridge.surfaceChanged(holder.surfaceFrame.width(), holder.surfaceFrame.height(), density)
        }
    }

    // A stylus barrel button becomes an eraser; see StylusEventRewriter.
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE) return mouse(event)
        val rewritten = StylusEventRewriter.rewrite(event) ?: return true
        return try {
            touch(rewritten)
        } finally {
            if (rewritten !== event) rewritten.recycle()
        }
    }

    private fun touch(event: MotionEvent): Boolean {
        val index = event.actionIndex
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> pointer(event, index, MoblBridge.TOUCH_START)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> pointer(event, index, MoblBridge.TOUCH_END)
            MotionEvent.ACTION_CANCEL -> for (i in 0 until event.pointerCount) pointer(event, i, MoblBridge.TOUCH_CANCEL)
            MotionEvent.ACTION_MOVE -> for (i in 0 until event.pointerCount) {
                // Only a stylus needs every hardware sample; gpui's recognizer is fine with a finger's per-frame one.
                if (isStylus(event.getToolType(i))) {
                    for (h in 0 until event.historySize) historical(event, i, h)
                }
                pointer(event, i, MoblBridge.TOUCH_MOVE)
            }
            else -> return false
        }
        return true
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (event.getToolType(0) != MotionEvent.TOOL_TYPE_MOUSE) return super.onGenericMotionEvent(event)
        return mouse(event)
    }

    private fun isStylus(tool: Int) = tool == MotionEvent.TOOL_TYPE_STYLUS || tool == MotionEvent.TOOL_TYPE_ERASER

    private fun pointer(e: MotionEvent, i: Int, phase: Int) = MoblBridge.pointer(
        phase, e.getPointerId(i), e.getX(i), e.getY(i), e.getPressure(i), e.getToolType(i),
        e.getAxisValue(MotionEvent.AXIS_TILT, i), e.getAxisValue(MotionEvent.AXIS_ORIENTATION, i), e.eventTime,
    )

    private fun historical(e: MotionEvent, i: Int, h: Int) = MoblBridge.pointer(
        MoblBridge.TOUCH_MOVE, e.getPointerId(i), e.getHistoricalX(i, h), e.getHistoricalY(i, h),
        e.getHistoricalPressure(i, h), e.getToolType(i),
        e.getHistoricalAxisValue(MotionEvent.AXIS_TILT, i, h),
        e.getHistoricalAxisValue(MotionEvent.AXIS_ORIENTATION, i, h), e.getHistoricalEventTime(h),
    )

    private fun mouse(e: MotionEvent): Boolean {
        val kind = when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> MoblBridge.MOUSE_DOWN
            MotionEvent.ACTION_UP -> MoblBridge.MOUSE_UP
            MotionEvent.ACTION_MOVE, MotionEvent.ACTION_HOVER_MOVE -> MoblBridge.MOUSE_MOVE
            MotionEvent.ACTION_SCROLL -> MoblBridge.MOUSE_SCROLL
            else -> return false
        }
        return MoblBridge.mouse(
            kind, e.x, e.y, e.buttonState,
            e.getAxisValue(MotionEvent.AXIS_HSCROLL), e.getAxisValue(MotionEvent.AXIS_VSCROLL),
        )
    }
}
