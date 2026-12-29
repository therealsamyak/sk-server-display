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

  window.pasteFromStatusDisplay = ({ text, image }) => {
    const clipboardData = new DataTransfer();
    if (text) clipboardData.setData('text/plain', text);
    if (image) {
      const bytes = Uint8Array.from(atob(image.data), (char) => char.charCodeAt(0));
      const name = `pasted.${image.kind.split('/')[1]}`;
      clipboardData.items.add(new File([bytes], name, { type: image.kind }));
    }
    const target = document.activeElement ?? document.body;
    const paste = new ClipboardEvent('paste', { clipboardData, bubbles: true, cancelable: true });
    // A page that does not handle the paste itself gets the text as typed input.
    if (target.dispatchEvent(paste) && text) document.execCommand('insertText', false, text);
  };
})();
