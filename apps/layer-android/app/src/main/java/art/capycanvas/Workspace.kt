package art.capycanvas

import android.view.PointerIcon as AndroidPointerIcon
import android.os.Build
import androidx.compose.ui.platform.LocalConfiguration
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.ui.MotionDurationScale
import androidx.compose.foundation.focusable
import androidx.compose.foundation.focusGroup
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.foundation.Canvas
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.VectorConverter
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.shape.GenericShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.zIndex
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.viewinterop.AndroidView
import org.json.JSONArray
import org.json.JSONObject
import kotlin.math.roundToInt
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlin.coroutines.resume

internal suspend fun CanvasHost.awaitQuery(query: JSONObject): JSONObject? = suspendCancellableCoroutine { continuation ->
    query(query) { if (continuation.isActive) continuation.resume(it as? JSONObject) }
}
internal fun Modifier.placed(rect: JSONObject, density: Float): Modifier = offset {
    IntOffset((rect.number("x") * density).roundToInt(), (rect.number("y") * density).roundToInt())
}.size(rect.number("width").coerceAtLeast(0f).dp, rect.number("height").coerceAtLeast(0f).dp)

internal fun Modifier.placedAbsolute(rect: JSONObject, density: Float): Modifier = absoluteOffset {
    IntOffset((rect.number("x") * density).roundToInt(), (rect.number("y") * density).roundToInt())
}.size(rect.number("width").coerceAtLeast(0f).dp, rect.number("height").coerceAtLeast(0f).dp)

internal suspend fun workspaceFrames(durationMs: Long, animate: Boolean = true, place: suspend (Float) -> Unit) {
    val duration=durationMs*1_000_000f*(kotlinx.coroutines.currentCoroutineContext()[MotionDurationScale]?.scaleFactor ?: 1f)
    if(!animate || duration<=0f) { place(1f); return }
    val start=withFrameNanos { it }
    do {
        val progress=((withFrameNanos { it }-start)/duration).coerceIn(0f,1f)
        place(progress)
    } while(progress<1f)
}

@Composable internal fun rememberZenOpacity(visible: Boolean): State<Float> =
    animateFloatAsState(if(visible) 1f else 0f, tween(180, easing=CubicBezierEasing(0f,0f,.58f,1f)), label="zen-opacity")

private val HiddenChromeShape=object:Shape {
    override fun createOutline(size:Size,layoutDirection:androidx.compose.ui.unit.LayoutDirection,density:androidx.compose.ui.unit.Density)=Outline.Rectangle(Rect.Zero)
}

@Composable internal fun ZenChrome(visible: Boolean, modifier: Modifier = Modifier, opacity: State<Float>? = null, content: @Composable BoxScope.() -> Unit) {
    val layer=rememberGraphicsLayer()
    val alpha=opacity ?: rememberZenOpacity(visible)
    Box((if(visible) Modifier else Modifier.clearAndSetSemantics {}).then(modifier)) {
        CompositionLocalProvider(LocalWorkspaceOpacity provides alpha) {
        Box(Modifier.matchParentSize().graphicsLayer { clip=!visible;shape=HiddenChromeShape }
            .focusProperties { canFocus=visible }.drawWithContent {
                if(visible) {
                    layer.record { this@drawWithContent.drawContent() }
                    layer.alpha=alpha.value
                    drawLayer(layer)
                }
            },content=content)
        }
        Canvas(Modifier.matchParentSize()) {
            if(!visible && alpha.value>0f) { layer.alpha=alpha.value;drawLayer(layer) }
        }
    }
}

@Composable private fun floatingBounds(bounds: JSONObject, dragging: Boolean, host: CanvasHost, group: Int): JSONObject {
    val target = Rect(bounds.number("x"), bounds.number("y"),
        bounds.number("x") + bounds.number("width"), bounds.number("y") + bounds.number("height"))
    val animated = remember { Animatable(target, Rect.VectorConverter) }
    val wasDragging = remember { mutableStateOf(false) }
    LaunchedEffect(target, dragging) {
        val finishedDrag = wasDragging.value && !dragging
        wasDragging.value = dragging
        if (dragging) animated.snapTo(target) else {
            if (finishedDrag) host.lastWorkspaceGroup?.takeIf { it.first == group }?.let { animated.snapTo(it.second) }
            animated.animateTo(target, tween(200))
        }
    }
    val r = if (dragging) target else animated.value
    return obj("x" to r.left, "y" to r.top, "width" to r.width, "height" to r.height)
}

@Composable fun CapyApp(host: CanvasHost) {
    val launch = host.bootstrap
    if (launch == null) {
        Box(Modifier.fillMaxSize().background(colorResource(R.color.canvas_launch_background)), contentAlignment = Alignment.Center) {
            host.notice?.takeIf { it.id == null }?.let { Text(it.text, Modifier.padding(24.dp), color = colorResource(R.color.capy_splash_foreground)) }
        }
        return
    }
    val source = LocalContext.current
    val configuration = LocalConfiguration.current
    val activeTag = launch.getString("active_tag")
    val localized = remember(configuration, activeTag) {
        android.content.res.Configuration(configuration).apply {
            setLocales(android.os.LocaleList.forLanguageTags(activeTag))
        }
    }
    val context = remember(source) {
        android.view.ContextThemeWrapper(source, source.theme).apply { applyOverrideConfiguration(localized) }
    }
    @Suppress("DEPRECATION")
    if (context.resources.configuration != localized) {
        context.resources.updateConfiguration(localized, context.resources.displayMetrics)
    }
    CompositionLocalProvider(LocalContext provides context, LocalConfiguration provides localized) {
        CapyWorkspace(host, launch)
    }
}
@Composable private fun CapyWorkspace(host: CanvasHost, launch: JSONObject) {
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val snapshot = host.snapshot
    val state = snapshot?.getJSONObject("state")
    if (state == null) {
        // The session publishes its palette before the native surface attaches.
        // Only the launch/error screen uses the system-themed launch background.
        Box(Modifier.fillMaxSize().background(colorResource(R.color.canvas_launch_background)), contentAlignment = Alignment.Center) {
            (host.failure ?: host.notice?.takeIf { it.id == null }?.text)?.let {
                Text(it, Modifier.padding(24.dp), color = colorResource(R.color.capy_splash_foreground))
            }
        }
        return
    }
    val colors = remember(state.getString("theme"), state.getJSONObject("palette").toString()) {
        Palette(state.getString("theme") != "light", state.getJSONObject("palette"))
    }
    val scheme = remember(colors) {
        (if (colors.dark) darkColorScheme() else lightColorScheme()).copy(surface = colors.panel, background = colors.surround,
            onSurface = colors.text, onBackground = colors.text, primary = colors.accent,
            onPrimary = colors.accentForeground,
            surfaceContainer = colors.panel, surfaceContainerHigh = colors.settingsBackground,
            surfaceContainerHighest = colors.tabs, surfaceContainerLow = colors.input,
            surfaceContainerLowest = colors.surround, surfaceTint = Color.Transparent,
            secondaryContainer = colors.active, onSecondaryContainer = colors.text,
            surfaceVariant = colors.tabs, onSurfaceVariant = colors.settingsSecondary, outline = colors.secondary,
            primaryContainer = colors.active, onPrimaryContainer = colors.text)
    }
    val activity = LocalActivity.current
    SideEffect {
        activity?.window?.let { window ->
            androidx.core.view.WindowCompat.getInsetsController(window, window.decorView).apply {
                isAppearanceLightStatusBars = !colors.dark
                isAppearanceLightNavigationBars = !colors.dark
            }
        }
    }
    val textSize = (host.catalog.optDouble("text_size_pt", 11.0) * 4 / 3).sp
    val textStyle = remember(textSize, launch.getString("active_tag")) { TextStyle(fontSize = textSize, lineHeight = 18.sp, letterSpacing = 0.sp,
        localeList = androidx.compose.ui.text.intl.LocaleList(launch.getString("active_tag"))) }
    val typography = remember(textStyle) { Typography().copy(bodyLarge = textStyle, bodyMedium = textStyle,
        bodySmall = textStyle, labelLarge = textStyle.copy(fontWeight = FontWeight.Bold),
        labelMedium = textStyle, labelSmall = textStyle,
        titleMedium = textStyle.copy(fontWeight = FontWeight.Bold)) }
    val dialogs = remember(host) { mutableStateListOf<@Composable () -> Unit>() }
    MaterialTheme(typography = typography, colorScheme = scheme) {
        CompositionLocalProvider(LocalPalette provides colors, LocalCanvasHost provides host, LocalContentColor provides colors.text, LocalDialogLayer provides dialogs) {
            ProvideTextStyle(textStyle) {
                StrokeRecordingSave(host)
                PaletteFiles(host)
                DocumentRequests(host)
                WorkspaceManager(host)
                BoxWithConstraints(Modifier.fillMaxSize()) {
                val phoneWindow = org.json.JSONTokener(Native.dialogUi(obj("kind" to "phone_window", "viewport" to JSONArray(listOf(maxWidth.value, maxHeight.value))).toString())).nextValue() == true
                val workspaceInsets = if (phoneWindow) WindowInsets.captionBar else WindowInsets.displayCutout
                    .union(WindowInsets.waterfall).union(WindowInsets.captionBar)
                Box(Modifier.fillMaxSize().background(colors.surround).windowInsetsPadding(workspaceInsets).pointerInput(host) {
                    awaitEachGesture {
                        val down=awaitFirstDown(requireUnconsumed=false,pass=PointerEventPass.Initial)
                        if (host.toolbarEditorBounds?.contains(down.position) == false) { focusManager.clearFocus(); keyboard?.hide() }
                        val swipe=host.layerSwipe
                        val onDelete=swipe.owner!=null && swipe.bounds.contains(down.position) && down.position.x>=swipe.bounds.right-swipe.offset
                        if(!swipe.bounds.contains(down.position))swipe.close()
                        var moved=false
                        do {
                            val change=awaitPointerEvent(PointerEventPass.Initial).changes.find { it.id==down.id } ?: break
                            moved=moved || (change.position-down.position).getDistance()>viewConfiguration.touchSlop
                            if(!change.pressed) { if(!moved && !onDelete)swipe.close(); break }
                        } while(true)
                    }
                }) {
                    Box(if (snapshot?.objectOrNull("preferences") != null) Modifier.clearAndSetSemantics {} else Modifier) {
                        Workspace(host, snapshot)
                    }
                    if (state != null && snapshot?.objectOrNull("preferences") == null) BrushSettingsPanel(host, state)
                    host.dialogError?.takeIf { snapshot?.objectOrNull("preferences") == null }?.let { message ->
                        DialogShell(host,host.bootstrap!!.getJSONObject("file_error_dialog"),host.dialogErrorTitle ?: host.bootstrap!!.getString("action_failed"),onCancel=host::clearActionError,tag="action-error",
                            responses=listOf(DialogResponse(host.bootstrap!!.getJSONObject("common").getString("ok"),"action-error-ok",action=host::clearActionError)),body={Text(message)})
                    }
                    CommandSearch(host)
                    ColorEditorLayer(host)
                    TextureDialogLayer(host)
                    NewDrawingLayer(host)
                    PreferencesOverlay(host, snapshot?.objectOrNull("preferences"))
                    ResponseCalibration(host, state, state.objectOrNull("pressure_calibration"), state.objectOrNull("tilt_calibration"))
                    if (snapshot?.objectOrNull("preferences") == null)
                        ToolPicker(host, snapshot?.objectOrNull("picker"))
                    if (snapshot?.objectOrNull("preferences") == null)
                        snapshot?.objectOrNull("toolbar_manager")?.let { ToolbarManager(host, it) }
                    if (snapshot?.objectOrNull("preferences") == null)
                        snapshot?.objectOrNull("toolbar_prompt")?.let { ToolbarPrompt(host, it) }
                    state?.getJSONObject("customization")?.optString("control")?.takeIf {
                        snapshot?.objectOrNull("preferences") == null && it.isNotEmpty() && it != "null"
                    }?.let {
                        val copy=host.catalog.getJSONObject("native_copy").getJSONObject("color")
                        val close={host.customize(obj("type" to "close_control"))}
                        DialogShell(host,copy.getJSONObject("control_dialog"),copy.getString("color"),
                            onCancel=close,tag="brush-control",responses=listOf(DialogResponse(host.bootstrap!!.getJSONObject("common").getString("done"),"brush-control-done",action=close)),body={padding ->
                                Column(Modifier.padding(padding)) {
                                    ColorControls(host)
                                }
                            })
                    }
                    WorkspaceDialogs()
                }
                }
            }
        }
    }
}

@Composable private fun Workspace(host: CanvasHost, snapshot: JSONObject?) {
    val dock = remember(host) { DockInteraction(host) }
    DisposableEffect(dock) {
        host.workspaceInteraction = dock
        onDispose { if (host.workspaceInteraction === dock) host.workspaceInteraction = null }
    }
    CompositionLocalProvider(LocalDock provides dock) { Workspace(host, snapshot, dock) }
    dock.publishMeasurements()
}

@Composable private fun Workspace(host: CanvasHost, snapshot: JSONObject?, dock: DockInteraction) {
    val colors = LocalPalette.current
    val density = LocalDensity.current.density
    val header = remember(host, dock) { HeaderInteraction(host, dock) }
    val bubbleScope = rememberCoroutineScope()
    val bubbles = remember(host, dock, header) { BubbleInteraction(host, dock, header, bubbleScope) }
    dock.bubbles = bubbles
    SideEffect {
        header.editing = snapshot?.objectOrNull("header")?.optBoolean("editing") == true
        header.enabled = snapshot != null && snapshot.getJSONObject("layout").objectOrNull("phone") == null && !snapshot.optBoolean("chrome_hidden") && snapshot.objectOrNull("preferences") == null && snapshot.objectOrNull("picker") == null && snapshot.objectOrNull("toolbar_prompt") == null && snapshot.objectOrNull("toolbar_manager") == null
    }
    DisposableEffect(host, header) {
        host.headerKeyHandler = { bubbles.key(it) || header.key(it) }
        onDispose { bubbles.cancel(); header.finish(true); host.headerKeyHandler = null }
    }
    val activity = LocalActivity.current
    val requestingMotionFrames = dock.dragging || bubbles.active || host.calibrationMotionActive
    DisposableEffect(requestingMotionFrames, activity) {
        val window = activity?.window
        val previous = window?.attributes?.preferredRefreshRate ?: 0f
        if (requestingMotionFrames && window != null) {
            val rate = window.decorView.display?.supportedModes?.maxOfOrNull { it.refreshRate }?.coerceAtMost(120f) ?: 60f
            window.attributes = window.attributes.apply { preferredRefreshRate = rate }
        }
        onDispose { if (requestingMotionFrames && window != null) window.attributes = window.attributes.apply { preferredRefreshRate = previous } }
    }
    dock.density = density
    val fontWeightAdjustment = if (Build.VERSION.SDK_INT >= 31) LocalConfiguration.current.fontWeightAdjustment else 0
    dock.panelMetrics(density, LocalDensity.current.fontScale, "compose:${host.languageTag}:${snapshot?.objectOrNull("state")?.optString("theme")}:$fontWeightAdjustment")
    val interactionEnabled = snapshot?.objectOrNull("preferences") == null && snapshot?.objectOrNull("picker") == null && snapshot?.objectOrNull("toolbar_prompt") == null && snapshot?.objectOrNull("toolbar_manager") == null
    SideEffect { dock.enabled = interactionEnabled }
    val panelModels = host.snapshot?.optJSONArray("panels")
    val panels = remember(panelModels) { panelModels?.objects()?.associateBy { it.getString("id") } ?: emptyMap() }
    val state = snapshot?.getJSONObject("state")
    val phone = snapshot?.getJSONObject("layout")?.objectOrNull("phone")
    PhoneBack(host,dock,phone != null)
    val expanded = state?.getJSONObject("customization")?.opt("expanded")?.takeIf { it != JSONObject.NULL } as? String
    var shownPanel by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(expanded) {
        val panel = expanded ?: shownPanel ?: return@LaunchedEffect
        shownPanel = panel
        val from = dock.expansion
        suspend fun place(progress: Float) {
            dock.expansion = host.awaitQuery(obj("type" to "expansion", "panel" to panel,
                "heights" to JSONArray(listOf(0f, dock.configurationHeight)), "progress" to progress,
                "from" to from, "closing" to (expanded == null)))
            dock.refresh()
        }
        workspaceFrames(host.catalog.optLong("panel_expansion_ms",200)) { place(it) }
        if (expanded == null) { dock.expansion = null; shownPanel = null; dock.refresh() }
        else snapshotFlow { host.snapshot?.optJSONObject("layout")?.copy()?.toString() to dock.configurationHeight }.collect { place(1f) }
    }
    BackHandler(phone == null && expanded != null) { host.customize(obj("type" to "close_expanded")) }
    BoxWithConstraints(Modifier.fillMaxSize().clipToBounds().testTag("workspace")
        .then(if (phone != null) Modifier.focusProperties { onEnter = { if(dock.popupOpen)cancelFocusChange() } }.focusRequester(host.workspaceFocus).focusGroup() else Modifier)
        .then(if (phone == null) Modifier.bubbleGestures(bubbles).headerGestures(header) else Modifier.phoneGestures(host, dock)).workspaceGestures(dock)
        .imageCanvasDropTarget(host) { point ->
            dock.chromeRegions.values.any { it.bounds.contains(point) } || dock.regions.values.any { it.bounds.contains(point) }
        }
        .drawWithContent { drawContent(); host.recordUiDraw() }
        .onGloballyPositioned { dock.bounds = it.boundsInRoot(); dock.origin = dock.bounds.topLeft; host.surfaceOrigin = dock.origin }) {
        dock.viewport = JSONArray(listOf(maxWidth.value, maxHeight.value))
        AndroidView(factory = { CanvasSurfaceView(it, host) { x, y ->
            val point = androidx.compose.ui.geometry.Offset(x, y)
            host.brushSettingsBounds?.contains(point) == true || dock.chromeRegions.values.any { region -> region.bounds.contains(point) } || dock.regions.values.any { region -> region.bounds.contains(point) } || dock.bubbles?.pointerTarget(point) != null
        }.also { dock.canvas = it } }, modifier = Modifier.fillMaxSize(), update = { view ->
            view.contentDescription = host.bootstrap?.getString("drawing_canvas")
        })
        if (snapshot?.objectOrNull("launch")?.optBoolean("finished") == true && !host.surfaceReady) {
            Box(Modifier.fillMaxSize().background(colors.surround).testTag("canvas-placeholder"))
        }
        if (snapshot != null && !snapshot.isNull("canvas_notice") && snapshot.objectOrNull("launch")?.optBoolean("finished") == true && host.failure == null) {
            Surface(Modifier.align(Alignment.BottomCenter).padding(bottom = 48.dp), shape = SurfaceShape, tonalElevation = 3.dp) {
                Text(host.bootstrap!!.getString("preparing_${snapshot.getString("canvas_notice")}"), Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
            }
        }
        host.failure?.let { message ->
            Surface(Modifier.align(Alignment.Center).widthIn(max = 440.dp).padding(24.dp), shape = RoundedCornerShape(16.dp), shadowElevation = 8.dp) {
                Column(Modifier.padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(host.bootstrap!!.getString("canvas_init_failed"), style = MaterialTheme.typography.titleLarge)
                    SelectionContainer { Text(message, Modifier.heightIn(max = 180.dp).verticalScroll(rememberScrollState())) }
                    TextButton({ host.restartCanvas() }) { Text(host.bootstrap!!.getString("restart_canvas")) }
                }
            }
        }
        if (snapshot != null && state != null && state.optBoolean("workspace_ready")) {
            val hidden = snapshot.optBoolean("chrome_hidden")
            val shown = snapshot.objectOrNull("preferences") == null && (!hidden || snapshot.optBoolean("keep_zen_button"))
            if (phone != null) PhoneFrame(host, snapshot, dock)
            else {
            Layout(content = { WorkspaceHeader(host, snapshot, header) },
                modifier = Modifier.fillMaxSize().zIndex(if (hidden) 1000f else 300f)
                    .then(if (shown) Modifier else Modifier.clearAndSetSemantics {})) { children, constraints ->
                val child = children.single().measure(constraints)
                layout(constraints.maxWidth, constraints.maxHeight) {
                    if(snapshot.objectOrNull("preferences")==null) child.place(0, 0)
                }
            }
            ToolBubbles(bubbles)
            val layout = snapshot.getJSONObject("layout")
            WorkspaceColumns(host,layout,state,panels,dock,hidden)
            PanelWindows(host,layout,panels,dock,state,hidden)
            }
            val layout = snapshot.getJSONObject("layout")
            ContentDrawers(host, snapshot, panels, dock)
            if (phone != null) PhoneMenu(host, snapshot, dock)
            CanvasBar(host, dock, IntSize(constraints.maxWidth, constraints.maxHeight))
            NoticeBubble(host, dock, layout.getJSONObject("notice"))
            if (phone != null) WorkspaceStatus(host,dock,layout.getJSONObject("notice"))
            CanvasSizePanel(host, dock, layout.getJSONObject("work_area"), state)
            ImageSizePanel(host, dock, layout.getJSONObject("work_area"), state)
            val tools = state.getJSONObject("layer_tools")
            PreviewPanel(host, dock, layout.getJSONObject("status"), tools.objectOrNull("selection_resize"), "selection-refine",
                PreviewOps("selection", "resize_radius", "apply_resize", "cancel_resize"))
            PreviewPanel(host, dock, layout.getJSONObject("status"), tools.objectOrNull("frequency_separation"), "frequency-separation",
                PreviewOps("frequency_separation", "radius", "apply", "cancel"))
            if (phone == null) WorkspaceDividers(host,layout,dock,hidden)
            if (phone == null && state.getJSONObject("workspace").getJSONObject("layout").getJSONObject("canvas_info").optBoolean("visible")) ZenChrome(!hidden,Modifier.placed(layout.getJSONObject("status"),density)) {
            Row(Modifier.fillMaxSize().padding(horizontal = 4.dp), horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.Bottom) {
                Row(Modifier.weight(1f),horizontalArrangement=Arrangement.spacedBy(12.dp),verticalAlignment=Alignment.Bottom) {
                    if(host.proof.status.isNotEmpty()) Surface(Modifier.glass(TileShape),color=colors.headerSurface,shape=TileShape) {
                        Text(host.proof.status,Modifier.testTag("proof-status").clickable {host.invoke("soft_proof_setup")}
                            .padding(horizontal=10.dp,vertical=3.dp),maxLines=1,overflow=TextOverflow.Ellipsis)
                    }
                    if(host.hdr.status.isNotEmpty()) Surface(Modifier.glass(TileShape),color=colors.headerSurface,shape=TileShape) {
                        Text(host.hdr.status,Modifier.testTag("tone-status").padding(horizontal=10.dp,vertical=3.dp),
                            maxLines=1,overflow=TextOverflow.Ellipsis)
                    }
                    ScreenStatus(host,state.optJSONObject("screen"))
                }
                Surface(Modifier.glass(TileShape), color = colors.headerSurface, shape = TileShape) {
                    ZoomReadout(host)
                }
            }
        }
        }
        FillGestureOverlay(host)
        WorkspaceDropHint(dock)
        PaletteDragOverlay(host, dock.origin)
        dock.contextMenu?.let { menu ->
            val anchor = dock.contextAnchor
            val screen = IntArray(2)
            androidx.compose.ui.platform.LocalView.current.getLocationOnScreen(screen)
            val screenAnchor = anchor.translate(dock.origin+Offset(screen[0].toFloat(),screen[1].toFloat()))
            val position: androidx.compose.ui.unit.Density.() -> IntOffset = { IntOffset(anchor.left.roundToInt(),anchor.top.roundToInt()) }
            Box((if(phone != null)Modifier.align(androidx.compose.ui.AbsoluteAlignment.TopLeft).absoluteOffset(position) else Modifier.offset(position))
                .size((anchor.width / density).dp, (anchor.height / density).dp)) {
                WorkspaceMenu(host, menu, preserveContact = dock.contactHeld, copy = { dock.contextRequest?.let { host.menuCopy(it) } },showTitle = phone == null,
                    presentation = dock.contextPresentation,anchor = screenAnchor,dismiss = dock::closeContext)
            }
        }
    }
}

@Composable private fun WorkspaceColumns(host: CanvasHost, layout: JSONObject, state: JSONObject,
    panels: Map<String,JSONObject>, dock: DockInteraction, hidden: Boolean) {
    val vectorGroups by remember(layout) { derivedStateOf { layout.array("vector_surfaces").objects().map { it.getInt("group") }.toSet() } }
    CompositionLocalProvider(LocalWorkspaceVisible provides !hidden) {
        ZenChrome(!hidden,Modifier.fillMaxSize().zIndex(160f)) { CollapsedColumns(host,layout.array("collapsed"),state.getJSONObject("customization").array("column_drawers"),vectorGroups,panels,dock) }
    }
}

@Composable private fun PanelWindows(host: CanvasHost, layout: JSONObject, panels: Map<String,JSONObject>, dock: DockInteraction,
    state: JSONObject, hidden: Boolean) {
    val groups by remember(layout,dock) { derivedStateOf {
        layout.array("groups").objects().sortedBy { it.getInt("id") == dock.expansion?.getInt("group") }.map { it.getInt("id") }
    } }
    val columns by remember(host) { derivedStateOf { host.panelVectorColumns.map { it.id } } }
    val detached by remember(layout,hidden) { derivedStateOf {
        val connected=layout.array("vector_surfaces").objects().map { it.getInt("group") }.toSet()
        layout.array("groups").objects().filter { it.getInt("id") !in connected || (hidden && it.optBoolean("zen_kept")) }.map { it.getInt("id") }.toSet()
    } }
    for (column in columns) key(column) {
        ConnectedPanelColumn(host,column,layout,groups,panels,dock,state,hidden)
    }
    groups.forEachIndexed { index,id -> key(id) {
        if (id in detached) PanelWindowModel(host,layout,id,index,panels,dock,state,hidden)
    } }
}

@Composable private fun ConnectedPanelColumn(host: CanvasHost, id: Int, layout: JSONObject, groups: List<Int>,
    panels: Map<String,JSONObject>, dock: DockInteraction, state: JSONObject, hidden: Boolean) {
    val bounds by remember(host,id) { derivedStateOf { host.panelVectorColumns.firstOrNull { it.id==id }?.bounds?.rect() } }
    val members by remember(host,id) { derivedStateOf { host.panelVectorColumns.firstOrNull { it.id==id }?.groups ?: emptySet() } }
    val rect=bounds ?: return
    val origin=remember(rect) { obj("x" to rect.left,"y" to rect.top,"width" to rect.width,"height" to rect.height) }
    ZenChrome(!hidden,Modifier.placed(origin,LocalDensity.current.density).zIndex(99f)) {
        Box(Modifier.fillMaxSize()) {
            PanelColumnSurface(host,id,Modifier.matchParentSize())
            groups.forEachIndexed { index,group -> key(group) {
                if (group in members) PanelWindowModel(host,layout,group,index,panels,dock,state,hidden,origin)
            } }
        }
    }
}

@Composable private fun PanelColumnSurface(host: CanvasHost, id: Int, modifier: Modifier) {
    val column=host.panelVectorColumns.firstOrNull { it.id==id } ?: return
    Box(modifier.panelConnectionShadow(6.dp,column.shape).background(LocalPalette.current.onGlass.panelFill,column.shape))
}

@Composable private fun PanelWindowModel(host: CanvasHost, layout: JSONObject, id: Int, index: Int, panels: Map<String,JSONObject>,
    dock: DockInteraction, state: JSONObject, hidden: Boolean, origin: JSONObject? = null) {
    val group by remember(layout,id) { derivedStateOf { layout.array("groups").objects().firstOrNull { it.getInt("id")==id } } }
    group?.let { PanelWindow(host,it,index,panels,dock,state,hidden,origin) }
}

@Composable private fun WorkspaceDividers(host: CanvasHost, layout: JSONObject, dock: DockInteraction, hidden: Boolean) {
    val colors=LocalPalette.current
    val density=LocalDensity.current.density
    if (!hidden) layout.array("dividers").objects().filterNot { it.optBoolean("fixed") }.forEach { divider ->
        val dividerId = divider.getInt("id")
        var focused by remember(dividerId) { mutableStateOf(false) }
        DisposableEffect(host, dividerId) { onDispose { if(host.dividerFocus == dividerId) host.dividerFocus = null } }
        val rect = divider.getJSONObject("bounds")
        val horizontal = divider.getString("axis") == "horizontal"
        val hit = JSONObject(rect.toString()).apply {
            val extent = if (horizontal) "width" else "height"
            val start = if (horizontal) "x" else "y"
            val extra = (16f - rect.number(extent)).coerceAtLeast(0f)
            put(start, rect.number(start) - extra / 2); put(extent, rect.number(extent) + extra)
        }
        CompositionLocalProvider(LocalWorkspaceZ provides 170) {
            Box(Modifier.placed(hit, density).zIndex(170f).testTag("divider-${divider.getInt("id")}")
                .drawBehind { if(focused) drawRect(colors.accent.copy(alpha=.3f)) }
                .semantics { contentDescription=host.catalog.getJSONObject("document_delivery_copy").getString("resize_dock") }
                .onFocusChanged { focused=it.isFocused;if (it.isFocused) host.dividerFocus = dividerId else if (host.dividerFocus == dividerId) host.dividerFocus = null }.focusable()
                .workspaceSource(dock,
                obj("type" to "drag_divider", "id" to divider.getInt("id")), priority = 4,
                cursor = if (horizontal) AndroidPointerIcon.TYPE_HORIZONTAL_DOUBLE_ARROW else AndroidPointerIcon.TYPE_VERTICAL_DOUBLE_ARROW))
        }
    }
}

@Composable private fun PanelWindow(host: CanvasHost, group: JSONObject, index: Int, panels: Map<String,JSONObject>,
    dock: DockInteraction, state: JSONObject, hidden: Boolean, origin: JSONObject? = null) {
    val colors=LocalPalette.current
    val density=LocalDensity.current.density
    val connected=origin!=null
    val source = dock.drawerSources["tool"]?.anchor?.optString("panel") == group.getString("active")
    val z = if (source) 199 else (if (group.optBoolean("floating")) 180 else 100) + index
    val visible = !hidden || group.optBoolean("floating") || group.optBoolean("zen_kept")
    val opacity = if (connected) LocalWorkspaceOpacity.current else rememberZenOpacity(visible)
    CompositionLocalProvider(LocalWorkspaceZ provides z, LocalWorkspaceVisible provides visible, LocalWorkspaceOpacity provides opacity) {
      val expansion = dock.expansion?.takeIf { it.getInt("group") == group.getInt("id") }
      val base = group.getJSONObject("bounds")
      val shown = if (group.optBoolean("floating")) floatingBounds(base, dock.dragging, host, group.getInt("id")) else base
      val bounds = expansion?.getJSONObject("bounds") ?: shown
      val vectorShape by remember(host,group.getInt("id")) { derivedStateOf(structuralEqualityPolicy()) { host.panelVectorSurfaces[group.getInt("id")] } }
      val vector = vectorShape?.takeIf { connected }
      val shape = expansion?.takeIf { it.getJSONObject("configuration").number("y") > 0f }
          ?.let { expandedShape(it, density) } ?: if (vector != null) group.panelCornerShape() else dock.drawerContainerShape(bounds,
              radius = group.objectOrNull("tiles")?.takeIf { !group.getBoolean("tabs_visible") }
                  ?.number("tile_corner_radius") ?: SurfaceRadius.value)
      val clip = if (expansion == null && vector != null) vector.body else shape
      val placement = if (origin != null) Modifier.placed(obj("x" to bounds.number("x")-origin.number("x"),
          "y" to bounds.number("y")-origin.number("y"), "width" to bounds.number("width"), "height" to bounds.number("height")),density)
          else if (expansion == null) Modifier.workspacePlaced(host, group.getInt("id"), bounds, shown, density) else Modifier.placed(bounds, density)
      val opening = remember { PanelOpening() }
      val content: @Composable BoxScope.() -> Unit = {
      Box(Modifier.fillMaxSize().chromeRegion(dock).edgeSurface(dock)
          .then(if (expansion != null) Modifier.shadow(16.dp, shape).clip(shape)
              else if (connected) Modifier.panelOpening(opening).clip(clip) else Modifier.panelSurface(6.dp, shape, opening = opening))
          .then(if (expansion == null) Modifier.glass(shape).vectorGlass(vector) else Modifier)) {
          val preview = expansion?.getJSONObject("preview")
          val mod = if (preview == null) Modifier.fillMaxSize() else Modifier.placed(preview, density)
          val projected = expansion?.objectOrNull("tiles")?.let { JSONObject(group.toString()).put("tiles", it) } ?: group
          CompositionLocalProvider(LocalPalette provides if (expansion == null) colors.onGlass else colors,
              LocalVectorPanel provides (vector != null),
              LocalPanelOpening provides opening.takeIf { expansion == null }) {
              PanelGroup(host, host.snapshot?.getJSONObject("state") ?: state, panelContent(projected), panels, dock, mod)
          }
          expansion?.getJSONObject("configuration")?.let { rect ->
              Box(Modifier.placed(rect, density).background(colors.panel)) {
                  panels[group.getString("active")]?.let { ConfigurePanel(host, it) { height -> dock.configurationHeight = height } }
              }
          }
      }
      }
      val window=placement.zIndex(z.toFloat()).testTag("group-${group.getInt("id")}")
      if (connected) Box(window,content=content) else ZenChrome(visible,window,opacity,content)
      if (expansion == null) group.array("resize_handles").objects().forEach { handle ->
          val edge = handle.getString("edge")
          val hit = handle.getJSONObject("bounds").rect().let { r ->
              // Extend external handles outward, keeping panel
              // controls and tabs fully reachable.
              obj("x" to (r.left - if ("left" in edge) 6f else 0f),
                  "y" to (r.top - if ("top" in edge) 6f else 0f),
                  "width" to (r.width + if ("left" in edge || "right" in edge) 6f else 0f),
                  "height" to (r.height + if ("top" in edge || "bottom" in edge) 6f else 0f))
          }
          Box(Modifier.workspacePlaced(host, group.getInt("id"), hit, base, density, edge).zIndex(z.toFloat())
              .testTag("resize-${group.getInt("id")}-${handle.getString("edge")}").workspaceSource(dock,
              obj("type" to "resize_floating", "group" to group.getInt("id"), "edge" to handle.getString("edge")),
              priority = 4, cursor = resizePointerIcon(handle.getString("edge"))))
      }
    }
}

/** Transient feedback must not invalidate the workspace and every panel. */
@Composable private fun WorkspaceDropHint(dock: DockInteraction) {
    val visible by remember(dock) { derivedStateOf { dock.hint != null } }
    if (!visible) return
    val density = LocalDensity.current.density
    val accent = LocalPalette.current.accent
    Layout(content = {}, modifier = Modifier.offset {
        val b = dock.hint?.objectOrNull("bounds")
        IntOffset(((b?.number("x") ?: 0f) * density).roundToInt(), ((b?.number("y") ?: 0f) * density).roundToInt())
    }.zIndex(Float.MAX_VALUE).drawBehind {
        val hint = dock.hint
        val b = hint?.objectOrNull("bounds")
        val body = hint?.objectOrNull("target")?.optString("kind") == "tab" &&
            (b?.number("width") ?: 0f) > 3f && (b?.number("height") ?: 0f) > 3f
        if (body) {
            drawRect(accent.copy(alpha = .25f))
            val stroke = 2.dp.toPx()
            drawRect(accent, Offset(stroke / 2, stroke / 2),
                Size((size.width - stroke).coerceAtLeast(0f), (size.height - stroke).coerceAtLeast(0f)), style = Stroke(stroke))
        } else drawRect(accent)
    }.testTag("workspace-drop-hint")) { _, _ ->
        val b = dock.hint?.objectOrNull("bounds")
        layout(((b?.number("width") ?: 0f) * density).roundToInt().coerceAtLeast(0),
            ((b?.number("height") ?: 0f) * density).roundToInt().coerceAtLeast(0)) {}
    }
}

/** One outline/shadow for both columns, with the drawer below the tab strip. */
private fun expandedShape(expansion: JSONObject, density: Float) = GenericShape { size, _ ->
    val preview = expansion.getJSONObject("preview")
    val configuration = expansion.getJSONObject("configuration")
    val left = preview.number("x") * density
    val right = left + preview.number("width") * density
    val top = configuration.number("y") * density
    val radius = minOf(SurfaceRadius.value * density, size.height / 2, size.width / 2)
    val join = minOf(8 * density, radius)
    moveTo(left + radius, 0f)
    lineTo(right - radius, 0f); squircleTo(Offset(right - radius, radius), Offset(0f, -radius), Offset(radius, 0f))
    if (right < size.width) {
        lineTo(right, top); lineTo(size.width - radius, top)
        squircleTo(Offset(size.width - radius, top + radius), Offset(0f, -radius), Offset(radius, 0f))
    }
    lineTo(size.width, size.height - radius)
    squircleTo(Offset(size.width - radius, size.height - radius), Offset(radius, 0f), Offset(0f, radius))
    lineTo(radius, size.height); squircleTo(Offset(radius, size.height - radius), Offset(0f, radius), Offset(-radius, 0f))
    if (left > 0f) {
        lineTo(0f, top + radius); squircleTo(Offset(radius, top + radius), Offset(-radius, 0f), Offset(0f, -radius))
        if (expansion.optBoolean("concave_join")) {
            lineTo(left - join, top); squircleTo(Offset(left - join, top - join), Offset(0f, join), Offset(join, 0f))
        } else lineTo(left, top)
    }
    lineTo(left, radius); squircleTo(Offset(left + radius, radius), Offset(-radius, 0f), Offset(0f, -radius)); close()
}

@Composable internal fun ZenButton(host: CanvasHost, snapshot: JSONObject, input: HeaderInteraction, bounds: JSONObject?, size: JSONObject) {
    val dock = input.dock
    val command = snapshot.getJSONObject("header").getJSONObject("capy")
    val target = remember { obj("kind" to "zen_mode") }
    Layout(modifier = Modifier.fillMaxSize().zIndex(1000f), content = {
    HeaderButton(command.getString("tooltip"), false, bounds != null && command.optBoolean("enabled"), null,
        Modifier.size(size.number("tile").dp).alpha(if (command.optBoolean("enabled")) 1f else .4f).testTag("zen-button")
            .chromeRegion(dock, header = !snapshot.optBoolean("chrome_hidden"), active = bounds != null)
            .then(if (bounds != null) Modifier.contextAnchor(dock, target)
                .headerSource(input, obj("kind" to "control"), command.getString("tooltip"), 2) else Modifier)
            .pointerInput(dock) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    if (currentEvent.buttons.isSecondaryPressed) { down.consume(); dock.context(target) }
                }
            },
        active = bounds != null, onLongClick = { dock.holdContext(target) }, onClick = { host.invoke("zen_mode") }) {
        SharedIcon(command.getString("icon"), command.getString("tooltip"), Modifier.size(size.number("capy_icon").dp))
    }
    }) { children, constraints ->
        val child = children.single().measure(constraints.copy(minWidth = 0, minHeight = 0))
        layout(constraints.maxWidth, constraints.maxHeight) {
            bounds?.let { child.place((it.number("x") * dock.density).roundToInt(), (it.number("y") * dock.density).roundToInt()) }
        }
    }
}

internal class PanelContent(val id: Int, val active: String, val panels: JSONArray, val tabs: Boolean,
    val minimumBody: Float, val tiles: JSONObject?, val vertical: Boolean, val footer: Float?, val tabPresentations: JSONArray)

@Composable private fun panelContent(group: JSONObject): PanelContent {
    val id=group.getInt("id"); val active=group.getString("active"); val panels=group.array("panels")
    val tabs=group.getBoolean("tabs_visible"); val minimum=group.number("min_body_height")
    val tiles=group.objectOrNull("tiles"); val vertical=group.optString("axis")=="vertical"
    val footer=group.objectOrNull("footer_grip")?.number("height")
    val tabPresentations=group.array("tab_presentations")
    return remember(id,active,panels,tabs,minimum,tiles,vertical,footer,tabPresentations) { PanelContent(id,active,panels,tabs,minimum,tiles,vertical,footer,tabPresentations) }
}

@Composable internal fun PanelGroup(host: CanvasHost, state: JSONObject, group: PanelContent,
    panels: Map<String, JSONObject>, dock: DockInteraction, modifier: Modifier) {
    val colors = LocalPalette.current
    val active = group.active
    val vector = LocalVectorPanel.current
    val panel = panels[active] ?: return
    val groupItem = obj("kind" to "group", "group" to group.id)
    val visible = LocalWorkspaceVisible.current
    DisposableEffect(group.id, group.panels, visible) {
        val prefix = "${group.id}:"
        if(!visible) { dock.tabs.keys.removeAll { it.startsWith(prefix) }; dock.tabSlots.keys.removeAll { it.startsWith(prefix) }; dock.tabClips.remove(group.id) }
        onDispose { dock.tabs.keys.removeAll { it.startsWith(prefix) }; dock.tabSlots.keys.removeAll { it.startsWith(prefix) }; dock.tabClips.remove(group.id) }
    }
    Surface(modifier, color = if (group.tabs || vector) Color.Transparent else colors.panelFill) {
        Column {
            if (group.tabs) PanelGroupTabs(host,dock,group.id,group.panels,group.tabPresentations,panels,active,panel.optBoolean("expanded"))
            BoxWithConstraints(Modifier.weight(1f).testTag("panel-body-$active").then(if (group.tabs && !vector) Modifier.background(colors.panelFill) else Modifier)) {
                PanelGroupBody(host, state, group, panel, dock, group.tiles == null && maxHeight < group.minimumBody.dp)
            }
            group.footer?.let { height ->
                Box(Modifier.fillMaxWidth().height(height.dp).testTag("group-grip-${group.id}").dragSource(dock, groupItem)
                    .combinedClickable(onClick = {},
                        onLongClick = { dock.holdContext(groupItem) }), contentAlignment = Alignment.Center) { PanelGrip(host.catalog.getJSONObject("document_delivery_copy").getString("move_group"), vertical = true) }
            }
        }
    }
}

@Composable private fun PanelGroupBody(host: CanvasHost, state: JSONObject, group: PanelContent,
    panel: JSONObject, dock: DockInteraction, constrained: Boolean) {
    val scroll = rememberScrollState()
    val origins = (listOf(group.active) + listOf("palettes", "color").filter { it != group.active && group.panels.values().contains(it) })
        .associateWith { dock.measurementOrigin(it) }
    val origin = origins[group.active]
    val contextItem = remember(group.active) { obj("kind" to "panel", "panel" to group.active) }
    val onContent = remember(dock, group.active, origin) { { content: PanelContentSize ->
        dock.measure(group.active, origin, content = content)
    } }
    Box(Modifier.fillMaxSize().onGloballyPositioned {
        val width = it.size.width / dock.density
        origins.forEach { (panel, request) -> dock.measure(panel, request, actualWidth = width) }
    }
        .then(if (constrained) Modifier.panelScroll(scroll) else Modifier)) {
        if (group.tiles != null) ToolRibbon(host, panel, group.tiles, dock, Modifier.fillMaxSize(), group.vertical)
        else key(group.active) {
            PanelControls(host, state, panel, Modifier.fillMaxWidth().then(if (constrained) Modifier.height(group.minimumBody.dp) else Modifier.fillMaxHeight())
                .contextSource(dock, contextItem),
                onContent = onContent)
        }
    }
    for ((panel, companion) in origins) if (panel != group.active) key(panel) {
        val report = { content: PanelContentSize -> dock.measure(panel, companion, content = content) }
        when (panel) { "palettes" -> PaletteMeasurement(host, report); "color" -> ColorMeasurement(host, report) }
    }
}

@Composable private fun PanelGroupTabs(host: CanvasHost, dock: DockInteraction, groupId: Int,
    panelIds: JSONArray, presentations: JSONArray, panels: Map<String,JSONObject>, active: String, expanded: Boolean) {
    val vector=LocalVectorPanel.current
    val colors=LocalPalette.current
    val visible=LocalWorkspaceVisible.current
    val groupItem=obj("kind" to "group","group" to groupId)
    PanelHeaderFeedback {
                Row(Modifier.fillMaxWidth().height(36.dp).testTag("group-header-${groupId}").dragSource(dock, groupItem, cursor = AndroidPointerIcon.TYPE_ARROW)
                    .combinedClickable(onClick = { if (expanded) host.customize(obj("type" to "close_expanded")) },
                        onLongClick = { dock.holdContext(groupItem) }), verticalAlignment = Alignment.CenterVertically) {
                    val cutout = remember { TabStrip() }
                    Row(Modifier.weight(1f).onGloballyPositioned { if(!visible) return@onGloballyPositioned;dock.tabClips[groupId] = it.boundsInRoot().translate(-dock.origin) }
                        .tabStrip(cutout, colors.strip, colors.panelFill).horizontalScroll(rememberScrollState()).clickable(enabled = expanded) { host.customize(obj("type" to "close_expanded")) }) {
                        panelIds.values().forEachIndexed { index, id ->
                            val p = panels[id.toString()] ?: return@forEachIndexed
                            key(id) {
                                val tab = Modifier.testTag("tab-$id").dragSource(dock, obj("kind" to "panel", "panel" to id), cursor = AndroidPointerIcon.TYPE_ARROW)
                                    .onGloballyPositioned { coords ->
                                        if(!visible) return@onGloballyPositioned
                                        val r = coords.boundsInRoot(); val pos = (r.topLeft - dock.origin) / dock.density
                                        // Contact handling needs the panel ID as well as the drop-target geometry.
                                        dock.tabs["${groupId}:$index"] = obj("group" to groupId, "index" to index, "panel" to id,
                                            "bounds" to obj("x" to pos.x, "y" to pos.y, "width" to r.width / dock.density, "height" to r.height / dock.density))
                                        val natural = (coords.positionInRoot() - dock.origin) / dock.density
                                        dock.tabSlots["${groupId}:$index"] = obj("group" to groupId, "index" to index, "panel" to id,
                                            "bounds" to obj("x" to natural.x, "y" to natural.y, "width" to coords.size.width / dock.density, "height" to coords.size.height / dock.density))
                                    }
                                WorkspaceTab(host, dock, p, groupId, index, id == active, cutout, tab, presentation = presentations.getJSONObject(index))
                            }
                        }
                    }
                    Box(Modifier.width(20.dp).height(36.dp).then(if (vector) Modifier.drawBehind { drawRect(colors.strip,blendMode=androidx.compose.ui.graphics.BlendMode.Src) } else Modifier.background(colors.strip)).testTag("group-grip-${groupId}")
                        .dragSource(dock, groupItem)
                        .combinedClickable(onClick = { if (expanded) host.customize(obj("type" to "close_expanded")) },
                            onLongClick = { dock.holdContext(obj("kind" to "group", "group" to groupId)) }), contentAlignment = Alignment.Center) { PanelGrip(host.catalog.getJSONObject("document_delivery_copy").getString("move_group")) }
                }
            }
 }
