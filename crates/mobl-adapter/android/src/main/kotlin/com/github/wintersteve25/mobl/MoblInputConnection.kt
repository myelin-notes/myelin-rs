package com.github.wintersteve25.mobl

import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.ExtractedText
import android.view.inputmethod.ExtractedTextRequest

/**
 * Forwards the IME's edits to the focused gpui text field (`PlatformInputHandler`) through
 * [MoblBridge]. gpui owns the text; offsets here are UTF-16, the same as gpui's and Java's.
 * Hardware keys never come through here unless the IME consumes them, so each key is inserted
 * either by the IME (via this connection) or by gpui (via `MoblActivity.dispatchKeyEvent`), once.
 */
class MoblInputConnection(view: View) : BaseInputConnection(view, false) {
    override fun getTextBeforeCursor(n: Int, flags: Int): CharSequence? {
        val s = MoblBridge.textState() ?: return null
        return MoblBridge.textRange(maxOf(0, s[0] - n), s[0])
    }

    override fun getTextAfterCursor(n: Int, flags: Int): CharSequence? {
        val s = MoblBridge.textState() ?: return null
        return MoblBridge.textRange(s[1], if (s[4] >= 0) minOf(s[4], s[1] + n) else s[1] + n)
    }

    override fun getSelectedText(flags: Int): CharSequence? {
        val s = MoblBridge.textState() ?: return null
        return if (s[0] == s[1]) null else MoblBridge.textRange(s[0], s[1])
    }

    override fun getExtractedText(request: ExtractedTextRequest?, flags: Int): ExtractedText? {
        val s = MoblBridge.textState() ?: return null
        if (s[4] < 0) return null
        return ExtractedText().apply {
            text = MoblBridge.textRange(0, s[4])
            selectionStart = s[0]
            selectionEnd = s[1]
        }
    }

    override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
        val s = MoblBridge.textState() ?: return false
        val start = if (s[2] >= 0) s[2] else s[0]
        MoblBridge.textReplace(-1, -1, text.toString())
        if (newCursorPosition != 1) {
            val at = if (newCursorPosition > 0) start + text.length + newCursorPosition - 1 else start + newCursorPosition
            MoblBridge.textSelect(maxOf(0, at), maxOf(0, at))
        }
        return true
    }

    override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
        val cursor = (if (newCursorPosition > 0) text.length + newCursorPosition - 1 else newCursorPosition)
            .coerceIn(0, text.length)
        MoblBridge.textMark(-1, -1, text.toString(), cursor, cursor)
        return true
    }

    override fun setComposingRegion(start: Int, end: Int): Boolean {
        val a = minOf(start, end).coerceAtLeast(0)
        val b = maxOf(start, end).coerceAtLeast(0)
        if (a == b) {
            MoblBridge.textUnmark()
            return true
        }
        val text = MoblBridge.textRange(a, b) ?: return false
        MoblBridge.textMark(a, b, text, text.length, text.length)
        return true
    }

    override fun finishComposingText(): Boolean {
        MoblBridge.textUnmark()
        return true
    }

    override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
        val s = MoblBridge.textState() ?: return false
        // After first: deleting before the cursor would shift its offsets.
        if (afterLength > 0) MoblBridge.textReplace(s[1], s[1] + afterLength, "")
        if (beforeLength > 0) MoblBridge.textReplace(maxOf(0, s[0] - beforeLength), s[0], "")
        return true
    }

    override fun setSelection(start: Int, end: Int): Boolean {
        MoblBridge.textSelect(minOf(start, end), maxOf(start, end))
        return true
    }

    // Backspace and Enter from soft keyboards take gpui's key path, so its bindings handle them.
    override fun sendKeyEvent(event: KeyEvent): Boolean = MoblBridge.sendKey(event) || super.sendKeyEvent(event)

    override fun performEditorAction(editorAction: Int): Boolean {
        for (action in intArrayOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) {
            MoblBridge.sendKey(KeyEvent(action, KeyEvent.KEYCODE_ENTER))
        }
        return true
    }
}
