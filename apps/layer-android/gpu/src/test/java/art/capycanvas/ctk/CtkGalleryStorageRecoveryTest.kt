package art.capycanvas.ctk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CtkGalleryStorageRecoveryTest {
    @Test
    fun backupRecoveryOnlyTouchesManagedDrawingsAndTrashMeta() {
        val nowMs = 10_000_000_000L
        val entries = listOf(
            SafRecoveryEntry("b1", ".tmp-bak-Harbour.capy", false, nowMs - 1_000L),
            SafRecoveryEntry("b2", ".tmp-bak-Sketch.capy", false, nowMs - 1_000L),
            SafRecoveryEntry("f2", "Sketch.capy", false, nowMs - 500L),
            SafRecoveryEntry("b3", ".tmp-bak-.meta.json", false, nowMs - 1_000L),
            SafRecoveryEntry("b4", ".tmp-bak-notes.txt", false, nowMs - 1_000L),
            SafRecoveryEntry("f4", "notes.txt", false, nowMs - 500L),
            SafRecoveryEntry("b5", ".tmp-bak-readme.md", false, nowMs - 1_000L),
            SafRecoveryEntry("b6", ".tmp-bak-.capy", false, nowMs - 1_000L),
            SafRecoveryEntry("b7", ".tmp-bak-.tmp-1-2.capy", false, nowMs - 1_000L),
            SafRecoveryEntry("d1", ".tmp-bak-Dir.capy", true, nowMs - 1_000L)
        )

        val plan = planSafDirRecovery(entries, nowMs)
        assertEquals(
            listOf(
                SafRecoveryAction.Restore("b1", "Harbour.capy"),
                SafRecoveryAction.Delete("b2"),
                SafRecoveryAction.Restore("b3", ".meta.json")
            ),
            plan
        )
    }

    @Test
    fun backupRecoveryDeletesStaleTrashMetaBackupWhenMetaExists() {
        val nowMs = 10_000_000_000L
        val entries = listOf(
            SafRecoveryEntry("m1", ".meta.json", false, nowMs - 500L),
            SafRecoveryEntry("mb1", ".tmp-bak-.meta.json", false, nowMs - 1_000L)
        )

        assertEquals(
            listOf(SafRecoveryAction.Delete("mb1")),
            planSafDirRecovery(entries, nowMs)
        )
    }

    @Test
    fun staleManagedTempsAreDeletedWhileFreshOrUserTempsRemain() {
        val nowMs = 10_000_000_000L
        val entries = listOf(
            SafRecoveryEntry("t_stale", ".tmp-123456789-1.capy", false, nowMs - STALE_TEMP_AGE_MS),
            SafRecoveryEntry("t_older", ".tmp-987654321-42.capy", false, nowMs - STALE_TEMP_AGE_MS - 60_000L),
            SafRecoveryEntry("t_fresh", ".tmp-555555555-2.capy", false, nowMs - STALE_TEMP_AGE_MS + 1_000L),
            SafRecoveryEntry("t_unknown_time", ".tmp-666666666-3.capy", false, 0L),
            SafRecoveryEntry("t_user_capy", ".tmp-notes.capy", false, nowMs - STALE_TEMP_AGE_MS - 60_000L),
            SafRecoveryEntry("t_user_txt", ".tmp-123-1.txt", false, nowMs - STALE_TEMP_AGE_MS - 60_000L),
            SafRecoveryEntry("t_dir", ".tmp-123-1.capy", true, nowMs - STALE_TEMP_AGE_MS - 60_000L)
        )

        assertEquals(
            listOf(
                SafRecoveryAction.Delete("t_stale"),
                SafRecoveryAction.Delete("t_older")
            ),
            planSafDirRecovery(entries, nowMs)
        )
        assertTrue(isManagedTempName(".tmp-123456789-1.capy"))
        assertFalse(isManagedTempName(".tmp-bak-Harbour.capy"))
        assertFalse(isManagedTempName(".tmp-123-4-5.capy"))
        assertFalse(isManagedTempName(".tmp--1.capy"))
        assertFalse(isManagedBackupTarget("notes.txt"))
        assertTrue(isManagedBackupTarget("Harbour.CAPY"))
        assertTrue(isManagedBackupTarget(".meta.json"))
    }
}
