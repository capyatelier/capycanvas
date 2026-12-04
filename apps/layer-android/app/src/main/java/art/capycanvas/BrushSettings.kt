package art.capycanvas

import android.graphics.Bitmap
import android.view.KeyEvent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import androidx.compose.ui.zIndex
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.nio.ByteBuffer
import kotlin.coroutines.resume
import kotlin.math.hypot
import kotlin.math.roundToInt

private val PenIcons = mapOf(
    "pressure" to "pen-pressure",
    "tilt" to "pen-tilt",
    "twist" to "pen-twist",
    "speed" to "pen-speed",
    "direction" to "pen-direction",
    "random" to "pen-random",
    "fade" to "pen-fade",
    "stroke_random" to "pen-random",
)

private fun stripIconName(name: String): String = name.removePrefix("layer-").removeSuffix("-symbolic")

private fun penRangeOf(setting: JSONObject): Pair<Double, Double>? =
    setting.optJSONArray("pen_range")?.takeIf { it.length() == 2 }?.let { it.getDouble(0) to it.getDouble(1) }

internal fun alphaBitmap(width: Int, height: Int, alpha: ByteArray): ImageBitmap =
    Bitmap.createBitmap(width, height, Bitmap.Config.ALPHA_8).apply {
        copyPixelsFromBuffer(ByteBuffer.wrap(alpha))
    }.asImageBitmap()

private fun grayBitmap(size: Int, gray: ByteArray): ImageBitmap {
    val pixels = IntArray(gray.size) { index ->
        val v = gray[index].toInt() and 0xFF
        (0xFF shl 24) or (v shl 16) or (v shl 8) or v
    }
    return Bitmap.createBitmap(pixels, size, size, Bitmap.Config.ARGB_8888).asImageBitmap()
}

@Composable internal fun BrushSettingsDot(
    changed: Boolean,
    tooltip: String = "",
    modifier: Modifier = Modifier,
    color: Color = LocalPalette.current.accent,
    testTag: String? = null,
    onClick: (() -> Unit)? = null,
) {
    if (!changed) return
    val dot = @Composable {
        Box(
            Modifier.size(6.dp).clip(CircleShape).background(color)
                .then(if (testTag != null && onClick == null) Modifier.testTag(testTag) else Modifier)
        )
    }
    if (onClick == null) {
        Box(modifier, contentAlignment = Alignment.Center) { dot() }
    } else {
        HoverTip(tooltip, modifier) {
            Box(
                Modifier.size(20.dp).clip(CircleShape)
                    .then(if (testTag != null) Modifier.testTag(testTag) else Modifier)
                    .clickable(onClick = onClick)
                    .semantics { if (tooltip.isNotEmpty()) contentDescription = tooltip },
                contentAlignment = Alignment.Center,
            ) { dot() }
        }
    }
}

@Composable internal fun BrushPenButton(
    host: CanvasHost,
    setting: JSONObject,
    room: Int,
    testTagPrefix: String,
    openSignal: Int = 0,
) {
    val dynamics = setting.optJSONArray("dynamics")?.objects().orEmpty()
    if (dynamics.isEmpty()) return
    val copy = remember(host.catalog) { host.catalog.getJSONObject("native_copy").getJSONObject("brush_settings") }
    val inputs = setting.optJSONArray("inputs")?.values()?.map { it.toString() }.orEmpty()
    val tooltip = setting.optString("pen_tooltip").ifEmpty { copy.getString("pen_dynamics") }
    val id = setting.getString("id")
    var open by remember(id) { mutableStateOf(false) }
    LaunchedEffect(openSignal) { if (openSignal > 0) open = true }

    Box {
        HoverTip(tooltip) {
            Row(
                Modifier.height(18.dp).clip(RoundedCornerShape(4.dp))
                    .clickable { open = !open }
                    .padding(horizontal = 3.dp)
                    .testTag("$testTagPrefix-$id")
                    .semantics { contentDescription = tooltip },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                if (inputs.isEmpty()) {
                    SharedIcon("pen", null, Modifier.size(14.dp).alpha(0.35f))
                } else {
                    val shown = if (inputs.size > room) room - 1 else inputs.size
                    inputs.take(shown).forEach { input ->
                        SharedIcon(PenIcons[input] ?: "pen", null, Modifier.size(14.dp).alpha(0.75f))
                    }
                    if (inputs.size > shown) {
                        Text("+${inputs.size - shown}", fontSize = 11.sp, color = LocalPalette.current.text.copy(alpha = 0.75f))
                    }
                }
            }
        }
        if (open) {
            val density = LocalDensity.current.density
            Popup(
                alignment = Alignment.TopCenter,
                offset = IntOffset(0, (32 * density).roundToInt()),
                onDismissRequest = { open = false },
                properties = PopupProperties(focusable = true),
            ) {
                val colors = LocalPalette.current
                Surface(
                    Modifier.width(280.dp).border(1.dp, colors.divider, SurfaceShape).testTag("brush-dynamics-popover"),
                    shape = SurfaceShape,
                    color = colors.panel,
                    contentColor = colors.text,
                    shadowElevation = 8.dp,
                ) {
                    Column(Modifier.padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(copy.getString("pen_dynamics"), fontWeight = FontWeight.Bold)
                        Text(setting.getString("label"), color = colors.secondary, modifier = Modifier.padding(bottom = 4.dp))
                        dynamics.forEach { dynamic ->
                            val dynSetting = dynamic.getJSONObject("setting")
                            val dynId = dynSetting.getString("id")
                            val dynLabel = dynSetting.getString("label")
                            val dynDesc = dynSetting.optString("description")
                            Row(
                                Modifier.fillMaxWidth().heightIn(min = 28.dp).testTag("brush-dynamic-$dynId"),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                HoverTip(dynDesc.ifEmpty { dynLabel }, Modifier.width(108.dp)) {
                                    Text(
                                        dynLabel,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }
                                NumericSetting(
                                    dynLabel,
                                    dynSetting.number("value"),
                                    dynSetting.getJSONObject("numeric"),
                                    Modifier.weight(1f),
                                    description = dynDesc,
                                    id = dynId,
                                    inline = true,
                                    fieldFill = colors.text.copy(alpha = 0.12f),
                                    onReset = { host.dispatch(obj("type" to "set_tool_setting", "id" to dynId, "value" to 0.0)) },
                                ) { value ->
                                    host.dispatch(obj("type" to "set_tool_setting", "id" to dynId, "value" to value))
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable internal fun BrushSettingsPanel(host: CanvasHost, state: JSONObject) {
    val view = state.objectOrNull("brush_settings")
    if (view == null) {
        SideEffect {
            host.brushSettingsBounds = null
            host.brushSettingsKeyHandler = null
            host.brushSettingsFocused = false
        }
        return
    }
    val colors = LocalPalette.current
    val density = LocalDensity.current.density
    val copy = remember(host.catalog) { host.catalog.getJSONObject("native_copy").getJSONObject("brush_settings") }
    val current by rememberUpdatedState(view)
    val searchFocus = remember { FocusRequester() }
    val narrow = view.optBoolean("narrow")
    val phone = view.optBoolean("phone")
    val available = view.optBoolean("available", true)
    fun send(action: JSONObject) = host.dispatch(obj("type" to "brush_settings", "action" to action))

    DisposableEffect(host) {
        host.brushSettingsKeyHandler = { event ->
            if (event.action == KeyEvent.ACTION_DOWN && (event.isCtrlPressed || event.isMetaPressed) && !event.isAltPressed &&
                event.keyCode == KeyEvent.KEYCODE_F && host.brushSettingsFocused && current.optBoolean("available", true)) {
                runCatching { searchFocus.requestFocus() }
                true
            } else false
        }
        onDispose {
            host.brushSettingsBounds = null
            host.brushSettingsKeyHandler = null
            host.brushSettingsFocused = false
        }
    }
    BackHandler(phone || host.brushSettingsFocused) { send(obj("type" to "close")) }

    BoxWithConstraints(Modifier.fillMaxSize().zIndex(350f)) {
        val viewport = JSONArray(listOf(maxWidth.value, maxHeight.value))
        val bounds = view.getJSONObject("bounds")
        var extent by remember { mutableStateOf(Offset.Zero) }
        var lastMeasured by remember { mutableStateOf("") }
        LaunchedEffect(extent, maxWidth, maxHeight, available) {
            if (extent.x > 0f && extent.y > 0f) {
                val key = "${extent.x.roundToInt()}x${extent.y.roundToInt()}@${maxWidth.value.roundToInt()}x${maxHeight.value.roundToInt()}:$available"
                if (key != lastMeasured) {
                    lastMeasured = key
                    send(obj("type" to "measure", "extent" to JSONArray(listOf(extent.x, extent.y)), "viewport" to viewport))
                }
            }
        }

        val panelShape = if (phone) RoundedCornerShape(topStart = 16.dp, topEnd = 16.dp) else RoundedCornerShape(12.dp)
        val panelModifier = Modifier
            .offset { IntOffset((bounds.number("x") * density).roundToInt(), (bounds.number("y") * density).roundToInt()) }
            .width(bounds.number("width").dp)
            .then(if (available) Modifier.height(bounds.number("height").dp) else Modifier.heightIn(max = maxHeight))
            .onSizeChanged { extent = Offset(it.width / density, it.height / density) }
            .onGloballyPositioned { host.brushSettingsBounds = it.boundsInRoot() }
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        if (event.changes.any { it.pressed }) host.setBrushSettingsFocus(true)
                    }
                }
            }
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        val event = awaitPointerEvent()
                        if (event.changes.any { it.pressed || it.previousPressed }) event.changes.forEach { it.consume() }
                    }
                }
            }
            .border(1.dp, colors.divider, panelShape)
            .testTag("brush-settings-panel")
            .semantics { paneTitle = if (available) "${copy.getString("title")}: ${view.getString("title")}" else view.getString("empty_message") }

        Surface(
            panelModifier,
            shape = panelShape,
            color = colors.panel,
            contentColor = colors.text,
            shadowElevation = 10.dp,
        ) {
            if (!available) {
                BrushSettingsCollapsedHeader(view, copy, phone, viewport, density, ::send)
            } else {
                Column(Modifier.fillMaxSize()) {
                    BrushSettingsHeader(host, view, copy, narrow, phone, viewport, density, ::send)
                    BrushSettingsPadStrip(host, state.optLong("revision"), view, ::send)
                    HorizontalDivider(color = colors.divider)
                    if (narrow) {
                        BrushSettingsNarrowBar(host, view, copy, searchFocus, ::send)
                    }
                    Row(Modifier.weight(1f).fillMaxWidth()) {
                        if (!narrow) {
                            BrushSettingsRail(view, copy, searchFocus, ::send)
                            VerticalDivider(color = colors.divider)
                        }
                        BrushSettingsPage(host, state, view, copy, Modifier.weight(1f).fillMaxHeight(), ::send)
                    }
                }
            }
        }
    }
}

@Composable private fun BrushSettingsCollapsedHeader(
    view: JSONObject,
    copy: JSONObject,
    phone: Boolean,
    viewport: JSONArray,
    density: Float,
    send: (JSONObject) -> Unit,
) {
    var origin by remember { mutableStateOf(Offset.Zero) }
    Row(
        Modifier.fillMaxWidth()
            .onGloballyPositioned { origin = it.positionInRoot() }
            .then(if (phone) Modifier else brushSettingsDragModifier({ origin }, viewport, density, send))
            .padding(start = 14.dp, end = 10.dp, top = 10.dp, bottom = 10.dp)
            .testTag("brush-settings-collapsed"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            view.getString("empty_message"),
            color = LocalPalette.current.text.copy(alpha = 0.75f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).testTag("brush-settings-empty-message"),
        )
        HeaderIconButton("window-close", copy.getString("close"), view.getString("close_tooltip"), "brush-settings-close") {
            send(obj("type" to "close"))
        }
    }
}

private fun brushSettingsDragModifier(
    origin: () -> Offset,
    viewport: JSONArray,
    density: Float,
    send: (JSONObject) -> Unit,
): Modifier = Modifier.pointerInput(viewport.toString()) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false)
        if (down.isConsumed) return@awaitEachGesture
        val start = origin() + down.position
        var active = false
        var released = false
        fun contact(phase: String, at: Offset) = send(
            obj("type" to "drag", "phase" to phase, "position" to JSONArray(listOf(at.x / density, at.y / density)), "viewport" to viewport)
        )
        try {
            while (true) {
                val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                val current = origin() + change.position
                if (!change.pressed) {
                    if (active) contact("up", current)
                    released = true
                    break
                }
                if (!active) {
                    if (hypot(current.x - start.x, current.y - start.y) < 4f * density) continue
                    active = true
                    contact("down", start)
                }
                change.consume()
                contact("move", current)
            }
        } finally {
            if (active && !released) contact("cancel", Offset.Zero)
        }
    }
}

@Composable private fun HeaderIconButton(
    icon: String,
    label: String,
    tooltip: String,
    tag: String,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    HoverTip(tooltip) {
        Box(
            Modifier.size(30.dp).clip(RoundedCornerShape(6.dp))
                .alpha(if (enabled) 1f else 0.35f)
                .clickable(enabled = enabled, onClick = onClick)
                .testTag(tag)
                .semantics { contentDescription = label },
            contentAlignment = Alignment.Center,
        ) {
            SharedIcon(icon, null, Modifier.size(16.dp))
        }
    }
}

@Composable private fun BrushSettingsHeader(
    host: CanvasHost,
    view: JSONObject,
    copy: JSONObject,
    narrow: Boolean,
    phone: Boolean,
    viewport: JSONArray,
    density: Float,
    send: (JSONObject) -> Unit,
) {
    val colors = LocalPalette.current
    val scope = rememberCoroutineScope()
    var origin by remember { mutableStateOf(Offset.Zero) }
    var menuOpen by remember { mutableStateOf(false) }
    val naming = view.optBoolean("naming")
    val preset = view.getInt("preset")
    val title = view.getString("title")
    val own = view.optBoolean("own")
    val currentNaming by rememberUpdatedState(naming)
    val currentPreset by rememberUpdatedState(preset)
    val nameFocus = remember { FocusRequester() }
    var draft by remember(naming, preset, title) { mutableStateOf(TextFieldValue(title, TextRange(0, title.length))) }
    var nameError by remember(naming, preset) { mutableStateOf<String?>(null) }
    var hadFocus by remember(naming, preset) { mutableStateOf(false) }
    var fieldActive by remember(naming, preset) { mutableStateOf(true) }

    DisposableEffect(naming, preset) {
        fieldActive = true
        onDispose { fieldActive = false }
    }

    LaunchedEffect(naming, preset) {
        if (naming) {
            hadFocus = false
            runCatching { nameFocus.requestFocus() }
        }
    }

    fun commitRename(cancel: Boolean) {
        if (!fieldActive || !currentNaming) return
        val targetId = preset
        if (cancel) {
            nameError = null
            send(obj("type" to "cancel_rename"))
            return
        }
        val text = draft.text
        scope.launch {
            val err = host.checkBrushName(targetId, text)
            if (!fieldActive || !currentNaming || currentPreset != targetId) return@launch
            if (err != null) {
                nameError = err
            } else {
                nameError = null
                send(obj("type" to "rename", "id" to targetId, "name" to text))
            }
        }
    }

    Row(
        Modifier.fillMaxWidth()
            .onGloballyPositioned { origin = it.positionInRoot() }
            .then(if (phone) Modifier else brushSettingsDragModifier({ origin }, viewport, density, send))
            .padding(start = 14.dp, end = 10.dp, top = 12.dp, bottom = 9.dp)
            .testTag("brush-settings-header"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(if (narrow) Modifier.weight(1f) else Modifier.width(168.dp)) {
            Column(Modifier.fillMaxWidth().testTag("brush-settings-titles")) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        copy.getString("title").uppercase(),
                        fontSize = 10.5.sp,
                        lineHeight = 13.sp,
                        letterSpacing = 0.2.sp,
                        color = colors.text.copy(alpha = 0.6f),
                        maxLines = 1,
                    )
                    val changesText = view.optString("changes_text")
                    if (changesText.isNotEmpty()) {
                        Text(
                            "· $changesText",
                            fontSize = 10.5.sp,
                            lineHeight = 13.sp,
                            color = colors.text.copy(alpha = 0.6f),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.testTag("brush-settings-changes"),
                        )
                    }
                }
                if (naming) {
                    CoreTextField(
                        draft,
                        { next ->
                            draft = next
                            val targetId = preset
                            scope.launch { nameError = host.checkBrushName(targetId, next.text) }
                        },
                        Modifier.fillMaxWidth().height(24.dp)
                            .textCursorRegion()
                            .focusRequester(nameFocus)
                            .onFocusChanged {
                                if (it.isFocused) hadFocus = true
                                else if (hadFocus && fieldActive && currentNaming) {
                                    val targetId = preset
                                    scope.launch {
                                        val err = host.checkBrushName(targetId, draft.text)
                                        commitRename(err != null)
                                    }
                                }
                            }
                            .onPreviewKeyEvent { ev ->
                                if (ev.type == KeyEventType.KeyDown && ev.key == Key.Enter) { commitRename(false); true }
                                else if (ev.type == KeyEventType.KeyDown && ev.key == Key.Escape) { commitRename(true); true }
                                else false
                            }
                            .testTag("brush-settings-name-entry"),
                        singleLine = true,
                        textStyle = LocalTextStyle.current.copy(fontSize = 14.sp, fontWeight = FontWeight.Bold, color = colors.text),
                        cursorBrush = SolidColor(colors.accent),
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { commitRename(false) }),
                        decorationBox = { inner ->
                            Box(
                                Modifier.fillMaxSize()
                                    .clip(RoundedCornerShape(6.dp))
                                    .background(colors.input)
                                    .border(1.dp, if (nameError != null) colors.error else colors.accent, RoundedCornerShape(6.dp))
                                    .padding(horizontal = 6.dp),
                                contentAlignment = Alignment.CenterStart,
                            ) { inner() }
                        },
                    )
                } else {
                    HoverTip(view.optString("name_tooltip")) {
                        Box(
                            Modifier.fillMaxWidth().height(22.dp).clip(RoundedCornerShape(4.dp))
                                .then(if (own) Modifier.clickable { send(obj("type" to "begin_rename")) } else Modifier)
                                .testTag("brush-settings-name"),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            Text(title, fontSize = 14.sp, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
            }
            if (naming && nameError != null) {
                Popup(alignment = Alignment.BottomStart, offset = IntOffset(0, (4 * density).roundToInt())) {
                    Surface(
                        Modifier.border(1.dp, colors.divider, RoundedCornerShape(6.dp)).testTag("brush-settings-name-error"),
                        shape = RoundedCornerShape(6.dp),
                        color = colors.panel,
                        shadowElevation = 6.dp,
                    ) {
                        Text(nameError!!, color = colors.error, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp))
                    }
                }
            }
        }

        if (!narrow) {
            BrushTypeSlot(host, view, fixedWidth = true, send = send)
            Spacer(Modifier.weight(1f).height(30.dp).testTag("brush-settings-spacer"))
        }

        Row(horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.CenterVertically) {
            HeaderIconButton("undo", copy.getString("undo"), copy.getString("undo_tooltip"), "brush-settings-undo", view.optBoolean("can_undo")) {
                send(obj("type" to "undo"))
            }
            HeaderIconButton("redo", copy.getString("redo"), copy.getString("redo_tooltip"), "brush-settings-redo", view.optBoolean("can_redo")) {
                send(obj("type" to "redo"))
            }
        }
        Box(Modifier.width(1.dp).height(18.dp).background(colors.divider))
        Box {
            HeaderIconButton("more", copy.getString("more"), copy.getString("more"), "brush-settings-more") {
                menuOpen = true
            }
            if (menuOpen) {
                WorkspaceMenu(host, view.getJSONObject("menu"), showTitle = false, dismiss = { menuOpen = false })
            }
        }
        HeaderIconButton("window-close", copy.getString("close"), view.getString("close_tooltip"), "brush-settings-close") {
            send(obj("type" to "close"))
        }
    }
}

@Composable private fun BrushTypeSlot(
    host: CanvasHost,
    view: JSONObject,
    fixedWidth: Boolean,
    send: (JSONObject) -> Unit,
) {
    val brushType = view.objectOrNull("brush_type") ?: return
    val options = brushType.array("options").objects()
    val selected = options.indexOfFirst { it.optBoolean("selected") }.coerceAtLeast(0)
    val desc = brushType.optString("description")
    Row(
        Modifier.then(if (fixedWidth) Modifier.width(176.dp) else Modifier).testTag("brush-settings-type-slot"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        HoverTip(desc) {
            Text(brushType.getString("label"), fontSize = 12.5.sp, color = LocalPalette.current.text.copy(alpha = 0.65f), maxLines = 1)
        }
        PropertyChoice(
            brushType.getString("label"),
            options.map { it.getString("label") },
            selected,
            modifier = Modifier.width(112.dp).testTag("brush-settings-type"),
            optionTag = { "brush-type-${options[it].getString("kind")}" },
            fontWeight = FontWeight.Bold,
        ) { index ->
            host.dispatch(options[index].getJSONObject("action"))
        }
        BrushSettingsDot(
            brushType.optBoolean("changed"),
            brushType.optString("default_tooltip"),
            testTag = "brush-type-changed",
        ) { send(obj("type" to "reset_setting", "id" to "brush_type")) }
    }
}

@Composable private fun BrushSettingsPadStrip(
    host: CanvasHost,
    stateRevision: Long,
    view: JSONObject,
    send: (JSONObject) -> Unit,
) {
    val density = LocalDensity.current.density
    val padColor = view.array("pad_color")
    val inkColor = Color(padColor.getDouble(0).toFloat(), padColor.getDouble(1).toFloat(), padColor.getDouble(2).toFloat(), 1f)
    var lastSize by remember { mutableStateOf("") }
    var stamp by remember { mutableStateOf<Pair<Long, ImageBitmap>?>(null) }
    var revision by remember { mutableIntStateOf(0) }

    LaunchedEffect(host, stateRevision, revision) {
        while (isActive) {
            val reply = suspendCancellableCoroutine<Array<Any>?> { continuation ->
                host.brushPadStamp(stamp?.first ?: 0L) { if (continuation.isActive) continuation.resume(it) }
            }
            if (reply != null) {
                val meta = JSONObject(reply[0] as String)
                val alpha = reply[1] as ByteArray
                val reqId = meta.optLong("request_id")
                if (alpha.isNotEmpty() && reqId != stamp?.first) {
                    val bmp = withContext(Dispatchers.Default) {
                        alphaBitmap(meta.getInt("width"), meta.getInt("height"), alpha)
                    }
                    stamp = reqId to bmp
                }
                if (!meta.optBoolean("pending")) break
            }
            withFrameNanos {}
        }
    }

    val shape = RoundedCornerShape(8.dp)
    Box(
        Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, bottom = 10.dp)
            .height(64.dp).clip(shape)
            .background(Color(0xFFFAF9F6))
            .border(1.dp, Color(0x1A000000), shape)
            .onSizeChanged { sz ->
                if (sz.width > 0 && sz.height > 0) {
                    val scale = density.coerceAtMost(2f)
                    val w = sz.width / density
                    val h = sz.height / density
                    val key = "${w.roundToInt()}x${h.roundToInt()}@$scale"
                    if (key != lastSize) {
                        lastSize = key
                        send(obj("type" to "pad_size", "size" to JSONArray(listOf(w, h)), "scale" to scale))
                        revision++
                    }
                }
            }
            .testTag("brush-settings-pad"),
    ) {
        stamp?.let { (reqId, bitmap) ->
            Image(
                bitmap,
                "pad-stamp-$reqId",
                Modifier.fillMaxSize().testTag("brush-settings-pad-image"),
                contentScale = ContentScale.FillBounds,
                colorFilter = ColorFilter.tint(inkColor),
            )
        }
    }
}

@Composable private fun BrushSettingsSearchField(
    view: JSONObject,
    copy: JSONObject,
    focusRequester: FocusRequester,
    send: (JSONObject) -> Unit,
) {
    val colors = LocalPalette.current
    val query = view.optString("query")
    var text by remember { mutableStateOf(TextFieldValue(query)) }
    LaunchedEffect(query) {
        if (text.text != query) text = TextFieldValue(query, TextRange(query.length))
    }
    Row(
        Modifier.fillMaxWidth().height(34.dp).clip(RoundedCornerShape(6.dp))
            .background(colors.input).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        SharedIcon("search", null, Modifier.size(14.dp).alpha(0.6f))
        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
            if (text.text.isEmpty()) {
                Text(copy.getString("search"), color = colors.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            CoreTextField(
                text,
                { next ->
                    text = next
                    send(obj("type" to "search", "query" to next.text))
                },
                Modifier.fillMaxWidth().textCursorRegion().focusRequester(focusRequester)
                    .onPreviewKeyEvent { ev ->
                        if (ev.type == KeyEventType.KeyDown && ev.key == Key.Escape && text.text.isNotEmpty()) {
                            text = TextFieldValue("")
                            send(obj("type" to "search", "query" to ""))
                            true
                        } else false
                    }
                    .testTag("brush-settings-search")
                    .semantics { contentDescription = copy.getString("search") },
                singleLine = true,
                textStyle = LocalTextStyle.current.copy(color = colors.text),
                cursorBrush = SolidColor(colors.accent),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            )
        }
        if (text.text.isNotEmpty()) {
            Box(
                Modifier.size(20.dp).clip(RoundedCornerShape(4.dp)).clickable {
                    text = TextFieldValue("")
                    send(obj("type" to "search", "query" to ""))
                }.testTag("brush-settings-search-clear"),
                contentAlignment = Alignment.Center,
            ) {
                SharedIcon("window-close", null, Modifier.size(14.dp).alpha(0.6f))
            }
        }
    }
}

@Composable private fun BrushSettingsNarrowBar(
    host: CanvasHost,
    view: JSONObject,
    copy: JSONObject,
    searchFocus: FocusRequester,
    send: (JSONObject) -> Unit,
) {
    val colors = LocalPalette.current
    val activeSection = view.getString("section")
    val hasQuery = view.optString("query").isNotEmpty()
    Column(
        Modifier.fillMaxWidth().padding(start = 10.dp, end = 10.dp, top = 10.dp, bottom = 5.dp),
        verticalArrangement = Arrangement.spacedBy(9.dp),
    ) {
        BrushTypeSlot(host, view, fixedWidth = false, send = send)
        BrushSettingsSearchField(view, copy, searchFocus, send)
        Row(
            Modifier.fillMaxWidth().padding(top = 1.dp).horizontalScroll(rememberScrollState()).testTag("brush-settings-chips"),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            view.array("sections").objects().forEach { group ->
                val sec = group.getString("section")
                val selected = !hasQuery && sec == activeSection
                HoverTip(group.optString("description")) {
                    Row(
                        Modifier.height(24.dp).clip(RoundedCornerShape(999.dp))
                            .background(if (selected) colors.accent else colors.text.copy(alpha = 0.08f))
                            .clickable { send(obj("type" to "section", "section" to sec)) }
                            .padding(horizontal = 10.dp)
                            .testTag("brush-chip-$sec"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                    ) {
                        Text(
                            group.getString("label"),
                            color = if (selected) colors.accentForeground else colors.text,
                            maxLines = 1,
                        )
                        BrushSettingsDot(
                            group.optBoolean("changed"),
                            color = if (selected) colors.accentForeground else colors.accent,
                        )
                    }
                }
            }
        }
    }
}

@Composable private fun BrushSettingsRail(
    view: JSONObject,
    copy: JSONObject,
    searchFocus: FocusRequester,
    send: (JSONObject) -> Unit,
) {
    val colors = LocalPalette.current
    val activeSection = view.getString("section")
    val hasQuery = view.optString("query").isNotEmpty()
    Column(
        Modifier.width(176.dp).fillMaxHeight().background(colors.sidebar)
            .testTag("brush-settings-rail")
            .padding(horizontal = 6.dp, vertical = 10.dp)
            .verticalScroll(rememberScrollState()),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        BrushSettingsSearchField(view, copy, searchFocus, send)
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            view.array("sections").objects().forEach { group ->
                val sec = group.getString("section")
                val selected = !hasQuery && sec == activeSection
                HoverTip(group.optString("description")) {
                    Row(
                        Modifier.fillMaxWidth().height(30.dp).clip(RoundedCornerShape(6.dp))
                            .background(if (selected) colors.text.copy(alpha = 0.10f) else Color.Transparent)
                            .clickable { send(obj("type" to "section", "section" to sec)) }
                            .padding(horizontal = 6.dp)
                            .testTag("brush-section-$sec"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            group.getString("label"),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        BrushSettingsDot(group.optBoolean("changed"))
                    }
                }
            }
        }
    }
}

@Composable private fun BrushRowContextMenu(
    host: CanvasHost,
    menu: JSONArray?,
    open: Boolean,
    onPenDynamics: (() -> Unit)? = null,
    dismiss: () -> Unit,
) {
    if (!open || menu == null || menu.length() == 0) return
    val items = menu.objects()
    DropdownMenu(true, dismiss, containerColor = LocalPalette.current.panel, shape = RoundedCornerShape(10.dp)) {
        items.forEach { item ->
            DropdownMenuItem(
                text = { Text(item.getString("label"), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                onClick = {
                    dismiss()
                    if (item.getString("type") == "action") host.dispatch(item.getJSONObject("action"))
                    else onPenDynamics?.invoke()
                },
            )
        }
    }
}

@Composable private fun BrushSettingsPage(
    host: CanvasHost,
    state: JSONObject,
    view: JSONObject,
    copy: JSONObject,
    modifier: Modifier,
    send: (JSONObject) -> Unit,
) {
    val shown = view.array("shown").objects()
    val hasQuery = view.optString("query").isNotEmpty()
    val more = view.objectOrNull("more")
    Column(
        modifier.verticalScroll(rememberScrollState())
            .padding(start = 12.dp, end = 12.dp, top = 12.dp, bottom = 16.dp)
            .testTag("brush-settings-form"),
    ) {
        if (shown.isEmpty()) {
            Text(
                copy.getString("no_match"),
                color = LocalPalette.current.secondary,
                modifier = Modifier.padding(start = 36.dp, top = 16.dp).testTag("brush-settings-empty-match"),
            )
        } else {
            shown.forEachIndexed { index, group ->
                val sec = group.getString("section")
                val rows = group.array("rows").objects()
                val choices = group.array("choices").objects()
                val colorsList = group.array("colors").objects()
                HoverTip(group.optString("description")) {
                    Text(
                        group.getString("label"),
                        fontWeight = FontWeight.Bold,
                        modifier = Modifier.padding(start = 36.dp, top = if (index > 0) 24.dp else 0.dp, bottom = 5.dp).testTag("brush-heading-$sec"),
                    )
                }
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    val lead = group.optInt("leading_rows", 0).coerceIn(0, rows.size)
                    val headRows = rows.take(lead)
                    val tailRows = rows.drop(lead)
                    headRows.forEach { rowData -> BrushSettingSliderRow(host, rowData, send) }
                    if (sec == "tip" && !hasQuery) view.objectOrNull("tip_well")?.let { BrushTipWell(host, it, send) }
                    if (sec == "texture" && !hasQuery) view.objectOrNull("texture_well")?.let { BrushTextureWell(host, it, send) }
                    colorsList.forEach { colorData -> BrushSettingColorRow(host, colorData, send) }
                    val toggles = choices.filter { it.getJSONObject("option").has("Checklist") }
                    val nonToggles = choices.filterNot { it.getJSONObject("option").has("Checklist") }
                    nonToggles.forEach { choiceData -> BrushSettingChoiceRow(host, choiceData, send) }
                    tailRows.forEach { rowData -> BrushSettingSliderRow(host, rowData, send) }
                    toggles.forEach { choiceData -> BrushSettingChoiceRow(host, choiceData, send) }
                    if (sec == "pen" && !hasQuery) BrushPenSection(host, state, view.getJSONObject("pen"), send)
                }
            }
            if (more != null) {
                Spacer(Modifier.height(12.dp))
                HoverTip(more.optString("tooltip")) {
                    Row(
                        Modifier.padding(start = 36.dp).height(36.dp).clip(RoundedCornerShape(6.dp))
                            .clickable { send(more.getJSONObject("action")) }
                            .padding(horizontal = 6.dp)
                            .testTag("brush-settings-more-settings"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(more.getString("label"), color = LocalPalette.current.text.copy(alpha = 0.55f))
                        SharedIcon(
                            "chevron-down",
                            null,
                            Modifier.size(16.dp).alpha(0.55f).rotate(if (more.optBoolean("open")) 180f else 0f),
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable private fun BrushSettingSliderRow(
    host: CanvasHost,
    rowData: JSONObject,
    send: (JSONObject) -> Unit,
) {
    val setting = rowData.getJSONObject("setting")
    val id = setting.getString("id")
    val inPanel = if (rowData.isNull("in_tool_panel")) null else rowData.getBoolean("in_tool_panel")
    val active = inPanel ?: true
    val menu = rowData.optJSONArray("menu")
    var menuOpen by remember(id) { mutableStateOf(false) }
    var penOpenSignal by remember(id) { mutableIntStateOf(0) }

    Box {
        Row(
            Modifier.fillMaxWidth()
                .combinedClickable(
                    onClick = {},
                    onLongClick = { if (menu != null && menu.length() > 0) menuOpen = true },
                )
                .pointerInput(id) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        if (currentEvent.buttons.isSecondaryPressed && menu != null && menu.length() > 0) {
                            down.consume()
                            menuOpen = true
                        }
                    }
                }
                .testTag("brush-row-$id"),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            HoverTip(rowData.optString("panel_tooltip")) {
                Box(
                    Modifier.width(28.dp).height(24.dp).clip(RoundedCornerShape(6.dp))
                        .clickable(enabled = inPanel != null) { send(obj("type" to "show_in_tool_panel", "setting" to id)) }
                        .testTag("brush-eye-$id")
                        .semantics { contentDescription = rowData.optString("panel_tooltip") },
                    contentAlignment = Alignment.Center,
                ) {
                    SharedIcon(
                        if (active) "eye" else "eye-hidden",
                        null,
                        Modifier.size(16.dp).alpha(if (active && inPanel != null) 1f else 0.35f),
                    )
                }
            }
            NumericSetting(
                setting.getString("label"),
                setting.number("value"),
                setting.getJSONObject("numeric"),
                Modifier.weight(1f),
                description = setting.optString("description"),
                id = id,
                fieldFill = LocalPalette.current.text.copy(alpha = 0.12f),
                band = penRangeOf(setting),
                sliderStartPadding = 0.dp,
                captionSuffix = {
                    BrushPenButton(host, setting, room = 3, testTagPrefix = "brush-pen", openSignal = penOpenSignal)
                    BrushSettingsDot(
                        rowData.optBoolean("changed"),
                        rowData.optString("default_tooltip"),
                        testTag = "brush-changed-$id",
                    ) { send(obj("type" to "reset_setting", "id" to id)) }
                },
                onReset = { send(obj("type" to "reset_setting", "id" to id)) },
            ) { value ->
                host.dispatch(obj("type" to "set_tool_setting", "id" to id, "value" to value))
            }
        }
        BrushRowContextMenu(host, menu, menuOpen, onPenDynamics = { penOpenSignal++ }) { menuOpen = false }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable private fun BrushSettingChoiceRow(
    host: CanvasHost,
    choiceData: JSONObject,
    send: (JSONObject) -> Unit,
) {
    val colors = LocalPalette.current
    val option = choiceData.getJSONObject("option")
    val desc = choiceData.optString("description")
    val menu = choiceData.optJSONArray("menu")
    var menuOpen by remember { mutableStateOf(false) }

    if (option.has("Checklist")) {
        val spec = option.getJSONObject("Checklist")
        val id = spec.getString("id")
        val item = spec.array("items").objects().firstOrNull() ?: return
        val selected = item.optBoolean("selected")
        Box(Modifier.padding(start = 36.dp)) {
            HoverTip(desc) {
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 36.dp)
                        .combinedClickable(
                            onClick = { host.dispatch(item.getJSONObject("action")) },
                            onLongClick = { if (menu != null && menu.length() > 0) menuOpen = true },
                        )
                        .testTag("brush-row-$id"),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    EditorCheck(selected, item.getString("label"), enabled = item.optBoolean("enabled", true)) {
                        host.dispatch(item.getJSONObject("action"))
                    }
                    Text(item.getString("label"), modifier = Modifier.weight(1f, fill = false))
                    BrushSettingsDot(choiceData.optBoolean("changed"), choiceData.optString("default_tooltip")) {
                        send(obj("type" to "reset_setting", "id" to id))
                    }
                }
            }
            BrushRowContextMenu(host, menu, menuOpen) { menuOpen = false }
        }
        return
    }

    val spec = option.getJSONObject("Choice")
    val id = spec.getString("id")
    val items = spec.array("items").objects()
    val selected = items.indexOfFirst { it.optBoolean("selected") }.coerceAtLeast(0)
    Box(Modifier.padding(start = 36.dp)) {
        HoverTip(desc) {
            Row(
                Modifier.fillMaxWidth().heightIn(min = 36.dp)
                    .combinedClickable(
                        onClick = {},
                        onLongClick = { if (menu != null && menu.length() > 0) menuOpen = true },
                    )
                    .testTag("brush-row-$id"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    Modifier.widthIn(min = 115.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(spec.getString("label"), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    BrushSettingsDot(choiceData.optBoolean("changed"), choiceData.optString("default_tooltip")) {
                        send(obj("type" to "reset_setting", "id" to id))
                    }
                }
                if (spec.optBoolean("segmented")) {
                    Row(Modifier.clip(ControlShape).selectableGroup()) {
                        items.forEach { item ->
                            val isSel = item.optBoolean("selected")
                            Box(
                                Modifier.height(26.dp)
                                    .background(colors.text.copy(alpha = if (isSel) 0.22f else 0.08f))
                                    .selectable(selected = isSel, enabled = item.optBoolean("enabled", true), role = Role.RadioButton) {
                                        host.dispatch(item.getJSONObject("action"))
                                    }
                                    .padding(horizontal = 6.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(item.getString("label"), fontWeight = FontWeight.Bold)
                            }
                        }
                    }
                } else {
                    Box(Modifier.weight(1f)) {
                        PropertyChoice(
                            spec.getString("label"),
                            items.map { it.getString("label") },
                            selected,
                            enabled = items.any { it.optBoolean("enabled", true) },
                            modifier = Modifier.fillMaxWidth().testTag("brush-choice-$id"),
                            optionEnabled = { items[it].optBoolean("enabled", true) },
                            fontWeight = FontWeight.Bold,
                        ) { idx ->
                            host.dispatch(items[idx].getJSONObject("action"))
                        }
                    }
                }
            }
        }
        BrushRowContextMenu(host, menu, menuOpen) { menuOpen = false }
    }
}

@Composable private fun BrushSettingColorRow(
    host: CanvasHost,
    colorData: JSONObject,
    send: (JSONObject) -> Unit,
) {
    val id = colorData.getString("id")
    HoverTip(colorData.optString("description")) {
        Row(
            Modifier.fillMaxWidth().padding(start = 36.dp).heightIn(min = 36.dp).testTag("brush-row-$id"),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                Modifier.weight(1f),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(colorData.getString("label"), maxLines = 1, overflow = TextOverflow.Ellipsis)
                BrushSettingsDot(colorData.optBoolean("changed"), colorData.optString("default_tooltip")) {
                    send(obj("type" to "reset_setting", "id" to id))
                }
            }
            ManagedColorButton(
                host,
                colorData.getString("label"),
                colorData.getJSONObject("color"),
                enabled = true,
                compact = true,
            ) { next ->
                send(obj("type" to "set_color", "id" to id, "color" to next))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable private fun BrushTipWell(
    host: CanvasHost,
    tip: JSONObject,
    send: (JSONObject) -> Unit,
) {
    val colors = LocalPalette.current
    Column(Modifier.fillMaxWidth().padding(start = 36.dp).testTag("brush-row-tip_shape"), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        HoverTip(tip.optString("shape_description")) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(tip.getString("shape_label"))
                BrushSettingsDot(tip.optBoolean("shape_changed"), tip.optString("shape_default_tooltip")) {
                    send(obj("type" to "reset_setting", "id" to "tip"))
                }
            }
        }
        Row(Modifier.clip(ControlShape).selectableGroup()) {
            tip.array("shape_options").objects().forEach { opt ->
                val shapeName = opt.getString("shape")
                val selected = opt.optBoolean("selected")
                HoverTip(opt.optString("tooltip")) {
                    Box(
                        Modifier.height(26.dp)
                            .background(colors.text.copy(alpha = if (selected) 0.22f else 0.08f))
                            .selectable(selected = selected, role = Role.RadioButton) { host.dispatch(opt.getJSONObject("action")) }
                            .padding(horizontal = 6.dp)
                            .testTag("brush-tip-shape-$shapeName"),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(opt.getString("label"), fontWeight = FontWeight.Bold)
                    }
                }
            }
        }
    }

    if (tip.getString("shape") != "round") {
        val previewSize = tip.getInt("preview_size")
        val tiles = tip.array("tiles").objects()
        val importSpec = tip.objectOrNull("import")
        val tint = if (colors.dark) Color(0xFFF6F5F4) else Color(0xFF241F31)
        Column(Modifier.fillMaxWidth().padding(start = 36.dp).testTag("brush-well-tip"), verticalArrangement = Arrangement.spacedBy(9.dp)) {
            HoverTip(tip.optString("images_description")) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(tip.getString("images_label"))
                    BrushSettingsDot(tip.optBoolean("changed"), tip.optString("shape_default_tooltip")) {
                        send(obj("type" to "reset_setting", "id" to "tip"))
                    }
                }
            }
            val totalCells = tiles.size + if (importSpec != null) 1 else 0
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                for (rowStart in 0 until totalCells step 5) {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        for (col in 0 until 5) {
                            val idx = rowStart + col
                            Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                                if (idx < tiles.size) {
                                    val tile = tiles[idx]
                                    val id = tile.getString("id")
                                    val selected = tile.optBoolean("selected")
                                    var bitmap by remember(id) { mutableStateOf<ImageBitmap?>(null) }
                                    LaunchedEffect(host, id) {
                                        val bytes = host.tipPreview(id)
                                        if (bytes != null && bytes.size == previewSize * previewSize) {
                                            bitmap = withContext(Dispatchers.Default) { alphaBitmap(previewSize, previewSize, bytes) }
                                        }
                                    }
                                    HoverTip(tile.getString("label")) {
                                        Box(
                                            Modifier.size(46.dp).clip(RoundedCornerShape(6.dp))
                                                .background(colors.text.copy(alpha = 0.10f))
                                                .then(if (selected) Modifier.border(2.dp, colors.accent, RoundedCornerShape(6.dp)) else Modifier)
                                                .clickable { host.dispatch(tile.getJSONObject("action")) }
                                                .padding(5.dp)
                                                .testTag("brush-tip-tile-$idx")
                                                .semantics { contentDescription = tile.getString("label") },
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            bitmap?.let {
                                                Image(it, null, Modifier.fillMaxSize(), contentScale = ContentScale.Fit, colorFilter = ColorFilter.tint(tint))
                                            }
                                            if (!tile.isNull("order_index")) {
                                                Text(
                                                    "${tile.getInt("order_index") + 1}",
                                                    fontSize = 10.sp,
                                                    fontWeight = FontWeight.Bold,
                                                    color = colors.accent,
                                                    modifier = Modifier.align(Alignment.TopEnd).padding(end = 1.dp),
                                                )
                                            }
                                        }
                                    }
                                } else if (idx == tiles.size && importSpec != null) {
                                    HoverTip(importSpec.getString("label")) {
                                        Box(
                                            Modifier.size(46.dp).clip(RoundedCornerShape(6.dp))
                                                .background(colors.text.copy(alpha = 0.10f))
                                                .clickable { host.dispatch(importSpec.getJSONObject("action")) }
                                                .testTag("brush-tip-import")
                                                .semantics { contentDescription = importSpec.getString("label") },
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            Text("+", fontSize = 18.sp, fontWeight = FontWeight.Medium)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    tip.objectOrNull("order")?.let { BrushSettingChoiceRow(host, it, send) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable private fun BrushTextureWell(
    host: CanvasHost,
    texture: JSONObject,
    send: (JSONObject) -> Unit,
) {
    val colors = LocalPalette.current
    val previewSize = texture.getInt("preview_size")
    val tiles = texture.array("tiles").objects()
    val importSpec = texture.objectOrNull("import")
    Column(Modifier.fillMaxWidth().padding(start = 36.dp).testTag("brush-well-texture"), verticalArrangement = Arrangement.spacedBy(9.dp)) {
        HoverTip(texture.optString("description")) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(texture.getString("label"))
                BrushSettingsDot(texture.optBoolean("changed"), texture.optString("default_tooltip")) {
                    send(obj("type" to "reset_setting", "id" to "texture"))
                }
            }
        }
        val totalCells = tiles.size + if (importSpec != null) 1 else 0
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            for (rowStart in 0 until totalCells step 5) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    for (col in 0 until 5) {
                        val idx = rowStart + col
                        Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                            if (idx < tiles.size) {
                                val tile = tiles[idx]
                                val id = tile.getString("id")
                                val previewKey = tile.optString("preview_key", id)
                                val selected = tile.optBoolean("selected")
                                var bitmap by remember(previewKey) { mutableStateOf<ImageBitmap?>(null) }
                                LaunchedEffect(host, previewKey) {
                                    val bytes = host.texturePreview(previewKey)
                                    if (bytes != null && bytes.size == previewSize * previewSize) {
                                        bitmap = withContext(Dispatchers.Default) { grayBitmap(previewSize, bytes) }
                                    }
                                }
                                HoverTip(tile.getString("label")) {
                                    Box(
                                        Modifier.size(46.dp).clip(RoundedCornerShape(6.dp))
                                            .background(colors.text.copy(alpha = 0.10f))
                                            .then(if (selected) Modifier.border(2.dp, colors.accent, RoundedCornerShape(6.dp)) else Modifier)
                                            .clickable { host.dispatch(tile.getJSONObject("action")) }
                                            .padding(5.dp)
                                            .testTag("brush-texture-tile-$idx")
                                            .semantics { contentDescription = tile.getString("label") },
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        bitmap?.let { Image(it, null, Modifier.fillMaxSize().clip(RoundedCornerShape(4.dp)), contentScale = ContentScale.Crop) }
                                    }
                                }
                            } else if (idx == tiles.size && importSpec != null) {
                                HoverTip(importSpec.getString("label")) {
                                    Box(
                                        Modifier.size(46.dp).clip(RoundedCornerShape(6.dp))
                                            .background(colors.text.copy(alpha = 0.10f))
                                            .clickable { host.dispatch(importSpec.getJSONObject("action")) }
                                            .testTag("brush-texture-import")
                                            .semantics { contentDescription = importSpec.getString("label") },
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Text("+", fontSize = 18.sp, fontWeight = FontWeight.Medium)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable private fun BrushPenSection(
    host: CanvasHost,
    state: JSONObject,
    pen: JSONObject,
    send: (JSONObject) -> Unit,
) {
    val colors = LocalPalette.current
    Text(
        pen.getString("note"),
        color = colors.secondary,
        modifier = Modifier.padding(start = 36.dp),
    )
    pen.array("active").objects().forEach { input ->
        val inputKey = input.getString("input")
        Column(
            Modifier.fillMaxWidth().padding(start = 36.dp, top = 17.dp).testTag("brush-pen-input-$inputKey"),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            HoverTip(input.optString("description")) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    SharedIcon(stripIconName(input.getString("icon")), null, Modifier.size(16.dp))
                    Text(input.getString("label"), fontWeight = FontWeight.Bold)
                }
            }
            Box(Modifier.widthIn(max = 244.dp).fillMaxWidth().padding(bottom = 5.dp)) {
                SharedCurveControl(
                    host,
                    state,
                    input.getJSONObject("curve"),
                    input.getString("label"),
                    input.getJSONObject("curve_target"),
                    minimumSize = androidx.compose.ui.unit.DpSize(200.dp, 200.dp),
                    plotFill = colors.text.copy(alpha = 0.12f),
                )
            }
            input.array("bindings").objects().forEach { binding ->
                val dynamicId = binding.getString("dynamic_id")
                val amount = binding.getJSONObject("amount")
                Box(Modifier.fillMaxWidth().heightIn(min = 45.dp).testTag("brush-pen-row-$dynamicId"), contentAlignment = Alignment.TopStart) {
                    NumericSetting(
                        binding.getString("label"),
                        amount.number("value"),
                        amount.getJSONObject("numeric"),
                        Modifier.fillMaxWidth(),
                        description = amount.optString("description"),
                        id = dynamicId,
                        fieldFill = colors.text.copy(alpha = 0.12f),
                        sliderStartPadding = 0.dp,
                        trackSuffix = {
                            HoverTip(binding.getString("remove_tooltip")) {
                                Box(
                                    Modifier.size(24.dp).clip(RoundedCornerShape(6.dp))
                                        .clickable { host.dispatch(binding.getJSONObject("remove")) }
                                        .testTag("brush-pen-remove-$dynamicId")
                                        .semantics { contentDescription = binding.getString("remove_tooltip") },
                                    contentAlignment = Alignment.Center,
                                ) {
                                    SharedIcon("window-close", null, Modifier.size(16.dp).alpha(0.85f))
                                }
                            }
                        },
                    ) { value ->
                        host.dispatch(obj("type" to "set_tool_setting", "id" to dynamicId, "value" to value))
                    }
                }
            }
            val addable = input.array("addable").objects()
            if (addable.isNotEmpty()) {
                var addOpen by remember(inputKey) { mutableStateOf(false) }
                Box {
                    HoverTip(input.optString("add_tooltip")) {
                        Row(
                            Modifier.height(34.dp).clip(ControlShape).background(colors.input)
                                .clickable { addOpen = true }
                                .padding(horizontal = 12.dp)
                                .testTag("brush-pen-add-$inputKey"),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(pen.getString("add_setting_label"), fontWeight = FontWeight.Bold)
                            SharedIcon("chevron-down", null, Modifier.size(12.dp))
                        }
                    }
                    DropdownMenu(addOpen, { addOpen = false }, containerColor = colors.panel, shape = RoundedCornerShape(10.dp)) {
                        addable.forEach { item ->
                            DropdownMenuItem(
                                text = { Text(item.getString("label"), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                                onClick = {
                                    addOpen = false
                                    host.dispatch(item.getJSONObject("action"))
                                },
                            )
                        }
                    }
                }
            }
        }
    }
    val unused = pen.array("unused").objects()
    if (unused.isNotEmpty()) {
        Text(
            pen.getString("more_inputs_label"),
            fontWeight = FontWeight.SemiBold,
            color = colors.secondary,
            modifier = Modifier.padding(start = 36.dp, top = 4.dp),
        )
        FlowRow(
            Modifier.padding(start = 36.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            unused.forEach { item ->
                HoverTip(item.optString("description")) {
                    Row(
                        Modifier.height(30.dp).clip(ControlShape).background(colors.input)
                            .clickable { host.dispatch(item.getJSONObject("action")) }
                            .padding(horizontal = 10.dp)
                            .testTag("brush-pen-unused-${item.getString("input")}"),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        SharedIcon(stripIconName(item.getString("icon")), null, Modifier.size(14.dp))
                        Text(item.getString("label"))
                    }
                }
            }
        }
    }
}
