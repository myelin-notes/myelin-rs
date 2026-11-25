package com.github.wintersteve25.mobl

import android.content.Context
import android.content.res.Configuration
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
}
