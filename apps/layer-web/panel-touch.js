let nextSurface = 0;
export const panelTouchSurface = () => ++nextSurface;

const phases = {pointerdown:'down', pointermove:'move', pointerup:'up', pointercancel:'cancel', lostpointercapture:'cancel'};

function panelTouches({app,applyChange,wake}, type, capture) {
  const contacts = new Map(), claimed = new Set();
  function send(id, phase, contact, time) {
    const reply = app.input({type,...contact,id,phase,time_ns:Math.round(time * 1e6)});
    applyChange(reply.change); wake(); return reply.handled;
  }
  function cancel(event) {
    const time = event?.timeStamp ?? performance.now();
    for (const [id, contact] of contacts) {
      contacts.delete(id);
      send(id,'cancel',contact,time);
      if (claimed.has(contact.surface)) capture?.release(id);
    }
    claimed.clear();
  }
  window.addEventListener('blur',cancel);
  return {
    has: id => contacts.has(id),
    get claimed() { return claimed.size > 0; },
    cancel,
    route(event, owner) {
      const phase = phases[event.type], id = event.pointerId;
      if (event.pointerType !== 'touch' || !phase) return false;
      let contact = contacts.get(id);
      if (phase === 'down') {
        if (!owner || contact) return false;
        contact = {...owner};
      } else if (!contact) return false;
      if (event.type !== 'lostpointercapture' && Number.isFinite(event.clientX) && Number.isFinite(event.clientY)) {
        contact.position = [event.clientX * devicePixelRatio, event.clientY * devicePixelRatio];
      } else if (!contact.position || phase === 'move') return false;
      const ending = phase === 'cancel' || phase === 'up';
      if (phase === 'down') contacts.set(id,contact);
      if (ending) contacts.delete(id);
      const handled = send(id,phase,contact,event.timeStamp);
      if (handled && !claimed.has(contact.surface)) {
        claimed.add(contact.surface);
        if (capture) {
          capture.claim();
          for (const [key, entry] of contacts) if (entry.surface === contact.surface) capture.take(key);
        }
      } else if (phase === 'down' && claimed.has(contact.surface)) capture?.take(id);
      const owned = claimed.has(contact.surface);
      if (ending) {
        if (owned) capture?.release(id);
        if (owned && ![...contacts.values()].some(c => c.surface === contact.surface)) claimed.delete(contact.surface);
      }
      return owned;
    },
    dispose() { cancel(); window.removeEventListener('blur',cancel); }
  };
}

export function colorTouchInput(options) {
  const wheel = {surface:panelTouchSurface()}, touches = panelTouches(options,'color_touch');
  return {route:(event,inside,owner=wheel) => touches.route(event,inside && owner),dispose:touches.dispose};
}

export function layerTouchInput({list,rowAt,cancelNative,...options}) {
  const surface = panelTouchSurface();
  let suppressUntil = 0;
  const touches = panelTouches(options,'layer_touch',{
    claim:cancelNative,
    take(id) { try { list.setPointerCapture(id); } catch {} },
    release(id) { if (list.hasPointerCapture(id)) list.releasePointerCapture(id); }
  });
  const route = event => {
    const row = event.type === 'pointerdown' && !event.target.closest('input') ? rowAt(event.target) : null;
    if (touches.route(event,row == null ? null : {surface,row})) {
      event.preventDefault(); event.stopImmediatePropagation(); suppressUntil = performance.now()+400;
    }
  };
  const scroll = event => { if (touches.claimed && event.cancelable) event.preventDefault(); };
  const click = event => { if (event.pointerType === 'touch' && performance.now()<suppressUntil) { event.preventDefault(); event.stopImmediatePropagation(); } };
  const lost = event => { if (event.target === list && touches.has(event.pointerId)) touches.cancel(event); };
  const types = ['pointerdown','pointermove','pointerup','pointercancel'];
  for (const type of types) list.addEventListener(type,route,true);
  list.addEventListener('touchmove',scroll,{capture:true,passive:false});
  list.addEventListener('click',click,true); list.addEventListener('lostpointercapture',lost,true);
  return {surface,cancel:touches.cancel,dispose() {
    touches.dispose();
    for (const type of types) list.removeEventListener(type,route,true);
    list.removeEventListener('touchmove',scroll,true); list.removeEventListener('click',click,true); list.removeEventListener('lostpointercapture',lost,true);
  }};
}
