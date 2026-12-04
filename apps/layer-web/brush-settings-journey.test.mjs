import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";

export async function checkBrushSettings({ call, evaluate, settle }) {
  const captureDir = process.env.LAYER_TEST_ARTIFACTS || "";
  if (captureDir) await mkdir(captureDir, { recursive: true });

  const shot = async (name) => {
    if (!captureDir) return;
    await settle();
    const png = await call("Page.captureScreenshot", { format: "png" });
    await writeFile(path.join(captureDir, name), Buffer.from(png.data, "base64"));
  };

  const waitFor = async (expr, label, timeoutMs = 15000) => {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (await evaluate(expr)) return;
      await new Promise(r => setTimeout(r, 50));
    }
    throw new Error(`Timed out waiting for: ${label}`);
  };

  const clickCenter = async (selector) => {
    const pt = await evaluate(`(() => {
      const el = document.querySelector(${JSON.stringify(selector)});
      if (!el) return null;
      el.scrollIntoView({ block: 'nearest' });
      const r = el.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
    })()`);
    assert.ok(pt, `missing element ${selector}`);
    await call("Input.dispatchMouseEvent", { type: "mouseMoved", x: pt.x, y: pt.y });
    await call("Input.dispatchMouseEvent", { type: "mousePressed", x: pt.x, y: pt.y, button: "left", clickCount: 1 });
    await call("Input.dispatchMouseEvent", { type: "mouseReleased", x: pt.x, y: pt.y, button: "left", clickCount: 1 });
    await settle();
  };

  const pressKey = async (key, code, windowsVirtualKeyCode, modifiers = 0) => {
    await call("Input.dispatchKeyEvent", { type: "keyDown", key, code, windowsVirtualKeyCode, modifiers });
    await call("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode, modifiers });
    await settle();
  };

  const drag = async (from, to) => {
    await call("Input.dispatchMouseEvent", { type: "mouseMoved", x: from[0], y: from[1] });
    await call("Input.dispatchMouseEvent", { type: "mousePressed", x: from[0], y: from[1], button: "left", buttons: 1, clickCount: 1 });
    for (let i = 1; i <= 8; i++) {
      const t = i / 8;
      await call("Input.dispatchMouseEvent", {
        type: "mouseMoved",
        x: from[0] + (to[0] - from[0]) * t,
        y: from[1] + (to[1] - from[1]) * t,
        button: "left",
        buttons: 1,
      });
    }
    await call("Input.dispatchMouseEvent", { type: "mouseReleased", x: to[0], y: to[1], button: "left", buttons: 0, clickCount: 1 });
    await settle();
  };

  const headerSlots = () => evaluate(`(() => {
    const panel = document.querySelector('#brush-settings-panel');
    const origin = panel.querySelector('[data-brush-settings="header"]').getBoundingClientRect().left;
    return ['titles','type-slot','undo','redo','more','close'].map(name => {
      const r = panel.querySelector('[data-brush-settings="' + name + '"]').getBoundingClientRect();
      return Math.round(r.left - origin);
    });
  })()`);

  const sameSlots = (actual, expected, label) => {
    assert.equal(actual.length, expected.length, label);
    for (let i = 0; i < actual.length; i++) {
      assert.ok(Math.abs(actual[i] - expected[i]) <= 1, `${label}: slot ${i} shifted ${actual} vs ${expected}`);
    }
  };

  await settle();

  for (const theme of ["light", "dark"]) {
    const labelTheme = theme === "light" ? "Light" : "Dark";
    await call("Emulation.setTouchEmulationEnabled", { enabled: false });
    await call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
    await evaluate(`layerApp.dispatch({ type: 'set_theme', theme: ${JSON.stringify(theme)} })`);
    await evaluate(`layerApp.dispatch({ type: 'invoke', command: 'brush' })`);
    await evaluate(`layerApp.dispatch({ type: 'select_brush', id: 8 })`);
    await evaluate(`if (layerApp.app.state().brush_changed) layerApp.dispatch({ type: 'invoke', command: 'reset_brush' })`);
    await evaluate(`layerApp.dispatch({ type: 'invoke', command: 'fit_canvas' })`);
    await settle();

    const resetHiddenBefore = await evaluate(`(() => {
      const btn = document.querySelector('[data-tool-action="reset_brush"]');
      const dot = document.querySelector('[data-tool-action-edit-changed]');
      return { resetHidden: !btn || btn.hidden, dotHidden: !dot || dot.hidden };
    })()`);
    assert.equal(resetHiddenBefore.resetHidden, true, `${theme}: unchanged brush hides Reset`);
    assert.equal(resetHiddenBefore.dotHidden, true, `${theme}: unchanged brush hides Edit Brush dot`);

    const readCanvasExpr = (selectorExpr) => `(() => {
      const c = document.querySelector(${selectorExpr});
      if (!c || c.width === 0 || c.height === 0) return null;
      const scratch = document.createElement('canvas');
      scratch.width = c.width;
      scratch.height = c.height;
      const ctx = scratch.getContext('2d', { willReadFrequently: true });
      if (!ctx) return null;
      ctx.drawImage(c, 0, 0);
      const data = ctx.getImageData(0, 0, c.width, c.height).data;
      let nonZero = 0, hash = 2166136261;
      for (let i = 0; i < data.length; i += 4) {
        const a = data[i + 3];
        if (a > 0) nonZero++;
        hash = Math.imul(hash ^ data[i] ^ (a << 8), 16777619) >>> 0;
      }
      return { nonZero, hash };
    })()`;
    const canvasPixels = (selector) => evaluate(readCanvasExpr(JSON.stringify(selector)));

    await clickCenter('[data-tool-action="edit_brush"]');
    await waitFor(`Boolean(document.querySelector('#brush-settings-panel'))`, "Brush Settings panel opens");
    await waitFor(`((p) => Boolean(p && p.nonZero > 0))(${readCanvasExpr(JSON.stringify('[data-brush-settings="pad"]'))})`, "64 px preview strip renders non-blank pixels");
    const stripBefore = await canvasPixels('[data-brush-settings="pad"]');
    assert.ok(stripBefore && stripBefore.nonZero > 0, `${theme}: preview strip has visible ink`);

    const frame = await evaluate(`(() => {
      const panel = document.querySelector('#brush-settings-panel').getBoundingClientRect();
      const pad = document.querySelector('[data-brush-settings="pad"]').getBoundingClientRect();
      const rail = document.querySelector('[data-brush-settings="rail"]').getBoundingClientRect();
      const sizeY = document.querySelector('[data-brush-row="size"]').getBoundingClientRect().top;
      const flowY = document.querySelector('[data-brush-row="flow"]').getBoundingClientRect().top;
      const shapeY = document.querySelector('[data-brush-row="tip_shape"]').getBoundingClientRect().top;
      return { width: Math.round(panel.width), height: Math.round(panel.height), padHeight: Math.round(pad.height), railWidth: Math.round(rail.width), ordered: sizeY < flowY && flowY < shapeY };
    })()`);
    assert.equal(frame.width, 560, `${theme}: desktop panel is 560 px wide`);
    assert.equal(frame.padHeight, 64, `${theme}: preview strip is 64 px tall`);
    assert.equal(frame.railWidth, 176, `${theme}: sidebar is 176 px wide`);
    assert.equal(frame.ordered, true, `${theme}: Size and Strength lead Tip before Shape`);

    const referenceSlots = await headerSlots();
    await shot(`brush-settings-tip-${labelTheme}.png`);

    const panelDrag = await evaluate(`(() => {
      const h = document.querySelector('[data-brush-settings="header"]').getBoundingClientRect();
      const s = document.querySelector('[data-brush-settings="spacer"]').getBoundingClientRect();
      return { x: s.left + s.width / 2, y: h.top + h.height / 2, panelX: document.querySelector('#brush-settings-panel').getBoundingClientRect().left };
    })()`);
    const dx = panelDrag.panelX > 420 ? -100 : 120;
    await drag([panelDrag.x, panelDrag.y], [panelDrag.x + dx, panelDrag.y + (dx > 0 ? 40 : -20)]);
    const movedX = await evaluate(`document.querySelector('#brush-settings-panel').getBoundingClientRect().left`);
    assert.ok(Math.abs(movedX - panelDrag.panelX) > 60, `${theme}: dragging header moves floating panel`);
    sameSlots(await headerSlots(), referenceSlots, `${theme}: drag keeps header slots fixed`);

    const revBefore = await evaluate(`Number(layerApp.app.state().document_file.revision)`);
    const onPanel = await evaluate(`(() => {
      const r = document.querySelector('[data-brush-settings="pad"]').getBoundingClientRect();
      return [r.left + r.width * 0.5, r.top + r.height * 0.5];
    })()`);
    await drag(onPanel, [onPanel[0] + 60, onPanel[1]]);
    const revOnPanel = await evaluate(`Number(layerApp.app.state().document_file.revision)`);
    assert.equal(revOnPanel, revBefore, `${theme}: dragging over panel never paints canvas`);

    const onCanvas = await evaluate(`(() => {
      const c = layerApp.canvas.getBoundingClientRect();
      for (const yFrac of [0.5, 0.35, 0.65, 0.8]) {
        const y = Math.round(c.top + c.height * yFrac);
        for (let x = Math.round(c.left + c.width * 0.25); x < Math.round(c.right - c.width * 0.22); x += 24) {
          if (document.elementFromPoint(x, y) === layerApp.canvas && document.elementFromPoint(x + 40, y + 10) === layerApp.canvas) {
            return [x, y];
          }
        }
      }
      return null;
    })()`);
    assert.ok(onCanvas, `${theme}: exposed canvas area exists while Brush Settings is open`);
    await drag(onCanvas, [onCanvas[0] + 40, onCanvas[1] + 10]);
    await waitFor(`Number(layerApp.app.state().document_file.revision) > ${revBefore}`, "painting canvas while open produces stroke");
    await pressKey("Escape", "Escape", 27);
    assert.ok(await evaluate(`Boolean(document.querySelector('#brush-settings-panel'))`), `${theme}: Esc leaves Brush Settings open after canvas stroke`);

    const sidebarPitch = await evaluate(`(() => {
      const rows = [...document.querySelectorAll('.brush-settings-section-row')].map(n => n.getBoundingClientRect());
      return rows.length >= 2 ? Math.round(rows[1].top - rows[0].top) : 0;
    })()`);
    assert.equal(sidebarPitch, 32, `${theme}: sidebar row pitch matches GTK 32 px`);

    await clickCenter('[data-brush-section="stroke"]');
    await waitFor(`Boolean(document.querySelector('[data-brush-row="spacing"]'))`, "Stroke section opens");
    await evaluate(`layerApp.dispatch({ type: 'set_tool_setting', id: 'spacing', value: 0.68 })`);
    await settle();
    await waitFor(`((p) => Boolean(p && p.nonZero > 0 && p.hash !== ${stripBefore.hash}))(${readCanvasExpr(JSON.stringify('[data-brush-settings="pad"]'))})`, "preview strip pixels change after editing Spacing");
    const changed = await evaluate(`(() => {
      const view = layerApp.app.state().brush_settings;
      const reset = document.querySelector('[data-tool-action="reset_brush"]');
      const editDot = document.querySelector('[data-tool-action-edit-changed]');
      const toolSetDot = document.querySelector('[data-brush-id="8"] [data-tool-set-changed]');
      return {
        changes: Number(view.changes),
        resetVisible: Boolean(reset && !reset.hidden),
        editDotVisible: Boolean(editDot && !editDot.hidden),
        toolSetDotVisible: Boolean(toolSetDot && !toolSetDot.hidden),
      };
    })()`);
    assert.equal(changed.changes, 1, `${theme}: Spacing edit counts as 1 change`);
    assert.equal(changed.resetVisible, true, `${theme}: changed brush shows Reset in Tool panel`);
    assert.equal(changed.editDotVisible, true, `${theme}: changed brush marks Edit Brush with dot`);
    assert.equal(changed.toolSetDotVisible, true, `${theme}: changed brush marks Tool Set row with dot`);
    sameSlots(await headerSlots(), referenceSlots, `${theme}: changed badge keeps header slots fixed`);
    await shot(`brush-settings-changed-${labelTheme}.png`);

    await evaluate(`layerApp.dispatch({ type: 'invoke', command: 'reset_brush' })`);
    await settle();
    await clickCenter('[data-brush-section="tip"]');
    await evaluate(`layerApp.dispatch({ type: 'set_tool_setting', id: 'size@pressure', value: 0.40 })`);
    await settle();
    await clickCenter('[data-brush-pen="size"]');
    await waitFor(`Boolean(document.querySelector('.brush-setting-dynamics-popover:popover-open'))`, "Pen dynamics popover opens");
    await shot(`brush-settings-dynamics-${theme}.png`);
    await pressKey("Escape", "Escape", 27);
    await evaluate(`layerApp.dispatch({ type: 'invoke', command: 'reset_brush' })`);
    await settle();

    await clickCenter('[data-brush-settings="more"]');
    await waitFor(`Boolean(document.querySelector('.panel-context-menu:popover-open'))`, "overflow menu opens");
    await shot(`own-brushes-menu-built-in-${theme}.png`);
    await evaluate(`(() => {
      const items = [...document.querySelectorAll('.panel-context-menu:popover-open button')];
      items.find(b => b.textContent.trim() === 'Duplicate').click();
    })()`);
    await waitFor(`layerApp.app.state().brush.preset >= 1000 && layerApp.app.state().brush_settings.naming`, "Duplicate creates own brush and starts inline rename");
    await evaluate(`(() => {
      const input = document.querySelector('[data-brush-settings="name-entry"]');
      input.value = 'Mist';
      input.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await pressKey("Enter", "Enter", 13);
    await waitFor(`layerApp.app.state().brush_settings.title === 'Mist' && !layerApp.app.state().brush_settings.naming`, "Enter commits rename");
    await waitFor(`((p) => Boolean(p && p.nonZero > 0))(${readCanvasExpr(`'[data-brush-id="' + layerApp.app.state().brush.preset + '"] canvas'`)})`, "own brush renders non-blank GPU swatch in Tool Set");
    await shot(`own-brushes-copy-${labelTheme}.png`);

    await evaluate(`layerApp.dispatch({ type: 'brush_settings', action: { type: 'delete' } })`);
    await settle();
    await evaluate(`(() => { const n = layerApp.app.state().notice; if (n) layerApp.dispatch({ type: 'notice', id: n.id, accept: false, action: null }); })()`);
    await settle();

    await evaluate(`layerApp.dispatch({ type: 'select_brush', id: 4 })`);
    await evaluate(`if (layerApp.app.state().brush_changed) layerApp.dispatch({ type: 'invoke', command: 'reset_brush' })`);
    await settle();
    sameSlots(await headerSlots(), referenceSlots, `${theme}: Paintbrush keeps header slots fixed`);
    await clickCenter('[data-brush-section="pen"]');
    await waitFor(`Boolean(document.querySelector('[data-brush-pen-remove]'))`, "Pen section renders bindings");
    const penMetrics = await evaluate(`(() => {
      const rows = [...document.querySelectorAll('[data-brush-pen-row]')];
      const plot = document.querySelector('.brush-pen-curve .curve-editor').getBoundingClientRect();
      const row = rows[0];
      const slider = row.querySelector('input.number-slider').getBoundingClientRect();
      const remove = row.querySelector('.brush-pen-remove').getBoundingClientRect();
      const pitch = rows.length >= 2 ? Math.round(rows[1].getBoundingClientRect().top - rows[0].getBoundingClientRect().top) : 0;
      return {
        plotW: Math.round(plot.width),
        plotH: Math.round(plot.height),
        pitch,
        dy: Math.abs((remove.top + remove.height / 2) - (slider.top + slider.height / 2)),
        rightOfSlider: remove.left > slider.right,
      };
    })()`);
    assert.equal(penMetrics.plotW, 200, `${theme}: Pen curve plot width matches GTK 200 px`);
    assert.equal(penMetrics.plotH, 200, `${theme}: Pen curve plot height matches GTK 200 px`);
    assert.equal(penMetrics.pitch, 56, `${theme}: Pen amount row pitch matches GTK 56 px`);
    assert.ok(penMetrics.dy <= 3 && penMetrics.rightOfSlider, `${theme}: Pen × centers on slider line (${JSON.stringify(penMetrics)})`);
    await shot(`p5-${theme}-paintbrush-pen.png`);

    await clickCenter('[data-brush-section="texture"]');
    await waitFor(`Boolean(document.querySelector('[data-brush-well="texture"]'))`, "Texture well renders");
    await shot(`p5-${theme}-paintbrush-texture.png`);

    await evaluate(`layerApp.dispatch({ type: 'invoke', command: 'hand' })`);
    await waitFor(`document.querySelector('#brush-settings-panel')?.classList.contains('brush-settings-collapsed')`, "Hand tool shrinks panel");
    const collapsedMsg = await evaluate(`document.querySelector('.brush-settings-empty-message')?.textContent`);
    assert.equal(collapsedMsg, "Choose a brush to edit");
    await evaluate(`layerApp.dispatch({ type: 'select_brush', id: 4 })`);
    await waitFor(`!document.querySelector('#brush-settings-panel')?.classList.contains('brush-settings-collapsed')`, "Selecting brush restores panel");

    await clickCenter('[data-brush-section="tip"]');
    await evaluate(`layerApp.dispatch({ type: 'set_tool_setting', id: 'size', value: 200 })`);
    await settle();
    await call("Emulation.setDeviceMetricsOverride", { width: 580, height: 860, deviceScaleFactor: 1, mobile: false });
    await waitFor(`document.querySelector('#brush-settings-panel')?.classList.contains('brush-settings-narrow')`, "Narrow window switches sidebar to chip row");
    await shot(`brush-settings-narrow-${labelTheme}.png`);
    await evaluate(`layerApp.dispatch({ type: 'invoke', command: 'reset_brush' })`);
    await settle();

    await call("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
    await call("Emulation.setDeviceMetricsOverride", { width: 412, height: 891, deviceScaleFactor: 1, mobile: true });
    await evaluate(`layerApp.dispatch({ type: 'select_brush', id: 8 })`);
    await evaluate(`if (layerApp.app.state().brush_changed) layerApp.dispatch({ type: 'invoke', command: 'reset_brush' })`);
    await settle();
    await waitFor(`document.querySelector('#brush-settings-panel')?.classList.contains('brush-settings-phone')`, "Phone viewport switches to bottom sheet");
    const phoneRect = await evaluate(`(() => {
      const r = document.querySelector('#brush-settings-panel').getBoundingClientRect();
      return { top: r.top, height: r.height, vh: window.innerHeight };
    })()`);
    assert.ok(phoneRect.top > phoneRect.vh * 0.4, `${theme}: phone bottom sheet leaves canvas exposed above (${JSON.stringify(phoneRect)})`);
    await shot(`brush-settings-phone-tip-${labelTheme}.png`);

    await clickCenter('[data-brush-settings="close"]');
    await waitFor(`!document.querySelector('#brush-settings-panel')`, "Close button closes Brush Settings");

    await call("Emulation.setTouchEmulationEnabled", { enabled: false });
    await call("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
    await settle();
    await clickCenter('[data-brush-id="8"]');
    await waitFor(`Boolean(document.querySelector('#brush-settings-panel'))`, "Tapping selected brush reopens Brush Settings");
    await clickCenter('[data-brush-section="tip"]');
    await pressKey("Escape", "Escape", 27);
    await waitFor(`!document.querySelector('#brush-settings-panel')`, "Esc closes focused Brush Settings");
  }

  console.log("PASS: Web floating Brush Settings, 64 px preview strip, own brushes, narrow chip row and phone bottom sheet");
}
