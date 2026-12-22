package com.github.wintersteve25.mobl

import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.OpenableColumns
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.view.HapticFeedbackConstants
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** System services behind `MoblBridge.sync` (answers at once) and `MoblBridge.invoke` (answers through `complete`). UI thread. */
object MoblServices {
    private const val KEY_ALIAS = "mobl_credentials"
    private var thermalListening = false

    private var pickId = 0L

    fun sync(method: String, arg: String): String? {
        val activity = MoblBridge.activity ?: return null
        return when (method) {
            "output" -> OutputViews.command(activity, org.json.JSONObject(arg))
            "appearance" -> activity.resources.configuration.uiMode.toString()
            "clipboardRead" -> activity.getSystemService(ClipboardManager::class.java)
                .primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(activity)?.toString()
            "clipboardReadHtml" -> activity.getSystemService(ClipboardManager::class.java)
                .primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.htmlText
            "clipboardWrite" -> {
                activity.getSystemService(ClipboardManager::class.java)
                    .setPrimaryClip(ClipData.newPlainText("text", arg))
                null
            }
            "openUrl" -> {
                try {
                    activity.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(arg)))
                } catch (e: android.content.ActivityNotFoundException) {
                    android.util.Log.w("mobl", "no app opens $arg")
                }
                null
            }
            "thermal" -> {
                listenForThermal(activity)
                if (Build.VERSION.SDK_INT >= 29) {
                    activity.getSystemService(PowerManager::class.java).currentThermalStatus.toString()
                } else "0"
            }
            "haptic" -> {
                val kind = when (arg) {
                    "alignment" -> HapticFeedbackConstants.KEYBOARD_TAP
                    "levelChange" -> HapticFeedbackConstants.CLOCK_TICK
                    else -> HapticFeedbackConstants.CONTEXT_CLICK
                }
                MoblBridge.view?.performHapticFeedback(kind)
                null
            }
            else -> null
        }
    }

    // API 29+. Registered on the first thermal read, which gpui makes at startup.
    fun listenForThermal(context: Context) {
        if (thermalListening || Build.VERSION.SDK_INT < 29) return
        thermalListening = true
        val app = context.applicationContext
        app.getSystemService(PowerManager::class.java)
            .addThermalStatusListener(app.mainExecutor) { MoblBridge.thermalChanged() }
    }

    fun invoke(id: Long, method: String, args: String) {
        try {
            // Calls without arguments send `null`.
            val json = if (args == "null") JSONObject() else JSONObject(args)
            when (method) {
                "alert.show" -> alert(id, json)
                "files.pick" -> pick(id, json.getBoolean("multiple"))
                "credentials.write" -> {
                    writeCredentials(json)
                    MoblBridge.complete(id, "null", null)
                }
                "credentials.read" -> MoblBridge.complete(id, readCredentials(json.getString("url")), null)
                "credentials.delete" -> {
                    prefs().edit().remove(json.getString("url")).apply()
                    MoblBridge.complete(id, "null", null)
                }
                else -> MoblFeatures.invoke(id, method, json)
            }
        } catch (e: Exception) {
            MoblBridge.complete(id, null, e.toString())
        }
    }

    private fun alert(id: Long, json: JSONObject) {
        val activity = MoblBridge.activity ?: throw IllegalStateException("no Activity")
        val buttons = json.getJSONArray("buttons")
        val cancel = if (json.isNull("cancel")) -1 else json.getInt("cancel")
        var answered = false
        fun answer(index: Int) {
            if (!answered) {
                answered = true
                MoblBridge.complete(id, index.toString(), null)
            }
        }
        val builder = AlertDialog.Builder(activity).setTitle(json.getString("title"))
        if (!json.isNull("detail")) builder.setMessage(json.getString("detail"))
        // A dialog has three button slots; the first answer takes the positive one.
        if (buttons.length() > 0) builder.setPositiveButton(buttons.getString(0)) { _, _ -> answer(0) }
        if (buttons.length() > 1) builder.setNegativeButton(buttons.getString(1)) { _, _ -> answer(1) }
        if (buttons.length() > 2) builder.setNeutralButton(buttons.getString(2)) { _, _ -> answer(2) }
        // Back and a tap outside the dialog both cancel it.
        if (cancel >= 0) builder.setOnCancelListener { answer(cancel) } else builder.setCancelable(false)
        builder.show()
    }

    private fun pick(id: Long, multiple: Boolean) {
        val activity = MoblBridge.activity ?: throw IllegalStateException("no Activity")
        pickId = id
        activity.pickFiles(multiple)
    }

    /** The files [uris] the picker returned (empty on cancel), copied into the cache dir for Rust to open. */
    fun picked(context: Context, uris: List<Uri>) {
        val id = pickId
        if (uris.isEmpty()) return MoblBridge.complete(id, "null", null)
        // Copying can be slow; `complete` may be called from any thread.
        Thread {
            try {
                val dir = File(context.cacheDir, "picked/$id").apply { mkdirs() }
                val paths = JSONArray()
                uris.forEachIndexed { index, uri ->
                    val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                        ?.use { if (it.moveToFirst()) it.getString(0) else null }
                    val target = File(dir, "$index-" + File(name ?: "file").name)
                    context.contentResolver.openInputStream(uri)!!.use { input ->
                        target.outputStream().use { input.copyTo(it) }
                    }
                    paths.put(target.absolutePath)
                }
                MoblBridge.complete(id, paths.toString(), null)
            } catch (e: Exception) {
                MoblBridge.complete(id, null, e.toString())
            }
        }.start()
    }

    private fun prefs() = MoblBridge.activity!!.getSharedPreferences("mobl_credentials", Context.MODE_PRIVATE)

    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return it }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(
                KeyGenParameterSpec.Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
            generateKey()
        }
    }

    private fun writeCredentials(json: JSONObject) {
        val password = json.getJSONArray("password").let { array -> ByteArray(array.length()) { array.getInt(it).toByte() } }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key()) }
        val stored = JSONObject()
            .put("username", json.getString("username"))
            .put("iv", Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
            .put("password", Base64.encodeToString(cipher.doFinal(password), Base64.NO_WRAP))
        prefs().edit().putString(json.getString("url"), stored.toString()).apply()
    }

    /** JSON `{username, password: [bytes]}`, or `null` when nothing is stored. */
    private fun readCredentials(url: String): String {
        val stored = JSONObject(prefs().getString(url, null) ?: return "null")
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply {
            init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, Base64.decode(stored.getString("iv"), Base64.NO_WRAP)))
        }
        val password = cipher.doFinal(Base64.decode(stored.getString("password"), Base64.NO_WRAP))
        return JSONObject()
            .put("username", stored.getString("username"))
            .put("password", JSONArray(password.map { it.toInt() and 0xff }))
            .toString()
    }
}
