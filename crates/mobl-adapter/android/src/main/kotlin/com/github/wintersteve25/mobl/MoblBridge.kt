package com.github.wintersteve25.mobl

import android.view.Surface

/** JNI entry points into `libclient.so` (crates/mobl-adapter/src/android/jni.rs). UI thread only. */
object MoblBridge {
    // `lifecycle` phases; jni.rs maps them to gpui's AppLifecyclePhase.
    const val PHASE_ACTIVE = 0
    const val PHASE_INACTIVE = 1
    const val PHASE_BACKGROUND = 2
    const val PHASE_FOREGROUND = 3

    // `pointer` phases and `mouse` kinds; src/android/convert.rs and input.rs interpret them.
    const val TOUCH_START = 0
    const val TOUCH_MOVE = 1
    const val TOUCH_END = 2
    const val TOUCH_CANCEL = 3
    const val MOUSE_DOWN = 0
    const val MOUSE_UP = 1
    const val MOUSE_MOVE = 2
    const val MOUSE_SCROLL = 3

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

    /** One sample of one pointer: [x], [y] in view pixels, [tool] a `MotionEvent.TOOL_TYPE_*`, [tilt] and [orientation] in radians. */
    @JvmStatic
    external fun pointer(
        phase: Int, id: Int, x: Float, y: Float, pressure: Float, tool: Int,
        tilt: Float, orientation: Float, timeMs: Long,
    )

    /** A mouse event; [dx] and [dy] are wheel lines for [MOUSE_SCROLL]. Returns whether gpui handled it. */
    @JvmStatic
    external fun mouse(kind: Int, x: Float, y: Float, buttons: Int, dx: Float, dy: Float): Boolean

    /** A hardware key; [chars] and [base] are `getUnicodeChar(metaState)` and `getUnicodeChar(0)`. Returns whether gpui handled it. */
    @JvmStatic
    external fun key(down: Boolean, code: Int, meta: Int, chars: Int, base: Int, repeat: Int): Boolean
}
