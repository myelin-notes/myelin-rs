package com.github.wintersteve25.mobl

import android.view.Surface

/** JNI entry points into `libclient.so` (crates/mobl-adapter/src/android/jni.rs). UI thread only. */
object MoblBridge {
    /** Calls `mobl_main`. Once per process. */
    @JvmStatic external fun start()

    @JvmStatic external fun surfaceCreated(surface: Surface)

    /** [width] and [height] are physical pixels, [density] is pixels per dp. */
    @JvmStatic external fun surfaceChanged(width: Int, height: Int, density: Float)

    @JvmStatic external fun surfaceDestroyed()
}
