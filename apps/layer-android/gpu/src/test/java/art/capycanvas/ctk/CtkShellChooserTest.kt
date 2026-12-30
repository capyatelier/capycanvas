package art.capycanvas.ctk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CtkShellChooserTest {
    @Test
    fun aRequestCodeTellsWhetherTheChooserOpensFiles() {
        for (opens in listOf(false, true)) for (id in listOf(0, 1, 255)) {
            assertEquals(Chooser(id, opens), chooserOf(chooserRequest(Chooser(id, opens))))
        }
        assertNull(chooserOf(chooserRequest(Chooser(0, false)) - 1))
        assertNull(chooserOf(chooserRequest(Chooser(255, true)) + 1))
    }
}
