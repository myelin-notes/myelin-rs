package com.github.wintersteve25.mobl

import android.view.KeyEvent
import android.view.Surface
import androidx.activity.OnBackPressedCallback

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

    /** A hardware or IME-sent [event]. Returns whether gpui handled it. */
    fun sendKey(event: KeyEvent): Boolean = event.keyCode != KeyEvent.KEYCODE_BACK &&
        event.action != KeyEvent.ACTION_MULTIPLE &&
        key(
            event.action == KeyEvent.ACTION_DOWN, event.keyCode, event.metaState,
            event.getUnicodeChar(), event.getUnicodeChar(0), event.repeatCount,
        )

    /** `[left, top, right, bottom]` of each inset, in physical pixels. */
    @JvmStatic external fun insets(safe: IntArray, ime: IntArray, density: Float)

    @JvmStatic external fun backPressed()

    /** `[selection start, end, marked start, end, length]` (-1 where unknown), or null with no focused text field. */
    @JvmStatic external fun textState(): IntArray?

    @JvmStatic external fun textRange(start: Int, end: Int): String?

    /** Replaces [start]..[end], or the marked text or selection when [start] < 0. */
    @JvmStatic external fun textReplace(start: Int, end: Int, text: String)

    /** Like [textReplace], and marks the new text; [selStart]..[selEnd] is relative to [text]. */
    @JvmStatic external fun textMark(start: Int, end: Int, text: String, selStart: Int, selEnd: Int)

    @JvmStatic external fun textUnmark()

    @JvmStatic external fun textSelect(start: Int, end: Int)

    /** Answers a feature call: [ok] is JSON, or [err] is set. */
    @JvmStatic external fun complete(id: Long, ok: String?, err: String?)

    /** A deep link. */
    @JvmStatic external fun openUrl(url: String)

    @JvmStatic external fun appearanceChanged()

    @JvmStatic external fun thermalChanged()

    // Called from Rust (host.rs).

    @JvmStatic fun sync(method: String, arg: String): String? = MoblServices.sync(method, arg)

    @JvmStatic fun invoke(id: Long, method: String, args: String) = MoblServices.invoke(id, method, args)

    @JvmField var activity: MoblActivity? = null

    /** Set before [start], when `activity` isn't yet. */
    @JvmField var assets: android.content.res.AssetManager? = null

    /** The bundled CBDT Noto Color Emoji; the system's is COLRv1, which gpui can't draw. */
    @JvmStatic fun emojiFont(): ByteArray? =
        assets?.open("NotoColorEmoji.ttf")?.use { it.readBytes() }

    /** Whether a gpui text field has focus; [MoblSurfaceView.onCheckIsTextEditor] reports it. */
    @JvmField var editing = false
    @JvmField var inputType = 1
    @JvmField var imeOptions = 0
    @JvmField var view: MoblSurfaceView? = null
    @JvmField var backCallback: OnBackPressedCallback? = null
    /** The enabled state a new back callback starts with. */
    var backIsEnabled = false

    @JvmStatic
    fun textInputConfig(inputType: Int, imeOptions: Int) {
        if (inputType == this.inputType && imeOptions == this.imeOptions) return
        this.inputType = inputType
        this.imeOptions = imeOptions
        view?.restartInput()
    }

    @JvmStatic
    fun textInputActive(active: Boolean) {
        editing = active
        view?.setKeyboardShown(active)
    }

    @JvmStatic
    fun textStateChanged() {
        view?.updateSelection()
    }

    @JvmStatic
    fun backEnabled(enabled: Boolean) {
        backIsEnabled = enabled
        backCallback?.isEnabled = enabled
    }
}
