package com.github.wintersteve25.mobl

import android.content.Context
import android.view.SurfaceHolder
import android.view.SurfaceView

/** The gpui window's surface. Forwards its lifecycle to Rust. */
class MoblSurfaceView(context: Context) : SurfaceView(context), SurfaceHolder.Callback {
    init {
        holder.addCallback(this)
    }

    override fun surfaceCreated(holder: SurfaceHolder) = MoblBridge.surfaceCreated(holder.surface)

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) =
        MoblBridge.surfaceChanged(width, height, resources.displayMetrics.density)

    override fun surfaceDestroyed(holder: SurfaceHolder) = MoblBridge.surfaceDestroyed()
}
