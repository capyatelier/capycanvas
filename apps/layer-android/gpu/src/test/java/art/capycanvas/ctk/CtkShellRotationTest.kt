package art.capycanvas.ctk

import android.view.WindowManager
import org.junit.Assert.assertEquals
import org.junit.Test

class CtkShellRotationTest {
    @Test
    fun preDrawWithNewDisplayRotationBeforeSurfaceChangedKeepsSurfaceRotation() {
        var surfaceRotation = 3
        var surfaceDisplayId = 0

        surfaceRotation = resolvedSurfaceRotation(surfaceRotation, surfaceDisplayId, 0, 1)
        assertEquals(3, surfaceRotation)

        surfaceRotation = 1
        surfaceDisplayId = 0
        surfaceRotation = resolvedSurfaceRotation(surfaceRotation, surfaceDisplayId, 0, 1)
        assertEquals(1, surfaceRotation)

        surfaceRotation = resolvedSurfaceRotation(surfaceRotation, surfaceDisplayId, 2, 2)
        surfaceDisplayId = 2
        assertEquals(2, surfaceRotation)

        surfaceRotation = resolvedSurfaceRotation(surfaceRotation, surfaceDisplayId, 2, 0)
        assertEquals(2, surfaceRotation)
    }

    @Test
    fun rotationAnimationUsesJumpcutOnApi35AndSeamlessBelow() {
        for (sdk in 31..34) {
            assertEquals(WindowManager.LayoutParams.ROTATION_ANIMATION_SEAMLESS, rotationAnimationForSdk(sdk))
        }
        for (sdk in 35..37) {
            assertEquals(WindowManager.LayoutParams.ROTATION_ANIMATION_JUMPCUT, rotationAnimationForSdk(sdk))
        }
    }
}
