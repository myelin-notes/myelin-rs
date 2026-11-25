package com.github.wintersteve25.mobl

import android.view.Surface

/** JNI entry points into `libclient.so` (crates/mobl-adapter/src/android/jni.rs). UI thread only. */
object MoblBridge {
    // `lifecycle` phases; jni.rs maps them to gpui's AppLifecyclePhase.
    const val PHASE_ACTIVE = 0
    const val PHASE_INACTIVE = 1
    const val PHASE_BACKGROUND = 2
    const val PHASE_FOREGROUND = 3

    /** Calls `mobl_main`. Once per process. */
    @JvmStatic external fun start()

    @JvmStatic external fun surfaceCreated(surface: Surface)

    /**
     * [width] and [height] are physical pixels, [density] is pixels per dp. Returns false when the
     * app couldn't start on this surface (no working Vulkan driver).
     */
    @JvmStatic external fun surfaceChanged(width: Int, height: Int, density: Float): Boolean

    @JvmStatic external fun surfaceDestroyed()

    @JvmStatic external fun lifecycle(phase: Int)

    @JvmStatic external fun memoryWarning()
}
