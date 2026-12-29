export const guarded = `(() => { const event = new Event('beforeunload', {cancelable: true}); window.dispatchEvent(event); return event.defaultPrevented; })()`;
export const gallerySettled = `!document.getElementById('launch') && Boolean(document.querySelector('.ctk-a11y [role="region"]:not([aria-busy="true"])'))`;
export const control = pattern => `(() => {
  const found = [...document.querySelectorAll('.ctk-a11y [aria-label]')].find(element => ${pattern}.test(element.getAttribute('aria-label')));
  if (!found) return null;
  const {x, y, width, height} = found.getBoundingClientRect();
  return width > 0 && [x + width / 2, y + height / 2];
})()`;
export async function pressAt(cdp, [x, y]) {
  const mouse = params => cdp.call('Input.dispatchMouseEvent', {x, y, button: 'left', clickCount: 1, ...params});
  await mouse({type: 'mouseMoved', button: 'none'});
  await mouse({type: 'mousePressed', buttons: 1});
  await new Promise(resolve => setTimeout(resolve, 60));
  await mouse({type: 'mouseReleased', buttons: 0});
}
export async function openDrawing(cdp) {
  const shown = async pattern => {
    for (const start = performance.now(); performance.now() - start < 90000;) {
      const at = await cdp.evaluate(control(pattern));
      if (at) return at;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw Error(`${pattern} never showed`);
  };
  await cdp.evaluate(`document.querySelector('.ctk-a11y [role=button]').focus(); document.activeElement.blur()`);
  await shown(/^(?:Drawing canvas|New(?: drawing)?)$/);
  const open = await cdp.evaluate(control(/^Drawing canvas$/));
  if (open) return open;
  while (!await cdp.evaluate(gallerySettled)) await new Promise(resolve => setTimeout(resolve, 100));
  await pressAt(cdp, await shown(/^New(?: drawing)?$/));
  await pressAt(cdp, await shown(/^Create$/));
  return shown(/^Drawing canvas$/);
}
