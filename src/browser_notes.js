// Comments on a page, the part that lives in the page: pins, the outline under the pointer,
// regions and drawings. It runs in someone else's document, so it touches nothing of theirs: one
// host element with a closed shadow root, styles through a constructed sheet and nodes made by
// hand (a strict content policy blocks inline styles and markup strings), and one unlisted
// property on the document that `remove` takes away again. What people write stays in Molly; the
// page only ever sees numbers. Molly sends the whole state with `apply` and waits on `next`.
(function (doc, key, look) {
  const win = doc.defaultView;
  if (doc[key]) doc[key].remove();
  const NS = 'http://www.w3.org/2000/svg';
  const PIN = 24;
  const MAX_POINTS = 240;
  const MAX_STROKES = 40;
  const gone = new AbortController();
  const on = (target, type, run, more) => target.addEventListener(type, run, { signal: gone.signal, ...more });

  // ---- What goes back to Molly ----
  let queue = [];
  let waiter = null;
  const flush = () => {
    if (!waiter || !queue.length) return;
    const give = waiter;
    waiter = null;
    give(queue.splice(0));
  };
  const emit = (event) => {
    // Only the latest place of a pin, and the latest pin under the pointer, matter.
    if (event.t === 'where' || event.t === 'over') queue = queue.filter((e) => e.t !== event.t || e.id !== event.id && event.t === 'where');
    if (queue.length < 200) queue.push(event);
    flush();
  };
  const next = () => new Promise((give) => {
    if (waiter) waiter([]);
    waiter = give;
    flush();
  });

  // ---- Our corner of the page ----
  const host = doc.createElement('div');
  host.style.cssText = ['all:initial', 'display:block', 'position:absolute', 'left:0', 'top:0', 'width:0', 'height:0',
    'overflow:visible', 'pointer-events:none', 'direction:ltr', 'z-index:2147483647'].map((s) => s + ' !important').join(';');
  const root = host.attachShadow({ mode: 'closed' });
  const sheet = new win.CSSStyleSheet();
  sheet.replaceSync(`
    .all { position: absolute; left: 0; top: 0; width: 0; height: 0; }
    .layer { position: fixed; inset: 0; pointer-events: auto; cursor: crosshair; touch-action: none; user-select: none; }
    .use .layer { display: none; }
    .box { position: absolute; left: 0; top: 0; box-sizing: border-box; pointer-events: none; border-radius: 4px; }
    .hover, .lit { border: 2px solid ${look.ink}; background: ${look.tint}; }
    .wide { background: none; }
    .region { border: 2px solid ${look.ink}; }
    .drag { border: 2px solid ${look.ink}; box-shadow: 0 0 0 200vmax ${look.dim}; }
    svg { position: absolute; left: 0; top: 0; overflow: visible; pointer-events: none; }
    polyline { fill: none; stroke: ${look.ink}; stroke-width: 3px; stroke-linecap: round; stroke-linejoin: round; vector-effect: non-scaling-stroke; }
    .pin { all: unset; position: absolute; left: 0; top: 0; box-sizing: border-box; width: ${PIN}px; height: ${PIN}px; pointer-events: auto; cursor: default;
      border-radius: 12px 12px 12px 3px; transform-origin: 0 100%; background: ${look.ink}; color: ${look.number}; box-shadow: 0 0 0 1.5px ${look.ring}, ${look.shadow};
      font: 600 12px/${PIN}px -apple-system, system-ui, sans-serif; font-variant-numeric: tabular-nums; text-align: center; user-select: none;
      transition: scale 140ms cubic-bezier(.2,.8,.2,1); animation: drop 200ms cubic-bezier(.2,.8,.2,1); }
    .pin.down { border-radius: 3px 12px 12px 12px; transform-origin: 0 0; }
    .pin.left { border-radius: 12px 12px 3px 12px; transform-origin: 100% 100%; }
    .pin.down.left { border-radius: 12px 3px 12px 12px; transform-origin: 100% 0; }
    .pin.lit { background: ${look.ink}; border: 0; scale: 1.18; z-index: 1; }
    .pin:active { scale: 1.08; }
    .still .pin { transition: none; animation: none; }
    [hidden] { display: none !important; }
    .shoot .layer, .shoot .box, .shoot .pin, .shoot svg:not(.keep) { visibility: hidden; }
    @keyframes drop { from { scale: .4; opacity: 0; } }
    @media (prefers-reduced-motion: reduce) { .pin { transition: none; animation: none; } }
    @media (forced-colors: active) { .pin, .box { forced-color-adjust: none; } }`);
  root.adoptedStyleSheets = [sheet];
  const node = (name, parent) => {
    const e = doc.createElement('div');
    e.className = name;
    parent.appendChild(e);
    return e;
  };
  const all = node('all', root);
  const layer = node('layer', all);
  const marksAt = node('all', all);
  const hover = node('box hover', all);
  const lit = node('box lit', all);
  const drag = node('box drag', all);
  const pinsAt = node('all', all);
  hover.hidden = lit.hidden = drag.hidden = true;

  // The top layer keeps the pins over the page's own dialogs. Outside an open modal dialog
  // everything is inert, so they move in with it.
  let homes = 0;
  const home = () => {
    const modal = [...doc.querySelectorAll('dialog[open]')].filter((d) => d.matches(':modal')).pop();
    const parent = modal || doc.documentElement;
    if (host.parentNode === parent || homes > 40) return;
    homes++;
    parent.appendChild(host);
    if (host.showPopover) {
      host.setAttribute('popover', 'manual');
      host.showPopover();
    }
  };
  // The page's own handlers never hear what happens on ours.
  for (const type of ['pointerdown', 'pointerup', 'pointermove', 'mousedown', 'mouseup', 'mousemove', 'click', 'dblclick', 'auxclick',
    'touchstart', 'touchend', 'touchmove', 'wheel', 'pointerover', 'mouseover', 'pointerout', 'mouseout']) {
    on(host, type, (e) => e.stopPropagation());
  }
  // A press on ours leaves the page's focus, and any menu it has open, alone.
  on(host, 'mousedown', (e) => e.preventDefault());

  // ---- Reading the page ----
  const fold = (s, max) => String(s || '').replace(/\s+/g, ' ').trim().slice(0, max);
  const innerDoc = (el) => {
    try { return el.tagName === 'IFRAME' || el.tagName === 'FRAME' ? el.contentDocument : null; } catch (_) { return null; }
  };
  const at = (x, y) => {
    let from = doc, el = null, ox = 0, oy = 0;
    for (let i = 0; i < 12; i++) {
      const hit = from.elementsFromPoint(x - ox, y - oy).find((e) => e !== host);
      if (!hit || hit === el) break;
      el = hit;
      if (el.shadowRoot) { from = el.shadowRoot; continue; }
      const inner = innerDoc(el);
      if (!inner) break;
      const r = el.getBoundingClientRect();
      ox += r.left + el.clientLeft;
      oy += r.top + el.clientTop;
      from = inner;
    }
    return el && el === el.ownerDocument.documentElement ? el.ownerDocument.body || el : el;
  };
  // One level out, from a shadow tree to its host and from a frame to where it sits.
  const up = (el) => {
    if (el.parentElement) return el.parentElement;
    const from = el.getRootNode();
    return from.host || (from !== doc && from.defaultView && from.defaultView.frameElement) || null;
  };
  // An element's box in the window, through any frames it sits in.
  const boxOf = (el) => {
    const r = el.getBoundingClientRect();
    const b = { x: r.left, y: r.top, w: r.width, h: r.height };
    let d = el.ownerDocument;
    while (d !== doc) {
      const frame = d.defaultView && d.defaultView.frameElement;
      if (!frame) break;
      const f = frame.getBoundingClientRect();
      b.x += f.left + frame.clientLeft;
      b.y += f.top + frame.clientTop;
      d = frame.ownerDocument;
    }
    return b;
  };
  // Whether a point on `el` shows, or is scrolled out of a list or pane it's in.
  const shows = (el, x, y) => {
    for (let e = up(el); e; e = up(e)) {
      if (e === doc.documentElement || e === doc.body) continue;
      const style = win.getComputedStyle(e);
      if (style.overflowX === 'visible' && style.overflowY === 'visible') continue;
      const b = boxOf(e);
      if (x < b.x - 1 || y < b.y - 1 || x > b.x + b.w + 1 || y > b.y + b.h + 1) return false;
    }
    return true;
  };
  const esc = (s) => win.CSS.escape(s);
  const one = (from, css, el) => {
    try { const found = from.querySelectorAll(css); return found.length === 1 && found[0] === el; } catch (_) { return false; }
  };
  // The way back to an element after a reload: exact steps from the nearest unique id, crossing
  // into shadow trees (`>>>`) and frames (`>>|`).
  const pathOf = (el) => {
    const parts = [];
    let cur = el;
    for (let hops = 0; cur && hops < 8; hops++) {
      const from = cur.getRootNode();
      const steps = [];
      for (let e = cur; e; e = e.parentElement) {
        if (e.id && one(from, '#' + esc(e.id), e)) { steps.unshift('#' + esc(e.id)); break; }
        let i = 1;
        for (let p = e.previousElementSibling; p; p = p.previousElementSibling) if (p.localName === e.localName) i++;
        steps.unshift(esc(e.localName) + ':nth-of-type(' + i + ')');
      }
      parts.unshift(steps.join(' > '));
      if (from.host) { cur = from.host; parts.unshift('>>>'); }
      else if (from !== doc && from.defaultView && from.defaultView.frameElement) { cur = from.defaultView.frameElement; parts.unshift('>>|'); }
      else break;
    }
    return parts.join('\n');
  };
  const words = (el, max) => fold(el.textContent, max);
  const anchorOf = (el) => ({ path: pathOf(el), tag: el.localName, text: words(el, 80) });
  const find = (a) => {
    let from = doc, el = null;
    try {
      for (const part of a.path.split('\n')) {
        if (part === '>>>') from = el && el.shadowRoot;
        else if (part === '>>|') from = el && innerDoc(el);
        else el = from && from.querySelector(part);
        if (!from) { el = null; break; }
      }
    } catch (_) { el = null; }
    if (el && el.localName !== a.tag) el = null;
    // The same place with other words in it is likely the next row of a list, not the one that
    // was marked.
    if (el && (!a.text || words(el, 80) === a.text)) return el;
    if (a.text.length > 1) {
      const same = [];
      let left = 3000;
      for (const e of doc.getElementsByTagName(a.tag)) {
        if (!left-- || same.length > 1) break;
        if (words(e, 80) === a.text) same.push(e);
      }
      if (same.length === 1) return same[0];
    }
    // An id, or being the only one of its kind (`main`, `body`), is as good as the words.
    return el && (/#[^>]*$/.test(a.path) || doc.getElementsByTagName(a.tag).length === 1) ? el : null;
  };
  // The shortest selector that finds only `el`, for an agent to look it up in the page or in the
  // code: what the page's makers gave it first (an id, a test's name, a class), its place among
  // its siblings only when none of those will do.
  const selectorOf = (el) => {
    const from = el.getRootNode();
    let below = '';
    for (let e = el, steps = 0; e && steps < 12; e = e.parentElement, steps++) {
      const kind = esc(e.localName), test = e.getAttribute('data-testid');
      const given = [e.id && '#' + esc(e.id), test && '[data-testid="' + esc(test) + '"]', ...[...e.classList].slice(0, 6).map((c) => '.' + esc(c)), ''];
      for (const g of given) if (typeof g === 'string' && one(from, kind + g + below, el)) return kind + g + below;
      const beside = e.parentNode ? [...e.parentNode.children] : [e];
      const alone = beside.every((c) => c === e || c.localName !== e.localName);
      const step = alone ? kind : kind + ':nth-child(' + (beside.indexOf(e) + 1) + ')';
      if (one(from, step + below, el)) return step + below;
      below = ' > ' + step + below;
    }
    return below.slice(3);
  };
  // What the page calls an element: a label made for it, or the words on it if it's a control.
  const nameOf = (el) => {
    const from = el.getRootNode();
    const labels = (el.getAttribute('aria-labelledby') || '').split(/\s+/).map((id) => id && from.getElementById(id)).filter(Boolean);
    const said = [labels.map((l) => l.textContent).join(' '), el.ariaLabel, el.labels && el.labels.length && el.labels[0].textContent, el.alt,
      el.matches('a, button, summary, [role]') && (el.innerText || el.textContent), el.placeholder, el.title];
    for (const s of said) if (typeof s === 'string' && fold(s, 80)) return fold(s, 80);
    return '';
  };
  const ROLES = { a: 'link', button: 'button', summary: 'button', select: 'list', textarea: 'text box' };
  const INPUTS = { checkbox: 'checkbox', radio: 'radio button', button: 'button', submit: 'button', reset: 'button', image: 'button', range: 'slider', file: 'file' };
  const about = (el) => ({
    selector: selectorOf(el),
    role: el.getAttribute('role') || (el.localName === 'input' ? INPUTS[el.type] || 'text box' : ROLES[el.localName]) || '',
    name: nameOf(el),
    text: fold(el.innerText || el.textContent, 160),
  });
  // The words inside a dragged region.
  const wordsIn = (el, b) => {
    const walk = el.ownerDocument.createTreeWalker(el, 4);
    const own = boxOf(el), r0 = el.getBoundingClientRect();
    const dx = own.x - r0.left, dy = own.y - r0.top;
    let out = '';
    for (let i = 0; i < 1500 && out.length < 200; i++) {
      const t = walk.nextNode();
      if (!t) break;
      if (!t.data.trim()) continue;
      const range = el.ownerDocument.createRange();
      range.selectNodeContents(t);
      const r = range.getBoundingClientRect();
      const x = r.left + r.width / 2 + dx, y = r.top + r.height / 2 + dy;
      if (r.width && x >= b.x && x <= b.x + b.w && y >= b.y && y <= b.y + b.h) out += ' ' + t.data;
    }
    return fold(out, 160);
  };

  // ---- Marks ----
  // `id` is Molly's; `mark` numbers the ones made here that Molly hasn't answered yet.
  let marks = [];
  let state = { tool: 'use', open: 0, lit: 0, still: false };
  let made = 0;
  const boxIn = (m, e) => (m.box
    ? { x: e.x + m.box[0] * e.w, y: e.y + m.box[1], w: m.box[2] * e.w, h: m.box[3] }
    : e);
  const move = (el, x, y) => { el.style.translate = `${x}px ${y}px`; };
  const lay = (el, b) => {
    move(el, b.x + win.scrollX, b.y + win.scrollY);
    el.style.width = b.w + 'px';
    el.style.height = b.h + 'px';
    // A tint over most of the window would colour the page itself: the outline is enough.
    el.classList.toggle('wide', b.w * b.h > win.innerWidth * win.innerHeight * 0.4);
  };
  const watched = new Set();
  const watch = (d) => {
    if (watched.has(d)) return;
    watched.add(d);
    // Every scroll, in the page or a pane of it. Watching costs nothing until one happens.
    on(d, 'scroll', tick, { capture: true, passive: true });
    for (const type of ['transitionend', 'animationend', 'load', 'toggle']) on(d, type, tick, { capture: true, passive: true });
    changes.observe(d, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ['class', 'style', 'hidden', 'open'] });
  };
  let frame = 0;
  const tick = () => { if (!frame) frame = win.requestAnimationFrame(() => { frame = 0; place(); }); };
  let looked = 0, later = 0, searched = false;
  const relocate = (m) => {
    // Looking for a lost element reads a lot of the page: a few times a second at most.
    const wait = looked + 300 - win.performance.now();
    if (wait > 0 && m.state === 'gone') {
      if (!later) later = win.setTimeout(() => { later = 0; tick(); }, wait);
      return;
    }
    m.el = find(m.anchor);
    searched = true;
    if (m.el) { watch(m.el.ownerDocument); sizes.observe(m.el); }
  };
  const place = () => {
    if (gone.signal.aborted) return;
    home();
    if (!host.isConnected) return;
    const width = doc.documentElement.clientWidth;
    let glow = null;
    for (const m of marks) {
      if (!m.el || !m.el.isConnected) { m.el = null; relocate(m); }
      let now = 'gone', b = null, x = 0, y = 0;
      if (m.el) {
        const e = boxOf(m.el);
        b = boxIn(m, e);
        x = b.x + m.at[0] * b.w;
        y = b.y + m.at[1] * b.h;
        now = e.w > 0 && e.h > 0 && shows(m.el, x, y) ? 'here' : 'hidden';
      }
      const here = now === 'here';
      m.pin.hidden = !here;
      if (m.svg) m.svg.hidden = !here;
      if (m.edge) m.edge.hidden = !here;
      if (here) {
        const px = x + win.scrollX, py = y + win.scrollY;
        // At the page's edges the pin turns, so its number is never cut off.
        const left = px + PIN + 2 > width, down = py < PIN + 2;
        m.pin.classList.toggle('left', left);
        m.pin.classList.toggle('down', down);
        move(m.pin, left ? px - PIN : px, down ? py : py - PIN);
        if (m.svg) {
          lay(m.svg, b);
          m.svg.setAttribute('width', b.w);
          m.svg.setAttribute('height', b.h);
        }
        if (m.edge) lay(m.edge, b);
        if (m.id && (m.id === state.lit || m.id === state.open && !state.lit) || !m.id) glow = m.edge || m.svg ? null : b;
      }
      const at = here ? [b.x, b.y, b.w, b.h, x, y].map((v) => Math.round(v * 10) / 10) : null;
      const same = m.state === now && (m.id !== state.open || String(at) === String(m.told));
      if (m.id && !same) {
        m.told = at;
        emit({ t: 'where', id: m.id, state: now, at });
      }
      m.state = now;
    }
    if (searched) { looked = win.performance.now(); searched = false; }
    lit.hidden = !glow;
    if (glow) lay(lit, glow);
    if (hovered && !hover.hidden) hovered.isConnected ? lay(hover, boxOf(hovered)) : point(null);
  };
  const changes = new win.MutationObserver((list) => { if (list.some((c) => c.target !== host)) tick(); });
  const sizes = new win.ResizeObserver(tick);

  const line = (points) => {
    const p = doc.createElementNS(NS, 'polyline');
    const twice = points.length === 1 ? [points[0], [points[0][0] + 1e-4, points[0][1]]] : points;
    p.setAttribute('points', twice.map((q) => q.join(',')).join(' '));
    return p;
  };
  const dress = (m) => {
    if (!m.pin) {
      m.pin = doc.createElement('button');
      m.pin.tabIndex = -1;
      pinsAt.appendChild(m.pin);
      on(m.pin, 'click', () => { if (m.id) emit({ t: 'press', id: m.id }); });
      on(m.pin, 'pointerdown', (e) => e.stopPropagation());
      on(m.pin, 'pointerenter', () => { point(null); if (m.id) emit({ t: 'over', id: m.id }); });
      on(m.pin, 'pointerleave', () => { if (m.id) emit({ t: 'over', id: 0 }); });
    }
    if (m.kind === 'region' && !m.edge) m.edge = node('box region', marksAt);
    if (m.strokes.length || m.svg) {
      if (!m.svg) {
        m.svg = doc.createElementNS(NS, 'svg');
        m.svg.setAttribute('viewBox', '0 0 1 1');
        m.svg.setAttribute('preserveAspectRatio', 'none');
        marksAt.appendChild(m.svg);
      }
      m.svg.replaceChildren(...m.strokes.map(line));
    }
    m.pin.className = 'pin' + (m.id === state.lit || m.id === state.open || !m.id ? ' lit' : '');
    m.pin.textContent = String(m.n);
    m.pin.setAttribute('aria-label', 'Comment ' + m.n);
  };
  const undress = (m) => {
    for (const e of [m.pin, m.svg, m.edge]) if (e) e.remove();
  };
  const report = (m) => {
    const e = boxOf(m.el), b = boxIn(m, e);
    return {
      t: 'mark', mark: m.mark, kind: m.kind, anchor: m.anchor, about: m.about, at: m.at, box: m.box, strokes: m.strokes,
      where: [b.x, b.y, b.w, b.h, b.x + m.at[0] * b.w, b.y + m.at[1] * b.h],
    };
  };
  const add = (kind, el, spot, box, strokes) => {
    // One waiting mark at a time: a second click moves it.
    marks = marks.filter((m) => m.id || (undress(m), false));
    const m = { id: 0, mark: ++made, n: marks.length + 1, kind, el, anchor: anchorOf(el), about: about(el), at: spot, box, strokes: strokes || [], state: 'here' };
    if (box) {
      const inside = wordsIn(el, boxIn(m, boxOf(el)));
      m.about.text = inside;
    }
    watch(el.ownerDocument);
    sizes.observe(el);
    marks.push(m);
    dress(m);
    tick();
    emit(report(m));
  };
  const tight = (b) => {
    let el = at(b.x + b.w / 2, b.y + b.h / 2) || doc.body || doc.documentElement;
    for (;;) {
      const e = boxOf(el);
      if (e.w > 0 && e.x <= b.x + 1 && e.y <= b.y + 1 && e.x + e.w >= b.x + b.w - 1 && e.y + e.h >= b.y + b.h - 1) return el;
      const out = up(el);
      if (!out) return doc.body || el;
      el = out;
    }
  };
  // Kept to the element around it: across with its width, down from its top, as text flows.
  const held = (el, b) => {
    const e = boxOf(el);
    const w = e.w || 1;
    return [(b.x - e.x) / w, b.y - e.y, b.w / w, b.h];
  };

  // ---- The pointer ----
  let hovered = null, start = null, points = null, ink = null;
  const point = (el) => {
    hovered = el;
    hover.hidden = !el;
    if (el) lay(hover, boxOf(el));
  };
  const span = (e) => {
    const x0 = start.x - win.scrollX, y0 = start.y - win.scrollY;
    return { x: Math.min(x0, e.clientX), y: Math.min(y0, e.clientY), w: Math.abs(e.clientX - x0), h: Math.abs(e.clientY - y0) };
  };
  const stop = () => {
    start = points = null;
    drag.hidden = true;
    if (ink) { ink.remove(); ink = null; }
  };
  on(layer, 'pointerdown', (e) => {
    if (e.button !== 0) return;
    layer.setPointerCapture(e.pointerId);
    start = { x: e.clientX + win.scrollX, y: e.clientY + win.scrollY };
    if (state.tool === 'draw') {
      points = [[start.x, start.y]];
      ink = doc.createElementNS(NS, 'svg');
      ink.setAttribute('width', 1);
      ink.setAttribute('height', 1);
      marksAt.appendChild(ink);
      ink.replaceChildren(line(points));
    }
  });
  on(layer, 'pointermove', (e) => {
    if (!start) {
      if (state.tool === 'note') point(at(e.clientX, e.clientY));
      return;
    }
    if (points) {
      const last = points[points.length - 1], x = e.clientX + win.scrollX, y = e.clientY + win.scrollY;
      if (Math.hypot(x - last[0], y - last[1]) < 2) return;
      points.push([x, y]);
      ink.replaceChildren(line(points));
      return;
    }
    const b = span(e);
    if (drag.hidden && b.w < 6 && b.h < 6) return;
    point(null);
    drag.hidden = false;
    lay(drag, b);
  });
  on(layer, 'pointerleave', () => { if (!start) point(null); });
  on(layer, 'pointercancel', stop);
  on(layer, 'pointerup', (e) => {
    if (!start) return;
    if (points) {
      // Enough points for the shape, however long the line took to draw.
      const every = Math.ceil(points.length / MAX_POINTS);
      const drawn = points.filter((_, i) => i % every === 0 || i === points.length - 1);
      const b = span(e);
      stop();
      sketch(drawn, b);
      return;
    }
    const b = span(e), dragged = !drag.hidden;
    stop();
    if (dragged && b.w >= 8 && b.h >= 8) {
      const el = tight(b);
      add('region', el, [0, 0], held(el, b));
    } else if (!dragged) {
      const el = at(e.clientX, e.clientY);
      if (!el) return;
      const r = boxOf(el);
      add('element', el, [r.w ? (e.clientX - r.x) / r.w : 0, r.h ? (e.clientY - r.y) / r.h : 0], null);
    }
  });
  const sketch = (drawn) => {
    const onto = (b) => drawn.map(([x, y]) => [(x - win.scrollX - b.x) / (b.w || 1), (y - win.scrollY - b.y) / (b.h || 1)].map((v) => Math.round(v * 1e4) / 1e4));
    // More lines while a comment is open belong to it.
    const m = marks.find((m) => (m.id ? m.id === state.open : true) && m.el && m.box);
    if (m) {
      if (m.strokes.length >= MAX_STROKES) return;
      m.strokes = [...m.strokes, onto(boxIn(m, boxOf(m.el)))];
      dress(m);
      tick();
      emit({ t: 'strokes', id: m.id, mark: m.mark, strokes: m.strokes });
      return;
    }
    const xs = drawn.map((p) => p[0] - win.scrollX), ys = drawn.map((p) => p[1] - win.scrollY);
    const x = Math.min(...xs), y = Math.min(...ys);
    const b = { x, y, w: Math.max(8, Math.max(...xs) - x), h: Math.max(8, Math.max(...ys) - y) };
    const el = tight(b);
    add('drawing', el, [0, 0], held(el, b), [onto(b)]);
  };
  // The page under the layer still scrolls, the pane under the pointer first.
  on(layer, 'wheel', (e) => {
    if (e.ctrlKey) return;
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? win.innerHeight : 1;
    const dx = e.deltaX * unit, dy = e.deltaY * unit;
    for (let el = at(e.clientX, e.clientY); el; el = up(el)) {
      if (el === doc.documentElement || el === doc.body) break;
      const style = win.getComputedStyle(el);
      const can = (flow, d, now, max) => d && /auto|scroll|overlay/.test(flow) && (d < 0 ? now > 0 : now < max - 1);
      if (can(style.overflowY, dy, el.scrollTop, el.scrollHeight - el.clientHeight)
        || can(style.overflowX, dx, el.scrollLeft, el.scrollWidth - el.clientWidth)) {
        e.preventDefault();
        el.scrollBy({ left: dx, top: dy, behavior: 'instant' });
        return;
      }
    }
  }, { passive: false });

  // ---- The keyboard: Molly has the keys and asks for steps ----
  const worth = (el) => {
    if (el === host) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 4 || r.height < 4 || win.getComputedStyle(el).visibility === 'hidden') return false;
    return el.matches('a[href],button,input,select,textarea,summary,img,svg,video,canvas,iframe,[role]')
      || [...el.childNodes].some((n) => n.nodeType === 3 && n.data.trim());
  };
  const step = (way) => {
    let el = hovered && hovered.ownerDocument === doc && hovered.getClientRects().length ? hovered : null;
    if (way === 'out' || way === 'in') {
      const to = el && (way === 'out' ? el.parentElement : [...el.children].find((c) => c.getBoundingClientRect().width > 0));
      if (to && to !== doc.documentElement) el = to;
    } else {
      const walk = doc.createTreeWalker(doc.body || doc.documentElement, 1, (n) => (worth(n) ? 1 : 3));
      if (el) walk.currentNode = el;
      let to = way === 'back' ? walk.previousNode() : walk.nextNode();
      // From nothing, start with what's on screen.
      while (!el && to && to.getBoundingClientRect().bottom < 0) to = walk.nextNode();
      el = to || el;
    }
    if (!el) return null;
    el.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
    point(el);
    return about(el);
  };
  const markStep = () => {
    if (!hovered || !hovered.isConnected) return false;
    add('element', hovered, [0.5, 0.5], null);
    return true;
  };

  // ---- From Molly ----
  const apply = (want) => {
    if (want.tool !== state.tool) { stop(); point(null); }
    state = want;
    all.classList.toggle('use', want.tool === 'use');
    all.classList.toggle('still', !!want.still);
    const keep = new Set();
    marks = want.pins.map((p) => {
      let m = marks.find((m) => (m.id ? m.id === p.id : p.mark && m.mark === p.mark));
      if (!m) m = { el: null, mark: 0, kind: p.kind, anchor: p.anchor, at: p.at, box: p.box, strokes: p.strokes || [], state: '' };
      m.id = p.id;
      m.n = p.n;
      keep.add(m);
      return m;
    }).concat(marks.filter((m) => !m.id && m.mark > (want.seen || 0)));
    const kept = new Set(marks);
    for (const pin of [...pinsAt.children]) if (![...kept].some((m) => m.pin === pin)) pin.remove();
    for (const extra of [...marksAt.children]) if (![...kept].some((m) => m.svg === extra || m.edge === extra) && extra !== ink) extra.remove();
    for (const m of marks) dress(m);
    place();
    return true;
  };
  const settled = () => new Promise((done) => {
    win.requestAnimationFrame(() => win.requestAnimationFrame(done));
    // A page that isn't being drawn may stop giving frames.
    win.setTimeout(done, 250);
  });
  const show = (id) => {
    const m = marks.find((m) => m.id === id);
    if (!m || !m.el) return false;
    const b = boxIn(m, boxOf(m.el));
    const y = b.y + m.at[1] * b.h;
    if (y < 48 || y > win.innerHeight - 160 || !shows(m.el, b.x + m.at[0] * b.w, y)) {
      m.el.scrollIntoView({ block: b.h > win.innerHeight * 0.7 ? 'start' : 'center', inline: 'nearest', behavior: state.still ? 'instant' : 'smooth' });
    }
    return true;
  };
  // Clears our things off the page for its picture, all but the comment's own lines.
  let back = null;
  const shoot = async (id) => {
    const m = id ? marks.find((m) => m.id === id) : null;
    if (id && (!m || !m.el)) return null;
    const W = win.innerWidth, H = win.innerHeight;
    let b = { x: 0, y: 0, w: W, h: H };
    if (m) {
      const r = boxIn(m, boxOf(m.el));
      if (r.y < 0 || r.y + r.h > H || r.x < 0 || r.x + r.w > W) {
        back = [win.scrollX, win.scrollY];
        win.scrollTo({ left: Math.max(0, r.x + win.scrollX - Math.max(0, (W - r.w) / 2)), top: Math.max(0, r.y + win.scrollY - Math.max(0, (H - r.h) / 2)), behavior: 'instant' });
        place();
      }
      if (m.kind === 'region') {
        const now = boxIn(m, boxOf(m.el));
        const x = Math.max(0, now.x), y = Math.max(0, now.y);
        b = { x, y, w: Math.min(W, now.x + now.w) - x, h: Math.min(H, now.y + now.h) - y };
      }
      if (m.svg) m.svg.classList.add('keep');
    }
    all.classList.add('shoot');
    await settled();
    return { clip: [b.x + win.scrollX, b.y + win.scrollY, b.w, b.h], dpr: win.devicePixelRatio || 1 };
  };
  const unshoot = () => {
    all.classList.remove('shoot');
    for (const m of marks) if (m.svg) m.svg.classList.remove('keep');
    if (back) win.scrollTo({ left: back[0], top: back[1], behavior: 'instant' });
    back = null;
    return true;
  };
  const remove = () => {
    if (gone.signal.aborted) return;
    gone.abort();
    changes.disconnect();
    sizes.disconnect();
    win.cancelAnimationFrame(frame);
    win.clearTimeout(later);
    host.remove();
    delete doc[key];
    if (waiter) waiter([]);
  };

  Object.defineProperty(doc, key, { configurable: true, value: Object.freeze({ next, apply, step, mark: markStep, show, shoot, unshoot, remove }) });
  watch(doc);
  on(win, 'resize', tick);
  // Before the page goes into history, so coming back finds it as it was.
  on(win, 'pagehide', remove);
  home();
  return true;
})
