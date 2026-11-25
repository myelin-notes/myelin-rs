package com.github.wintersteve25.mobl

import android.content.Context
import android.content.res.Configuration
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView

/** The gpui window's surface. Forwards its lifecycle to Rust. */
class MoblSurfaceView(context: Context) : SurfaceView(context), SurfaceHolder.Callback {
    private var density = resources.displayMetrics.density

    init {
        holder.addCallback(this)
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

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE) return mouse(event)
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
