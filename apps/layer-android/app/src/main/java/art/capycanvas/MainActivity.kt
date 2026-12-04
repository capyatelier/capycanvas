package art.capycanvas

import android.annotation.SuppressLint
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.graphics.ColorSpace
import androidx.activity.OnBackPressedCallback
import android.os.Bundle
import android.view.KeyEvent
import android.view.KeyCharacterMap
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory

class MainActivity : ComponentActivity() {
    internal val launchSplash by lazy { LaunchSplashWindow(this) }
    val host: CanvasHost by viewModels {
        viewModelFactory {
            initializer { CanvasHost(application, screenInfo(androidx.core.content.ContextCompat.getDisplayOrDefault(this@MainActivity))) }
        }
    }
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        launchSplash.install()
        host.attachWindow(this)
        if(isFinishing)return
        updateDeviceClass()
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() { host.drawingTabs.closeWindow() }
        })
        enableEdgeToEdge()
        window.enterCanvasFullscreen()
        window.colorMode=if(wideColorWindow())ActivityInfo.COLOR_MODE_WIDE_COLOR_GAMUT else ActivityInfo.COLOR_MODE_DEFAULT
        updateTheme(resources.configuration)
        setContentView(CanvasContent(this, host))
        if(savedInstanceState==null)openIntent(intent)
    }
    override fun onNewIntent(intent:android.content.Intent) {
        super.onNewIntent(intent);setIntent(intent);openIntent(intent)
    }
    private fun openIntent(intent:android.content.Intent) {
        val uris=when(intent.action) {
            android.content.Intent.ACTION_VIEW->listOfNotNull(intent.data)
            android.content.Intent.ACTION_SEND->listOfNotNull(androidx.core.content.IntentCompat.getParcelableExtra(intent,android.content.Intent.EXTRA_STREAM,android.net.Uri::class.java))
            android.content.Intent.ACTION_SEND_MULTIPLE->androidx.core.content.IntentCompat.getParcelableArrayListExtra(intent,android.content.Intent.EXTRA_STREAM,android.net.Uri::class.java).orEmpty()
            else->emptyList()
        }.filter(android.net.Uri::fromContentProvider)
        if(uris.isNotEmpty())host.documents.openUris(uris,intent.flags)
    }
    private fun wideColorWindow()=resources.configuration.isScreenWideColorGamut&&
        androidx.core.content.ContextCompat.getDisplayOrDefault(this).preferredWideGamutColorSpace?.id==ColorSpace.Named.DISPLAY_P3.ordinal
    private fun updateTheme(config: Configuration) {
        host.dispatch(obj("type" to "system_theme_changed", "theme" to
            if (config.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES) "dark" else "light",
            "accent" to if (android.os.Build.VERSION.SDK_INT >= 31)
                "#%06x".format(getColor(android.R.color.system_accent1_500) and 0xffffff) else null))
    }
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        updateTheme(newConfig)
        updateDeviceClass()
        host.systemLocalesChanged(newConfig.locales)
    }
    private val devices = object : android.hardware.input.InputManager.InputDeviceListener {
        override fun onInputDeviceAdded(id: Int) { host.forgetPenDevice(id) }
        override fun onInputDeviceChanged(id: Int) { host.forgetPenDevice(id) }
        override fun onInputDeviceRemoved(id: Int) {
            host.forgetPenDevice(id)
            host.input(obj("type" to "axes", "pan" to org.json.JSONArray(listOf(0, 0)), "zoom" to 0))
            for (code in KeyEvent.KEYCODE_BUTTON_A..KeyEvent.KEYCODE_BUTTON_MODE) deviceKey(code)?.let { key ->
                host.input(obj("type" to "key", "key" to key, "pressed" to false, "repeat" to false))
            }
        }
    }
    private val displays = object : android.hardware.display.DisplayManager.DisplayListener {
        override fun onDisplayAdded(id: Int) = Unit
        override fun onDisplayRemoved(id: Int) = Unit
        override fun onDisplayChanged(id: Int) {
            val display = window.decorView.display?.takeIf { it.displayId == id } ?: return
            updateDeviceClass()
            host.displayRefresh(display.refreshRate)
        }
    }
    override fun onStart() {
        super.onStart()
        host.recovery.foreground()
        getSystemService(android.hardware.input.InputManager::class.java).registerInputDeviceListener(devices, null)
        getSystemService(android.hardware.display.DisplayManager::class.java).registerDisplayListener(displays, null)
        window.decorView.display?.let { host.displayRefresh(it.refreshRate) }
        host.systemLocalesChanged(resources.configuration.locales)
        host.filterPreviewCache.resume()
        if (!host.restartingWindow) host.workspaceInput(obj("type" to "resume"))
        host.restartingWindow = false
    }
    override fun onPause() {
        host.retirePhoneContacts()
        host.endCalibrationMotion()
        host.input(obj("type" to "blur"))
        super.onPause()
    }
    override fun onStop() {
        getSystemService(android.hardware.input.InputManager::class.java).unregisterInputDeviceListener(devices)
        getSystemService(android.hardware.display.DisplayManager::class.java).unregisterDisplayListener(displays)
        host.filterPreviewCache.pause()
        host.recovery.background()
        host.restartingWindow = isChangingConfigurations
        if (!host.restartingWindow) host.workspaceInput(obj("type" to "suspend"))
        super.onStop()
    }
    override fun onDestroy() {
        launchSplash.close()
        host.detachWindow(this)
        super.onDestroy()
    }
    // This is Activity's public Window.Callback override. AndroidX's internal
    // superclass carries a class-wide restriction that lint also inherits here.
    @SuppressLint("RestrictedApi")
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (host.launchHolding(launchSplash.reveal) && host.dialogKeyHandler == null)
            return if (event.keyCode == KeyEvent.KEYCODE_BACK || deviceKey(event.keyCode) != null) super.dispatchKeyEvent(event) else true
        host.shaderInput()
        if (host.textComposition.owns(event)) return super.dispatchKeyEvent(event)
        if (host.numberKeyHandler?.invoke(event) == true) return true
        host.dialogKeyHandler?.let { return it(event) || super.dispatchKeyEvent(event) }
        if (host.headerKeyHandler?.invoke(event) == true) return true
        if (host.brushSettingsKeyHandler?.invoke(event) == true) return true
        host.menuKeyHandler?.let { return it(event) || super.dispatchKeyEvent(event) }
        if (host.dividerFocus != null && event.keyCode in listOf(KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN)) { host.key(event); return true }
        if (host.drawingTabs.key(event)) return true
        if (host.palettes.key(event)) return true
        if (event.action == KeyEvent.ACTION_DOWN && host.workspaceInteraction?.phone?.active == true) host.retirePhoneContacts()
        if (event.action == KeyEvent.ACTION_DOWN && (event.isCtrlPressed || event.isMetaPressed))
            host.dispatch(obj("type" to "command_search", "action" to obj("type" to "focus",
                "focus" to host.commandFocus())))
        if (host.claimsDeviceKey(event)) {
            host.key(event)
            return true
        }
        if (deviceKey(event.keyCode) != null) return super.dispatchKeyEvent(event)
        if (!host.drawingTabs.takes(event)) host.key(event)
        return super.dispatchKeyEvent(event)
    }
    override fun dispatchTouchEvent(event: android.view.MotionEvent): Boolean {
        host.shaderInput()
        if (event.actionMasked == android.view.MotionEvent.ACTION_DOWN && host.brushSettingsFocused && host.colorEditor == null) {
            val pt = androidx.compose.ui.geometry.Offset(event.x, event.y)
            if (host.brushSettingsBounds?.contains(pt) != true) host.setBrushSettingsFocus(false)
        }
        host.observePen(event, window.decorView.display?.rotation ?: 0)
        PointerScrollbars.input(event)
        return try { super.dispatchTouchEvent(event) } finally {
            if(event.actionMasked == android.view.MotionEvent.ACTION_UP || event.actionMasked == android.view.MotionEvent.ACTION_CANCEL)
                host.workspaceInteraction?.phone?.endGesture()
        }
    }
    override fun dispatchGenericMotionEvent(event: android.view.MotionEvent): Boolean {
        host.shaderInput()
        host.observePen(event, window.decorView.display?.rotation ?: 0)
        if (!event.isFromSource(android.view.InputDevice.SOURCE_JOYSTICK)) PointerScrollbars.input(event)
        if (event.isFromSource(android.view.InputDevice.SOURCE_JOYSTICK) && event.actionMasked == android.view.MotionEvent.ACTION_MOVE) {
            fun axis(axis: Int): Double {
                val flat = event.device?.getMotionRange(axis, event.source)?.flat ?: 0f
                return event.getAxisValue(axis).let { if (kotlin.math.abs(it) > flat) it.toDouble() else 0.0 }
            }
            host.input(obj("type" to "axes", "pan" to org.json.JSONArray(listOf(axis(android.view.MotionEvent.AXIS_X), axis(android.view.MotionEvent.AXIS_Y))),
                "zoom" to -axis(android.view.MotionEvent.AXIS_RZ)))
            return true
        }
        return super.dispatchGenericMotionEvent(event)
    }
    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            window.enterCanvasFullscreen()
            host.workspaceInput(obj("type" to "focus"))
        } else {
            host.retirePhoneContacts()
            if (!host.pickerPopupOpen) host.input(obj("type" to "blur"))
        }
    }

    private fun updateDeviceClass() {
        val density = resources.displayMetrics.density
        val size = if (android.os.Build.VERSION.SDK_INT >= 30) windowManager.maximumWindowMetrics.bounds.let { it.width() to it.height() }
        else android.util.DisplayMetrics().also { @Suppress("DEPRECATION") windowManager.defaultDisplay.getRealMetrics(it) }.let { it.widthPixels to it.heightPixels }
        host.deviceClass(minOf(size.first, size.second) / density < 600f)
    }
}

internal fun deviceKey(code: Int): String? = when (code) {
    KeyEvent.KEYCODE_VOLUME_UP -> "volumeup"
    KeyEvent.KEYCODE_VOLUME_DOWN -> "volumedown"
    KeyEvent.KEYCODE_VOLUME_MUTE -> "volumemute"
    KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> "mediaplaypause"
    KeyEvent.KEYCODE_MEDIA_NEXT -> "mediatracknext"
    KeyEvent.KEYCODE_MEDIA_PREVIOUS -> "mediatrackprevious"
    KeyEvent.KEYCODE_BUTTON_A -> "gamepad_a"
    KeyEvent.KEYCODE_BUTTON_B -> "gamepad_b"
    KeyEvent.KEYCODE_BUTTON_X -> "gamepad_x"
    KeyEvent.KEYCODE_BUTTON_Y -> "gamepad_y"
    KeyEvent.KEYCODE_BUTTON_L1 -> "gamepad_l1"
    KeyEvent.KEYCODE_BUTTON_R1 -> "gamepad_r1"
    KeyEvent.KEYCODE_BUTTON_L2 -> "gamepad_l2"
    KeyEvent.KEYCODE_BUTTON_R2 -> "gamepad_r2"
    KeyEvent.KEYCODE_BUTTON_SELECT -> "gamepad_select"
    KeyEvent.KEYCODE_BUTTON_START -> "gamepad_start"
    KeyEvent.KEYCODE_BUTTON_THUMBL -> "gamepad_l3"
    KeyEvent.KEYCODE_BUTTON_THUMBR -> "gamepad_r3"
    KeyEvent.KEYCODE_BUTTON_MODE -> "gamepad_home"
    else -> null
}

/** Device keys keep their system meaning unless a shortcut claims them. */
internal fun CanvasHost.claimsDeviceKey(event: KeyEvent): Boolean {
    val name = deviceKey(event.keyCode) ?: return false
    val shortcuts = snapshot?.objectOrNull("state")?.objectOrNull("settings")?.optJSONObject("shortcuts") ?: return false
    val holds = snapshot?.objectOrNull("state")?.objectOrNull("settings")?.optJSONArray("hold_keys")?.objects().orEmpty()
    return holds.any { it.objectOrNull("key")?.optString("key") == name } || shortcuts.keys().asSequence().any { id ->
        shortcuts.optJSONArray(id)?.objects()?.any { it.optString("key") == name } == true
    }
}

/** Both the Activity and native dialog windows forward the same key schema. */
internal fun CanvasHost.key(event: KeyEvent) {
    if (textComposition.owns(event)) return
    if (numberKeyHandler?.invoke(event) == true) return
    if (pointControlFocus != null && (event.action == KeyEvent.ACTION_UP || !(event.isCtrlPressed || event.isMetaPressed || event.isAltPressed))
        && event.keyCode in listOf(KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_DEL, KeyEvent.KEYCODE_FORWARD_DEL, KeyEvent.KEYCODE_ESCAPE)) return
    if (rangeControlFocus != null && event.keyCode in listOf(KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT,
        KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_PAGE_UP, KeyEvent.KEYCODE_PAGE_DOWN,
        KeyEvent.KEYCODE_MOVE_HOME, KeyEvent.KEYCODE_MOVE_END, KeyEvent.KEYCODE_ESCAPE)) return
    if (colorControlFocus != null && event.keyCode in listOf(KeyEvent.KEYCODE_SPACE, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER)) return
    val key = keyName(event)
    if (key != null) input(obj("type" to "key", "key" to key, "latin" to latinKey(event, key, latinKeyMap), "pressed" to (event.action == KeyEvent.ACTION_DOWN),
            "repeat" to (event.repeatCount > 0), "editing" to editingText, "divider" to (dividerFocus ?: org.json.JSONObject.NULL),
            "modifiers" to obj("command" to (event.isCtrlPressed || event.isMetaPressed), "shift" to event.isShiftPressed, "alt" to event.isAltPressed)))
}

internal fun latinKey(event: KeyEvent, key: String, map: KeyCharacterMap?): String? =
    map?.get(event.keyCode, event.metaState and KeyEvent.META_SHIFT_MASK)?.takeIf { it in 33..126 }
        ?.toChar()?.toString()?.takeUnless { it == key }

/** The shared key names the core records and matches. */
internal fun keyName(event: KeyEvent): String? = when (event.keyCode) {
    KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_SHIFT_RIGHT -> "shift"
    KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_ALT_RIGHT -> "alt"
    KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT -> "control"
    KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT -> "meta"
    KeyEvent.KEYCODE_SPACE -> " "
    KeyEvent.KEYCODE_ESCAPE -> "escape"
    KeyEvent.KEYCODE_ENTER -> "enter"
    KeyEvent.KEYCODE_TAB -> "tab"
    KeyEvent.KEYCODE_DEL -> "backspace"
    KeyEvent.KEYCODE_FORWARD_DEL -> "delete"
    KeyEvent.KEYCODE_INSERT -> "insert"
    KeyEvent.KEYCODE_MOVE_HOME -> "home"
    KeyEvent.KEYCODE_MOVE_END -> "end"
    KeyEvent.KEYCODE_PAGE_UP -> "pageup"
    KeyEvent.KEYCODE_PAGE_DOWN -> "pagedown"
    in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> "f${event.keyCode - KeyEvent.KEYCODE_F1 + 1}"
    KeyEvent.KEYCODE_DPAD_LEFT -> "arrowleft"
    KeyEvent.KEYCODE_DPAD_RIGHT -> "arrowright"
    KeyEvent.KEYCODE_DPAD_UP -> "arrowup"
    KeyEvent.KEYCODE_DPAD_DOWN -> "arrowdown"
    in KeyEvent.KEYCODE_BUTTON_1..KeyEvent.KEYCODE_BUTTON_16 -> "pad_button_${event.keyCode - KeyEvent.KEYCODE_BUTTON_1 + 1}"
    else -> deviceKey(event.keyCode) ?: event.getUnicodeChar(event.metaState and (KeyEvent.META_SHIFT_MASK or KeyEvent.META_CAPS_LOCK_ON))
        .takeIf { it > 0 && Character.isValidCodePoint(it) }?.let { String(Character.toChars(it)) }
}
