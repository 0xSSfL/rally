(() => {
  // Finite page interface for the agent tools. Arguments come from Rust as
  // JSON; the agent never supplies code (there is deliberately no evaluate
  // action). Every action returns JSON text.
  //
  // Token discipline (Playwright-MCP / agent-browser pattern): interactive
  // elements get short stable refs (e1, e2, ...) instead of long CSS
  // selectors, snapshots are compact lines, and actions return only the
  // snapshot *diff* so the model does not re-read the whole page per click.
  //
  // Secret hygiene, honestly scoped: element lines carry no input,
  // textarea, contenteditable or select values at all (their labels come
  // from aria/label/placeholder/name, never their content), and every
  // returned string (url, title, page text, element labels, console,
  // network, frames) passes scrub(), which replaces current sensitive
  // field values, sensitive query/fragment parameter values
  // (session/sid/signature/credential/pass/token/secret/auth/otp/code/…),
  // Bearer/Basic credentials, JWTs, known token prefixes, sensitive
  // key=value pairs and token-like URL path segments. Best-effort, not a
  // guarantee: a secret the page prints in another shape (split, encoded,
  // logged before it was typed, a one-character password) or shows on
  // screen in a screenshot can still reach the agent.
  const a = __RALLY_ARGS__;
  const state = window.__rallyAgent || (window.__rallyAgent = { next: 1, prev: null, prevUrl: '' });
  const visible = el => el.getClientRects().length && getComputedStyle(el).visibility !== 'hidden';
  // Replace current sensitive-field values, URL userinfo passwords,
  // sensitive query/fragment parameter values, Bearer/Basic credentials,
  // JWTs, known token prefixes, sensitive key=value pairs and token-like
  // path segments (keys/shape kept so the agent can still see structure).
  // Mirrors scrubBrowserAgentText in lib/browserAgent.ts plus the field
  // values only the page can see; keep the patterns in sync with that
  // file and CONSOLE_HOOK in browser.rs.
  const SENSITIVE_KEY = /pass(?:word|wd)?|pwd|token|secret|credential|session|signature|cookie|csrf|xsrf|authorization|authentication|api[-_]?key|private[-_]?key|otp|2fa|mfa|cvv|cvc|cc[-_]?|pincode|credit[-_ ]?card|one[-_ ]?time|verification|(?:^|[-_\s:])(?:auth|sid|sig|jwt|key|code|pin)(?:[-_\s:]|$)/i;
  // Computed once per script invocation (the script is re-evaluated per
  // action); scrub() runs per line, so rescanning inputs each time was
  // O(lines x inputs).
  let sensitiveCache = null;
  const sensitiveValues = () => {
    if (sensitiveCache) return sensitiveCache;
    const values = [];
    for (const el of document.querySelectorAll('input,textarea,[contenteditable]:not([contenteditable=false])')) {
      const labelledBy = el.getAttribute('aria-labelledby');
      const hint = [el.type, el.name, el.id, el.getAttribute('autocomplete'),
        el.getAttribute('aria-label'), el.getAttribute('placeholder'),
        labelledBy ? labelledBy.split(/\s+/).map(id => document.getElementById(id)?.textContent || '').join(' ') : '',
        el.labels && el.labels[0] ? el.labels[0].textContent : ''].filter(Boolean).join(' ');
      if (el.type !== 'password' && !SENSITIVE_KEY.test(hint)) continue;
      const value = el.isContentEditable ? el.textContent : el.value;
      if (value && value.length >= 2) values.push(value);
    }
    sensitiveCache = values;
    return values;
  };
  const isPathToken = segment => {
    if (segment.length < 24 || !/^[A-Za-z0-9_-]+$/.test(segment)) return false;
    if (/^[a-f0-9]{32,}$/i.test(segment)) return true;
    const digits = (segment.match(/[0-9]/g) || []).length;
    const upper = /[A-Z]/.test(segment), lower = /[a-z]/.test(segment);
    if (!digits || !(upper || lower)) return false;
    return (upper && lower) || digits / segment.length >= 0.2 || segment.length >= 40;
  };
  const scrub = text => {
    let out = String(text);
    for (const value of sensitiveValues()) out = out.split(value).join('[redacted]');
    out = out.replace(/\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{8,}/gi, '$1 [redacted]');
    out = out.replace(/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/g, '[redacted]');
    out = out.replace(/\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|AIza[A-Za-z0-9_-]{20,})\b/g, '[redacted]');
    out = out.replace(/(\/\/)[^\/@\s:]+:[^\/@\s]+@/g, '$1[redacted]@');
    out = out.replace(/([?&#;])([^=&#;\s]+)=([^&#;\s]*)/g, (match, sep, key) => {
      let name = key;
      try { name = decodeURIComponent(key); } catch { /* keep raw key */ }
      return SENSITIVE_KEY.test(name) ? sep + key + '=[redacted]' : match;
    });
    out = out.replace(/(["']?\b(?:password|passwd|pwd|token|secret|credential|session|sid|signature|authorization|auth|cookie|csrf|xsrf|otp|jwt|api[-_]?key)\b["']?\s*[:=]\s*)(?!(?:Bearer|Basic)\b|\[redacted\])(?:"[^"]*"|'[^']*'|[^\s,;\]}]+)/gi, '$1[redacted]');
    return out.replace(/(^|\/)([A-Za-z0-9_-]{24,})(?=\/|$|[?#\s"'])/g,
      (match, sep, segment) => isPathToken(segment) ? sep + '[redacted]' : match);
  };
  // Element label: aria-label, aria-labelledby, associated <label>,
  // placeholder, name — and text content ONLY for links/buttons, whose
  // text is their caption. A textarea/contenteditable/select/input's
  // content is user data, never a label.
  const label = el => {
    let text = el.getAttribute('aria-label') || '';
    if (!text) {
      const ids = (el.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean);
      text = ids.map(id => document.getElementById(id)?.textContent || '').join(' ');
    }
    if (!text && el.labels && el.labels[0]) text = el.labels[0].textContent || '';
    if (!text) text = el.getAttribute('placeholder') || el.getAttribute('name') || '';
    if (!text && (el.localName === 'a' || el.localName === 'button'
      || el.getAttribute('role') === 'button')) {
      text = el.textContent || '';
    }
    return scrub(text).replace(/\s+/g, ' ').trim().slice(0, 80);
  };
  const refOf = el => {
    if (!el.__rallyRef) el.__rallyRef = 'e' + state.next++;
    return el.__rallyRef;
  };
  const INTERACTIVE = 'a,button,input,textarea,select,[role=button],[contenteditable=true]';
  const elements = () => [...document.querySelectorAll(INTERACTIVE)]
    .filter(visible).slice(0, 100)
    .map(el => {
      const kind = el.localName === 'input' ? 'input[' + (el.type || 'text') + ']' : el.localName;
      // No values, ever: an input's current text (or a select's picked
      // option) may be a credential or other secret the agent has no need
      // to read back. Checked/disabled state is not a value and stays.
      const checked = (el.type === 'checkbox' || el.type === 'radio') && el.checked ? ' checked' : '';
      return refOf(el) + ' ' + kind + ' "' + label(el) + '"' + (el.disabled ? ' disabled' : '') + checked;
    });
  const textLines = max => {
    const seen = new Set(); const lines = []; let chars = 0;
    for (const raw of (document.body?.innerText || '').split('\n')) {
      const line = scrub(raw.replace(/\s+/g, ' ').trim());
      if (!line || seen.has(line)) continue;
      seen.add(line); lines.push(line); chars += line.length + 1;
      if (chars >= max || lines.length >= 120) break;
    }
    return lines;
  };
  const snapshot = () => ({ url: scrub(location.href), title: scrub(document.title), elements: elements(), text: textLines(a.maxText || 6000) });
  const diff = snap => {
    const now = new Set([...snap.elements, ...snap.text]);
    const prev = state.prev;
    state.prev = now; state.prevUrl = snap.url;
    if (!prev) return { url: snap.url, title: snap.title, elements: snap.elements, text: snap.text.join('\n') };
    const added = [...now].filter(line => !prev.has(line)).slice(0, 60);
    const removed = [...prev].filter(line => !now.has(line)).length;
    return { url: snap.url, title: snap.title, changed: added, removed };
  };
  const resolve = target => {
    // Agents often echo refs as "@e3" (Playwright style); accept that.
    if (typeof target === 'string') target = target.replace(/^@/, '');
    if (!target) throw new Error('Missing element ref. Read the page first.');
    if (/^e[1-9][0-9]*$/.test(target)) {
      const el = [...document.querySelectorAll(INTERACTIVE + ',iframe')]
        .find(node => node.__rallyRef === target);
      if (!el || !el.isConnected) {
        throw new Error('Stale ref ' + target + '. Read the page again.');
      }
      return el;
    }
    const el = document.querySelector(target);
    if (!el || !el.isConnected) {
      throw new Error('Element is unavailable. Read the page again.');
    }
    return el;
  };
  const SENSITIVE_HINT = /pass(?:word|wd)?|pwd|token|secret|credential|session|signature|cookie|csrf|xsrf|authorization|authentication|api[-_]?key|private[-_]?key|otp|2fa|mfa|cvv|cvc|cc[-_]?|pincode|pin[-_]?code|credit[-_ ]?card|card[-_ ]?(?:number|code)|verification[-_ ]?code|one[-_ ]?time[-_ ]?code|(?:^|[-_\s:])(?:auth|sid|sig|jwt|key|code|pin)(?:[-_\s:]|$)/i;
  const isSensitive = el => {
    if (!el || el.nodeType !== 1) return false;
    if (el.type === 'password') return true;
    const labelledBy = el.getAttribute && el.getAttribute('aria-labelledby');
    const hint = [el.type, el.name, el.id, el.getAttribute && el.getAttribute('autocomplete'),
      el.getAttribute && el.getAttribute('aria-label'), el.getAttribute && el.getAttribute('placeholder'),
      labelledBy ? labelledBy.split(/\s+/).map(id => document.getElementById(id)?.textContent || '').join(' ') : '',
      el.labels && el.labels[0] ? el.labels[0].textContent : ''].filter(Boolean).join(' ');
    if (SENSITIVE_HINT.test(hint)) return true;
    // Nested target inside a sensitive contenteditable root.
    const rootEl = el.closest && el.closest('[contenteditable]');
    return !!(rootEl && rootEl !== el && isSensitive(rootEl));
  };
  const refuseSensitive = el => {
    if (isSensitive(el)) throw new Error('Refused: sensitive field. The user must enter passwords/codes personally; never ask for or type them.');
  };
  const typeInto = (el, text) => {
    refuseSensitive(el);
    // A real user focuses the field before typing; press-after-fill and
    // form behaviour depend on it.
    if (el.focus) el.focus();
    if (el.isContentEditable) { el.textContent = text; }
    else {
      if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement)
        || (el instanceof HTMLInputElement && ['file', 'hidden', 'submit', 'button', 'checkbox', 'radio', 'image', 'reset'].includes(el.type))) {
        throw new Error('Select a text input or textarea.');
      }
      if (el.readOnly) throw new Error('Input is read only.');
      const setter = Object.getOwnPropertyDescriptor(
        el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype, 'value').set;
      setter.call(el, text);
    }
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };

  // Bounded console capture, installed only from an agent action (which
  // the shell refuses without explicit consent) or by the shell's
  // document-start hook when consent was already on at guest creation —
  // never unconditionally. Disabling consent clears the buffer and sets
  // consoleEnabled=false (shell-side), and push() honours that flag, so
  // nothing is buffered while consent is off. Entries are
  // {id, level, text, ts, textTruncated, source?}; caps 200 entries /
  // 500 chars, overwrites counted in consoleDropped. Keep in sync with
  // CONSOLE_HOOK in browser.rs.
  const installConsole = () => {
    state.consoleEnabled = true;
    if (state.consoleInstalled) return;
    state.consoleInstalled = true;
    state.console = state.console || [];
    state.consoleSeq = state.consoleSeq || 0;
    state.consoleDropped = state.consoleDropped || 0;
    const format = value => {
      if (value instanceof Error) return value.message || String(value);
      if (typeof value === 'string') return value;
      try { return JSON.stringify(value) ?? String(value); } catch { return String(value); }
    };
    const push = (level, args, source) => {
      try {
        if (state.consoleEnabled === false) return;
        const full = scrub(args.map(format).join(' '));
        state.console.push({
          id: 'console_' + (++state.consoleSeq), level,
          text: full.slice(0, 500), ts: Date.now(),
          textTruncated: full.length > 500,
          ...(source && source.url ? { source } : {}),
        });
        while (state.console.length > 200) {
          state.console.shift();
          state.consoleDropped++;
        }
      } catch { /* capture must never break the page */ }
    };
    for (const level of ['debug', 'log', 'info', 'warn', 'error']) {
      const original = console[level];
      if (typeof original !== 'function') continue;
      console[level] = function (...args) { push(level, args); return original.apply(this, args); };
    }
    window.addEventListener('error', event => push('error', [event.message || 'error'],
      event.filename ? {
        url: scrub(event.filename).slice(0, 500),
        line: event.lineno || 0, column: event.colno || 0,
      } : undefined));
    window.addEventListener('unhandledrejection', event => push('error', [event.reason]));
  };
  try { installConsole(); } catch { /* a frozen console is not fatal */ }

  const center = el => {
    const rect = el.getBoundingClientRect();
    return { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2 };
  };
  const mouse = (el, type, bubbles = true) => el.dispatchEvent(
    new MouseEvent(type, { bubbles, cancelable: true, view: window, ...center(el) }));
  const newTransfer = () => {
    try { return new DataTransfer(); } catch {
      // Best-effort stand-in where the constructor is unavailable; handlers
      // that only read types/files still see a shaped object.
      return {
        files: [], items: [], types: [], dropEffect: 'none', effectAllowed: 'all',
        setData() {}, getData() { return ''; }, clearData() {},
      };
    }
  };
  const dragEvent = (el, type, transfer) => {
    let event;
    try {
      event = new DragEvent(type, { bubbles: true, cancelable: true, view: window, dataTransfer: transfer, ...center(el) });
    } catch {
      event = new MouseEvent(type, { bubbles: true, cancelable: true, view: window, ...center(el) });
      Object.defineProperty(event, 'dataTransfer', { value: transfer });
    }
    el.dispatchEvent(event);
  };
  // Files arrive as {name, mime, dataBase64} (Rust caps count and total
  // decoded size; the cap is repeated here as defence in depth). Names are
  // reduced to a basename so a path can never ride along.
  const makeFiles = files => {
    let total = 0;
    return (files || []).map(file => {
      const encoded = String(file.dataBase64 || '');
      total += Math.floor(encoded.length * 3 / 4);
      if (total > 5 * 1024 * 1024) throw new Error('Files are larger than 5 MiB in total.');
      let binary;
      try { binary = atob(encoded); } catch { throw new Error('A file is not valid base64.'); }
      const bytes = new Uint8Array(binary.length);
      for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
      const name = String(file.name || 'file').split(/[\\/]/).pop()
        .replace(/[\u0000-\u001f\u007f]/g, '').slice(0, 255) || 'file';
      const mime = /^[\w.+-]+\/[\w.+-]+$/.test(file.mime || '') ? file.mime : 'application/octet-stream';
      return new File([bytes], name, { type: mime });
    });
  };
  const transferWith = files => {
    const transfer = newTransfer();
    for (const file of files) {
      if (transfer.items && typeof transfer.items.add === 'function') transfer.items.add(file);
      else transfer.files.push(file);
    }
    return transfer;
  };
  const fileSummary = files => files.map(file => ({ name: file.name, size: file.size, type: file.type }));
  const clampInt = (value, fallback, min, max) => {
    const number = Number(value);
    return Number.isFinite(number) ? Math.min(max, Math.max(min, Math.trunc(number))) : fallback;
  };


  const cssEscape = value => (window.CSS && CSS.escape) ? CSS.escape(value) : String(value).replace(/[^a-zA-Z0-9_-]/g, '\\$&');
  const selectorPath = el => {
    const parts = [];
    for (let node = el; node && node.nodeType === 1 && parts.length < 8; node = node.parentElement) {
      let part = node.localName;
      if (node.id) { parts.unshift(part + '#' + cssEscape(node.id)); break; }
      const classes = [...node.classList].slice(0, 3).map(c => '.' + cssEscape(c)).join('');
      part += classes;
      const parent = node.parentElement;
      if (parent) {
        const siblings = [...parent.children].filter(c => c.localName === node.localName);
        if (siblings.length > 1) part += ':nth-of-type(' + (siblings.indexOf(node) + 1) + ')';
      }
      parts.unshift(part);
    }
    return parts.join(' > ');
  };
  const resolveAny = target => {
    if (target && typeof target === 'object' && Number.isFinite(target.x) && Number.isFinite(target.y)) {
      const el = document.elementFromPoint(target.x, target.y);
      if (!el) throw new Error('No element at that point.');
      return el;
    }
    if (typeof target === 'string' && /^@?e[1-9][0-9]*$/.test(target)) return resolve(target);
    const el = document.querySelector(String(target || ''));
    if (!el) throw new Error('Element is unavailable. Read the page again.');
    return el;
  };
  const STYLE_KEYS = ['display','position','width','height','margin','padding','color','backgroundColor','fontFamily','fontSize','fontWeight','lineHeight','letterSpacing','textAlign','border','borderRadius','boxShadow','opacity','flexDirection','justifyContent','alignItems','gap','gridTemplateColumns','overflow','zIndex'];
  const matchedRules = el => {
    const rules = []; let incomplete = false;
    const walk = (list, condition) => {
      for (const rule of list || []) {
        if (rules.length >= 20) { incomplete = true; return; }
        if (rule.styleSheet) { try { walk(rule.styleSheet.cssRules, condition); } catch { incomplete = true; } continue; }
        if (!rule.selectorText && rule.cssRules) {
          const cond = rule.conditionText || (rule.media && rule.media.mediaText) || '';
          if (rule.media && rule.media.mediaText && !matchMedia(rule.media.mediaText).matches) continue;
          walk(rule.cssRules, cond || condition); continue;
        }
        if (!rule.selectorText || !rule.style) continue;
        let hit = false; try { hit = el.matches(rule.selectorText); } catch { continue; }
        if (hit) rules.push({ selector: scrub(rule.selectorText).slice(0, 200),
          declarations: scrub(rule.style.cssText).slice(0, 500), ...(condition ? { condition: scrub(condition).slice(0, 200) } : {}) });
      }
    };
    for (const sheet of document.styleSheets) {
      let list; try { list = sheet.cssRules; } catch { incomplete = true; continue; }
      const before = rules.length; walk(list);
      for (let i = before; i < rules.length; i++) rules[i].sheet = scrub(sheet.href || '(inline <style>)').slice(0, 300);
    }
    return { rules, incomplete };
  };
  const inspectElement = el => {
    const rect = el.getBoundingClientRect();
    const cs = getComputedStyle(el);
    const styles = {}; for (const key of STYLE_KEYS) styles[key] = cs[key];
    const sourceHints = {};
    for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
      for (const attr of ['data-source','data-file','data-component','data-testid']) {
        if (!sourceHints[attr] && node.getAttribute(attr)) sourceHints[attr] = scrub(node.getAttribute(attr)).slice(0, 300);
      }
    }
    const parent = el.parentElement;
    return {
      url: scrub(location.href), title: scrub(document.title),
      selector: scrub(selectorPath(el)), tag: el.localName,
      id: el.id ? scrub(el.id) : null, classes: [...el.classList].slice(0, 10).map(c => scrub(c)),
      role: el.getAttribute('role'), label: label(el),
      text: (() => {
        if (el.isContentEditable || ['input','textarea','select'].includes(el.localName)) return '';
        const clone = el.cloneNode(true);
        clone.querySelectorAll('input,textarea,select,[contenteditable]:not([contenteditable=false])').forEach(n => n.remove());
        return scrub((clone.innerText || clone.textContent || '').replace(/\s+/g, ' ').trim()).slice(0, 300);
      })(),
      rect: { x: Math.round(rect.x), y: Math.round(rect.y), width: Math.round(rect.width), height: Math.round(rect.height) },
      viewport: { width: innerWidth, height: innerHeight, scrollX: Math.round(scrollX), scrollY: Math.round(scrollY), devicePixelRatio: window.devicePixelRatio || 1 },
      styles, ...(() => { const m = matchedRules(el); return { matchedRules: m.rules, rulesIncomplete: m.incomplete }; })(), sourceHints,
      parent: parent ? { selector: selectorPath(parent), display: getComputedStyle(parent).display } : null,
      children: el.children.length,
      editable: ['localhost','127.0.0.1','[::1]'].includes(location.hostname)
        ? 'local dev page: edit workspace source, hot-reload, re-inspect/screenshot to verify'
        : 'external page: read-only inspection; never edit the live site, propose changes only',
    };
  };
  const clearAnnotations = () => {
    (state.annotations || []).forEach(node => node.remove());
    state.annotations = [];
  };
  const annotate = targets => {
    clearAnnotations();
    const drawn = []; const skipped = []; state.annotations = state.annotations || [];
    targets.slice(0, 20).forEach((target, index) => {
      let el; try { el = resolveAny(target.selector || target.ref || target); } catch { skipped.push(index + 1); return; }
      const rect = el.getBoundingClientRect();
      const box = document.createElement('div');
      box.setAttribute('data-rally-annotation', '1');
      box.style.cssText = 'position:fixed;z-index:2147483647;pointer-events:none;border:2px solid #e8590c;border-radius:4px;'
        + 'left:' + (rect.left - 2) + 'px;top:' + (rect.top - 2) + 'px;width:' + rect.width + 'px;height:' + rect.height + 'px';
      const tag = document.createElement('div');
      tag.textContent = (index + 1) + ' ' + String(target.label || el.localName).slice(0, 40);
      tag.style.cssText = 'position:absolute;left:-2px;top:-22px;background:#e8590c;color:#fff;font:600 11px system-ui;padding:2px 6px;border-radius:3px;white-space:nowrap';
      box.appendChild(tag); document.body.appendChild(box); state.annotations.push(box);
      drawn.push({ n: index + 1, selector: selectorPath(el), rect: { x: Math.round(rect.x), y: Math.round(rect.y), width: Math.round(rect.width), height: Math.round(rect.height) } });
    });
    return { drawn, skipped };
  };

  try {
    if (a.action === 'inspect') {
      return JSON.stringify(inspectElement(resolveAny(a.selector || a.ref || (Number.isFinite(a.x) ? { x: a.x, y: a.y } : null))));
    }
    if (a.action === 'annotate') {
      const result = annotate(a.targets || []); return JSON.stringify({ url: scrub(location.href), annotated: result.drawn, skipped: result.skipped });
    }
    if (a.action === 'clear_annotations') { clearAnnotations(); return JSON.stringify({ cleared: true }); }
    if (a.action === 'read') {
      const snap = snapshot();
      return JSON.stringify(a.diff ? diff(snap) : (state.prev = new Set([...snap.elements, ...snap.text]), state.prevUrl = snap.url,
        { url: snap.url, title: snap.title, elements: snap.elements, text: snap.text.join('\n') }));
    }
    if (a.action === 'snapshot_content') {
      const snap = snapshot();
      state.prev = new Set([...snap.elements, ...snap.text]); state.prevUrl = snap.url;
      const maxChars = clampInt(a.maxChars, 6000, 200, 24000);
      const full = [...snap.elements, '', ...snap.text].join('\n');
      const truncated = full.length > maxChars;
      return JSON.stringify({
        content: truncated ? full.slice(0, maxChars) : full,
        truncated, url: snap.url, title: snap.title,
      });
    }
    if (a.action === 'find' || a.action === 'find_content') {
      const needle = String(a.text || '').toLowerCase();
      if (a.action === 'find_content' && !needle) throw new Error('Missing text to find.');
      const hits = elements().filter(line => line.toLowerCase().includes(needle));
      const textHits = textLines(24000).filter(line => line.toLowerCase().includes(needle));
      if (a.action === 'find') {
        return JSON.stringify({ url: scrub(location.href), elements: hits.slice(0, 20), text: textHits.slice(0, 20) });
      }
      const matches = [...hits, ...textHits];
      return JSON.stringify({
        url: scrub(location.href), title: scrub(document.title),
        content: matches.slice(0, 50).join('\n'),
        matches: matches.slice(0, 50), truncated: matches.length > 50,
      });
    }
    if (a.action === 'open') { location.href = a.url; return JSON.stringify({ navigated: scrub(a.url) }); }
    if (['back', 'forward', 'reload', 'stop'].includes(a.action)) {
      if (a.action === 'stop') window.stop();
      else if (a.action === 'reload') location.reload();
      else history[a.action]();
      return JSON.stringify({ navigated: a.action });
    }
    if (a.action === 'press') {
      // Key/chord: modifiers dispatch as real modifier flags; a printable
      // character inserts into the focused editable, Backspace/Delete
      // delete, Tab moves focus, Enter submits the focused form. Other
      // named keys dispatch keydown/keyup only (page handlers see them;
      // native caret/selection behaviour is not synthesized).
      const el = document.activeElement || document.body;
      // MCP callers pass the chord as one string (Control+A); the GUI
      // executor passes key + modifiers separately. Accept both.
      let key = String(a.key || '');
      let modifiers = Array.isArray(a.modifiers) ? [...a.modifiers] : [];
      if (!modifiers.length && key.includes('+')) {
        const parts = key.split('+').map(part => part.trim());
        const names = { alt: 'Alt', option: 'Alt', control: 'Control', ctrl: 'Control',
          meta: 'Meta', cmd: 'Meta', command: 'Meta', shift: 'Shift' };
        const parsed = parts.slice(0, -1).map(part => names[part.toLowerCase()]);
        if (parsed.every(Boolean) && parts[parts.length - 1]) {
          modifiers = parsed;
          key = parts[parts.length - 1];
        }
      }
      const flags = {
        altKey: modifiers.includes('Alt'), ctrlKey: modifiers.includes('Control'),
        metaKey: modifiers.includes('Meta'), shiftKey: modifiers.includes('Shift'),
      };
      const init = { key: key, bubbles: true, cancelable: true, ...flags };
      if (isSensitive(el) && !flags.ctrlKey && !flags.metaKey && (key.length === 1 || key === 'Backspace' || key === 'Delete')) refuseSensitive(el);
      const notPrevented = el.dispatchEvent(new KeyboardEvent('keydown', init));
      if (notPrevented && !flags.ctrlKey && !flags.metaKey && !flags.altKey) {
        const editable = el.isContentEditable
          || el instanceof HTMLTextAreaElement
          || (el instanceof HTMLInputElement
            && !['file', 'hidden', 'submit', 'button', 'checkbox', 'radio', 'image', 'reset'].includes(el.type));
        if (key === 'Enter' && el.form) el.form.requestSubmit();
        else if (key === 'Tab') {
          const focusable = [...document.querySelectorAll(
            'a[href],button,input,textarea,select,[contenteditable=true],[tabindex]')]
            .filter(node => visible(node) && !node.disabled && node.tabIndex >= 0);
          const at = focusable.indexOf(el);
          const next = focusable[at + (flags.shiftKey ? -1 : 1)];
          if (next) next.focus();
        } else if (editable && key.length === 1) {
          if (!document.execCommand('insertText', false, key)) {
            if (el.isContentEditable) el.textContent += key;
            else {
              const at = el.selectionStart ?? el.value.length;
              el.value = el.value.slice(0, at) + key + el.value.slice(el.selectionEnd ?? at);
              el.setSelectionRange(at + 1, at + 1);
            }
            el.dispatchEvent(new Event('input', { bubbles: true }));
          }
        } else if (editable && (key === 'Backspace' || key === 'Delete')) {
          document.execCommand(key === 'Backspace' ? 'delete' : 'forwardDelete');
        } else if (key === 'Escape' && el.blur) el.blur();
      }
      el.dispatchEvent(new KeyboardEvent('keyup', init));
      return JSON.stringify(diff(snapshot()));
    }
    if (a.action === 'fill_form') {
      const fields = (a.fields || []).slice(0, 50).map(field => ({ el: resolve(field.ref || field.selector), text: String(field.text || '') }));
      fields.forEach(field => refuseSensitive(field.el));
      fields.forEach(field => typeInto(field.el, field.text));
      return JSON.stringify(diff(snapshot()));
    }
    if (a.action === 'scroll') {
      const deltaX = Math.min(10000, Math.max(-10000, Number(a.deltaX) || 0));
      const deltaY = Math.min(10000, Math.max(-10000, Number(a.deltaY) || 0));
      if (a.ref || a.selector) resolve(a.ref || a.selector).scrollBy(deltaX, deltaY);
      else window.scrollBy(deltaX, deltaY);
      return JSON.stringify({ ...diff(snapshot()), scrollX: window.scrollX, scrollY: window.scrollY });
    }
    if (a.action === 'frames') {
      const frames = [...document.querySelectorAll('iframe,frame')].slice(0, 50).map(el => {
        let accessible = false; let title = el.title || el.name || '';
        try {
          accessible = !!el.contentDocument;
          if (accessible && !title) title = el.contentDocument.title || '';
        } catch { accessible = false; }
        return {
          ref: refOf(el),
          src: scrub(el.src || el.getAttribute('src') || '').slice(0, 500),
          title: scrub(title).slice(0, 200),
          accessible, sameOrigin: accessible,
        };
      });
      return JSON.stringify({ url: scrub(location.href), frames });
    }
    if (a.action === 'console') {
      const level = a.level === 'warning' ? 'warn' : a.level;
      const limit = clampInt(a.limit, 50, 1, 200);
      const messages = (state.console || [])
        .filter(entry => !level || entry.level === level)
        .slice(-limit)
        .map(entry => ({
          id: entry.id, level: entry.level,
          text: scrub(entry.text).slice(0, 500), ts: entry.ts,
          textTruncated: entry.textTruncated === true,
          ...(entry.source ? { source: entry.source } : {}),
        }));
      return JSON.stringify({
        url: scrub(location.href), messages,
        dropped: state.consoleDropped || 0,
      });
    }
    if (a.action === 'network') {
      // Resource timing only: no method, headers or bodies. Entries carry
      // the timing facts that exist (start timestamp, duration, initiator,
      // transfer size, response status when the engine exposes it).
      const limit = clampInt(a.limit, 50, 1, 500);
      const contains = String(a.urlContains || '').toLowerCase();
      const all = performance.getEntriesByType('resource')
        .filter(entry => !contains || entry.name.toLowerCase().includes(contains));
      const entries = all.slice(-limit).map(entry => ({
        name: scrub(entry.name).slice(0, 500),
        timestampMs: Math.round(performance.timeOrigin + entry.startTime),
        duration: Math.round(entry.duration),
        initiatorType: entry.initiatorType || '',
        transferSize: entry.transferSize || 0,
        ...(entry.responseStatus > 0 ? { statusCode: entry.responseStatus } : {}),
      }));
      return JSON.stringify({ url: scrub(location.href), entries, total: all.length });
    }
    if (a.action === 'drag') {
      const from = resolve(a.from || a.fromRef);
      const to = resolve(a.to || a.toRef);
      if (!visible(from) || !visible(to)) throw new Error('Drag source or target is unavailable. Read the page again.');
      const transfer = newTransfer();
      try { transfer.effectAllowed = 'all'; } catch { /* read-only in some engines */ }
      mouse(from, 'mousedown');
      dragEvent(from, 'dragstart', transfer);
      dragEvent(to, 'dragenter', transfer);
      dragEvent(to, 'dragover', transfer);
      mouse(to, 'mousemove');
      dragEvent(to, 'drop', transfer);
      mouse(to, 'mouseup');
      dragEvent(from, 'dragend', transfer);
      return JSON.stringify(diff(snapshot()));
    }

    if (!['click', 'hover', 'drop', 'type', 'upload', 'select', 'check'].includes(a.action)) {
      throw new Error('Unknown browser operation.');
    }
    const el = resolve(a.ref || a.selector);
    if (el.disabled) throw new Error('Element is unavailable or disabled. Read the page again.');
    if (a.action === 'upload') {
      // File inputs are routinely hidden behind a styled label; visibility
      // is not required to set their files.
      if (!(el instanceof HTMLInputElement) || el.type !== 'file') {
        throw new Error('Select a file input to upload to.');
      }
      const files = makeFiles(a.files);
      if (!files.length) throw new Error('No files to upload.');
      const transfer = transferWith(files);
      try { el.files = transfer.files; } catch { throw new Error('The browser refused the files.'); }
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return JSON.stringify({ ...diff(snapshot()), uploaded: fileSummary(files) });
    }
    if (a.action === 'select') {
      if (!(el instanceof HTMLSelectElement)) throw new Error('Select a <select> element.');
      // Caps mirror the Rust/schema limits (100 values, 2048 chars each).
      const values = (a.values || []).slice(0, 100).map(value => String(value));
      if (!values.length) throw new Error('No option values to select.');
      if (values.some(value => value.length > 2048)) throw new Error('Option values must be at most 2048 characters.');
      const options = [...el.options];
      const matched = values.map(value => {
        const option = options.find(candidate => candidate.value === value)
          || options.find(candidate => candidate.text.trim() === value);
        if (!option) throw new Error('Option not found: ' + scrub(value).slice(0, 80));
        return option;
      });
      const chosen = el.multiple ? matched : [matched[matched.length - 1]];
      for (const option of options) option.selected = chosen.includes(option);
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      const selected = [...el.selectedOptions].map(option => scrub(option.value));
      return JSON.stringify({ ...diff(snapshot()), selected });
    }
    if (a.action === 'check') {
      if (!(el instanceof HTMLInputElement) || !['checkbox', 'radio'].includes(el.type)) {
        throw new Error('Select a checkbox or radio input.');
      }
      const wanted = a.checked !== false;
      if (el.type === 'radio' && !wanted) throw new Error('A radio button cannot be unchecked directly; check another in its group.');
      if (el.checked !== wanted) {
        el.click();
        if (el.checked !== wanted) {
          // A handler prevented the click's default; set the state and
          // announce it the way a real toggle would.
          el.checked = wanted;
          el.dispatchEvent(new Event('input', { bubbles: true }));
          el.dispatchEvent(new Event('change', { bubbles: true }));
        }
      }
      return JSON.stringify({ ...diff(snapshot()), checked: el.checked });
    }
    if (!visible(el)) throw new Error('Element is unavailable or disabled. Read the page again.');
    if (a.action === 'click') {
      // Synthetic click() alone does not focus in every engine; a real
      // click does, and press-after-click depends on the focus.
      if (el.focus) el.focus();
      el.click();
      return JSON.stringify(diff(snapshot()));
    }
    if (a.action === 'hover') {
      mouse(el, 'mouseover');
      mouse(el, 'mouseenter', false);
      mouse(el, 'mousemove');
      return JSON.stringify(diff(snapshot()));
    }
    if (a.action === 'drop') {
      const files = makeFiles(a.files);
      if (!files.length) throw new Error('No files to drop.');
      const transfer = transferWith(files);
      try { transfer.dropEffect = 'copy'; } catch { /* read-only in some engines */ }
      dragEvent(el, 'dragenter', transfer);
      dragEvent(el, 'dragover', transfer);
      dragEvent(el, 'drop', transfer);
      return JSON.stringify({ ...diff(snapshot()), dropped: fileSummary(files) });
    }
    if (a.action === 'type') {
      typeInto(el, a.text || '');
      if (a.submit && el.form) el.form.requestSubmit();
      return JSON.stringify(diff(snapshot()));
    }
    throw new Error('Unknown browser operation.');
  } catch (error) {
    return JSON.stringify({ error: String(error.message || error).slice(0, 500) });
  }
})()
