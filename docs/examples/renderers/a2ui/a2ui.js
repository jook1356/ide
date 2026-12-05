// A2UI v1.0 renderer for Meninx previews (basic catalog). No dependencies, no inline script.
//
// The agent sends the whole list of A2UI messages as the preview's content
// (`meninx_preview {kind: "a2ui", content: [...]}`); showing the same id again replaces it, and
// this page redraws without a reload (`meninx.preview.onUpdate`). Buttons send their action
// with `meninx.preview.send("a2ui.action", {version: "1.0", action: {...}})`.
//
// Spec: https://github.com/a2ui-project/a2ui/tree/main/specification/v1_0
'use strict';
(() => {
  const ko = (navigator.language || '').toLowerCase().startsWith('ko');
  const T = ko
    ? {
        sending: '에이전트에게 보내는 중…',
        sent: '에이전트에게 보냈어요.',
        failed: '보내지 못했어요: ',
        empty: '보여 줄 화면이 없어요.',
        problems: 'A2UI 메시지 문제',
        close: '닫기',
        filter: '찾기',
      }
    : {
        sending: 'Sending to the agent…',
        sent: 'Sent to the agent.',
        failed: 'Could not send: ',
        empty: 'Nothing to show.',
        problems: 'Problems in the A2UI messages',
        close: 'Close',
        filter: 'Filter',
      };

  const root = document.getElementById('surfaces');
  const statusEl = document.getElementById('status');
  let surfaces = new Map();
  let problems = [];

  // ---- Messages ------------------------------------------------------------------------

  /** The content as a list of messages: an array, `{messages: [...]}`, one message, or JSONL. */
  function messagesOf(content) {
    if (typeof content === 'string') {
      const out = [];
      content.split(/\r?\n/).forEach((line, i) => {
        if (!line.trim()) return;
        try {
          out.push(JSON.parse(line));
        } catch (e) {
          problems.push(`line ${i + 1}: not JSON (${e.message})`);
        }
      });
      return out;
    }
    if (Array.isArray(content)) return content;
    if (content && Array.isArray(content.messages)) return content.messages;
    return content ? [content] : [];
  }

  const KINDS = ['createSurface', 'updateComponents', 'updateDataModel', 'deleteSurface'];

  function apply(content) {
    surfaces = new Map();
    problems = [];
    messagesOf(content).forEach((m, i) => {
      const at = `message ${i + 1}`;
      if (!m || typeof m !== 'object' || Array.isArray(m)) {
        problems.push(`${at}: not an object`);
        return;
      }
      if ('surfaceUpdate' in m || 'beginRendering' in m || 'dataModelUpdate' in m) {
        problems.push(`${at}: an A2UI v0.8 message; this renderer takes v1.0 (createSurface, updateComponents, updateDataModel, deleteSurface)`);
        return;
      }
      if (m.version !== '1.0') problems.push(`${at}: "version" should be "1.0"`);
      const kinds = KINDS.filter((k) => k in m);
      if (kinds.length !== 1) {
        const other = Object.keys(m).filter((k) => k !== 'version');
        problems.push(`${at}: needs exactly one of ${KINDS.join(', ')} (has ${other.join(', ') || 'none'})`);
        return;
      }
      const kind = kinds[0];
      const body = m[kind] || {};
      const sid = body.surfaceId;
      if (typeof sid !== 'string' || !sid) {
        problems.push(`${at}: ${kind} needs a "surfaceId"`);
        return;
      }
      let s = surfaces.get(sid);
      switch (kind) {
        case 'createSurface':
          if (s) problems.push(`${at}: surface "${sid}" exists already (replaced)`);
          s = {
            id: sid,
            catalogId: body.catalogId,
            sendDataModel: body.sendDataModel === true,
            components: new Map(),
            data: body.dataModel && typeof body.dataModel === 'object' ? structuredClone(body.dataModel) : {},
            watchers: [],
          };
          surfaces.set(sid, s);
          addComponents(s, body.components, at);
          break;
        case 'updateComponents':
          if (!s) {
            problems.push(`${at}: no surface "${sid}" (createSurface first)`);
            return;
          }
          addComponents(s, body.components, at);
          break;
        case 'updateDataModel':
          if (!s) {
            problems.push(`${at}: no surface "${sid}" (createSurface first)`);
            return;
          }
          if (!('value' in body)) problems.push(`${at}: updateDataModel needs a "value"`);
          s.data = setAt(s.data, pointer(body.path || '/'), body.value === undefined ? null : structuredClone(body.value));
          break;
        case 'deleteSurface':
          if (!s) problems.push(`${at}: no surface "${sid}"`);
          surfaces.delete(sid);
          break;
      }
    });
  }

  function addComponents(s, list, at) {
    if (!Array.isArray(list)) {
      problems.push(`${at}: "components" should be an array`);
      return;
    }
    list.forEach((c, j) => {
      if (!c || typeof c.id !== 'string' || typeof c.component !== 'string') {
        problems.push(`${at}, component ${j + 1}: needs "id" and "component" (a type name such as "Text")`);
        return;
      }
      s.components.set(c.id, c);
    });
  }

  // ---- Data model (JSON Pointer) ---------------------------------------------------------

  function pointer(p) {
    if (p === '' || p === '/') return [];
    return String(p)
      .replace(/^\//, '')
      .split('/')
      .map((t) => t.replace(/~1/g, '/').replace(/~0/g, '~'));
  }
  const escTok = (t) => String(t).replace(/~/g, '~0').replace(/\//g, '~1');

  /** An absolute path for `p` (relative paths are inside the template item `scope`). */
  function resolve(p, scope) {
    p = String(p);
    if (p.startsWith('/')) return p;
    if (p === '' || p === '.') return scope || '/';
    return (scope && scope !== '/' ? scope : '') + '/' + p;
  }

  function getAt(data, toks) {
    let v = data;
    for (const t of toks) {
      if (v === null || typeof v !== 'object') return undefined;
      v = v[t];
    }
    return v;
  }

  /** `data` with `value` at `toks` (`null` removes it); creates what is missing. */
  function setAt(data, toks, value) {
    if (!toks.length) return value === null ? {} : value;
    if (data === null || typeof data !== 'object') data = {};
    let v = data;
    for (let i = 0; i < toks.length - 1; i++) {
      const t = toks[i];
      if (v[t] === null || typeof v[t] !== 'object') v[t] = /^\d+$/.test(toks[i + 1]) ? [] : {};
      v = v[t];
    }
    const last = toks[toks.length - 1];
    if (value === null) {
      if (Array.isArray(v) && /^\d+$/.test(last)) v.splice(Number(last), 1);
      else delete v[last];
    } else {
      v[last] = value;
    }
    return data;
  }

  // ---- Dynamic values and functions ------------------------------------------------------

  const isObj = (v) => v !== null && typeof v === 'object' && !Array.isArray(v);

  /** A dynamic value: a literal, `{"@path"}` or `{"@call", args}`. */
  function val(dv, ctx) {
    if (isObj(dv)) {
      if ('@path' in dv) return getAt(ctx.s.data, pointer(resolve(dv['@path'], ctx.scope)));
      if ('@call' in dv) return callFn(dv['@call'], dv.args || {}, ctx);
    }
    return dv;
  }
  const str = (v) => (v === undefined || v === null ? '' : typeof v === 'object' ? JSON.stringify(v) : String(v));

  function args(a, ctx) {
    const out = {};
    for (const [k, v] of Object.entries(a || {})) out[k] = Array.isArray(v) ? v.map((x) => val(x, ctx)) : val(v, ctx);
    return out;
  }

  const FUNCTIONS = {
    required: ({ value }) => !(value === undefined || value === null || value === '' || (Array.isArray(value) && !value.length)),
    regex: ({ value, pattern }) => {
      try {
        return new RegExp(String(pattern)).test(str(value));
      } catch {
        return false;
      }
    },
    length: ({ value, min, max }) => {
      const n = Array.isArray(value) ? value.length : str(value).length;
      return (min === undefined || n >= min) && (max === undefined || n <= max);
    },
    numeric: ({ value, min, max }) => {
      const n = typeof value === 'number' ? value : Number(str(value).trim() || NaN);
      return Number.isFinite(n) && (min === undefined || n >= min) && (max === undefined || n <= max);
    },
    email: ({ value }) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(str(value)),
    and: ({ values }) => (values || []).every(Boolean),
    or: ({ values }) => (values || []).some(Boolean),
    not: ({ value }) => !value,
    formatNumber: ({ value, decimals, grouping }) =>
      new Intl.NumberFormat(undefined, {
        minimumFractionDigits: decimals,
        maximumFractionDigits: decimals ?? 20,
        useGrouping: grouping !== false,
      }).format(Number(value)),
    formatCurrency: ({ value, currency, decimals, grouping }) =>
      new Intl.NumberFormat(undefined, {
        style: 'currency',
        currency: String(currency || 'USD'),
        minimumFractionDigits: decimals,
        maximumFractionDigits: decimals,
        useGrouping: grouping !== false,
      }).format(Number(value)),
    formatDate: ({ value, format }) => formatDate(value, format),
    pluralize: (a) => {
      const n = Number(a.value);
      const cat = n === 0 && a.zero !== undefined ? 'zero' : new Intl.PluralRules().select(n);
      return str(a[cat] ?? a.other);
    },
    openUrl: ({ url }) => {
      const u = str(url);
      if (/^https?:\/\//i.test(u)) window.open(u, '_blank', 'noopener');
    },
  };

  function callFn(name, a, ctx) {
    if (name === '@index') {
      if (ctx.index === undefined) return undefined;
      return ctx.index + Number(val(a.offset, ctx) || 0);
    }
    if (name === 'formatString') return formatString(str(val(a.value, ctx)), ctx);
    const f = FUNCTIONS[name];
    if (!f) {
      note(`unknown function "${name}"`);
      return undefined;
    }
    try {
      return f(args(a, ctx));
    } catch (e) {
      note(`${name}: ${e.message}`);
      return undefined;
    }
  }

  /** `${/path}` / `${relative}` in `t` replaced by their values; `\${` stays literal. */
  function formatString(t, ctx) {
    return t.replace(/\\\$\{|\$\{([^}]*)\}/g, (m, p) =>
      m === '\\${' ? '${' : str(getAt(ctx.s.data, pointer(resolve(p.trim(), ctx.scope)))),
    );
  }

  /** A subset of TR35 date patterns (yyyy MM dd HH mm ss, names: MMM MMMM EEE EEEE, a). */
  function formatDate(value, format) {
    const d = value instanceof Date ? value : new Date(str(value));
    if (Number.isNaN(d.getTime())) return str(value);
    if (!format) return d.toLocaleString();
    const pad = (n, w) => String(n).padStart(w, '0');
    const name = (opts) => new Intl.DateTimeFormat(undefined, opts).format(d);
    const h12 = d.getHours() % 12 || 12;
    const parts = {
      yyyy: d.getFullYear(), yy: pad(d.getFullYear() % 100, 2), y: d.getFullYear(),
      MMMM: name({ month: 'long' }), MMM: name({ month: 'short' }), MM: pad(d.getMonth() + 1, 2), M: d.getMonth() + 1,
      dd: pad(d.getDate(), 2), d: d.getDate(),
      EEEE: name({ weekday: 'long' }), EEE: name({ weekday: 'short' }),
      HH: pad(d.getHours(), 2), H: d.getHours(), hh: pad(h12, 2), h: h12,
      mm: pad(d.getMinutes(), 2), m: d.getMinutes(), ss: pad(d.getSeconds(), 2), s: d.getSeconds(),
      a: d.getHours() < 12 ? 'AM' : 'PM',
    };
    return String(format).replace(/'([^']*)'|yyyy|yy|y|MMMM|MMM|MM|M|dd|d|EEEE|EEE|HH|H|hh|h|mm|m|ss|s|a/g, (m, lit) =>
      lit !== undefined ? lit : String(parts[m]),
    );
  }

  // ---- Rendering ---------------------------------------------------------------------------

  const notes = new Set();
  function note(t) {
    notes.add(t);
  }

  /** Run `fn` now and whenever the surface's data changes. Nodes off the page (other tabs, a
   * closed dialog) keep theirs: they come back. New content rebuilds everything. */
  function bind(ctx, node, fn) {
    fn();
    ctx.s.watchers.push(fn);
  }

  function refresh(s) {
    for (const fn of s.watchers.slice()) fn();
  }

  /** Write an input's value back: to the data model when bound to a path. */
  function writeBack(dv, ctx, v) {
    if (isObj(dv) && '@path' in dv) {
      ctx.s.data = setAt(ctx.s.data, pointer(resolve(dv['@path'], ctx.scope)), v);
      refresh(ctx.s);
    }
  }

  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };

  const FLEX = {
    start: 'flex-start', end: 'flex-end', center: 'center', stretch: 'stretch',
    spaceBetween: 'space-between', spaceAround: 'space-around', spaceEvenly: 'space-evenly',
  };

  function build(id, ctx) {
    const c = ctx.s.components.get(id);
    if (!c) {
      const m = el('div', 'missing');
      m.title = `component "${id}" has not arrived`;
      return m;
    }
    if (ctx.path.includes(id) || ctx.path.length > 64) return el('div', 'problem', `component "${id}" contains itself`);
    const cx = { ...ctx, path: [...ctx.path, id] };
    let e;
    try {
      e = (RENDER[c.component] || unknown)(c, cx);
    } catch (err) {
      e = el('div', 'problem', `${c.component} "${id}": ${err.message}`);
    }
    if (typeof c.weight === 'number') {
      e.style.flex = `${c.weight} 1 0`;
      e.style.minWidth = '0';
    }
    const a = c['@accessibility'];
    if (isObj(a)) {
      bind(cx, e, () => {
        if (a.label !== undefined) e.setAttribute('aria-label', str(val(a.label, cx)));
        if (a.description !== undefined) e.title = str(val(a.description, cx));
        if (a.hidden !== undefined) e.setAttribute('aria-hidden', String(!!val(a.hidden, cx)));
      });
      if (a.live) e.setAttribute('aria-live', a.live);
    }
    e.dataset.id = id;
    return e;
  }

  function unknown(c) {
    return el('div', 'problem', `unknown component "${c.component}" (id "${c.id}")`);
  }

  /** Children: a list of ids, or a template `{path, componentId}` drawn once per item. */
  function children(spec, ctx, parent) {
    if (Array.isArray(spec)) {
      for (const id of spec) parent.append(build(String(id), ctx));
      return;
    }
    if (isObj(spec) && typeof spec.path === 'string' && typeof spec.componentId === 'string') {
      const base = resolve(spec.path, ctx.scope);
      let last = null;
      bind(ctx, parent, () => {
        const list = getAt(ctx.s.data, pointer(base));
        const keys = Array.isArray(list) ? list.map((_, i) => String(i)) : isObj(list) ? Object.keys(list) : [];
        const sig = keys.join('\u0000');
        if (sig === last) return;
        last = sig;
        parent.replaceChildren(
          ...keys.map((k, i) => build(spec.componentId, { ...ctx, scope: (base === '/' ? '' : base) + '/' + escTok(k), index: i })),
        );
      });
      return;
    }
    parent.append(el('div', 'problem', '"children" should be a list of ids or {path, componentId}'));
  }

  /** `@checks`: the messages of the conditions that fail. */
  function failing(c, ctx) {
    const checks = Array.isArray(c['@checks']) ? c['@checks'] : [];
    return checks.filter((k) => !val(k.condition, ctx)).map((k) => str(val(k.message, ctx)));
  }

  function field(c, ctx, control) {
    const wrap = el('label', 'field');
    if (c.label !== undefined) {
      const l = el('span', 'label');
      bind(ctx, l, () => (l.textContent = str(val(c.label, ctx))));
      wrap.append(l);
    }
    wrap.append(control);
    const errs = el('div', 'errors');
    let touched = false;
    control.addEventListener('input', () => (touched = true), true);
    control.addEventListener('change', () => (touched = true), true);
    bind(ctx, errs, () => {
      const f = touched ? failing(c, ctx) : [];
      errs.textContent = f.join(' ');
      errs.hidden = !f.length;
    });
    wrap.append(errs);
    return wrap;
  }

  const ICONS = {
    accountCircle: '👤', add: '＋', arrowBack: '←', arrowForward: '→', attachFile: '📎', calendarToday: '📅',
    call: '📞', camera: '📷', check: '✓', close: '✕', delete: '🗑', download: '⬇', edit: '✎', event: '📅',
    error: '⛔', fastForward: '⏩', favorite: '♥', favoriteOff: '♡', folder: '📁', help: '?', home: '⌂',
    info: 'ℹ', locationOn: '📍', lock: '🔒', lockOpen: '🔓', mail: '✉', menu: '☰', moreVert: '⋮',
    moreHoriz: '⋯', notificationsOff: '🔕', notifications: '🔔', pause: '⏸', payment: '💳', person: '👤',
    phone: '📱', photo: '🖼', play: '▶', print: '🖨', refresh: '↻', rewind: '⏪', search: '🔍', send: '➤',
    settings: '⚙', share: '⤴', shoppingCart: '🛒', skipNext: '⏭', skipPrevious: '⏮', star: '★',
    starHalf: '⯪', starOff: '☆', stop: '⏹', upload: '⬆', visibility: '👁', visibilityOff: '🙈',
    volumeDown: '🔉', volumeMute: '🔈', volumeOff: '🔇', volumeUp: '🔊', warning: '⚠',
  };

  const safeUrl = (u) => (/^(https?:|data:image\/|blob:)/i.test(u) || !/^[a-z][a-z0-9+.-]*:/i.test(u) ? u : '');

  const RENDER = {
    Text(c, ctx) {
      const v = c.variant || 'body';
      const e = /^h[1-5]$/.test(v) ? el(v, 'text') : el('p', `text ${v}`);
      bind(ctx, e, () => (e.textContent = str(val(c.text, ctx))));
      return e;
    },
    Image(c, ctx) {
      const e = el('img', `image ${c.variant || 'mediumFeature'}`);
      e.style.objectFit = c.fit === 'scaleDown' ? 'scale-down' : c.fit || 'fill';
      bind(ctx, e, () => {
        e.src = safeUrl(str(val(c.url, ctx)));
        e.alt = str(val(c.description, ctx));
      });
      return e;
    },
    Icon(c, ctx) {
      const e = el('span', 'icon-glyph');
      e.setAttribute('aria-hidden', 'true');
      bind(ctx, e, () => {
        const n = isObj(c.name) && 'svgPath' in c.name ? { svg: str(val(c.name.svgPath, ctx)) } : str(val(c.name, ctx));
        if (typeof n === 'object') {
          const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
          svg.setAttribute('viewBox', '0 0 24 24');
          const p = document.createElementNS('http://www.w3.org/2000/svg', 'path');
          p.setAttribute('d', n.svg);
          svg.append(p);
          e.replaceChildren(svg);
        } else {
          e.textContent = ICONS[n] || '•';
          e.title = n;
        }
      });
      return e;
    },
    Video(c, ctx) {
      const e = el('video');
      e.controls = true;
      bind(ctx, e, () => {
        e.src = safeUrl(str(val(c.url, ctx)));
        if (c.posterUrl !== undefined) e.poster = safeUrl(str(val(c.posterUrl, ctx)));
      });
      return e;
    },
    AudioPlayer(c, ctx) {
      const e = el('figure', 'field');
      e.style.margin = '0';
      const a = el('audio');
      a.controls = true;
      const cap = el('figcaption', 'label');
      e.append(a, cap);
      bind(ctx, e, () => {
        a.src = safeUrl(str(val(c.url, ctx)));
        cap.textContent = str(val(c.description, ctx));
      });
      return e;
    },
    Row: (c, ctx) => flex('row', c, ctx),
    Column: (c, ctx) => flex('column', c, ctx),
    List(c, ctx) {
      const e = el('div', `list ${c.direction === 'horizontal' ? 'horizontal' : 'vertical'}`);
      e.style.alignItems = FLEX[c.align] || 'stretch';
      children(c.children, ctx, e);
      return e;
    },
    Card(c, ctx) {
      const e = el('div', 'card');
      e.append(build(String(c.child), ctx));
      return e;
    },
    Divider(c) {
      return el('hr', `divider ${c.axis === 'vertical' ? 'vertical' : 'horizontal'}`);
    },
    Tabs(c, ctx) {
      const e = el('div', 'tabs');
      const bar = el('div', 'tab-bar');
      const body = el('div');
      const tabs = Array.isArray(c.tabs) ? c.tabs : [];
      const panes = tabs.map((t) => build(String(t.child), ctx));
      const buttons = tabs.map((t, i) => {
        const b = el('button');
        b.type = 'button';
        bind(ctx, b, () => (b.textContent = str(val(t.title, ctx))));
        b.addEventListener('click', () => pick(i));
        return b;
      });
      function pick(i) {
        buttons.forEach((b, j) => b.classList.toggle('on', i === j));
        body.replaceChildren(panes[i] || '');
      }
      bar.append(...buttons);
      e.append(bar, body);
      pick(0);
      return e;
    },
    Modal(c, ctx) {
      const e = el('span');
      const dlg = el('dialog', 'modal');
      const x = el('button', 'a2ui borderless modal-close', '✕');
      x.type = 'button';
      x.title = T.close;
      x.addEventListener('click', () => dlg.close());
      dlg.append(x, build(String(c.content), ctx));
      dlg.addEventListener('click', (ev) => ev.target === dlg && dlg.close());
      const trigger = build(String(c.trigger), ctx);
      trigger.addEventListener('click', () => dlg.showModal());
      e.append(trigger, dlg);
      return e;
    },
    Button(c, ctx) {
      const b = el('button', `a2ui ${c.variant || 'default'}`);
      b.type = 'button';
      b.append(build(String(c.child), ctx));
      bind(ctx, b, () => (b.disabled = failing(c, ctx).length > 0));
      b.addEventListener('click', () => fire(c, ctx));
      return b;
    },
    TextField(c, ctx) {
      const long = c.variant === 'longText';
      const i = el(long ? 'textarea' : 'input');
      if (!long) i.type = c.variant === 'number' ? 'number' : c.variant === 'obscured' ? 'password' : 'text';
      if (c.placeholder !== undefined) bind(ctx, i, () => (i.placeholder = str(val(c.placeholder, ctx))));
      bind(ctx, i, () => {
        if (document.activeElement !== i) i.value = str(val(c.value, ctx));
      });
      i.addEventListener('input', () =>
        writeBack(c.value, ctx, c.variant === 'number' && i.value !== '' ? Number(i.value) : i.value),
      );
      return field({ ...c }, ctx, i);
    },
    CheckBox(c, ctx) {
      const wrap = el('label', 'check');
      const i = el('input');
      i.type = 'checkbox';
      const l = el('span');
      bind(ctx, wrap, () => {
        i.checked = !!val(c.value, ctx);
        l.textContent = str(val(c.label, ctx));
      });
      i.addEventListener('change', () => writeBack(c.value, ctx, i.checked));
      wrap.append(i, l);
      const f = el('div', 'field');
      const errs = el('div', 'errors');
      bind(ctx, errs, () => {
        const m = failing(c, ctx);
        errs.textContent = m.join(' ');
        errs.hidden = !m.length;
      });
      f.append(wrap, errs);
      return f;
    },
    ChoicePicker(c, ctx) {
      const multi = c.variant === 'multipleSelection';
      const chips = c.displayStyle === 'chips';
      const box = el('div', `choices ${chips ? 'chips' : ''}`);
      const filter = c.filterable ? el('input') : null;
      const wrap = el('div', 'field');
      const current = () => {
        const v = val(c.value, ctx);
        return Array.isArray(v) ? v.map(String) : v === undefined || v === null || v === '' ? [] : [String(v)];
      };
      const set = (value, on) => {
        let next = current().filter((x) => x !== value);
        if (on) next = multi ? [...next, value] : [value];
        writeBack(c.value, ctx, next);
      };
      const name = `choice-${Math.random().toString(36).slice(2)}`;
      const options = Array.isArray(c.options) ? c.options : [];
      const items = options.map((o) => {
        const value = String(o.value);
        let node;
        let label;
        if (chips) {
          node = el('button', 'chip');
          node.type = 'button';
          label = node;
          node.addEventListener('click', () => set(value, !current().includes(value)));
        } else {
          node = el('label', 'check');
          const i = el('input');
          i.type = multi ? 'checkbox' : 'radio';
          i.name = name;
          i.addEventListener('change', () => set(value, i.checked));
          label = el('span');
          node.append(i, label);
        }
        bind(ctx, node, () => {
          const on = current().includes(value);
          label.textContent = str(val(o.label, ctx));
          if (chips) node.classList.toggle('on', on);
          else node.querySelector('input').checked = on;
          const q = filter ? filter.value.trim().toLowerCase() : '';
          node.hidden = !!q && !label.textContent.toLowerCase().includes(q);
        });
        return node;
      });
      box.append(...items);
      if (filter) {
        filter.placeholder = T.filter;
        filter.addEventListener('input', () => refresh(ctx.s));
      }
      if (c.label !== undefined) {
        const l = el('span', 'label');
        bind(ctx, l, () => (l.textContent = str(val(c.label, ctx))));
        wrap.append(l);
      }
      if (filter) wrap.append(filter);
      wrap.append(box);
      return wrap;
    },
    Slider(c, ctx) {
      const i = el('input');
      i.type = 'range';
      const min = Number(c.min ?? 0);
      const max = Number(c.max ?? 100);
      i.min = String(min);
      i.max = String(max);
      i.step = c.steps ? String((max - min) / Number(c.steps)) : 'any';
      const shown = el('span', 'slider-value');
      bind(ctx, i, () => {
        const v = Number(val(c.value, ctx) ?? min);
        if (document.activeElement !== i) i.value = String(v);
        shown.textContent = String(v);
      });
      i.addEventListener('input', () => {
        shown.textContent = i.value;
        writeBack(c.value, ctx, Number(i.value));
      });
      const f = field(c, ctx, i);
      f.insertBefore(shown, f.lastChild);
      return f;
    },
    DateTimeInput(c, ctx) {
      const i = el('input');
      const date = c.enableDate === true;
      const time = c.enableTime === true;
      i.type = date && time ? 'datetime-local' : time ? 'time' : 'date';
      const local = (v) => {
        v = str(v);
        if (i.type === 'datetime-local') return v.replace(/(:\d\d)(\.\d+)?(Z|[+-]\d\d:?\d\d)?$/, '$1').slice(0, 19);
        if (i.type === 'date') return v.slice(0, 10);
        const t = v.includes('T') ? v.split('T')[1] : v;
        return t.slice(0, 8).replace(/(Z|[+-].*)$/, '');
      };
      bind(ctx, i, () => {
        if (c.min !== undefined) i.min = local(val(c.min, ctx));
        if (c.max !== undefined) i.max = local(val(c.max, ctx));
        if (document.activeElement !== i) i.value = local(val(c.value, ctx));
      });
      i.addEventListener('change', () => writeBack(c.value, ctx, i.value));
      return field(c, ctx, i);
    },
  };

  function flex(dir, c, ctx) {
    const e = el('div', dir);
    e.style.justifyContent = c.justify === 'stretch' ? 'flex-start' : FLEX[c.justify] || 'flex-start';
    e.style.alignItems = FLEX[c.align] || 'stretch';
    children(c.children, ctx, e);
    if (c.justify === 'stretch') {
      for (const k of e.children) if (!k.style.flex) k.style.flex = '1 1 0';
    }
    return e;
  }

  // ---- Actions -----------------------------------------------------------------------------

  async function fire(c, ctx) {
    const a = c.action || {};
    if (a.functionCall) {
      val(a.functionCall, ctx);
      return;
    }
    const ev = a.event;
    if (!ev || typeof ev.name !== 'string') return;
    const context = {};
    if (Array.isArray(ev.context)) for (const k of ev.context) context[k.key] = val(k.value, ctx);
    else for (const [k, v] of Object.entries(ev.context || {})) context[k] = val(v, ctx);
    const action = {
      name: ev.name,
      surfaceId: ctx.s.id,
      sourceComponentId: c.id,
      timestamp: new Date().toISOString(),
      context,
    };
    if (ev.userMessage !== undefined) action.userMessage = str(val(ev.userMessage, ctx));
    const msg = { version: '1.0', action };
    // A2UI puts the data model in the transport's metadata; Meninx has none, so it rides along.
    if (ctx.s.sendDataModel) msg.dataModel = ctx.s.data;
    status(T.sending);
    try {
      await window.meninx.preview.send('a2ui.action', msg);
      status(T.sent);
    } catch (e) {
      status(T.failed + e.message, true);
    }
  }

  let statusTimer;
  function status(t, error) {
    statusEl.textContent = t;
    statusEl.classList.toggle('error', !!error);
    statusEl.hidden = false;
    clearTimeout(statusTimer);
    statusTimer = setTimeout(() => (statusEl.hidden = true), error ? 8000 : 2500);
  }

  // ---- Page --------------------------------------------------------------------------------

  function draw(content) {
    notes.clear();
    apply(content);
    const out = [];
    for (const s of surfaces.values()) {
      const box = el('section', 'surface');
      box.dataset.surface = s.id;
      if (!s.components.has('root')) problems.push(`surface "${s.id}": no component with id "root"`);
      box.append(build('root', { s, scope: '/', path: [], index: undefined }));
      out.push(box);
    }
    const all = [...problems, ...notes];
    if (all.length) out.unshift(el('div', 'problem', `${T.problems}:\n- ${all.join('\n- ')}`));
    if (!out.length) out.push(el('p', 'empty', T.empty));
    root.replaceChildren(...out);
  }

  async function start() {
    const m = window.meninx;
    if (!m || !m.preview) {
      root.replaceChildren(el('div', 'problem', 'Open this page as a Meninx preview (kind "a2ui").'));
      return;
    }
    m.preview.onUpdate(draw);
    try {
      draw(await m.preview.content());
    } catch (e) {
      root.replaceChildren(el('div', 'problem', e.message));
    }
  }
  start();
})();
