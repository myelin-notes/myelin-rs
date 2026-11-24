package com.github.wintersteve25.mobl

import android.app.Activity
import android.os.Bundle
import android.system.Os

/**
 * Hosts the app's one gpui window. The Rust app outlives this Activity: a recreated Activity
 * (rotation, config change) gets a new surface that Rust attaches to the existing window.
 */
open class MoblActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (!started) {
            started = true
            // Rust's std::env::temp_dir() reads TMPDIR, which Android leaves unset.
            Os.setenv("TMPDIR", cacheDir.absolutePath, true)
            System.loadLibrary("client")
            MoblBridge.start()
        }
        setContentView(MoblSurfaceView(this))
    }

    private companion object {
        var started = false
    }
}
