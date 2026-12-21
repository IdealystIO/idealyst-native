// The in-page half of `arena measure` (see measure/mod.rs). Injected with
// Page.addScriptToEvaluateOnNewDocument, so it runs before the app's own
// scripts. It collects raw facts (boxes, composited colours, accessible
// names, text) and holds no verdicts: the Rust evaluator judges them.
(() => {
  if (window.__arena) return;

  // `arena live` writes the Robot relay URL into index.html. A measured
  // page that dialled it would take the Robot bridge away from the live
  // client, so the URL reads as unset here and the inline assignment is
  // dropped.
  try {
    Object.defineProperty(window, 'IDEALYST_ROBOT_RELAY_URL', {
      get() { return undefined; },
      set(_) {},
      configurable: false,
    });
  } catch (_) {}

  const start = performance.now();
  let firstMutation = null;
  let lastMutation = start;
  let cls = 0;
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries()) if (!e.hadRecentInput) cls += e.value;
    }).observe({ type: 'layout-shift', buffered: true });
  } catch (_) {}
  new MutationObserver(() => {
    const now = performance.now();
    if (firstMutation === null) firstMutation = now;
    lastMutation = now;
  }).observe(document, { subtree: true, childList: true, attributes: true, characterData: true });

  const SEL = [
    'button', 'a[href]', 'input:not([type=hidden])', 'textarea', 'select',
    '[role=button]', '[role=link]', '[role=checkbox]', '[role=switch]', '[role=radio]',
    '[role=tab]', '[role=menuitem]', '[role=combobox]', '[role=textbox]', '[role=searchbox]',
    '[role=slider]', '[role=option]', '[role=spinbutton]',
  ].join(',');
  const NAV = 'nav,[role=navigation],[role=tablist],[role=menubar],[role=menu]';
  const HEAD = 'h1,h2,h3,h4,h5,h6,[role=heading],legend';
  const FIELD_ROLES = new Set(['textbox', 'searchbox', 'combobox', 'spinbutton']);
  const refs = [];

  // --- colour ------------------------------------------------------------------
  // Parsed colours are cached by their CSS string, and every caller gets
  // its own copy: a caller that scales the alpha (a text under a faded
  // ancestor) once wrote into the cached array and dimmed every later text
  // of the same colour, failing contrast on a page whose text was solid.
  const colours = new Map();
  let ctx = null;
  const colour = (s) => {
    if (!s || s === 'transparent') return [0, 0, 0, 0];
    if (colours.has(s)) return colours.get(s).slice();
    let out;
    const m = s.match(/^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+)(%?))?\s*\)$/);
    if (m) {
      const a = m[4] === undefined ? 1 : parseFloat(m[4]) / (m[5] ? 100 : 1);
      out = [+m[1], +m[2], +m[3], a];
    } else {
      // Any other syntax (oklch, color(), named): let canvas convert it.
      if (!ctx) {
        const c = document.createElement('canvas');
        c.width = c.height = 1;
        ctx = c.getContext('2d', { willReadFrequently: true });
      }
      ctx.clearRect(0, 0, 1, 1);
      ctx.fillStyle = '#000';
      ctx.fillStyle = s;
      ctx.fillRect(0, 0, 1, 1);
      const d = ctx.getImageData(0, 0, 1, 1).data;
      out = [d[0], d[1], d[2], d[3] / 255];
    }
    colours.set(s, out);
    return out.slice();
  };
  const over = (top, bottom) => {
    const a = top[3];
    return [top[0] * a + bottom[0] * (1 - a), top[1] * a + bottom[1] * (1 - a), top[2] * a + bottom[2] * (1 - a), 1];
  };
  const dist = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);

  // Per-call memo: one snapshot asks the same ancestors many times.
  let memo = null;
  const style = (el) => {
    if (!memo) return getComputedStyle(el);
    let s = memo.style.get(el);
    if (!s) { s = getComputedStyle(el); memo.style.set(el, s); }
    return s;
  };
  const withMemo = (f) => (...args) => {
    const outer = memo;
    memo = memo || { style: new Map(), backdrop: new Map(), visible: new Map() };
    try { return f(...args); } finally { memo = outer; }
  };

  // The colour behind el's content: each background from the page down,
  // composited. null when an image or gradient is in the way.
  const backdrop = (el) => {
    if (!el || el.nodeType !== 1) return [255, 255, 255, 1];
    if (memo && memo.backdrop.has(el)) return memo.backdrop.get(el);
    const below = backdrop(el.parentElement);
    let out = below;
    if (below !== null) {
      const cs = style(el);
      if (cs.backgroundImage && cs.backgroundImage !== 'none') out = null;
      else {
        const b = colour(cs.backgroundColor);
        if (b[3] > 0) out = over(b, below);
      }
    }
    if (memo) memo.backdrop.set(el, out);
    return out;
  };

  // --- visibility and geometry -------------------------------------------------
  const cssVisible = (el) => {
    if (!el || el.nodeType !== 1) return true;
    if (memo && memo.visible.has(el)) return memo.visible.get(el);
    const cs = style(el);
    let v = !(cs.display === 'none' || cs.visibility === 'hidden' || cs.visibility === 'collapse'
      || parseFloat(cs.opacity) < 0.05 || el.getAttribute('aria-hidden') === 'true' || el.hasAttribute('inert'));
    if (v) v = cssVisible(el.parentElement);
    if (memo) memo.visible.set(el, v);
    return v;
  };
  const opacity = (el) => {
    let o = 1;
    for (let n = el; n && n.nodeType === 1; n = n.parentElement) o *= parseFloat(style(n).opacity);
    return o;
  };
  // On the page: a box, not hidden by CSS, and not cut away entirely by an
  // ancestor that hides its overflow (a closed accordion). Content scrolled
  // out of a scroll container still counts: it can be scrolled to. Past
  // that scroller only the scroller's own box matters on the axis it
  // scrolls, since scrolling brings the content into it: an idea-ui-layout
  // page scrolls inside a rounded panel that clips, and everything below
  // the panel's edge is still on the page.
  const shown = (el, rect) => {
    rect = rect || el.getBoundingClientRect();
    if (rect.width < 1 || rect.height < 1 || !cssVisible(el)) return false;
    let { top, bottom, left, right } = rect;
    for (let n = el.parentElement; n && n !== document.documentElement; n = n.parentElement) {
      const cs = style(n);
      const hidesX = cs.overflowX === 'hidden' || cs.overflowX === 'clip';
      const hidesY = cs.overflowY === 'hidden' || cs.overflowY === 'clip';
      const scrollsX = /auto|scroll/.test(cs.overflowX);
      const scrollsY = /auto|scroll/.test(cs.overflowY);
      if (!hidesX && !hidesY && !scrollsX && !scrollsY) continue;
      const r = n.getBoundingClientRect();
      if (hidesY && (bottom <= r.top + 0.5 || top >= r.bottom - 0.5)) return false;
      if (hidesX && (right <= r.left + 0.5 || left >= r.right - 0.5)) return false;
      if (scrollsY) { top = r.top; bottom = r.bottom; }
      if (scrollsX) { left = r.left; right = r.right; }
    }
    return true;
  };
  // Page coordinates: the viewport box plus every scroll offset above it,
  // so a box keeps its place while the window or a container scrolls.
  const pageRect = (r, el) => {
    let dx = window.scrollX, dy = window.scrollY;
    for (let n = el && el.parentElement; n && n !== document.body && n !== document.documentElement; n = n.parentElement) {
      dx += n.scrollLeft;
      dy += n.scrollTop;
    }
    return { x: r.left + dx, y: r.top + dy, w: r.width, h: r.height };
  };
  const vpRect = (r) => ({ x: r.left, y: r.top, w: r.width, h: r.height });
  const rangeRect = (node, from, to) => {
    const range = document.createRange();
    if (from === undefined) range.selectNodeContents(node);
    else { range.setStart(node, from); range.setEnd(node, to); }
    return range.getBoundingClientRect();
  };

  // --- names and roles ---------------------------------------------------------
  const clean = (s) => (s || '').replace(/\s+/g, ' ').trim();
  // An element's text with a space between its text nodes. textContent runs
  // sibling spans together ("FF-0001Fiddle Leaf"), which defeats a `\b` in
  // a row pattern, although the page shows the two apart.
  const spacedText = (el) => {
    const parts = [];
    const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) parts.push(n.nodeValue);
    return parts.join(' ');
  };
  const roleOf = (el) => {
    const r = el.getAttribute('role');
    if (r) return r;
    const tag = el.tagName.toLowerCase();
    if (tag === 'button') return 'button';
    if (tag === 'a') return 'link';
    if (tag === 'textarea') return 'textbox';
    if (tag === 'select') return 'combobox';
    if (tag === 'input') {
      const t = (el.getAttribute('type') || 'text').toLowerCase();
      if (t === 'checkbox') return 'checkbox';
      if (t === 'radio') return 'radio';
      if (t === 'range') return 'slider';
      if (t === 'search') return 'searchbox';
      if (t === 'button' || t === 'submit' || t === 'reset') return 'button';
      if (t === 'number') return 'spinbutton';
      return 'textbox';
    }
    return tag;
  };
  const nameOf = (el) => {
    const al = el.getAttribute('aria-label');
    if (clean(al)) return clean(al);
    const lb = el.getAttribute('aria-labelledby');
    if (lb) {
      const t = lb.split(/\s+/).map((id) => document.getElementById(id)).filter(Boolean).map((n) => n.textContent).join(' ');
      if (clean(t)) return clean(t);
    }
    if (el.labels && el.labels.length) {
      const t = Array.from(el.labels).map((l) => l.textContent).join(' ');
      if (clean(t)) return clean(t);
    }
    const tag = el.tagName.toLowerCase();
    if (tag === 'input' || tag === 'textarea' || tag === 'select') return clean(el.getAttribute('title'));
    return clean(el.innerText || el.textContent || el.getAttribute('title'));
  };
  const isState = (el) => ['aria-pressed', 'aria-selected', 'aria-checked'].some((a) => el.getAttribute(a) === 'true')
    || (el.getAttribute('aria-current') && el.getAttribute('aria-current') !== 'false');
  const isDisabled = (el) => !!(el.disabled || el.closest('[aria-disabled=true]'));
  const valueOf = (el) => ('value' in el && typeof el.value === 'string') ? el.value : clean(el.textContent);

  // Visible text runs outside controls, in viewport coordinates, for the
  // label-proximity test.
  const looseTexts = () => {
    const out = [];
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const el = n.parentElement;
      if (!el || !clean(n.nodeValue) || el.closest(SEL) || /^(SCRIPT|STYLE)$/.test(el.tagName)) continue;
      const r = rangeRect(n);
      if (r.width < 1 || r.height < 1 || !shown(el, r)) continue;
      out.push(r);
    }
    return out;
  };
  // A field's label: visible text right above it, to its left on the same
  // line, or drawn over it (a floating label).
  const labelNear = (r, texts) => texts.some((t) => {
    const above = t.bottom <= r.top + 2 && r.top - t.bottom <= 40 && t.left < r.right && t.right > r.left;
    const midT = (t.top + t.bottom) / 2, midR = (r.top + r.bottom) / 2;
    const left = Math.abs(midT - midR) <= 16 && t.right <= r.left + 2 && r.left - t.right <= 48;
    const inside = t.left >= r.left - 1 && t.right <= r.right + 1 && t.top >= r.top - 1 && t.bottom <= r.bottom + 1;
    return above || left || inside;
  });

  const control = (el, texts) => {
    const r = el.getBoundingClientRect();
    const role = roleOf(el);
    const cs = style(el);
    let target = r;
    if (role === 'checkbox' || role === 'radio' || role === 'switch') {
      const lab = el.closest('label');
      if (lab) target = lab.getBoundingClientRect();
    }
    const surface = backdrop(el.parentElement) || [255, 255, 255, 1];
    const bg = colour(cs.backgroundColor);
    const field = FIELD_ROLES.has(role);
    const parentText = clean(el.parentElement && el.parentElement.textContent);
    const ownText = clean(el.textContent);
    return {
      role,
      name: nameOf(el),
      tag: el.tagName.toLowerCase(),
      rect: pageRect(r, el),
      target: vpRect(target),
      bg,
      surface,
      fill: over(bg, surface),
      fg: colour(cs.color),
      nav: !!el.closest(NAV),
      state: !!isState(el),
      field,
      inline: role === 'link' && cs.display === 'inline' && parentText.length > ownText.length + 10,
      label_visible: field && texts ? labelNear(r, texts) : false,
      placeholder: el.getAttribute('placeholder') || '',
      value: field ? valueOf(el) : '',
      disabled: isDisabled(el),
    };
  };

  const shownControls = () => Array.from(document.querySelectorAll(SEL)).filter((el) => shown(el));

  const snapshot = withMemo((opts) => {
    opts = opts || {};
    const texts = [];
    if (opts.texts !== false) {
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      for (let n = walker.nextNode(); n; n = walker.nextNode()) {
        const el = n.parentElement;
        const text = clean(n.nodeValue);
        if (!el || !text || /^(SCRIPT|STYLE|NOSCRIPT)$/.test(el.tagName)) continue;
        const r = rangeRect(n);
        if (r.width < 1 || r.height < 1 || !shown(el, r)) continue;
        const cs = style(el);
        const fg = colour(cs.color);
        fg[3] = fg[3] * opacity(el);
        texts.push({
          text,
          rect: pageRect(r, el),
          fg,
          bg: backdrop(el),
          size: parseFloat(cs.fontSize) || 16,
          weight: parseFloat(cs.fontWeight) || 400,
          disabled: isDisabled(el),
          nav: !!el.closest(NAV),
        });
      }
    }
    const loose = looseTexts();
    return {
      vw: document.documentElement.clientWidth,
      vh: window.innerHeight,
      scroll_width: document.documentElement.scrollWidth,
      controls: shownControls().map((el) => control(el, loose)),
      texts,
      headings: Array.from(document.querySelectorAll(HEAD)).filter((h) => shown(h)).map((h) => clean(h.textContent)),
      dialogs: Array.from(document.querySelectorAll('[role=dialog],[role=alertdialog],dialog[open]'))
        .filter((d) => shown(d)).map((d) => clean(d.innerText)),
      cls,
    };
  });

  // --- finding things to press -------------------------------------------------
  const center = (el) => {
    // Bring it into view vertically (the window and any scroll container),
    // never sideways: a sideways scroll would hide the overflow being tested.
    el.scrollIntoView({ block: 'center', inline: 'nearest' });
    const r = el.getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2, w: r.width, h: r.height };
  };
  const clickTarget = (el) => {
    const role = roleOf(el);
    if ((role === 'checkbox' || role === 'radio' || role === 'switch') && el.tagName === 'INPUT' && !shown(el)) {
      return el.closest('label') || el.parentElement;
    }
    return el;
  };
  const press = (el) => ({ ref: refs.push(clickTarget(el)) - 1 });
  const findControl = withMemo((pattern, avoid) => {
    const re = new RegExp(pattern, 'i');
    const no = avoid ? new RegExp(avoid, 'i') : null;
    const hits = shownControls().filter((c) => {
      const role = roleOf(c);
      if (FIELD_ROLES.has(role) || role === 'checkbox' || role === 'switch' || role === 'radio') return false;
      const n = nameOf(c);
      return re.test(n) && !(no && no.test(n));
    });
    // The page's own control before a navigation item of the same name.
    const el = hits.find((c) => !c.closest(NAV)) || hits[0];
    return el ? Object.assign(press(el), { control: control(el, null) }) : null;
  });
  // Buttons that open more (overflow menus): tried when an action is hidden.
  const menus = withMemo(() => shownControls()
    .filter((c) => /^(true|menu)$/.test(c.getAttribute('aria-haspopup') || '') && c.getAttribute('aria-expanded') !== 'true')
    .map((c) => Object.assign(press(c), { name: nameOf(c) })));
  // Tabs and collapsed sections that reveal more of the page.
  const revealers = withMemo(() => shownControls()
    .filter((c) => {
      const role = roleOf(c);
      if (FIELD_ROLES.has(role) || c.getAttribute('aria-haspopup')) return false;
      if (role === 'tab') return c.getAttribute('aria-selected') !== 'true';
      return c.getAttribute('aria-expanded') === 'false';
    })
    .map((c) => Object.assign(press(c), { name: nameOf(c) })));

  const fieldEls = () => shownControls().filter((el) => FIELD_ROLES.has(roleOf(el)));
  const labelAbove = (el) => {
    const r = el.getBoundingClientRect();
    let best = '', bestGap = 1e9;
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const p = n.parentElement;
      if (!p || !clean(n.nodeValue) || p.closest(SEL)) continue;
      const t = rangeRect(n);
      if (t.width < 1 || !shown(p, t)) continue;
      const above = t.bottom <= r.top + 2 && r.top - t.bottom <= 40 && t.left < r.right && t.right > r.left;
      const left = Math.abs((t.top + t.bottom) / 2 - (r.top + r.bottom) / 2) <= 16 && t.right <= r.left + 2 && r.left - t.right <= 48;
      const gap = above ? r.top - t.bottom : left ? r.left - t.right : 1e9;
      if (gap < bestGap) { bestGap = gap; best = clean(n.nodeValue); }
    }
    return best;
  };
  const matches = (el, ref) => {
    if (ref.value && new RegExp(ref.value, 'i').test(clean(valueOf(el)))) return true;
    if (ref.name) {
      const re = new RegExp(ref.name, 'i');
      return re.test(nameOf(el)) || re.test(labelAbove(el)) || re.test(el.getAttribute('placeholder') || '');
    }
    return false;
  };

  // --- grouping ----------------------------------------------------------------
  const boxed = (a) => {
    const cs = style(a);
    const own = colour(cs.backgroundColor);
    const surf = backdrop(a.parentElement) || [255, 255, 255, 1];
    const filled = own[3] > 0.5 && dist(over(own, surf), surf) > 6;
    const bordered = parseFloat(cs.borderTopWidth) >= 1 && cs.borderTopStyle !== 'none' && colour(cs.borderTopColor)[3] > 0.1;
    return filled || bordered || (cs.boxShadow && cs.boxShadow !== 'none');
  };
  const cards = new Map();
  // A field's group: the last heading before it, and the card (a boxed
  // ancestor holding at least two of the page's fields but not all) around it.
  const sectionKey = (el, all) => {
    let key = 'h:';
    for (const h of document.querySelectorAll(HEAD)) {
      if (!shown(h)) continue;
      if (h.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) key = 'h:' + clean(h.textContent);
    }
    let card = null;
    for (let a = el.parentElement; a && a !== document.body; a = a.parentElement) {
      const n = all.filter((f) => a.contains(f)).length;
      if (n >= all.length) break;
      if (n >= 2 && boxed(a)) { card = a; break; }
    }
    if (card && !cards.has(card)) cards.set(card, cards.size);
    return key + '|c:' + (card ? cards.get(card) : '');
  };
  const seen = new Map();
  // Assign a group to every field not seen yet: by `revealedBy` when a tab
  // or disclosure just brought it into view, else by its heading and card.
  const groupScan = withMemo((refsList, revealedBy) => {
    const all = fieldEls();
    for (const el of all) {
      if (seen.has(el)) continue;
      seen.set(el, revealedBy ? 'r:' + revealedBy : sectionKey(el, all));
    }
    const els = Array.from(seen.keys());
    if (refsList && refsList.length) {
      return refsList.map((ref) => {
        const el = els.find((e) => matches(e, ref));
        return { id: ref.id, found: !!el, key: el ? seen.get(el) : null };
      });
    }
    return els.map((el, i) => ({ id: nameOf(el) || 'field ' + (i + 1), found: true, key: seen.get(el) }));
  });

  // --- the rest ------------------------------------------------------------------
  const locate = withMemo((refsList) => {
    const all = fieldEls();
    return refsList.map((ref) => {
      const el = all.find((e) => matches(e, ref));
      return el
        ? { id: ref.id, found: true, rect: pageRect(el.getBoundingClientRect(), el) }
        : { id: ref.id, found: false };
    });
  });

  const shownTextNodes = () => {
    const out = [];
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const el = n.parentElement;
      if (!el || !clean(n.nodeValue) || /^(SCRIPT|STYLE)$/.test(el.tagName)) continue;
      const r = rangeRect(n);
      if (r.width < 1 || r.height < 1 || !shown(el, r)) continue;
      out.push({ node: n, el, r });
    }
    return out;
  };

  // Each value beside the anchor, shown in full: inside the viewport and
  // not cut off by any ancestor that clips or scrolls its overflow. The
  // anchor is literal text; each value is a regex, so a rubric can accept
  // a value in any format and leave formatting to an item of its own.
  const valuesVisible = withMemo((anchor, values) => {
    const nodes = shownTextNodes();
    const a = nodes.find((n) => n.node.nodeValue.includes(anchor));
    const all = [anchor].concat(values);
    if (!a) return all.map((v) => ({ text: v, found: false }));
    const vw = document.documentElement.clientWidth;
    return all.map((v, k) => {
      const re = k === 0 ? null : new RegExp(v, 'i');
      const find = (t) => {
        if (!re) { const i = t.indexOf(v); return i < 0 ? null : [i, i + v.length]; }
        const m = re.exec(t);
        return m ? [m.index, m.index + m[0].length] : null;
      };
      const hits = nodes.filter((n) => find(n.node.nodeValue));
      if (!hits.length) return { text: v, found: false };
      const near = hits.reduce((b, n) => (Math.abs(n.r.top - a.r.top) < Math.abs(b.r.top - a.r.top) ? n : b));
      const [i, j] = find(near.node.nodeValue);
      const r = rangeRect(near.node, i, j);
      let why = '';
      if (r.left < -0.5 || r.right > vw + 0.5) why = `runs off the ${vw}px screen (x ${Math.round(r.left)}–${Math.round(r.right)})`;
      for (let n = near.el; !why && n && n !== document.documentElement; n = n.parentElement) {
        const cs = style(n);
        if (cs.overflowX === 'visible') continue;
        const c = n.getBoundingClientRect();
        if (r.left < c.left - 0.5 || r.right > c.right + 0.5) {
          why = /auto|scroll/.test(cs.overflowX) ? 'is scrolled out of a sideways-scrolling box' : 'is cut off';
        }
      }
      return { text: v, found: true, visible: !why, rect: vpRect(r), why };
    });
  });

  const firstMatches = withMemo((patterns) => {
    const nodes = shownTextNodes();
    return patterns.map((p) => {
      const re = new RegExp(p, 'i');
      for (const n of nodes) {
        const m = re.exec(n.node.nodeValue);
        if (!m) continue;
        const r = rangeRect(n.node, m.index, m.index + m[0].length);
        return { text: p, found: true, visible: true, rect: pageRect(r, n.el) };
      }
      return { text: p, found: false };
    });
  });

  // Rows drawn (laid out, not hidden), whether or not scrolled into view.
  const countRendered = withMemo((pattern) => {
    const re = new RegExp(pattern, 'i');
    let n = 0;
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let t = walker.nextNode(); t; t = walker.nextNode()) {
      const el = t.parentElement;
      if (!el || !re.test(t.nodeValue)) continue;
      if (el.getClientRects().length === 0 || !cssVisible(el)) continue;
      n++;
    }
    return n;
  });

  const findSearch = withMemo(() => {
    const fields = fieldEls().filter((el) => !isDisabled(el));
    const re = /search|find|filter/i;
    const el = fields.find((f) => roleOf(f) === 'searchbox' || re.test(nameOf(f)) || re.test(f.getAttribute('placeholder') || ''))
      || fields.find((f) => roleOf(f) === 'textbox');
    return el ? press(el) : null;
  });

  // Up to `n` checkboxes that each belong to one list row (a near ancestor
  // holding exactly one row's text): never a "select all" box.
  const rowChecks = withMemo((pattern, n) => {
    const re = new RegExp(pattern, 'i');
    const reG = new RegExp(pattern, 'gi');
    const out = [];
    for (const el of shownControls()) {
      if (roleOf(el) !== 'checkbox' || isDisabled(el)) continue;
      let row = null;
      for (let a = el.parentElement, depth = 0; a && depth < 8; a = a.parentElement, depth++) {
        const text = spacedText(a);
        if (re.test(text)) { row = (text.match(reG) || []).length === 1 ? a : null; break; }
      }
      if (row) out.push(press(el));
      if (out.length >= n) break;
    }
    return out;
  });

  window.__arena = {
    state: () => ({
      ready: document.readyState === 'complete',
      since_start: performance.now() - start,
      since_first: firstMutation === null ? -1 : performance.now() - firstMutation,
      since_last: performance.now() - lastMutation,
      path: location.pathname,
      // Running transitions and finite animations. A colour caught mid-way
      // through a transition (idea-ui's text fades its colour over 0.25 s)
      // reads as faint text and fails contrast it really meets. Endless
      // ones (a spinner) never finish, so they don't count.
      animating: document.getAnimations().filter((a) => {
        if (a.playState !== 'running' || !a.effect) return false;
        return a.effect.getComputedTiming().endTime !== Infinity;
      }).length,
    }),
    snapshot,
    center: (ref) => center(refs[ref]),
    focus: (ref) => { refs[ref].focus(); return true; },
    findControl,
    menus,
    revealers,
    groupScan,
    locate,
    valuesVisible,
    firstMatches,
    countRendered,
    findSearch,
    rowChecks,
    hasNext: withMemo(() => shownControls().some((c) => !FIELD_ROLES.has(roleOf(c)) && /^\s*(next|continue)\b/i.test(nameOf(c)))),
    fieldCount: withMemo(() => fieldEls().length),
    focusRect: withMemo(() => {
      const el = document.activeElement;
      if (!el || el === document.body || el === document.documentElement) return null;
      const r = el.getBoundingClientRect();
      return shown(el, r) ? pageRect(r, el) : { x: 0, y: 0, w: 0, h: 0 };
    }),
    text: () => document.body.innerText,
  };
})();
