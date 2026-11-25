package com.github.wintersteve25.mobl

import android.content.pm.PackageManager
import android.os.Bundle
import android.system.Os
import android.view.Gravity
import android.view.KeyEvent
import android.widget.TextView
import androidx.activity.ComponentActivity

/**
 * Hosts the app's one gpui window. The Rust app outlives this Activity: a recreated Activity
 * gets a new surface that Rust attaches to the existing window.
 */
open class MoblActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (!packageManager.hasSystemFeature(PackageManager.FEATURE_VULKAN_HARDWARE_VERSION, VULKAN_1_1)) {
            showUnsupported()
            return
        }
        if (!started) {
            started = true
            // Rust's std::env::temp_dir() reads TMPDIR, which Android leaves unset.
            Os.setenv("TMPDIR", cacheDir.absolutePath, true)
            System.loadLibrary("client")
            MoblBridge.start()
        }
        setContentView(MoblSurfaceView(this))
    }

    // Back is the system's (back handling is M3); keys gpui doesn't use go on to the system too.
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (started && event.keyCode != KeyEvent.KEYCODE_BACK && event.action != KeyEvent.ACTION_MULTIPLE &&
            MoblBridge.key(
                event.action == KeyEvent.ACTION_DOWN, event.keyCode, event.metaState,
                event.getUnicodeChar(), event.getUnicodeChar(0), event.repeatCount,
            )
        ) {
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun onStart() {
        super.onStart()
        lifecycle(MoblBridge.PHASE_FOREGROUND)
    }

    override fun onResume() {
        super.onResume()
        lifecycle(MoblBridge.PHASE_ACTIVE)
    }

    override fun onPause() {
        super.onPause()
        lifecycle(MoblBridge.PHASE_INACTIVE)
    }

    override fun onStop() {
        super.onStop()
        lifecycle(MoblBridge.PHASE_BACKGROUND)
    }

    @Suppress("DEPRECATION") // The RUNNING_* levels are only sent before API 34, and by `am send-trim-memory`.
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        // Warn from RUNNING_LOW up, including the background levels; UI_HIDDEN only means "not visible".
        if (started && level >= TRIM_MEMORY_RUNNING_LOW && level != TRIM_MEMORY_UI_HIDDEN) MoblBridge.memoryWarning()
    }

    @Suppress("OVERRIDE_DEPRECATION", "DEPRECATION")
    override fun onLowMemory() {
        super.onLowMemory()
        if (started) MoblBridge.memoryWarning()
    }

    /** Replaces the app with a plain message; also used when Vulkan is advertised but broken. */
    fun showUnsupported() {
        setContentView(TextView(this).apply {
            text = "This device's graphics aren't supported: the app needs Vulkan 1.1."
            gravity = Gravity.CENTER
            setPadding(48, 48, 48, 48)
        })
    }

    // `started` is false on unsupported devices, where libclient.so was never loaded.
    private fun lifecycle(phase: Int) {
        if (started) MoblBridge.lifecycle(phase)
    }

    private companion object {
        var started = false

        // VK_MAKE_API_VERSION(0, 1, 1, 0); also in the app manifest's uses-feature.
        const val VULKAN_1_1 = 0x401000
    }
}
