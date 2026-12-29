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
