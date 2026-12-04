package art.capycanvas

import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown

import android.graphics.BitmapFactory
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.border
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Constraints
import kotlin.math.roundToInt
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import org.json.JSONArray
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlin.coroutines.resume

private const val OwnBrushFirst = 1 shl 24

/** The selected tool determines groups, subtools and settings in Rust. */
@OptIn(ExperimentalLayoutApi::class)
@Composable internal fun ToolSetControls(host: CanvasHost, state: JSONObject, panel: String = "brushes", projection: JSONObject? = null) {
    val view = projection ?: state.getJSONObject("tool_panels").optJSONObject(panel) ?: state.getJSONObject("tool_set")
    val shared = view.has("groups_are_rows")
    val rows = if (shared) view.getBoolean("groups_are_rows") else panel == "brush_sets" || panel == "sculpt_sets"
    val compact = state.array("tool_extra").objects().any { it.optJSONObject("Choice")?.optString("id") == "tonal-tones" }
    val groups = view.array("groups").objects()
    Column(verticalArrangement = Arrangement.spacedBy(if (shared) view.number("gap").dp else 6.dp)) {
        if (shared && groups.isNotEmpty()) {
            val density = LocalDensity.current.density
            Layout({
                groups.forEach { item -> ToolChoice(host,item,if (rows) "set" else "group",
                    Modifier.testTag(if (rows) "$panel-${item.getString("label")}" else "tool-group-${item.getString("label")}"),
                    height = view.number("group_height")) }
            }) { measurables, constraints ->
                val natural = JSONArray(measurables.map { it.maxIntrinsicWidth(Int.MAX_VALUE)/density })
                val columns = (org.json.JSONTokener(Native.toolbarUi(obj("type" to "tool_set_columns","width" to constraints.maxWidth/density,
                    "natural" to natural,"rows" to rows).toString(),host.languageTag)).nextValue() as JSONArray).values().map { (it as Number).toFloat() }
                if (columns.isEmpty()) return@Layout layout(constraints.maxWidth,0) {}
                val gap = (view.number("spacing")*density).roundToInt()
                val children = measurables.mapIndexed { index, child -> child.measure(Constraints.fixedWidth((columns[index%columns.size]*density).roundToInt())) }
                val heights = children.chunked(columns.size).map { row -> row.maxOf { it.height } }
                layout(constraints.maxWidth,heights.sum()+gap*(heights.size-1)) {
                    var y = 0
                    children.chunked(columns.size).forEachIndexed { row, items ->
                        var x = 0
                        items.forEach { child -> child.placeRelative(x,y);x+=child.width+gap }
                        y+=heights[row]+gap
                    }
                }
            }
        } else if (rows) Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            groups.forEach { item -> ToolChoice(host,item,"set",Modifier.fillMaxWidth().testTag("$panel-${item.getString("label")}"),compact) }
        } else FlowRow(horizontalArrangement = Arrangement.spacedBy(2.dp),verticalArrangement = Arrangement.spacedBy(2.dp)) {
            groups.forEach { item -> ToolChoice(host,item,"group",(if (groups.size == 1) Modifier.fillMaxWidth() else Modifier.width(108.dp))
                .testTag("tool-group-${item.getString("label")}"),compact) }
        }
        if (groups.isNotEmpty() && view.array("subtools").length() > 0 && (!shared || view.getBoolean("subtools_visible")))
            ToolbarDivider(Modifier.fillMaxWidth().height(1.dp).padding(horizontal = 4.dp).testTag("tool-set-divider"),horizontal = true,length = null)
        if (!shared || view.getBoolean("subtools_visible")) {
            val editAction = view.objectOrNull("edit")
            Column(verticalArrangement = Arrangement.spacedBy(if (shared) view.number("spacing").dp else 2.dp)) {
                view.array("subtools").objects().forEach { item -> ToolChoice(host,item,"subtool",Modifier.fillMaxWidth().testTag("subtool-${item.getString("label")}"),compact,
                    height = if (shared) view.number("plain_height") else null,previewGap = if (shared) view.number("gap") else null,editAction = editAction) }
            }
        }
    }
}

@Composable internal fun BrushPreview(host: CanvasHost, id: Int, modifier: Modifier) {
    if (id >= OwnBrushFirst) OwnBrushPreview(host, id, modifier)
    else BundledPreview(host, "$id-${if (LocalPalette.current.dark) "dark" else "light"}.webp", "brush-preview-$id", ContentScale.FillBounds, modifier)
}

@Composable private fun OwnBrushPreview(host: CanvasHost, id: Int, modifier: Modifier) {
    val dark = LocalPalette.current.dark
    val tint = if (dark) Color(0xFFF6F5F4) else Color(0xFF241F31)
    val revision = host.snapshot?.objectOrNull("state")?.optLong("revision") ?: -1L
    var cached by remember(host, id) { mutableStateOf(host.brushSwatches.get(id)) }
    LaunchedEffect(host, id, revision) {
        while (isActive) {
            val reply = suspendCancellableCoroutine<Array<Any>?> { continuation ->
                host.brushSwatch(id, cached?.first ?: 0L) { if (continuation.isActive) continuation.resume(it) }
            }
            if (reply != null) {
                val meta = JSONObject(reply[0] as String)
                val alpha = reply[1] as ByteArray
                val reqId = meta.optLong("request_id")
                if (alpha.isNotEmpty() && reqId != cached?.first) {
                    val bmp = withContext(Dispatchers.Default) {
                        alphaBitmap(meta.getInt("width"), meta.getInt("height"), alpha)
                    }
                    val next = reqId to bmp
                    host.brushSwatches.put(id, next)
                    cached = next
                }
                if (!meta.optBoolean("pending")) break
            }
            withFrameNanos {}
        }
    }
    Box(modifier) {
        cached?.second?.let { bmp ->
            Image(bmp, null, Modifier.fillMaxSize().testTag("brush-preview-$id"), contentScale = ContentScale.FillBounds, colorFilter = ColorFilter.tint(tint))
        }
    }
}

@Composable internal fun BundledPreview(host: CanvasHost, name: String, tag: String, scale: ContentScale, modifier: Modifier) {
    val context = LocalContext.current
    var image by remember(host, name) { mutableStateOf(host.bundledPreviews.get(name)) }
    LaunchedEffect(host, name) {
        if (image == null) image = withContext(Dispatchers.IO) {
            host.bundledPreviews.get(name) ?: context.assets.open(name).use { BitmapFactory.decodeStream(it).asImageBitmap() }
                .also { host.bundledPreviews.put(name, it) }
        }
    }
    Box(modifier) { image?.let { Image(it, null, Modifier.fillMaxSize().testTag(tag), contentScale = scale) } }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable private fun ToolChoice(host: CanvasHost, item: JSONObject, kind: String, modifier: Modifier, compact: Boolean = false, height: Float? = null, previewGap: Float? = null, editAction: JSONObject? = null) {
    val colors = LocalPalette.current
    val scope = rememberCoroutineScope()
    val label = item.getString("label")
    val action = item.getJSONObject("action")
    val enabled = item.optBoolean("enabled", true)
    val selected = item.optBoolean("selected")
    val changed = item.optBoolean("changed")
    val reason = item.nullableString("disabled_reason")
    val preview = item.opt("preview").takeIf { it is Number } as? Number
    val isBrush = action.optString("type") == "select_brush"
    val brushId = if (isBrush) action.getInt("id") else -1
    var reveal by remember { mutableIntStateOf(0) }
    var brushMenu by remember(brushId) { mutableStateOf<JSONObject?>(null) }
    val bringIntoView = remember { BringIntoViewRequester() }
    LaunchedEffect(selected, brushId) {
        if (selected && brushId >= OwnBrushFirst) bringIntoView.bringIntoView()
    }
    fun activate() {
        if (!enabled) { reveal++; return }
        host.dispatch(item.objectOrNull("tap_action") ?: action)
    }
    fun openBrushMenu() {
        if (!isBrush || editAction == null) return
        scope.launch { brushMenu = host.brushMenu(brushId) }
    }
    val row = @Composable {
        Box {
            Column(Modifier.fillMaxWidth().bringIntoViewRequester(bringIntoView).clip(ControlShape).alpha(if (enabled) 1f else .4f)
                .background(if (selected) colors.active else Color.Transparent)
                .combinedClickable(
                    enabled = enabled || reason != null,
                    onClick = ::activate,
                    onLongClick = if (isBrush && editAction != null) ::openBrushMenu else null,
                )
                .then(if (isBrush && editAction != null) Modifier.pointerInput(brushId) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        if (currentEvent.buttons.isSecondaryPressed) {
                            down.consume()
                            openBrushMenu()
                        }
                    }
                } else Modifier)
                .semantics { if (!enabled) disabled() }
                .alpha(if (enabled && reason != null) .4f else 1f).then(if (previewGap != null && preview != null) Modifier else Modifier.padding(horizontal = 6.dp, vertical = 3.dp))) {
                if (previewGap != null && preview != null) {
                    val density = LocalDensity.current.density
                    Layout({
                        BrushPreview(host,preview.toInt(),Modifier)
                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp),verticalAlignment = Alignment.CenterVertically) {
                            SharedIcon(item.getString("icon"),null,Modifier.testTag("tool-$kind-icon-$label"))
                            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(5.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                                BrushSettingsDot(changed, testTag = "tool-set-changed-$brushId")
                                Text(label, textAlign = TextAlign.End, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                    },Modifier.fillMaxWidth()) { measurables,constraints ->
                        val inset = (previewGap*density).roundToInt()
                        val width = (constraints.maxWidth-2*inset).coerceAtLeast(0)
                        val caption = measurables[1].maxIntrinsicHeight(width)/density
                        val geometry = toolbarUi(host.languageTag,obj("type" to "tool_preview","width" to width/density,"caption" to caption)) as JSONObject
                        val bounds = geometry.array("bounds").objects()
                        val children = measurables.mapIndexed { index,child -> child.measure(Constraints.fixed(width,(bounds[index].number("height")*density).roundToInt())) }
                        layout(constraints.maxWidth,(geometry.array("heights").getDouble(1)*density).roundToInt()) {
                            children.forEachIndexed { index,child -> child.place(inset,(bounds[index].number("y")*density).roundToInt()) }
                        }
                    }
                } else if (preview != null) {
                    BrushPreview(host, preview.toInt(), Modifier.fillMaxWidth().height(40.dp))
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                        SharedIcon(item.getString("icon"), null, Modifier.testTag("tool-$kind-icon-$label"))
                        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(5.dp, Alignment.End), verticalAlignment = Alignment.CenterVertically) {
                            BrushSettingsDot(changed, testTag = "tool-set-changed-$brushId")
                            Text(label, textAlign = TextAlign.End, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                } else Row(Modifier.heightIn(min = height?.let { (it-6f).coerceAtLeast(0f).dp } ?: if (compact) 30.dp else 42.dp), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    SharedIcon(item.getString("icon"), null, Modifier.testTag("tool-$kind-icon-$label"))
                    Text(label, fontWeight = FontWeight.Bold, maxLines = if (kind == "set") 1 else 2, overflow = TextOverflow.Ellipsis)
                }
            }
            brushMenu?.let { menu ->
                WorkspaceMenu(host, menu, showTitle = false, dismiss = { brushMenu = null })
            }
        }
    }
    if (reason == null) ActionTip(host, label, action, modifier.bubbleChoice(action), row)
    else HoverTip(reason, modifier.bubbleChoice(action), reveal = reveal, content = row)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable internal fun ToolSettingsControls(host: CanvasHost, state: JSONObject) {
    if (state.array("tool_extra").objects().any { it.optJSONObject("Choice")?.optString("id") == "tonal-tones" }) {
        key(state.optLong("toolbar_context_generation"), state.getJSONObject("document_file").optLong("epoch"), state.getJSONObject("layer_tools").optJSONObject("editing_layer")?.toString()) {
            TonalSettingsControls(host, state)
        }
        return
    }
    if (state.getJSONObject("layer_tools").optString("tool") in listOf("pick_visible", "pick_layer")) {
        val picker=state.getJSONObject("color_picker")
        val copy=remember(host.catalog) { host.catalog.getJSONObject("native_copy").getJSONObject("sampler") }
        val sizeLabels=remember(copy) { copy.array("sizes").values().associate { value -> (value as JSONArray).getInt(0) to value.getString(1) } }
        Column(verticalArrangement=Arrangement.spacedBy(panelMetrics().spacing)) {
            val labelWidth=panelLabelWidth(listOf(copy.getString("source"),copy.getString("sample_size")))
            Row(Modifier.fillMaxWidth().testTag("picker-setting-source"),horizontalArrangement=Arrangement.spacedBy(panelMetrics().spacing),verticalAlignment=Alignment.CenterVertically) {
                Text(copy.getString("source"),Modifier.width(labelWidth),maxLines=1)
                PropertyChoice(copy.getString("source"),if(picker.optBoolean("can_sample_layer"))listOf(copy.getString("visible_color"),copy.getString("selected_layer")) else listOf(copy.getString("visible_color")),if(picker.getBoolean("layer"))1 else 0,onOpenChanged={host.pickerPopupOpen=it}) {
                    host.dispatch(obj("type" to "color_picker","action" to obj("kind" to "source","layer" to (it==1))))
                }
            }
            val sizes=picker.array("sample_sizes").values().map{(it as Number).toInt()}
            Row(Modifier.fillMaxWidth().testTag("picker-setting-size"),horizontalArrangement=Arrangement.spacedBy(panelMetrics().spacing),verticalAlignment=Alignment.CenterVertically) {
                Text(copy.getString("sample_size"),Modifier.width(labelWidth),maxLines=1)
                PropertyChoice(copy.getString("sample_size"),sizes.map{sizeLabels.getValue(it)},sizes.indexOf(picker.getInt("sample_width")),onOpenChanged={host.pickerPopupOpen=it}) {
                    host.dispatch(obj("type" to "set_color_sample_size","width" to sizes[it]))
                }
            }
        }
        return
    }
    val metrics = panelMetrics()
    val controlCopy = remember(host.catalog) { host.catalog.getJSONObject("native_copy").getJSONObject("tool_controls") }
    val actions = state.array("tool_actions").objects()
    val commands = state.array("commands").let { list -> remember(list) { list.objects().associateBy { it.getString("id") } } }
    Column(verticalArrangement = Arrangement.spacedBy(metrics.group)) {
        if (actions.any { it.optBoolean("segmented") }) Column(verticalArrangement=Arrangement.spacedBy(metrics.spacing)) {
        actions.filter {it.optBoolean("segmented")}.groupBy {it.getString("group")}.forEach { (group, grouped) -> Row(Modifier.fillMaxWidth().clip(ControlShape).border(1.dp, LocalPalette.current.divider, ControlShape).selectableGroup().testTag(if(group=="selection-mode") "selection-mode-row" else "tool-action-group-$group")) {
            grouped.forEach { action ->
                val id = action.getString("command")
                val command = commands.getValue(id)
                val selected = command.getBoolean("selected")
                HoverTip(command.getString("tooltip"), Modifier.weight(1f)) {
                    Box(Modifier.fillMaxWidth().height(metrics.height).testTag("tool-action-$id")
                        .background(if (selected) LocalPalette.current.active else Color.Transparent)
                        .selectable(selected = selected, enabled = command.getBoolean("enabled"), role = Role.RadioButton) { host.invoke(id) },
                        contentAlignment = Alignment.Center) {
                        SharedIcon(command.getString("icon"), command.getString("label"), Modifier.size(metrics.icon))
                    }
                }
            }
        }
        }
        if (actions.any { it.optString("group")=="selection-mode" }) SelectionMenuButton(host, controlCopy.getString("selection_menu"), "selection", panel = true)
        }
        Column(verticalArrangement=Arrangement.spacedBy(metrics.spacing)) {
        val choices = state.array("tool_extra").objects().mapNotNull { it.optJSONObject("Choice") }
        val beside = choices.filter { it.has("beside") }.associateBy { it.getString("beside") }
        val before = choices.filter { it.has("before") }.associateBy { it.getString("before") }
        val choiceLabelWidth = panelLabelWidth(choices.filter { !it.getBoolean("segmented") }.map { it.getString("label") })
        choices.filterNot { it.has("beside") || it.has("before") }.forEach { choice ->
            if (choice.getBoolean("segmented") || choice.optBoolean("labeled")) {
                ToolbarChoice(choice, false, false, false, 20, host::dispatch, prefix = "tool", height = metrics.height.value)
            } else Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(metrics.spacing)) {
                Text(choice.getString("label"), Modifier.width(choiceLabelWidth), maxLines = 1, overflow = TextOverflow.Ellipsis)
                Box(Modifier.weight(1f)) { ToolbarChoice(choice, false, false, false, 20, host::dispatch, prefix = "tool", height = metrics.height.value) }
            }
        }
        state.array("tool_extra").objects().mapNotNull {it.optJSONObject("Gradient")}.forEach {GradientControl(host,it)}
        state.array("tool_extra").objects().mapNotNull {it.optJSONObject("Checklist")}.forEach {ToolChecklist(it, host::dispatch, "tool")}
        val generation = state.optLong("toolbar_context_generation")
        val fieldControl: @Composable (JSONObject, Boolean) -> Unit = { field, compact ->
            val id = field.getString("id")
            val phase: ((String) -> Unit)? = if (!field.optBoolean("preview")) null else {
                { phase ->
                if (host.snapshot?.getJSONObject("state")?.optLong("toolbar_context_generation") == generation)
                    host.dispatch(obj("type" to "tool_setting_contact", "id" to id, "phase" to phase))
                }
            }
            Box(Modifier.testTag("tool-setting-$id")) {
                if (compact) Row(Modifier.fillMaxWidth().height(metrics.height), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(metrics.spacing)) {
                    Text(field.getString("label"), Modifier.weight(1f), maxLines = 1)
                    NumericSetting(field.getString("label"), field.number("value"), field.getJSONObject("numeric"), id = id, inline = true, showSlider = false, onEditPhase = phase) {
                        host.dispatch(obj("type" to "set_tool_setting", "id" to id, "value" to it))
                    }
                } else NumericSetting(field.getString("label"), field.number("value"), field.getJSONObject("numeric"), id = id,
                    description = field.optString("description"),
                    band = field.optJSONArray("pen_range")?.takeIf { it.length() == 2 }?.let { it.getDouble(0) to it.getDouble(1) },
                    captionSuffix = if ((field.optJSONArray("dynamics")?.length() ?: 0) > 0) {
                        { BrushPenButton(host, field, room = 2, testTagPrefix = "tool-setting-inputs") }
                    } else null,
                    onEditPhase = phase,
                    onReset = { if (host.snapshot?.getJSONObject("state")?.optLong("toolbar_context_generation") == generation) host.dispatch(obj("type" to "reset_tool_setting", "id" to id)) }) {
                    if (host.snapshot?.getJSONObject("state")?.optLong("toolbar_context_generation") == generation) host.dispatch(obj("type" to "set_tool_setting", "id" to id, "value" to it))
                }
            }
        }
        val keySettings = state.optJSONArray("key_settings")?.values()?.map { it.toString() }?.toSet()
        val shownSettings = state.array("tool_settings").objects().let { all ->
            if (keySettings != null) all.filter { it.getString("id") in keySettings } else all
        }
        shownSettings.fold(mutableListOf<MutableList<JSONObject>>()) { groups, field ->
            if (groups.lastOrNull()?.last()?.getString("group_id") == field.getString("group_id")) groups.last().add(field)
            else groups.add(mutableListOf(field))
            groups
        }.forEachIndexed { index, fields ->
            val choice = beside[fields.first().getString("id")]
            val opening = before[fields.first().getString("id")]
            val title = choice?.getString("label") ?: fields.first().getString("group")
            val heading: @Composable (String) -> Unit = { Text(it, Modifier.padding(top=if(index>0)2.dp else 0.dp), fontWeight = FontWeight.Bold, color = LocalPalette.current.secondary) }
            opening?.optString("heading")?.takeIf { it.isNotEmpty() }?.let { heading(it); ToolbarChoice(opening, false, false, false, 20, host::dispatch, prefix = "tool", height = metrics.height.value) }
            if (title.isNotEmpty()) heading(title)
            if (opening != null && !opening.has("heading")) ToolbarChoice(opening, false, false, false, 20, host::dispatch, prefix = "tool", height = metrics.height.value)
            if (choice == null) fields.forEach { fieldControl(it, false) }
            else {
                val grid = choice.optInt("columns") > 0
                FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(metrics.compound),
                    verticalArrangement = Arrangement.spacedBy(metrics.spacing), itemVerticalAlignment = Alignment.CenterVertically,
                    maxItemsInEachRow = if (grid) 2 else 1) {
                    ToolbarChoice(choice, false, false, false, 20, host::dispatch, prefix = "tool", height = metrics.height.value)
                    Column(if (grid) Modifier.weight(1f) else Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(metrics.compound)) {
                        fields.forEach { fieldControl(it, grid) }
                    }
                }
            }
        }
        ToolActionRows(host,state,actions.filterNot {it.optBoolean("segmented")},commands)
        }
    }
}

@Composable private fun ToolActionRows(host:CanvasHost,state:JSONObject,actions:List<JSONObject>,commands:Map<String,JSONObject>) {
    val metrics=panelMetrics()
    val groups=host.catalog.array("tool_action_groups").objects().associateBy {it.getString("id")}
    val labelWidth=panelLabelWidth(actions.mapNotNull {it.optString("group").takeIf(String::isNotEmpty)}.distinct().map {groups.getValue(it).getString("label")})
    val completed=mutableSetOf<String>()
    actions.forEach {action ->
        val group=action.optString("group")
        val row=action.optString("row")
        if(group.isNotEmpty()) {
            if(completed.add(group)) {
                val choices=actions.filter {it.optString("group")==group}.map {commands.getValue(it.getString("command"))}
                val label=groups.getValue(group).getString("label")
                Row(Modifier.fillMaxWidth(),verticalAlignment=Alignment.CenterVertically,horizontalArrangement=Arrangement.spacedBy(metrics.spacing)) {
                    Text(label,Modifier.width(labelWidth),maxLines=1,overflow=TextOverflow.Ellipsis)
                    Box(Modifier.weight(1f)) {PropertyChoice(label,choices.map {it.getString("label")},choices.indexOfFirst {it.getBoolean("selected")},choices.any {it.getBoolean("enabled")},
                        modifier=Modifier.testTag("tool-action-group-$group"),optionEnabled={choices[it].getBoolean("enabled")},optionTag={"tool-action-${choices[it].getString("id")}"}) {host.invoke(choices[it].getString("id"))}}
                }
            }
        } else if(row.isNotEmpty()) {
            if(completed.add(row)) Row(Modifier.fillMaxWidth().testTag("tool-action-row-$row"),horizontalArrangement=Arrangement.spacedBy(metrics.spacing)) {
                actions.filter {it.optString("row")==row}.forEach {spec ->
                    val cmd = commands.getValue(spec.getString("command"))
                    if (row == "brush" && !cmd.getBoolean("enabled")) return@forEach
                    ToolActionButton(host,state,spec,cmd,if(spec.optBoolean("icon_only") || row == "brush")Modifier else Modifier.weight(1f))
                }
            }
        } else ToolActionButton(host,state,action,commands.getValue(action.getString("command")),Modifier.fillMaxWidth())
    }
}

@Composable private fun ToolActionButton(host:CanvasHost,state:JSONObject,action:JSONObject,command:JSONObject,modifier:Modifier) {
    val metrics=panelMetrics()
    val brushCopy=remember(host.catalog) { host.catalog.getJSONObject("native_copy").getJSONObject("brush_settings") }
    val id=command.getString("id")
    val enabled=command.getBoolean("enabled")
    val selected=command.getBoolean("selected")
    val label=command.getString("label")
    val iconOnly=action.optBoolean("icon_only")
    val shortLabel=if(id=="reset_brush") brushCopy.getString("reset") else null
    val caption=shortLabel ?: state.objectOrNull("canvas_bar")?.array("completion")?.objects()?.firstOrNull {it.objectOrNull("option")?.objectOrNull("Action")?.getJSONObject("state")?.getString("id")==id}?.getString("label")?:label
    HoverTip(command.getString("tooltip"),modifier) {
        if(action.optBoolean("checkable")) Row(Modifier.fillMaxWidth().heightIn(min=metrics.height).testTag("tool-action-$id")
            .toggleable(selected,enabled=enabled,role=Role.Checkbox){host.invoke(id)},verticalAlignment=Alignment.CenterVertically,horizontalArrangement=Arrangement.spacedBy(metrics.spacing)) {
            EditorCheck(selected,label,Modifier.clearAndSetSemantics{},enabled){host.invoke(id)}
            Text(label,maxLines=1,overflow=TextOverflow.Ellipsis)
        } else Row((if(iconOnly)Modifier.size(metrics.height)else if(action.optString("row")=="brush")Modifier.heightIn(min=metrics.height)else Modifier.fillMaxWidth().heightIn(min=metrics.height)).clip(ControlShape)
            .background(if(selected)LocalPalette.current.active else LocalPalette.current.button).alpha(if(enabled)1f else .4f)
            .clickable(enabled=enabled){host.invoke(id)}.padding(horizontal=if(iconOnly)0.dp else metrics.padding).testTag("tool-action-$id"),
            verticalAlignment=Alignment.CenterVertically,horizontalArrangement=if(iconOnly)Arrangement.Center else Arrangement.spacedBy(metrics.spacing)) {
            if(!command.isNull("icon")) SharedIcon(command.getString("icon"),if(iconOnly)label else null,Modifier.size(metrics.icon))
            if(id=="edit_brush") BrushSettingsDot(state.optBoolean("brush_changed"), testTag = "tool-action-edit-changed")
            if(!iconOnly)Text(caption,maxLines=1,overflow=TextOverflow.Ellipsis)
        }
    }
}

@Composable private fun TonalSettingsControls(host: CanvasHost, state: JSONObject) {
    val copy = remember(host.catalog) { host.catalog.getJSONObject("native_copy").getJSONObject("tool_controls") }
    val commands = state.array("commands").let { list -> remember(list) { list.objects().associateBy { it.getString("id") } } }
    val actions = state.array("tool_actions").objects()
    val modes = obj("id" to "selection-mode", "label" to copy.getString("selection_mode"), "segmented" to true, "items" to JSONArray(actions.map { action ->
        val command = commands.getValue(action.getString("command"))
        obj("icon" to command.getString("icon"), "label" to command.getString("label"), "selected" to command.getBoolean("selected"),
            "action" to obj("type" to "invoke", "command" to action.getString("command")))
    }))
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(panelMetrics().spacing)) {
        ToolbarChoice(modes, false, false, false, 20, host::dispatch, prefix="tool", height=panelMetrics().height.value)
        state.array("tool_extra").objects().forEach { option ->
            ToolbarChoice(option.getJSONObject("Choice"), false, false, false, 20, host::dispatch, prefix="tool", height=panelMetrics().height.value)
        }
        val fields = state.array("tool_settings").objects()
        if (fields.any { it.getString("id") == "tonal_lower" }) {
            val bounds = listOf("tonal_lower", "tonal_upper").map { id -> fields.first { it.getString("id") == id } }
            RangeControl(bounds, copy.getString("range_hint"), Modifier.fillMaxWidth()) { index, value ->
                host.dispatch(obj("type" to "set_tool_setting", "id" to bounds[index].getString("id"), "value" to value))
            }
        }
        fields.filter { it.getString("id") !in listOf("tonal_lower", "tonal_upper") }.forEach { field ->
            val id = field.getString("id")
            Row(Modifier.fillMaxWidth().height(panelMetrics().height).testTag("tool-setting-$id"), verticalAlignment=Alignment.CenterVertically, horizontalArrangement=Arrangement.spacedBy(panelMetrics().spacing)) {
                Text(field.getString("label"), Modifier.width(62.dp), maxLines=1)
                NumericSetting(field.getString("label"), field.number("value"), field.getJSONObject("numeric"), Modifier.weight(1f), id=id, inline=true) {
                    host.dispatch(obj("type" to "set_tool_setting", "id" to id, "value" to it))
                }
            }
        }
    }
}

internal class PickerActivation(val modifier: Modifier, val click: () -> Unit)

@Composable internal fun pickerClick(host: CanvasHost, control: JSONObject?, anchor: JSONObject, activate: () -> Unit): PickerActivation {
    val current by rememberUpdatedState(activate)
    val picker=control?.optString("kind")=="color_picker" || control?.optString("kind")=="command" && control.optString("command")=="eyedropper"
    val configuration=androidx.compose.ui.platform.LocalViewConfiguration.current
    data class Press(val device: androidx.compose.ui.input.pointer.PointerType, val time: Long)
    var pending by remember(anchor.toString(), picker) { mutableStateOf<Press?>(null) }
    var previous by remember(anchor.toString(), picker) { mutableStateOf<Press?>(null) }
    val modifier=if(!picker) Modifier else Modifier.onPreviewKeyEvent { pending=null; previous=null; false }.pointerInput(anchor.toString()) {
        awaitEachGesture {
            val down=awaitFirstDown(requireUnconsumed=false,pass=PointerEventPass.Initial)
            pending=Press(down.type,down.uptimeMillis)
            try {
                do { val event=awaitPointerEvent(PointerEventPass.Final) } while(event.changes.any { it.pressed })
            } finally { pending=null }
        }
    }
    return PickerActivation(modifier) {
        val press=pending; pending=null
        val last=previous; previous=null
        if(picker && press!=null && last!=null && press.device==last.device &&
            press.time-last.time in 0..configuration.doubleTapTimeoutMillis) {
            host.dispatch(obj("type" to "color_picker","action" to obj("kind" to "settings","anchor" to anchor)))
        } else { if(picker)previous=press; current() }
    }
}
