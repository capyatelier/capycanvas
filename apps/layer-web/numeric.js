import { composingKey } from "./text-input.js";
export function gestureNumberField({numberField,numeric,label,request,send,gesture,valueOnly=false}) {
  let owner;
  const action=value=>({...owner??request(),operation:{type:"value",value}});
  const number=numberField(numeric,label,value=>send(owner?gesture("move",action(value)):action(value)),valueOnly,valueOnly);
  number.onEditPhase=phase=>{
    if(phase==="down")owner=request();
    const next=action(number.getValue());
    if(phase!=="down")owner=null;
    send(gesture(phase,next));
  };
  if(!number.panel)captureSliderContacts(number);return number;
}
// Native text/range controls around Rust's numeric policy. No expression,
// range-mapping, unit-formatting or rounding rules are duplicated here.
export function createNumberField({ control, label, labels: captions, resolve, errorCaption, onChange, icon, inline = false, widthSamples, valueOnly = false, panel = true, readoutGestures = true }) {
  const node = (tag, cls) => { const el = document.createElement(tag); el.className = cls; return el; };
  const initialCaptions = typeof captions === "function" ? captions(label) : captions;
  const root = node("div", `number-control number-${control.kind}`);
  const header = node("div", "number-header"), labels = node("div", "number-labels");
  const title = node("span", "number-title"); title.textContent = label; title.title = label; labels.append(title);
  const valueButton = node("button", "number-value"); valueButton.type = "button";
  valueButton.setAttribute("aria-label", initialCaptions.edit);
  const entry = node("input", "number-entry"); entry.type = "text"; entry.inputMode = "decimal";
  entry.spellcheck = false; entry.autocomplete = "off"; entry.setAttribute("aria-label", label);
  const valueBox = node("div", "number-value-box"); valueBox.append(valueButton, entry);
  header.append(labels, valueBox); root.append(header);
  const track = node("div", "number-track");
  const slider = node("input", "number-slider"); slider.type = "range"; slider.min = 0; slider.max = 1; slider.step = "any";
  slider.setAttribute("aria-label", label);
  const step = (steps, name, caption) => {
    const button = node("button", "number-step"); button.type = "button"; button.append(icon(name));
    button.setAttribute("aria-label", caption);
    button.addEventListener("click", () => { if (finish()) apply({ type: "step", steps }); });
    return button;
  };
  const minus = step(-1, "minus", initialCaptions.decrease), plus = step(1, "plus", initialCaptions.increase);
  const ranged = control.kind === "slider";
  panel = panel && (ranged || control.kind === "dial") && !inline && !valueOnly;
  const spin = !ranged && !panel, buttonValue = !spin || valueOnly;
  if (panel) root.classList.add('number-panel');
  const dial = panel && !ranged ? node("div", "number-dial-face") : null;
  const samples = () => widthSamples || [control.min, control.max].map(value => resolve({ control, value, operation: { type: "format" } }).text);
  const widest = (list = samples()) => [...list].sort((a, b) => b.length - a.length)[0].replace(/\p{Number}/gu, "8");
  const bound = target => { target.setAttribute("aria-valuemin", control.min * control.scale); target.setAttribute("aria-valuemax", control.max * control.scale); };
  const measures = [];
  if (ranged) { if (panel) track.append(slider); else track.append(minus, slider, plus); root.append(track); }
  else if (dial) {
    dial.tabIndex = 0; dial.title = label;
    dial.setAttribute("role", "slider"); dial.setAttribute("aria-label", label);
    bound(dial);
    root.append(dial);
  }
  else {
    valueBox.classList.add("number-spin"); valueBox.append(minus, plus);
    const sampled=samples();
    entry.size=Math.max(3,...sampled.map(text=>text.length));
    if(!inline&&!valueOnly) {
      const field=node('div','number-spin-field'),measure=node('span','number-measure');
      measure.textContent=widest(sampled);measures.push(measure);
      measure.setAttribute('aria-hidden','true');field.append(entry,measure);valueBox.replaceChildren(field,minus,plus);
    }
  }
  if (inline) {
    root.classList.add("number-inline"); root.title = label;
    labels.remove(); minus.remove(); plus.remove();
    root.replaceChildren(track, valueBox);
    const measure = node("span", "number-measure");
    measure.textContent = widest(); measures.push(measure);
    valueBox.append(measure);
    if (valueOnly) { root.classList.add('number-value-only'); entry.size = 1; }
  }
  let value = control.min, display, presented, editing = false, disabled = false, errorReason = null,showUnits=true,band=null,hint="";
  let scrub = null, suppressClick = false, disposed = false;
  let gesture = false, cancelled = false, heldKey, releaseTimer, releasePointer;
  const finishGesture = (phase = 'up') => {
    clearTimeout(releaseTimer); releaseTimer = null;
    releasePointer?.(); releasePointer = null;
    window.removeEventListener('blur', blurGesture);
    const active=gesture&&!cancelled;
    gesture = cancelled = false; heldKey = null;
    if(active)root.onEditPhase?.(phase);
    if(buttonValue && !editing && !entry.hidden){
      const focused=document.activeElement===entry;
      entry.hidden=true;valueButton.hidden=false;
      if(focused)valueButton.focus();
    }
  };
  const blurGesture = () => scrub ? finishScrub(true) : finishGesture();
  const beginGesture = () => {
    if(releaseTimer)finishGesture();
    if(disabled || gesture)return;
    gesture = true;root.onEditPhase?.('down');window.addEventListener('blur',blurGesture);
  };
  root.addEventListener('pointerdown', e => {
    if(e.button || !(e.target===slider || e.target===dial || e.target.closest('.number-step')))return;
    document.activeElement?.blur?.();
    beginGesture();if(!gesture)return;
    const end = event => {
      if(event.pointerId!==e.pointerId)return;
      if(event.type==='pointercancel')finishGesture('cancel');
      else releaseTimer=setTimeout(()=>finishGesture(),0);
    };
    window.addEventListener('pointerup',end,true);window.addEventListener('pointercancel',end,true);
    releasePointer=()=>{window.removeEventListener('pointerup',end,true);window.removeEventListener('pointercancel',end,true);};
  },true);
  root.addEventListener('lostpointercapture',()=>{if(gesture&&!releaseTimer)finishGesture('cancel');});
  root.addEventListener('keydown',e=>{
    if(e.key==='Escape'&&gesture){
      e.preventDefault();e.stopPropagation();
      if(scrub){finishScrub(true);return;}
      if(!cancelled){root.onEditPhase?.('cancel');cancelled=true;}finish(true);return;
    }
    if((e.target===entry&&['ArrowUp','ArrowDown'].includes(e.key)) || ((e.target===slider||e.target===dial)&&['ArrowLeft','ArrowRight','ArrowUp','ArrowDown','PageUp','PageDown','Home','End'].includes(e.key))){
      if(heldKey&&heldKey!==e.key)finishGesture();
      beginGesture();heldKey=e.key;
    }
  },true);
  root.addEventListener('keyup',e=>{if(e.key===heldKey)finishGesture();},true);
  root.addEventListener('focusout',e=>{if(gesture&&!root.contains(e.relatedTarget)){if(scrub)finishScrub(true);else finishGesture();}});
  function paintBand(fill) {
    if (!ranged) return;
    if (!band) { slider.style.removeProperty?.("--track-bg"); return; }
    const low = Math.max(0, Math.min(1, resolve({ control, value: band[0], operation: { type: "format" } }).fill));
    const high = Math.max(low, Math.min(1, resolve({ control, value: band[1], operation: { type: "format" } }).fill));
    const f = Math.max(0, Math.min(1, fill));
    const solid = "var(--number-fill, var(--accent))";
    const muted = "color-mix(in srgb, var(--number-fill, var(--accent)) 38%, var(--number-track, var(--input)))";
    const trackBg = "var(--number-track, var(--input))";
    const pct = v => `${(v * 100).toFixed(3)}%`;
    const stops = [];
    const seg = (a, b, color) => { if (b > a + 1e-4) stops.push(`${color} ${pct(a)}`, `${color} ${pct(b)}`); };
    const a = Math.min(low, f);
    seg(0, a, solid);
    seg(a, low, trackBg);
    seg(low, high, muted);
    if (f > high) {
      seg(high, f, solid);
      seg(f, 1, trackBg);
    } else {
      seg(high, 1, trackBg);
    }
    slider.style.setProperty("--track-bg", stops.length ? `linear-gradient(to right, ${stops.join(", ")})` : trackBg);
  }
  function show(next) {
    value = next.value; display = next; valueButton.textContent = next.text;
    if (valueOnly) valueBox.querySelector('.number-measure').textContent = next.text;
    if (!editing) entry.value = spin&&showUnits ? next.text : next.edit;
    entry.setAttribute("aria-valuenow", value * control.scale);
    slider.value = next.fill; slider.style.setProperty("--fill", `${next.fill * 100}%`);
    paintBand(next.fill);
    slider.setAttribute("aria-valuetext", next.text);
    if (dial) { dial.style.setProperty("--angle", `${value * control.scale}deg`); dial.setAttribute("aria-valuenow", value * control.scale); dial.setAttribute("aria-valuetext", next.text); }
    minus.disabled = disabled || value <= control.min; plus.disabled = disabled || value >= control.max;
  }
  function clearError() {
    errorReason = null;root.classList.remove("error");entry.removeAttribute("aria-invalid");entry.title = "";
  }
  function apply(operation) {
    if(cancelled || disposed)return true;
    if(operation.type==='expression' && presented!=null && operation.text===presented){clearError();return true;}
    try {
      const next = resolve({ control, value, operation });
      clearError();
      const changed = next.value !== value; show(next); if (changed) onChange(next.value, operation);
      return true;
    } catch (error) {
      const known = error && typeof error === "object" && error.numeric_error != null && typeof error.message === "string";
      errorReason = known ? error.numeric_error : null;
      root.classList.add("error");entry.setAttribute("aria-invalid", "true");entry.title = known ? error.message : String(error);return false;
    }
  }
  function begin() {
    if (disabled) return;
    editing = true; entry.value = display.edit; entry.size = valueOnly ? 1 : Math.min(10, Math.max(3, display.edit.length));
    valueButton.hidden = true; entry.hidden = false; entry.focus(); entry.select();
  }
  function finish(cancel = false) {
    if (!editing) return true;
    if (!cancel && (composingKey({target:entry}) || !apply({ type: "expression", text: entry.value }))) return false;
    editing = false;clearError();
    entry.value = spin&&showUnits ? display.text : display.edit;
    if (buttonValue && !(gesture && heldKey && !cancelled)) { entry.hidden = true; valueButton.hidden = false; }
    return true;
  }
  valueButton.addEventListener("click", e => { if(suppressClick){suppressClick=false;e.preventDefault();}else begin(); });
  function finishScrub(cancel = false) {
    const contact = scrub;if(!contact)return;
    scrub = null;suppressClick = contact.moved;
    if(contact.moved){
      if(cancel){
        value = contact.start;
        if(root.onEditPhase)finishGesture('cancel');else if(!disposed)onChange(value);
      }else finishGesture();
      root.format();
    }
    if(valueButton.hasPointerCapture(contact.id))valueButton.releasePointerCapture(contact.id);
  }
  const wheel = e => {
    if(disabled)return;
    e.preventDefault();e.stopPropagation();
    if(finish())apply({type:'step',steps:-Math.sign(e.deltaY)});
  };
  if(readoutGestures)valueButton.addEventListener('wheel',wheel,{passive:false});
  entry.addEventListener('wheel',wheel,{passive:false});
  if(panel || readoutGestures){
    const scrubTo=e=>{
      if(!panel){apply({type:'position',position:scrub.fill+(scrub.y-e.clientY)/200});return;}
      const pixels=scrub.y-e.clientY;
      if(e.shiftKey!==scrub.fine)Object.assign(scrub,{fine:e.shiftKey,origin:value,base:scrub.last});
      scrub.last=pixels;
      apply({type:'scrub',origin:scrub.origin,pixels:pixels-scrub.base,fine:scrub.fine});
    };
    valueButton.addEventListener('pointerdown',e=>{
      if(e.button || disabled || scrub || (!panel && !['pen','touch'].includes(e.pointerType)) || !finish())return;
      suppressClick=false;scrub={id:e.pointerId,y:e.clientY,start:value,fill:display.fill,origin:value,fine:e.shiftKey,base:0,last:0,moved:false};
      valueButton.setPointerCapture(e.pointerId);
    });
    valueButton.addEventListener('pointermove',e=>{
      if(scrub?.id!==e.pointerId)return;
      if(!scrub.moved && Math.abs(scrub.y-e.clientY)<6)return;
      if(!scrub.moved){scrub.moved=true;beginGesture();}
      e.preventDefault();scrubTo(e);
    });
    valueButton.addEventListener('pointerup',e=>{
      if(scrub?.id!==e.pointerId)return;
      if(scrub.moved)scrubTo(e);
      finishScrub();
    });
    for(const type of ['pointercancel','lostpointercapture'])valueButton.addEventListener(type,()=>finishScrub(true));
    const reset=e=>{
      if(disabled)return;e.preventDefault();finish(true);
      if(gesture)finishGesture();
      if(root.onReset)root.onReset();else if(typeof control.default_value==='number')apply({type:'expression',text:''});
    };
    title.addEventListener('dblclick',reset);
    if(dial){
      dial.addEventListener('wheel',wheel,{passive:false});
      let contact=null;
      const point=e=>{const b=dial.getBoundingClientRect();apply({type:'dial',x:e.clientX-b.x-b.width/2,y:e.clientY-b.y-b.height/2,radius:Math.min(b.width,b.height)/2});};
      dial.addEventListener('pointerdown',e=>{
        if(e.button || disabled || !finish())return;
        e.preventDefault();dial.focus({preventScroll:true});
        contact=e.pointerId;dial.setPointerCapture(e.pointerId);point(e);
      });
      dial.addEventListener('pointermove',e=>{if(contact===e.pointerId){e.preventDefault();point(e);}});
      for(const type of ['pointerup','pointercancel','lostpointercapture'])dial.addEventListener(type,()=>{contact=null;});
      dial.addEventListener('dblclick',reset);
      const dialKey=e=>{
        if(disabled || e.ctrlKey || e.metaKey || e.altKey)return null;
        const stride=e.shiftKey?15:1;
        return {ArrowRight:stride,ArrowUp:stride,ArrowLeft:-stride,ArrowDown:-stride,PageUp:45,PageDown:-45,Home:0}[e.key]??null;
      };
      dial.addEventListener('keydown',e=>{
        const steps=dialKey(e);if(steps==null)return;
        e.preventDefault();e.stopPropagation();
        if(e.key==='Home')reset(e);else if(finish())apply({type:'step',steps});
      });
      dial.addEventListener('keyup',e=>{if(dialKey(e)!=null)e.stopPropagation();});
    }
  }
  entry.addEventListener("focus", () => { editing = true; });
  entry.addEventListener("input", () => { editing = true; });
  entry.addEventListener("blur", () => finish());
  entry.addEventListener("keydown", e => {
    if (e.key === "Enter" || e.key === "Escape") {
      e.preventDefault(); e.stopPropagation();
      if (finish(e.key === "Escape")) { entry.blur(); if (buttonValue) valueButton.focus(); }
    } else if (e.key === "Tab" && !finish()) e.preventDefault();
    else if (spin && ["ArrowUp", "ArrowDown"].includes(e.key)) {
      e.preventDefault(); if (finish()) apply({ type: "step", steps: e.key === "ArrowUp" ? 1 : -1 });
    }
  });
  slider.addEventListener("input", () => { if (finish()) apply({ type: "position", position: Number(slider.value) }); else show(display); });
  root.update = (next,text) => {
    if(!display || next!==value || text!==presented){presented=text;const result=resolve({control,value:next,operation:{type:'format'}});if(text!=null)result.text=result.edit=text;show(result);}
  };
  root.getValue = () => value;
  root.setShowUnits = next => {showUnits=next;show(display);};
  root.setDisabled = next => { if (disabled === next) return; if(next){finishScrub(true);finishGesture('cancel');}disabled = next; entry.disabled = next; valueButton.disabled = next; slider.disabled = next; if (dial) { dial.tabIndex = next ? -1 : 0; dial.setAttribute("aria-disabled", String(next)); } show(display); };
  root.setDescription = text => {
    labels.querySelector('.number-description')?.remove();
    if (text) { const p = node("p", "number-description"); p.textContent = text; labels.append(p); }
  };
  root.relabel = next => {
    label = next;
    const text = typeof captions === "function" ? captions(next) : captions;
    title.textContent = next;
    title.title = hint || next;
    slider.title = hint || next;
    if (inline) root.title = hint || next;
    entry.setAttribute("aria-label", next); slider.setAttribute("aria-label", next);
    if (dial) { dial.title = hint || next; dial.setAttribute("aria-label", next); }
    valueButton.setAttribute("aria-label", text.edit);
    minus.setAttribute("aria-label", text.decrease); plus.setAttribute("aria-label", text.increase);
    if (errorReason != null && errorCaption) entry.title = errorCaption(errorReason);
  };
  root.setBand = next => {
    const same = !band && !next || (band && next && band[0] === next[0] && band[1] === next[1]);
    if (same) return;
    band = next ? [next[0], next[1]] : null;
    if (display) paintBand(display.fill);
  };
  root.setHint = text => {
    const next = text || "";
    if (hint === next) return;
    hint = next;
    const tip = hint || label;
    title.title = tip;
    slider.title = tip;
    if (inline) root.title = tip;
    if (dial) dial.title = tip;
  };
  root.captionSuffix = suffix => { labels.append(suffix); };
  root.trackSuffix = suffix => { root.classList.add("has-track-suffix"); root.append(suffix); };
  root.labelsNode = labels;
  root.titleNode = title;
  root.entry = entry;
  root.valueButton = valueButton;
  root.slider = slider;
  root.format = () => {const result=resolve({control,value,operation:{type:'format'}});if(presented!=null)result.text=result.edit=presented;show(result);};
  root.setControl = next => {
    if (JSON.stringify(next) === JSON.stringify(control)) return;
    control = next;
    const sampled = samples();
    if (spin && !(inline && valueOnly)) entry.size = Math.max(3, ...sampled.map(text => text.length));
    for (const measure of measures) measure.textContent = widest(sampled);
    if (spin) bound(entry);
    if (dial) bound(dial);
    root.format();
  };
  root.apply = apply;
  root.cancelEditing = () => finish(true);
  root.commit = () => finish();
  root.dispose = () => {disposed=true;finishScrub(true);finishGesture('cancel');finish(true);};
  entry.hidden = buttonValue; valueButton.hidden = !buttonValue;
  if (spin) { entry.setAttribute("role", "spinbutton"); bound(entry); }
  root.update(value);
  root.panel = panel;
  if(panel&&ranged)captureSliderContacts(root);
  return root;
}

// Chromium's native range drag does not consistently consume tablet contacts.
// Keep the native keyboard control and capture pointer input on the track,
// mapping positions to the thumb's centre as the native control does.
export function captureSliderContacts(number) {
  const { slider } = number;
  let contact = null, start;
  const pick = e => {
    const b = slider.getBoundingClientRect(), thumb = parseFloat(getComputedStyle(slider).getPropertyValue("--thumb-size")) || 0;
    if (!number.commit()) return false;
    number.apply({ type: "position", position: (e.clientX - b.x - thumb / 2) / Math.max(1, b.width - thumb) });
    return true;
  };
  slider.addEventListener("pointerdown", e => {
    if (e.button || slider.disabled) return;
    e.preventDefault(); e.stopPropagation();
    if (!number.commit()) return;
    start = number.getValue(); pick(e);
    slider.focus({preventScroll:true});
    contact = e.pointerId; slider.setPointerCapture(e.pointerId);
  });
  slider.addEventListener("pointermove", e => { if (contact === e.pointerId) { e.preventDefault(); pick(e); } });
  slider.addEventListener("pointercancel", e => { if (contact === e.pointerId && !number.onEditPhase) number.apply({ type: "value", value: start }); });
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) slider.addEventListener(type, () => { contact = null; });
}
