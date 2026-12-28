export const guarded = `(() => { const event = new Event('beforeunload', {cancelable: true}); window.dispatchEvent(event); return event.defaultPrevented; })()`;
export const gallerySettled = `!document.getElementById('launch') && Boolean(document.querySelector('.ctk-a11y [role="region"]:not([aria-busy="true"])'))`;
