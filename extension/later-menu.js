// reIDM Integration — *Download later*, for the dialog and the grabber: the user's own queues, if there
// are any, in a small list over the button. A plain script, as both pages are.

/** `pick(queue)` is called with a queue's number, or without one for *Download Later*. Returns the function
 *  that sets the queues (`[{id, name}]`). */
globalThis.laterMenu = (button, pick) => {
  const plain = button.textContent;
  const menu = document.createElement('div');
  menu.className = 'queues';
  menu.setAttribute('role', 'menu');
  menu.hidden = true;
  menu.style.cssText = 'position:fixed;z-index:5;padding:4px;border:1px solid var(--line);border-radius:8px;background:var(--bg);box-shadow:0 6px 20px rgba(0,0,0,.25);max-height:220px;max-width:280px;overflow:auto';
  document.body.append(menu);
  let queues = [];
  const close = () => (menu.hidden = true);

  button.addEventListener('click', (ev) => {
    if (!queues.length) return pick();
    ev.stopPropagation();
    menu.hidden = !menu.hidden;
    if (menu.hidden) return;
    const r = button.getBoundingClientRect();
    menu.style.bottom = `${window.innerHeight - r.top + 4}px`;
    menu.style.left = `${Math.max(4, Math.min(r.left, window.innerWidth - menu.offsetWidth - 4))}px`;
    menu.firstChild.focus();
  });
  document.addEventListener('click', close);
  menu.addEventListener('keydown', (ev) => {
    const items = [...menu.children];
    const at = items.indexOf(document.activeElement);
    if (ev.key === 'Escape') {
      close();
      button.focus();
    } else if (ev.key === 'ArrowDown') items[(at + 1) % items.length].focus();
    else if (ev.key === 'ArrowUp') items[(at - 1 + items.length) % items.length].focus();
    else return;
    // Escape would otherwise cancel the download the dialog asks about.
    ev.preventDefault();
    ev.stopPropagation();
  });

  return (list) => {
    queues = Array.isArray(list) ? list : [];
    close();
    button.textContent = queues.length ? `${plain}…` : plain;
    menu.replaceChildren(...[{ name: 'Download Later' }, ...queues].map((q) => {
      const b = document.createElement('button');
      b.setAttribute('role', 'menuitem');
      b.textContent = q.name;
      b.style.cssText = 'display:block;width:100%;border:0;background:none;color:var(--fg);text-align:left;padding:6px 10px;font:inherit;cursor:pointer;white-space:nowrap;overflow:hidden;text-overflow:ellipsis';
      b.addEventListener('click', () => {
        close();
        pick(q.id);
      });
      return b;
    }));
  };
};
