// Runs in the T3 Code page before its own scripts. Headless Chrome has no
// pointer, clipboard or browser windows of its own, so the dashboard has them.
(() => {
  const tell = (kind, value) => tellStatusDisplay(JSON.stringify({ kind, value }));

  let cursor;
  addEventListener('mousemove', (event) => {
    let next = getComputedStyle(event.target).cursor;
    if (next === 'auto') {
      const text = event.target.closest('input, textarea, [contenteditable="true"]');
      next = text ? 'text' : 'default';
    }
    if (next !== cursor) tell('cursor', (cursor = next));
  }, { capture: true, passive: true });

  const copied = (event) => {
    const text = event.clipboardData?.getData('text/plain') || getSelection().toString();
    if (text) tell('copy', text);
  };
  addEventListener('copy', copied);
  addEventListener('cut', copied);
  if (navigator.clipboard) {
    navigator.clipboard.writeText = async (text) => tell('copy', String(text));
    navigator.clipboard.write = async (items) => {
      for (const item of items) {
        if (item.types.includes('text/plain')) {
          tell('copy', await (await item.getType('text/plain')).text());
        }
      }
    };
  }

  window.open = (url) => {
    if (url) tell('open', new URL(url, location.href).href);
    return null;
  };
  addEventListener('click', (event) => {
    const link = event.target.closest?.('a[href]');
    if (!link || event.defaultPrevented) return;
    if (link.target === '_blank' || link.origin !== location.origin) {
      event.preventDefault();
      tell('open', link.href);
    }
  });

  // Browsers paste images as PNG, but Windows gives the dashboard a BMP.
  const webImage = async ({ kind, data }) => {
    const bytes = Uint8Array.from(atob(data), (char) => char.charCodeAt(0));
    const image = new Blob([bytes], { type: kind });
    if (/^image\/(png|jpeg|gif|webp)$/.test(kind)) return image;
    const bitmap = await createImageBitmap(image);
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    canvas.getContext('2d').drawImage(bitmap, 0, 0);
    return canvas.convertToBlob();
  };

  window.pasteFromStatusDisplay = async ({ text, image }) => {
    const clipboardData = new DataTransfer();
    if (text) clipboardData.setData('text/plain', text);
    if (image) {
      const blob = await webImage(image);
      const name = `pasted.${blob.type.split('/')[1]}`;
      clipboardData.items.add(new File([blob], name, { type: blob.type }));
    }
    const target = document.activeElement ?? document.body;
    const paste = new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true });
    // A page that does not handle the paste itself gets the text as typed input.
    if (target.dispatchEvent(paste) && text) document.execCommand('insertText', false, text);
  };
})();
