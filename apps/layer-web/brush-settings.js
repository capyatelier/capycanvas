import { createContextPopover } from "./context-popover.js";
import { createCurveEditor } from "./curve-editor.js";
import { colorButton } from "./color-controls.js";
import { addScrollbar } from "./scrollbars.js";
import { liveCopy } from "./localization.js";
import { checklistField, choiceField } from "./toolbar-components.js";

const PEN_ICONS = {
  pressure: "pen-pressure",
  tilt: "pen-tilt",
  twist: "pen-twist",
  speed: "pen-speed",
  direction: "pen-direction",
  random: "pen-random",
  fade: "pen-fade",
  stroke_random: "pen-random",
};

const stripIconName = name => name.replace(/^layer-/, "").replace(/-symbolic$/, "");
const padInk = rgba => `rgb(${Math.round(rgba[0] * 255)}, ${Math.round(rgba[1] * 255)}, ${Math.round(rgba[2] * 255)})`;
const themeInk = dark => dark ? "rgb(246, 245, 244)" : "rgb(36, 31, 49)";

function placePopover(popover, anchor) {
  const r = anchor.getBoundingClientRect();
  const root = popover.root;
  root.style.left = "0px";
  root.style.top = "0px";
  const b = root.getBoundingClientRect();
  const x = Math.max(8, Math.min(window.innerWidth - b.width - 8, r.left + r.width / 2 - b.width / 2));
  const below = r.bottom + 12;
  const y = below + b.height <= window.innerHeight - 8 ? below : Math.max(8, r.top - b.height - 4);
  root.style.left = `${Math.round(x)}px`;
  root.style.top = `${Math.round(y)}px`;
}

export function createPenButton({ app, element, button, icon, numberField, setting, room, dispatch }) {
  const copy = () => liveCopy(app, "catalog").native_copy.brush_settings;
  const glyphs = element("span", "brush-setting-pen-glyphs");
  let current = setting;
  let shownKey = null;
  let amounts = [];
  const popover = createContextPopover({ element, classes: "brush-setting-dynamics-popover", popover: "auto" });
  popover.root.dataset.arrow = "false";
  const menu = element("div", "brush-setting-dynamics");
  const heading = element("strong", "brush-dynamics-heading", () => copy().pen_dynamics);
  const subtitle = element("span", "brush-dynamics-subtitle", setting.label);
  const rowsHost = element("div", "brush-dynamics-rows");
  menu.append(heading, subtitle, rowsHost);
  popover.body.append(menu);
  document.body.append(popover.root);
  popover.root.addEventListener("pointerdown", e => e.stopPropagation());
  popover.root.addEventListener("toggle", e => {
    if (e.newState === "open") {
      placePopover(popover, trigger);
    }
  });

  function buildDynamics(next) {
    amounts.forEach(([, n]) => n.dispose());
    amounts = [];
    rowsHost.replaceChildren();
    for (const dynamic of next.dynamics ?? []) {
      const row = element("div", "brush-dynamics-row");
      const label = element("span", "brush-dynamics-label", dynamic.setting.label);
      label.title = dynamic.setting.description || dynamic.setting.label;
      const control = numberField(
        dynamic.setting.numeric,
        dynamic.setting.label,
        value => dispatch({ type: "set_tool_setting", id: dynamic.setting.id, value }),
        true,
      );
      control.dataset.brushDynamic = dynamic.setting.id;
      control.setHint(dynamic.setting.description ?? "");
      control.onReset = () => dispatch({ type: "set_tool_setting", id: dynamic.setting.id, value: 0 });
      label.addEventListener("dblclick", e => {
        e.preventDefault();
        dispatch({ type: "set_tool_setting", id: dynamic.setting.id, value: 0 });
      });
      control.update(dynamic.setting.value);
      row.append(label, control);
      rowsHost.append(row);
      amounts.push([dynamic.setting.id, control]);
    }
  }

  function open() {
    if (!(current.dynamics?.length)) return;
    if (popover.root.matches(":popover-open")) {
      popover.root.hidePopover();
      return;
    }
    popover.root.showPopover();
    placePopover(popover, trigger);
  }

  const trigger = button("", open, "brush-setting-pen");
  trigger.append(glyphs);
  trigger.addEventListener("pointerdown", e => e.stopPropagation());

  function refresh(next) {
    current = next;
    const dynamics = next.dynamics ?? [];
    const inputs = next.inputs ?? [];
    const penTooltip = next.pen_tooltip ?? "";
    const hasDynamics = dynamics.length > 0;
    trigger.hidden = !hasDynamics;
    trigger.title = penTooltip || copy().pen_dynamics;
    trigger.setAttribute("aria-label", trigger.title);
    heading.textContent = copy().pen_dynamics;
    subtitle.textContent = next.label;
    const inputKey = JSON.stringify(inputs);
    if (inputKey !== shownKey) {
      shownKey = inputKey;
      glyphs.replaceChildren();
      if (inputs.length === 0) {
        const add = icon("pen");
        add.classList.add("brush-setting-pen-add");
        glyphs.append(add);
      } else {
        const shown = inputs.length > room ? room - 1 : inputs.length;
        for (const input of inputs.slice(0, shown)) {
          glyphs.append(icon(PEN_ICONS[input] || "pen"));
        }
        if (inputs.length > shown) {
          glyphs.append(element("span", "brush-setting-pen-more", `+${inputs.length - shown}`));
        }
      }
    }
    const ids = dynamics.map(d => d.setting.id).join(",");
    if (ids !== amounts.map(([id]) => id).join(",")) {
      buildDynamics(next);
    } else {
      for (const [id, control] of amounts) {
        const dynamic = dynamics.find(d => d.setting.id === id);
        if (dynamic) {
          control.setControl(dynamic.setting.numeric);
          control.update(dynamic.setting.value);
        }
      }
    }
  }

  refresh(setting);
  return {
    node: trigger,
    popover: popover.root,
    open,
    refresh,
    dispose() {
      if (popover.root.matches(":popover-open")) popover.root.hidePopover();
      popover.root.remove();
      amounts.forEach(([, n]) => n.dispose());
      amounts = [];
    },
  };
}

function renderAlphaCanvas(canvas, width, height, alpha, colorCss) {
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  const image = ctx.createImageData(width, height);
  const m = colorCss.match(/\d+/g)?.map(Number) ?? [92, 92, 97];
  for (let i = 0; i < alpha.length; i++) {
    const o = i * 4;
    image.data[o] = m[0];
    image.data[o + 1] = m[1];
    image.data[o + 2] = m[2];
    image.data[o + 3] = alpha[i];
  }
  ctx.putImageData(image, 0, 0);
}

function renderGrayCanvas(canvas, size, gray) {
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext("2d");
  if (!ctx) return;
  const image = ctx.createImageData(size, size);
  for (let i = 0; i < gray.length; i++) {
    const v = gray[i];
    const o = i * 4;
    image.data[o] = v;
    image.data[o + 1] = v;
    image.data[o + 2] = v;
    image.data[o + 3] = 255;
  }
  ctx.putImageData(image, 0, 0);
}

export function createBrushSettings({
  app,
  state,
  workspace,
  element,
  button,
  icon,
  dropdown,
  numberField,
  dispatch,
  openMenu,
  showContext,
  rasterWorker,
}) {
  const copy = () => liveCopy(app, "catalog").native_copy.brush_settings;
  const send = action => dispatch({ type: "brush_settings", action });
  const viewport = () => [workspace.clientWidth, workspace.clientHeight];
  const workspacePoint = e => {
    const r = workspace.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  };

  let panel = null;
  let scroll = null;
  let focused = false;
  let schemaKey = "";
  let sectionKey = "";
  let lastPadSize = "";
  let padRequest = undefined;
  let padBitmap = null;
  let padColor = [0.36, 0.36, 0.38, 1];
  let padFrame = 0;
  let padBusy = false;
  let padDirty = false;
  let padToken = 0;
  let padPreset = null;
  let measuredKey = "";
  let measureFrame = 0;
  let padObserver = null;
  let workspaceObserver = null;
  let drag = null;
  let namingActive = false;
  let namingPreset = null;

  let header, titles, eyebrowRow, eyebrow, changesText, nameButton, nameInput, nameError;
  let typeSlot, typeLabel, typeDropdown, typeDot;
  let emptyHeader, emptyLabel, emptyClose;
  let spacer, historyBox, undoBtn, redoBtn, rule, moreBtn, closeBtn;
  let padWrap, padCanvas, bodySep, narrowBar, chipRow, searchWrap, searchInput, searchClear;
  let main, rail, sectionList, page, scroller, form, emptyMatch, moreButton;

  let rows = [];
  let choices = [];
  let colors = [];
  let curves = [];
  let penAmounts = [];
  let penMenus = [];
  let sectionButtons = [];
  let tipDot = null;
  let textureDot = null;
  let typeChoiceMap = [];

  function setFocus(next) {
    if (focused === next) return;
    focused = next;
    if (state().brush_settings) send({ type: "focus", focused: next });
  }

  function makeDot(onReset) {
    const btn = button("", onReset, "brush-setting-changed");
    const dot = element("span", "brush-setting-dot");
    btn.append(dot);
    btn.hidden = true;
    return btn;
  }

  function updateDot(btn, changed, tooltip) {
    btn.hidden = !changed;
    btn.title = changed ? tooltip : "";
    btn.setAttribute("aria-label", changed ? tooltip : "");
  }

  function disposeForm() {
    rows.forEach(r => { r.control.dispose(); r.pen.dispose(); });
    rows = [];
    choices = [];
    colors.forEach(c => c.picker.dispose());
    colors = [];
    curves.forEach(c => c.editor.dispose());
    curves = [];
    penAmounts.forEach(a => a.control.dispose());
    penAmounts = [];
    penMenus = [];
    tipDot = null;
    textureDot = null;
  }

  function dispose() {
    if (padFrame) cancelAnimationFrame(padFrame);
    padFrame = 0;
    if (measureFrame) cancelAnimationFrame(measureFrame);
    measureFrame = 0;
    padObserver?.disconnect();
    padObserver = null;
    workspaceObserver?.disconnect();
    workspaceObserver = null;
    padBitmap?.close();
    padBitmap = null;
    padRequest = undefined;
    padBusy = false;
    padDirty = false;
    padToken++;
    padPreset = null;
    disposeForm();
    scroll?.disposeScrollbar();
    scroll = null;
    panel?.remove();
    panel = null;
    schemaKey = "";
    sectionKey = "";
    lastPadSize = "";
    measuredKey = "";
    drag = null;
    namingActive = false;
    namingPreset = null;
    focused = false;
  }

  function clearPad() {
    padToken++;
    padRequest = undefined;
    padBitmap?.close();
    padBitmap = null;
    if (padCanvas && padCanvas.width > 0 && padCanvas.height > 0) {
      padCanvas.getContext("2d")?.clearRect(0, 0, padCanvas.width, padCanvas.height);
    }
  }

  function paintPad() {
    if (!padCanvas || !padBitmap) return;
    const w = padBitmap.width;
    const h = padBitmap.height;
    if (padCanvas.width !== w || padCanvas.height !== h) {
      padCanvas.width = w;
      padCanvas.height = h;
    }
    const ctx = padCanvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, w, h);
    ctx.globalCompositeOperation = "source-over";
    ctx.drawImage(padBitmap, 0, 0, w, h);
    ctx.globalCompositeOperation = "source-in";
    ctx.fillStyle = padInk(padColor);
    ctx.fillRect(0, 0, w, h);
    ctx.globalCompositeOperation = "source-over";
  }

  async function pollPad() {
    padFrame = 0;
    const view = state().brush_settings;
    if (!panel || !view || !view.available) return;
    if (padBusy) { padDirty = true; return; }
    padBusy = true;
    padDirty = false;
    const opened = panel;
    const preset = view.preset;
    const token = padToken;
    try {
      const next = app.brush_pad_stamp(padRequest);
      if (next?.alpha?.length && next.request_id !== padRequest) {
        const bitmap = await rasterWorker({
          operation: "alpha-image",
          metadata: { width: next.width, height: next.height },
          buffers: [next.alpha],
        });
        const current = state().brush_settings;
        if (panel !== opened || !current || !current.available || current.preset !== preset || token !== padToken) {
          bitmap.close();
          return;
        }
        padBitmap?.close();
        padBitmap = bitmap;
        padRequest = next.request_id;
        paintPad();
      }
      if ((!next || next.pending) && panel === opened && token === padToken) {
        padFrame = requestAnimationFrame(pollPad);
      }
    } catch (error) {
      console.error(error);
    } finally {
      padBusy = false;
      if (padDirty && panel && state().brush_settings?.available && !padFrame) {
        padFrame = requestAnimationFrame(pollPad);
      }
    }
  }

  function queuePad() {
    if (!padFrame && panel && state().brush_settings?.available) {
      padFrame = requestAnimationFrame(pollPad);
    }
  }

  function syncPadSize() {
    if (!padCanvas || !state().brush_settings?.available) return;
    const r = padCanvas.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return;
    const scale = Math.min(devicePixelRatio || 1, 2);
    const key = `${Math.round(r.width)}x${Math.round(r.height)}@${scale}`;
    if (key !== lastPadSize) {
      lastPadSize = key;
      send({ type: "pad_size", size: [r.width, r.height], scale });
      queuePad();
    }
  }

  function measure() {
    measureFrame = 0;
    const view = state().brush_settings;
    if (!panel || !view) return;
    const v = viewport();
    if (v[0] <= 0 || v[1] <= 0) return;
    const r = panel.getBoundingClientRect();
    const extent = [r.width || view.bounds.width, r.height || view.bounds.height];
    const key = `${Math.round(extent[0])}x${Math.round(extent[1])}@${Math.round(v[0])}x${Math.round(v[1])}:${view.available}`;
    if (key !== measuredKey) {
      measuredKey = key;
      send({ type: "measure", extent, viewport: v });
    }
  }

  function queueMeasure() {
    if (!measureFrame && panel) measureFrame = requestAnimationFrame(measure);
  }

  function commitRename(cancel = false) {
    if (!namingActive) return;
    const id = namingPreset;
    if (cancel || id == null) {
      namingActive = false;
      namingPreset = null;
      nameError.hidden = true;
      send({ type: "cancel_rename" });
      return;
    }
    const text = nameInput.value;
    const err = app.check_brush_name(id, text);
    if (err) {
      nameError.textContent = err;
      nameError.hidden = false;
      return;
    }
    namingActive = false;
    namingPreset = null;
    nameError.hidden = true;
    send({ type: "rename", id, name: text });
  }

  function updateNameValidation() {
    if (!namingActive || namingPreset == null) { nameError.hidden = true; return; }
    const err = app.check_brush_name(namingPreset, nameInput.value);
    nameError.textContent = err || "";
    nameError.hidden = !err;
  }

  function rowContextMenu(rowId, penControl) {
    return () => {
      const view = state().brush_settings;
      if (!view) return null;
      const found = (rowId === "brush_type" ? view.brush_type : null)
        || (rowId === "tip" ? view.tip_well : null)
        || (rowId === "texture" ? view.texture_well : null)
        || view.sections.flatMap(g => g.rows).find(r => r.setting.id === rowId)
        || view.sections.flatMap(g => g.choices).find(c => (c.option.Choice ?? c.option.Checklist)?.id === rowId)
        || (view.tip_well?.order && (view.tip_well.order.option.Choice ?? view.tip_well.order.option.Checklist)?.id === rowId ? view.tip_well.order : null)
        || view.sections.flatMap(g => g.colors).find(c => c.id === rowId);
      if (!found?.menu?.length) return null;
      return {
        title: copy().title,
        sections: [
          found.menu.map(item => item.type === "action"
            ? { label: item.label, action: item.action, enabled: true }
            : { label: item.label, enabled: true, onSelect: () => penControl?.open() }),
        ],
      };
    };
  }

  function attachRowMenu(node, rowId, penControl) {
    node.menuTarget = { kind: "layer_row" };
    node.menuModel = rowContextMenu(rowId, penControl);
    node.addEventListener("contextmenu", e => {
      e.preventDefault();
      e.stopPropagation();
      showContext(node, [e.clientX, e.clientY]);
    });
  }

  function buildPanel() {
    panel = element("div", "dock-group floating-panel utility-panel brush-settings-panel");
    panel.id = "brush-settings-panel";
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-modal", "false");
    panel.dataset.brushSettings = "panel";

    header = element("div", "brush-settings-header");
    header.dataset.brushSettings = "header";

    titles = element("div", "brush-settings-titles");
    titles.dataset.brushSettings = "titles";
    eyebrowRow = element("div", "brush-settings-eyebrow-row");
    eyebrow = element("span", "brush-settings-eyebrow");
    changesText = element("span", "brush-settings-changes");
    changesText.dataset.brushSettings = "changes";
    eyebrowRow.append(eyebrow, changesText);

    nameButton = button("", () => {
      const view = state().brush_settings;
      if (view?.own) send({ type: "begin_rename" });
    }, "brush-settings-name");
    nameButton.dataset.brushSettings = "name";

    nameInput = element("input", "brush-settings-name-entry");
    nameInput.type = "text";
    nameInput.autocomplete = "off";
    nameInput.spellcheck = false;
    nameInput.hidden = true;
    nameInput.dataset.brushSettings = "name-entry";
    nameInput.addEventListener("input", updateNameValidation);
    nameInput.addEventListener("keydown", e => {
      if (e.key === "Enter") {
        e.preventDefault();
        e.stopPropagation();
        commitRename(false);
      } else if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        commitRename(true);
      }
    });
    nameInput.addEventListener("blur", () => {
      if (!namingActive || namingPreset == null) return;
      const err = app.check_brush_name(namingPreset, nameInput.value);
      commitRename(Boolean(err));
    });

    nameError = element("div", "brush-settings-name-error");
    nameError.dataset.brushSettings = "name-error";
    nameError.hidden = true;
    titles.append(eyebrowRow, nameButton, nameInput, nameError);

    typeSlot = element("div", "brush-settings-type-slot");
    typeSlot.dataset.brushSettings = "type-slot";
    typeLabel = element("span", "brush-settings-type-label");
    typeDropdown = dropdown("", value => {
      const choice = typeChoiceMap[Number(value)];
      if (choice) dispatch(choice.action);
    });
    typeDropdown.classList.add("brush-settings-type");
    typeDropdown.dataset.brushSettings = "type";
    typeDot = makeDot(() => send({ type: "reset_setting", id: "brush_type" }));
    typeSlot.append(typeLabel, typeDropdown, typeDot);

    spacer = element("div", "brush-settings-spacer");
    spacer.dataset.brushSettings = "spacer";

    historyBox = element("div", "brush-settings-history");
    undoBtn = button("", () => send({ type: "undo" }), "brush-settings-header-button");
    undoBtn.dataset.brushSettings = "undo";
    undoBtn.append(icon("undo"));
    redoBtn = button("", () => send({ type: "redo" }), "brush-settings-header-button");
    redoBtn.dataset.brushSettings = "redo";
    redoBtn.append(icon("redo"));
    historyBox.append(undoBtn, redoBtn);

    rule = element("span", "brush-settings-header-rule");

    moreBtn = button("", () => openMenu(moreBtn), "brush-settings-header-button");
    moreBtn.dataset.brushSettings = "more";
    moreBtn.append(icon("more"));
    moreBtn.menuModel = () => state().brush_settings?.menu ?? null;

    closeBtn = button("", () => send({ type: "close" }), "brush-settings-header-button");
    closeBtn.dataset.brushSettings = "close";
    closeBtn.append(icon("window-close"));

    header.append(titles, typeSlot, spacer, historyBox, rule, moreBtn, closeBtn);

    emptyHeader = element("div", "brush-settings-empty-header");
    emptyHeader.hidden = true;
    emptyLabel = element("span", "brush-settings-empty-message");
    emptyClose = button("", () => send({ type: "close" }), "brush-settings-header-button");
    emptyClose.dataset.brushSettings = "empty-close";
    emptyClose.append(icon("window-close"));
    emptyHeader.append(emptyLabel, emptyClose);

    padWrap = element("div", "brush-settings-pad-wrap");
    padCanvas = element("canvas", "brush-settings-pad");
    padCanvas.dataset.brushSettings = "pad";
    padWrap.append(padCanvas);

    bodySep = element("div", "brush-settings-body-sep");

    narrowBar = element("div", "brush-settings-narrow-bar");
    narrowBar.hidden = true;

    searchWrap = element("div", "brush-settings-search-wrap");
    searchWrap.append(icon("search"));
    searchInput = element("input", "brush-settings-search");
    searchInput.type = "search";
    searchInput.autocomplete = "off";
    searchInput.spellcheck = false;
    searchInput.dataset.brushSettings = "search";
    searchInput.addEventListener("input", () => send({ type: "search", query: searchInput.value }));
    searchInput.addEventListener("keydown", e => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        if (searchInput.value) {
          searchInput.value = "";
          send({ type: "search", query: "" });
        } else {
          send({ type: "close" });
        }
      }
    });
    searchClear = button("", () => {
      searchInput.value = "";
      send({ type: "search", query: "" });
      searchInput.focus();
    }, "brush-settings-search-clear");
    searchClear.append(icon("window-close"));
    searchClear.hidden = true;
    searchWrap.append(searchInput, searchClear);

    chipRow = element("div", "brush-settings-chip-row");
    chipRow.dataset.brushSettings = "chips";

    main = element("div", "brush-settings-main");
    rail = element("div", "brush-settings-rail");
    rail.dataset.brushSettings = "rail";
    sectionList = element("div", "brush-settings-sections");
    sectionList.dataset.brushSettings = "sections";
    rail.append(searchWrap, sectionList);

    page = element("div", "brush-settings-page");
    page.dataset.brushSettings = "page";
    scroller = element("div", "brush-settings-scroller");
    scroller.dataset.brushSettings = "scroller";
    form = element("div", "brush-settings-form");
    form.dataset.brushSettings = "form";
    emptyMatch = element("p", "brush-settings-empty-match");
    emptyMatch.hidden = true;
    moreButton = button("", () => {
      const more = state().brush_settings?.more;
      if (more) send(more.action);
    }, "brush-settings-more-line");
    moreButton.dataset.brushSettings = "more-settings";
    moreButton.hidden = true;
    scroller.append(form, emptyMatch);
    page.append(scroller);
    scroll = addScrollbar(scroller, page);

    main.append(rail, page);
    panel.append(header, emptyHeader, padWrap, bodySep, narrowBar, main);
    workspace.append(panel);

    const startDrag = (target, e) => {
      const view = state().brush_settings;
      if (e.button !== 0 || view?.phone) return;
      if (e.target.closest("button, input, select, .dropdown, .brush-settings-type-slot")) return;
      e.preventDefault();
      const start = workspacePoint(e);
      drag = { id: e.pointerId, start, active: false, target };
      target.setPointerCapture(e.pointerId);
    };
    const moveDrag = e => {
      if (!drag || drag.id !== e.pointerId) return;
      const pt = workspacePoint(e);
      if (!drag.active) {
        if (Math.hypot(pt[0] - drag.start[0], pt[1] - drag.start[1]) < 4) return;
        drag.active = true;
        send({ type: "drag", phase: "down", position: drag.start, viewport: viewport() });
      }
      send({ type: "drag", phase: "move", position: pt, viewport: viewport() });
    };
    const endDrag = (e, cancel = false) => {
      if (!drag || drag.id !== e.pointerId) return;
      const currentDrag = drag;
      drag = null;
      if (currentDrag.target.hasPointerCapture(e.pointerId)) {
        currentDrag.target.releasePointerCapture(e.pointerId);
      }
      if (!currentDrag.active) return;
      send({ type: "drag", phase: cancel ? "cancel" : "up", position: cancel ? [0, 0] : workspacePoint(e), viewport: viewport() });
    };
    for (const bar of [header, emptyHeader]) {
      bar.addEventListener("pointerdown", e => startDrag(bar, e));
      bar.addEventListener("pointermove", moveDrag);
      bar.addEventListener("pointerup", e => endDrag(e, false));
      bar.addEventListener("pointercancel", e => endDrag(e, true));
      bar.addEventListener("lostpointercapture", e => endDrag(e, true));
    }

    panel.addEventListener("pointerdown", e => {
      e.stopPropagation();
      setFocus(true);
    });
    panel.addEventListener("focusin", () => setFocus(true));
    panel.addEventListener("focusout", e => {
      const next = e.relatedTarget;
      if (next instanceof Element && (panel.contains(next) || next.closest(".brush-setting-dynamics-popover, .panel-context-menu, .color-dialog"))) return;
      setFocus(false);
    });

    padObserver = new ResizeObserver(syncPadSize);
    padObserver.observe(padCanvas);
    workspaceObserver = new ResizeObserver(() => {
      measuredKey = "";
      queueMeasure();
    });
    workspaceObserver.observe(workspace);
  }

  function buildSections(view) {
    const key = JSON.stringify([view.narrow, view.sections.map(g => [g.section, g.label])]);
    if (key === sectionKey) return;
    sectionKey = key;
    sectionButtons = [];
    sectionList.replaceChildren();
    chipRow.replaceChildren();
    for (const group of view.sections) {
      const row = button("", () => send({ type: "section", section: group.section }), "brush-settings-section-row");
      row.dataset.brushSection = group.section;
      row.title = group.description;
      const label = element("span", "brush-settings-section-label", group.label);
      const dot = element("span", "brush-setting-dot");
      dot.hidden = !group.changed;
      row.append(label, dot);
      sectionList.append(row);

      const chip = button("", () => send({ type: "section", section: group.section }), "brush-settings-chip");
      chip.dataset.brushChip = group.section;
      chip.title = group.description;
      const chipLabel = element("span", "", group.label);
      const chipDot = element("span", "brush-setting-dot");
      chipDot.hidden = !group.changed;
      chip.append(chipLabel, chipDot);
      chipRow.append(chip);

      sectionButtons.push({ section: group.section, row, label, dot, chip, chipLabel, chipDot });
    }
  }

  function formSchema(view, dark) {
    return JSON.stringify([
      view.preset,
      view.available,
      dark,
      view.query !== "",
      view.shown.map(g => [
        g.section,
        g.label,
        Number(g.leading_rows ?? 0),
        g.rows.map(r => [r.setting.id, r.setting.numeric.kind, r.setting.label]),
        g.choices.map(c => {
          const opt = c.option.Choice ?? c.option.Checklist;
          return [opt?.id, opt?.label];
        }),
        g.colors.map(c => [c.id, c.label]),
      ]),
      view.tip_well ? [view.tip_well.shape, view.tip_well.shape_label, view.tip_well.tiles.map(t => [t.id, t.selected, t.order_index == null ? null : Number(t.order_index)]), Boolean(view.tip_well.import), Boolean(view.tip_well.order)] : null,
      view.texture_well ? [view.texture_well.label, view.texture_well.tiles.map(t => [t.id, t.preview_key ?? t.id, t.selected]), Boolean(view.texture_well.import)] : null,
      view.shown.some(g => g.section === "pen") && !view.query ? [
        view.pen.note,
        view.pen.active.map(a => [a.input, a.label, a.bindings.map(b => [b.dynamic_id, b.label]), a.addable.map(s => [s.setting_id, s.label])]),
        view.pen.unused.map(u => [u.input, u.label]),
      ] : null,
    ]);
  }

  function makeImageWell(prefix, tiles, importSpec, renderTile) {
    const well = element("div", "brush-image-well");
    well.dataset.brushWell = prefix;
    for (const [index, tile] of tiles.entries()) {
      const btn = button("", () => dispatch(tile.action), "brush-tip-tile");
      btn.dataset.brushTile = `${prefix}-${index}`;
      btn.classList.toggle("selected", tile.selected);
      btn.title = tile.label;
      btn.setAttribute("aria-label", tile.label);
      btn.setAttribute("aria-pressed", String(tile.selected));
      const canvas = element("canvas", "brush-tip-canvas");
      renderTile(canvas, tile);
      btn.append(canvas);
      if (tile.order_index != null) {
        btn.append(element("span", "brush-tip-order", String(Number(tile.order_index) + 1)));
      }
      well.append(btn);
    }
    if (importSpec) {
      const add = button("+", () => dispatch(importSpec.action), "brush-tip-tile brush-tip-import");
      add.dataset.brushImport = prefix;
      add.title = importSpec.label;
      add.setAttribute("aria-label", importSpec.label);
      well.append(add);
    }
    return well;
  }

  function makeCaptionBlock(id, caption, description, controlNode, dot) {
    const block = element("div", "brush-setting-caption-block");
    block.dataset.brushRow = id;
    block.title = description;
    const head = element("div", "brush-setting-caption-head");
    const label = element("span", "brush-setting-caption-label", caption);
    label.title = description;
    head.append(label, dot);
    block.append(head, controlNode);
    return block;
  }

  function buildRow(sectionNode, rowData) {
    const setting = rowData.setting;
    const id = setting.id;
    const line = element("div", "brush-setting-row");
    line.dataset.brushRow = id;
    line.title = setting.description ?? "";

    const eye = button("", () => send({ type: "show_in_tool_panel", setting: id }), "brush-setting-eye");
    eye.dataset.brushEye = id;
    const active = rowData.in_tool_panel ?? true;
    eye.setAttribute("aria-pressed", String(active));
    eye.disabled = rowData.in_tool_panel == null;
    eye.title = rowData.panel_tooltip;
    eye.setAttribute("aria-label", rowData.panel_tooltip);
    eye.append(icon(active ? "eye" : "eye-hidden"));

    const control = numberField(
      setting.numeric,
      setting.label,
      value => dispatch({ type: "set_tool_setting", id, value }),
      false,
    );
    control.dataset.brushSetting = id;
    control.onReset = () => send({ type: "reset_setting", id });
    control.setHint(setting.description ?? "");
    control.setBand(setting.pen_range ?? null);
    control.update(setting.value);

    const pen = createPenButton({ app, element, button, icon, numberField, setting, room: 3, dispatch });
    pen.node.dataset.brushPen = id;

    const dot = makeDot(() => send({ type: "reset_setting", id }));
    updateDot(dot, rowData.changed, rowData.default_tooltip);

    const suffix = element("span", "brush-setting-suffix");
    suffix.append(pen.node, dot);
    control.captionSuffix(suffix);

    attachRowMenu(line, id, pen);
    line.append(eye, control);
    sectionNode.append(line);
    rows.push({ id, eye, control, pen, dot, active });
  }

  function buildChoice(sectionNode, choiceData) {
    const opt = choiceData.option;
    const id = (opt.Choice ?? opt.Checklist)?.id;
    const dot = makeDot(() => send({ type: "reset_setting", id }));
    updateDot(dot, choiceData.changed, choiceData.default_tooltip);

    if (opt.Checklist) {
      const field = checklistField({ element, button, icon }, opt.Checklist, dispatch);
      const wrap = element("div", "brush-setting-check-row");
      wrap.dataset.brushRow = id;
      wrap.title = choiceData.description;
      const checkRow = field.row.querySelector(".toolbar-check");
      const labelSpan = checkRow?.querySelector(".toolbar-action-label");
      if (labelSpan) {
        labelSpan.addEventListener("dblclick", e => { e.preventDefault(); send({ type: "reset_setting", id }); });
      }
      wrap.append(checkRow ?? field.row, dot);
      attachRowMenu(wrap, id, null);
      sectionNode.append(wrap);
      choices.push({ id, kind: "checklist", field, dot });
      return;
    }

    const spec = opt.Choice;
    const wrap = element("div", "brush-setting-choice-row");
    wrap.dataset.brushRow = id;
    wrap.title = choiceData.description;
    const labelWrap = element("div", "brush-setting-choice-label");
    const label = element("span", "", spec.label);
    label.title = choiceData.description;
    label.addEventListener("dblclick", e => { e.preventDefault(); send({ type: "reset_setting", id }); });
    labelWrap.append(label, dot);

    if (spec.segmented) {
      if (spec.items.every(item => item.icon)) {
        const field = choiceField({ app, element, button, icon }, spec, dispatch, { labels: true });
        wrap.append(labelWrap, field.row);
        attachRowMenu(wrap, id, null);
        sectionNode.append(wrap);
        choices.push({ id, kind: "segmented", field, dot });
      } else {
        const bar = element("div", "brush-tip-shapes");
        bar.setAttribute("role", "radiogroup");
        let currentItems = spec.items;
        const buttons = spec.items.map((item, i) => {
          const btn = button(item.label, () => {
            const picked = currentItems[i];
            if (picked) dispatch(picked.action);
          }, "brush-tip-shape");
          btn.setAttribute("role", "radio");
          bar.append(btn);
          return btn;
        });
        const sync = nextSpec => {
          currentItems = nextSpec.items;
          buttons.forEach((btn, i) => {
            const item = nextSpec.items[i];
            if (!item) return;
            btn.textContent = item.label;
            btn.title = item.disabled_reason ?? item.label;
            btn.disabled = item.enabled === false;
            btn.setAttribute("aria-checked", String(item.selected));
            btn.setAttribute("aria-pressed", String(item.selected));
          });
        };
        sync(spec);
        wrap.append(labelWrap, bar);
        attachRowMenu(wrap, id, null);
        sectionNode.append(wrap);
        choices.push({ id, kind: "dropdown", sync, dot });
      }
    } else {
      let currentItems = spec.items;
      const input = dropdown(spec.label, value => {
        const picked = currentItems[Number(value)];
        if (picked) dispatch(picked.action);
      });
      input.classList.add("brush-setting-choice-dropdown");
      input.dataset.brushChoice = id;
      const sync = nextSpec => {
        currentItems = nextSpec.items;
        input.update({
          label: nextSpec.label,
          choices: nextSpec.items.map((item, i) => ({ value: String(i), label: item.label, enabled: item.enabled })),
          value: String(Math.max(0, nextSpec.items.findIndex(i => i.selected))),
          disabled: nextSpec.items.every(i => i.enabled === false),
        });
      };
      sync(spec);
      wrap.append(labelWrap, input);
      attachRowMenu(wrap, id, null);
      sectionNode.append(wrap);
      choices.push({ id, kind: "dropdown", sync, dot });
    }
  }

  function buildColor(sectionNode, colorData) {
    const id = colorData.id;
    const dot = makeDot(() => send({ type: "reset_setting", id }));
    updateDot(dot, colorData.changed, colorData.default_tooltip);
    const wrap = element("div", "brush-setting-choice-row");
    wrap.dataset.brushRow = id;
    wrap.title = colorData.description;
    const labelWrap = element("div", "brush-setting-choice-label");
    const label = element("span", "", colorData.label);
    label.title = colorData.description;
    label.addEventListener("dblclick", e => { e.preventDefault(); send({ type: "reset_setting", id }); });
    labelWrap.append(label, dot);
    const picker = colorButton({
      app,
      label: colorData.label,
      element,
      button,
      current: () => String(state().brush_settings?.preset ?? ""),
      change: nextColor => send({ type: "set_color", id, color: nextColor }),
    });
    picker.node.dataset.brushColor = id;
    picker.update(colorData.color);
    wrap.append(labelWrap, picker.node);
    attachRowMenu(wrap, id, null);
    sectionNode.append(wrap);
    colors.push({ id, picker, dot });
  }

  function buildTip(sectionNode, tip, dark) {
    const shapes = element("div", "brush-tip-shapes");
    shapes.setAttribute("role", "radiogroup");
    for (const option of tip.shape_options) {
      const btn = button(option.label, () => dispatch(option.action), "brush-tip-shape");
      btn.dataset.brushTipShape = option.shape;
      btn.title = option.tooltip;
      btn.setAttribute("role", "radio");
      btn.setAttribute("aria-checked", String(option.selected));
      btn.setAttribute("aria-pressed", String(option.selected));
      shapes.append(btn);
    }
    const shapeDot = makeDot(() => send({ type: "reset_setting", id: "tip" }));
    updateDot(shapeDot, tip.shape_changed, tip.shape_default_tooltip);
    tipDot = shapeDot;
    sectionNode.append(makeCaptionBlock("tip_shape", tip.shape_label, tip.shape_description, shapes, shapeDot));

    if (tip.shape !== "round") {
      const ink = themeInk(dark);
      const well = makeImageWell("tip", tip.tiles, tip.import, (canvas, tile) => {
        const bytes = app.tip_preview(tile.id);
        if (bytes && bytes.length === tip.preview_size * tip.preview_size) {
          renderAlphaCanvas(canvas, tip.preview_size, tip.preview_size, bytes, ink);
        }
      });
      const imagesDot = makeDot(() => send({ type: "reset_setting", id: "tip" }));
      updateDot(imagesDot, tip.changed, tip.shape_default_tooltip);
      sectionNode.append(makeCaptionBlock("tip_images", tip.images_label, tip.images_description, well, imagesDot));
    }
    if (tip.order) {
      buildChoice(sectionNode, tip.order);
    }
  }

  function buildTexture(sectionNode, texture) {
    const well = makeImageWell("texture", texture.tiles, texture.import, (canvas, tile) => {
      const bytes = app.texture_preview(tile.preview_key ?? tile.id);
      if (bytes && bytes.length === texture.preview_size * texture.preview_size) {
        renderGrayCanvas(canvas, texture.preview_size, bytes);
      }
    });
    const dot = makeDot(() => send({ type: "reset_setting", id: "texture" }));
    updateDot(dot, texture.changed, texture.default_tooltip);
    textureDot = dot;
    sectionNode.append(makeCaptionBlock("texture_image", texture.label, texture.description, well, dot));
  }

  function buildPen(sectionNode, pen) {
    const note = element("p", "brush-pen-note", pen.note);
    sectionNode.append(note);
    for (const input of pen.active) {
      const block = element("div", "brush-pen-input");
      block.dataset.brushPenInput = input.input;
      const head = element("div", "brush-pen-head");
      head.title = input.description;
      head.append(icon(stripIconName(input.icon)), element("strong", "", input.label));
      block.append(head);

      const curve = createCurveEditor({
        element,
        button,
        icon,
        numberField,
        dispatch,
        target: input.curve_target,
        initial: input.curve,
        label: input.label,
        reset: true,
      });
      curve.node.classList.add("brush-pen-curve");
      block.append(curve.node);
      curves.push({ input: input.input, editor: curve });

      for (const binding of input.bindings) {
        const row = element("div", "brush-pen-row");
        row.dataset.brushPenRow = binding.dynamic_id;
        const control = numberField(
          binding.amount.numeric,
          binding.label,
          value => dispatch({ type: "set_tool_setting", id: binding.dynamic_id, value }),
          false,
        );
        control.dataset.brushSetting = binding.dynamic_id;
        control.setHint(binding.amount.description ?? "");
        control.update(binding.amount.value);
        const remove = button("", () => dispatch(binding.remove), "brush-pen-remove");
        remove.dataset.brushPenRemove = binding.dynamic_id;
        remove.title = binding.remove_tooltip;
        remove.setAttribute("aria-label", binding.remove_tooltip);
        remove.append(icon("window-close"));
        control.trackSuffix(remove);
        row.append(control);
        block.append(row);
        penAmounts.push({ id: binding.dynamic_id, control });
      }

      if (input.addable.length > 0) {
        const addBtn = button("", () => openMenu(addBtn), "brush-pen-add-setting");
        addBtn.dataset.brushPenAdd = input.input;
        addBtn.title = input.add_tooltip;
        addBtn.append(element("span", "", pen.add_setting_label), icon("chevron-down"));
        addBtn.menuModel = () => {
          const latest = state().brush_settings?.pen.active.find(a => a.input === input.input);
          if (!latest?.addable.length) return null;
          return {
            title: pen.add_setting_label,
            sections: [latest.addable.map(item => ({ label: item.label, action: item.action, enabled: true }))],
          };
        };
        block.append(addBtn);
        penMenus.push(addBtn);
      }
      sectionNode.append(block);
    }

    if (pen.unused.length > 0) {
      const moreHeading = element("div", "brush-pen-more-heading", pen.more_inputs_label);
      const list = element("div", "brush-pen-unused-list");
      for (const unused of pen.unused) {
        const btn = button("", () => dispatch(unused.action), "brush-pen-unused");
        btn.dataset.brushPenUnused = unused.input;
        btn.title = unused.description;
        btn.append(icon(stripIconName(unused.icon)), element("span", "", unused.label));
        list.append(btn);
      }
      sectionNode.append(moreHeading, list);
    }
  }

  function rebuildForm(view, dark) {
    disposeForm();
    form.replaceChildren();
    moreButton.remove();
    let lastSection = null;
    for (const [index, group] of view.shown.entries()) {
      const heading = element("h3", "brush-settings-heading", group.label);
      heading.dataset.brushHeading = group.section;
      heading.title = group.description;
      if (index > 0) heading.classList.add("subsequent");
      form.append(heading);
      const sectionNode = element("div", "brush-settings-section");
      form.append(sectionNode);
      const lead = Math.min(Number(group.leading_rows ?? 0), group.rows.length);
      const headRows = group.rows.slice(0, lead);
      const tailRows = group.rows.slice(lead);
      for (const r of headRows) buildRow(sectionNode, r);
      if (group.section === "tip" && view.tip_well && !view.query) buildTip(sectionNode, view.tip_well, dark);
      if (group.section === "texture" && view.texture_well && !view.query) buildTexture(sectionNode, view.texture_well);
      for (const c of group.colors) buildColor(sectionNode, c);
      const toggles = group.choices.filter(c => Boolean(c.option.Checklist));
      const nonToggles = group.choices.filter(c => !c.option.Checklist);
      for (const c of nonToggles) buildChoice(sectionNode, c);
      for (const r of tailRows) buildRow(sectionNode, r);
      for (const c of toggles) buildChoice(sectionNode, c);
      if (group.section === "pen" && !view.query) buildPen(sectionNode, view.pen);
      lastSection = sectionNode;
    }
    (lastSection ?? form).append(moreButton);
  }

  function updateFormValues(view) {
    const allRows = view.shown.flatMap(g => g.rows);
    for (const entry of rows) {
      const data = allRows.find(r => r.setting.id === entry.id);
      if (!data) continue;
      entry.control.setControl(data.setting.numeric);
      entry.control.setHint(data.setting.description ?? "");
      entry.control.setBand(data.setting.pen_range ?? null);
      entry.control.update(data.setting.value);
      entry.pen.refresh(data.setting);
      updateDot(entry.dot, data.changed, data.default_tooltip);
      const nextActive = data.in_tool_panel ?? true;
      if (entry.active !== nextActive) {
        entry.active = nextActive;
        entry.eye.setAttribute("aria-pressed", String(nextActive));
        entry.eye.replaceChildren(icon(nextActive ? "eye" : "eye-hidden"));
      }
      entry.eye.disabled = data.in_tool_panel == null;
      entry.eye.title = data.panel_tooltip;
      entry.eye.setAttribute("aria-label", data.panel_tooltip);
    }

    const allChoices = [
      ...view.shown.flatMap(g => g.choices),
      ...(view.tip_well?.order ? [view.tip_well.order] : []),
    ];
    for (const entry of choices) {
      const data = allChoices.find(c => (c.option.Choice ?? c.option.Checklist)?.id === entry.id);
      if (!data) continue;
      if (entry.kind === "dropdown") entry.sync(data.option.Choice);
      else entry.field.update(data.option);
      updateDot(entry.dot, data.changed, data.default_tooltip);
    }

    const allColors = view.shown.flatMap(g => g.colors);
    for (const entry of colors) {
      const data = allColors.find(c => c.id === entry.id);
      if (!data) continue;
      entry.picker.update(data.color);
      updateDot(entry.dot, data.changed, data.default_tooltip);
    }

    for (const input of view.pen.active) {
      const curve = curves.find(c => c.input === input.input);
      if (curve) curve.editor.update(input.curve, input.label);
      for (const binding of input.bindings) {
        const entry = penAmounts.find(a => a.id === binding.dynamic_id);
        if (entry) {
          entry.control.setControl(binding.amount.numeric);
          entry.control.update(binding.amount.value);
        }
      }
    }

    if (tipDot && view.tip_well) {
      updateDot(tipDot, view.tip_well.shape_changed, view.tip_well.shape_default_tooltip);
    }
    if (textureDot && view.texture_well) {
      updateDot(textureDot, view.texture_well.changed, view.texture_well.default_tooltip);
    }
  }

  function refresh() {
    const s = state();
    const view = s.brush_settings;
    if (!view) {
      if (panel) dispose();
      return;
    }
    if (!panel) buildPanel();

    const dark = s.theme === "dark";
    const text = copy();
    panel.classList.toggle("brush-settings-phone", view.phone);
    panel.classList.toggle("brush-settings-narrow", view.narrow);
    panel.classList.toggle("brush-settings-collapsed", !view.available);

    panel.style.left = `${Math.round(view.bounds.x)}px`;
    panel.style.top = `${Math.round(view.bounds.y)}px`;
    panel.style.width = `${Math.round(view.bounds.width)}px`;
    panel.style.height = view.available ? `${Math.round(view.bounds.height)}px` : "";
    panel.style.maxHeight = `${Math.max(48, workspace.clientHeight)}px`;

    header.hidden = !view.available;
    emptyHeader.hidden = view.available;
    padWrap.hidden = !view.available;
    bodySep.hidden = !view.available;
    main.hidden = !view.available;
    narrowBar.hidden = !view.available || !view.narrow;

    if (!view.available) {
      emptyLabel.textContent = view.empty_message;
      emptyClose.title = view.close_tooltip;
      emptyClose.setAttribute("aria-label", text.close);
      panel.setAttribute("aria-label", view.empty_message);
      queueMeasure();
      return;
    }

    panel.setAttribute("aria-label", `${text.title}: ${view.title}`);
    eyebrow.textContent = text.title.toUpperCase();
    changesText.textContent = view.changes_text ? `· ${view.changes_text}` : "";
    changesText.hidden = !view.changes_text;

    nameButton.textContent = view.title;
    nameButton.title = view.name_tooltip;
    nameButton.classList.toggle("own", view.own);
    nameButton.hidden = view.naming;
    nameInput.hidden = !view.naming;
    if (view.naming && (!namingActive || namingPreset !== view.preset)) {
      namingActive = true;
      namingPreset = view.preset;
      nameInput.value = view.title;
      nameError.hidden = true;
      requestAnimationFrame(() => {
        if (namingActive && nameInput.isConnected) {
          nameInput.focus();
          nameInput.select();
        }
      });
    } else if (!view.naming && namingActive) {
      namingActive = false;
      namingPreset = null;
      nameError.hidden = true;
    }

    if (view.brush_type) {
      typeSlot.hidden = false;
      typeLabel.textContent = view.brush_type.label;
      typeLabel.title = view.brush_type.description;
      typeChoiceMap = view.brush_type.options;
      typeDropdown.update({
        label: view.brush_type.label,
        choices: view.brush_type.options.map((opt, idx) => ({ value: String(idx), label: opt.label, enabled: true })),
        value: String(Math.max(0, view.brush_type.options.findIndex(o => o.selected))),
      });
      typeDropdown.title = view.brush_type.description;
      updateDot(typeDot, view.brush_type.changed, view.brush_type.default_tooltip);
    } else {
      typeSlot.hidden = true;
    }

    if (view.narrow) {
      if (typeSlot.parentElement !== narrowBar) narrowBar.append(typeSlot, searchWrap, chipRow);
    } else {
      if (typeSlot.parentElement !== header) header.insertBefore(typeSlot, spacer);
      if (searchWrap.parentElement !== rail) rail.insertBefore(searchWrap, sectionList);
    }

    rail.hidden = view.narrow;

    undoBtn.disabled = !view.can_undo;
    undoBtn.title = text.undo_tooltip;
    undoBtn.setAttribute("aria-label", text.undo);
    redoBtn.disabled = !view.can_redo;
    redoBtn.title = text.redo_tooltip;
    redoBtn.setAttribute("aria-label", text.redo);
    moreBtn.title = text.more;
    moreBtn.setAttribute("aria-label", text.more);
    closeBtn.title = view.close_tooltip;
    closeBtn.setAttribute("aria-label", text.close);

    searchInput.placeholder = text.search;
    searchInput.setAttribute("aria-label", text.search);
    if (document.activeElement !== searchInput && searchInput.value !== view.query) {
      searchInput.value = view.query;
    }
    searchClear.hidden = !view.query;

    buildSections(view);
    for (const item of sectionButtons) {
      const group = view.sections.find(g => g.section === item.section);
      const selected = !view.query && view.section === item.section;
      item.row.classList.toggle("selected", selected);
      item.row.setAttribute("aria-selected", String(selected));
      item.chip.classList.toggle("selected", selected);
      item.chip.setAttribute("aria-pressed", String(selected));
      if (group) {
        item.label.textContent = group.label;
        item.chipLabel.textContent = group.label;
        item.dot.hidden = !group.changed;
        item.chipDot.hidden = !group.changed;
      }
    }

    const nextSchema = formSchema(view, dark);
    if (nextSchema !== schemaKey) {
      schemaKey = nextSchema;
      rebuildForm(view, dark);
    }
    updateFormValues(view);

    const hasMatch = view.shown.length > 0;
    emptyMatch.textContent = text.no_match;
    emptyMatch.hidden = hasMatch;

    if (view.more) {
      moreButton.hidden = false;
      moreButton.title = view.more.tooltip;
      moreButton.classList.toggle("open", view.more.open);
      moreButton.replaceChildren(
        element("span", "", view.more.label),
        icon("chevron-down"),
      );
    } else {
      moreButton.hidden = true;
    }

    if (padPreset !== view.preset) {
      padPreset = view.preset;
      clearPad();
    }
    padColor = view.pad_color;
    syncPadSize();
    paintPad();
    queuePad();
    queueMeasure();
  }

  function handleKey(e) {
    const view = state().brush_settings;
    if (!panel || !view || !view.available) return false;
    if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "f" && (focused || panel.contains(document.activeElement))) {
      e.preventDefault();
      e.stopPropagation();
      searchInput.focus();
      searchInput.select();
      return true;
    }
    return false;
  }

  window.addEventListener("pointerdown", e => {
    if (!panel || !focused) return;
    if (e.target instanceof Element && (panel.contains(e.target) || e.target.closest(".brush-setting-dynamics-popover, .panel-context-menu, .color-dialog"))) return;
    setFocus(false);
  }, { capture: true });

  return { refresh, handleKey, dispose };
}
