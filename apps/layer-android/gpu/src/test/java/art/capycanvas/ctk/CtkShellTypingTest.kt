package art.capycanvas.ctk

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Test

class CtkShellTypingTest {
    @Test
    fun undoAndRedoReachTheAppBeforeTheKeyboardAppWhileTyping() {
        val ctrl = KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON
        val shift = KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON
        val beforeKeyboardApp = listOf(KeyEvent.KEYCODE_Z to ctrl, KeyEvent.KEYCODE_Z to (ctrl or shift), KeyEvent.KEYCODE_Y to ctrl)
        for ((key, meta) in beforeKeyboardApp) {
            assertEquals(true, isHistoryShortcutWhileTyping(true, key, meta))
            assertEquals(false, isHistoryShortcutWhileTyping(false, key, meta))
        }
        val throughKeyboardApp = listOf(KeyEvent.KEYCODE_Z to 0, KeyEvent.KEYCODE_Z to shift, KeyEvent.KEYCODE_SPACE to ctrl, KeyEvent.KEYCODE_A to ctrl)
        for ((key, meta) in throughKeyboardApp) assertEquals(false, isHistoryShortcutWhileTyping(true, key, meta))
    }
}
