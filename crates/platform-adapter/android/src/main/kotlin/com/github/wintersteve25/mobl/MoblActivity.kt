package com.github.wintersteve25.mobl

import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Bundle
import android.system.Os
import android.view.Gravity
import android.view.KeyEvent
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.WindowCompat

/**
 * Hosts the app's one gpui window. The Rust app outlives this Activity: a recreated Activity
 * gets a new surface that Rust attaches to the existing window.
 */
open class MoblActivity : ComponentActivity() {
    // Registered at construction, as the result API requires.
    private val pickOne = registerForActivityResult(ActivityResultContracts.OpenDocument()) {
        MoblServices.picked(this, listOfNotNull(it))
    }
    private val pickMany = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) {
        MoblServices.picked(this, it)
    }

    private val pickTree = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) {
        MoblFeatures.folderPicked(this, it)
    }

    fun pickFolder() = pickTree.launch(null)

    fun pickFiles(multiple: Boolean) {
        if (multiple) pickMany.launch(arrayOf("*/*")) else pickOne.launch(arrayOf("*/*"))
    }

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
            // Read by `platform_adapter::app_data_dir`.
            Os.setenv("MOBL_DATA_DIR", filesDir.absolutePath, true)
            System.loadLibrary("client")
            MoblBridge.start()
        }
        MoblBridge.activity = this
        MoblFeatures.logPersisted(this)
        MoblServices.listenForThermal(this)
        // A recreated Activity gets the same Intent again; only a fresh launch carries a new link.
        if (savedInstanceState == null) openLink(intent)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        // Disabled means the system handles back, which backgrounds or finishes this Activity.
        MoblBridge.backCallback = object : OnBackPressedCallback(MoblBridge.backIsEnabled) {
            override fun handleOnBackPressed() = MoblBridge.backPressed()
        }.also { onBackPressedDispatcher.addCallback(this, it) }
        setContentView(MoblSurfaceView(this))
        OutputViews.attach(this)
    }

    // singleTask: a link opened while the app runs arrives here instead of in a second Activity.
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openLink(intent)
    }

    private fun openLink(intent: Intent) {
        val url = intent.takeIf { it.action == Intent.ACTION_VIEW }?.dataString
        if (started && url != null) MoblBridge.openUrl(url)
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (started) MoblBridge.appearanceChanged()
    }

    override fun onDestroy() {
        OutputViews.detach(this)
        if (MoblBridge.activity === this) MoblBridge.activity = null
        super.onDestroy()
    }

    // Runs after the IME, so a key the IME consumed (composition) never reaches gpui as well.
    // Back goes to the OnBackPressedDispatcher; keys gpui doesn't use go on to the system.
    // RestrictedApi: lint false positive, this overrides the public Activity.dispatchKeyEvent.
    @SuppressLint("RestrictedApi")
    override fun dispatchKeyEvent(event: KeyEvent): Boolean =
        (started && MoblBridge.sendKey(event)) || super.dispatchKeyEvent(event)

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
