// Fragua floating button, injected into the active Brave tab (see src/plugins/brave_fab/fab.rs).
// `__CFG__` is replaced with {ver, model, projects:[{id,name}], rules:[{d,p}], pos:{x,y}|null}.
// Messages for Fragua are queued in window.__jtOut and drained by the app (~1 s).
(function () {
  var cfg = __CFG__;
  if (window.__jtFabVer === cfg.ver) return '';
  if (window.__jtFabDestroy) window.__jtFabDestroy();
  window.__jtOut = window.__jtOut || [];

  var SIZE = 48;
  var MODELS = [['sonnet', 'Sonnet'], ['opus', 'Opus'], ['haiku', 'Haiku']];
  var model = MODELS.some(function (m) { return m[0] === cfg.model; }) ? cfg.model : 'sonnet';

  var host = document.createElement('div');
  host.setAttribute('data-fragua-fab', '');
  host.style.cssText = 'all:initial;position:fixed;left:0;top:0;width:0;height:0;z-index:2147483647;';
  var root = host.attachShadow({ mode: 'closed' });

  // Same palette as the launcher (⌘Space): #1a1a1d card, #262629 hairlines, Fragua red accents.
  var style = document.createElement('style');
  style.textContent = [
    '*{box-sizing:border-box;font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased}',
    '.fab{position:fixed;width:' + SIZE + 'px;height:' + SIZE + 'px;cursor:grab;user-select:none;touch-action:none;opacity:.95;',
    'filter:drop-shadow(0 8px 14px rgba(0,0,0,.45));transition:opacity .15s,transform .15s}',
    '.fab:hover{opacity:1;transform:scale(1.07)}.fab.drag{cursor:grabbing;transition:none;transform:scale(1.1)}',
    '.fab svg{display:block;width:100%;height:100%;pointer-events:none}',
    '.back{position:fixed;left:0;top:0;width:100vw;height:100vh;display:none;background:rgba(0,0,0,.32);-webkit-backdrop-filter:blur(3px);backdrop-filter:blur(3px)}',
    '.back.open{display:block;animation:fade .12s ease-out}',
    '@keyframes fade{from{opacity:0}to{opacity:1}}',
    '.panel{position:fixed;left:50%;top:15vh;width:620px;max-width:calc(100vw - 24px);transform:translateX(-50%);display:none;overflow:hidden;',
    'background:#1a1a1d;color:#d7dae0;border:1px solid #262629;border-radius:14px;font-size:13px;',
    'box-shadow:0 28px 80px rgba(0,0,0,.6),0 0 0 .5px rgba(255,255,255,.04) inset}',
    '.panel.open{display:block;animation:pop .14s ease-out}',
    '@keyframes pop{from{opacity:0;transform:translateX(-50%) translateY(-8px) scale(.985)}to{opacity:1;transform:translateX(-50%)}}',
    '.top{display:flex;align-items:flex-start;gap:13px;padding:16px 18px 14px;border-bottom:1px solid #262629}',
    '.top .logo{width:24px;height:24px;flex:none;margin-top:2px}',
    'textarea{flex:1;min-width:0;display:block;min-height:26px;max-height:260px;resize:none;padding:0;margin:0;border:0;outline:0;background:transparent;',
    'color:#e8eaee;font-size:17px;line-height:1.45;caret-color:#ff5a5f}',
    'textarea::placeholder{color:#5c6168}',
    '.quote{display:none;padding:10px 18px;border-bottom:1px solid #262629;background:#17171a}',
    '.quote.on{display:block}',
    '.quote label{display:inline-flex;align-items:center;gap:7px;cursor:pointer;font-size:11.5px;color:#8a8f98;font-weight:550}',
    '.quote input{accent-color:#ff5a5f;margin:0}',
    '.quote .t{margin-top:5px;font-size:12px;line-height:1.4;color:#6f747c;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}',
    '.chips{display:flex;align-items:center;gap:8px;padding:11px 14px}',
    '.seg{display:flex;gap:4px}',
    '.chip{border:0;font:inherit;font-size:11.5px;padding:4px 11px;border-radius:10px;background:#232326;color:#8a8f98;cursor:pointer;transition:background .1s,color .1s}',
    '.chip:hover{background:#2a2a2f;color:#d7dae0}.chip.on{background:#2a2a2f;color:#fff;box-shadow:inset 0 0 0 1px rgba(255,90,95,.55)}',
    'select.chip{padding-right:26px;max-width:210px;-webkit-appearance:none;appearance:none;outline:none;text-overflow:ellipsis;',
    'background:#232326 url("data:image/svg+xml;utf8,<svg xmlns=\'http://www.w3.org/2000/svg\' width=\'10\' height=\'6\'><path d=\'M1 1l4 4 4-4\' fill=\'none\' stroke=\'%238a8f98\' stroke-width=\'1.5\' stroke-linecap=\'round\'/></svg>") no-repeat right 10px center}',
    'select.chip:hover{background-color:#2a2a2f}select.chip option{background:#2a2a2f;color:#d7dae0}',
    '.sp{flex:1}.host{font-size:11px;color:#5c6168;max-width:170px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}',
    '.foot{display:flex;align-items:center;gap:14px;height:38px;padding:0 14px;border-top:1px solid #262629;background:#161618;font-size:11.5px;color:#5c6168}',
    '.foot span{display:flex;align-items:center;gap:6px}',
    'kbd{font:inherit;font-size:10.5px;padding:1px 6px;border-radius:5px;background:#232326;color:#8a8f98}',
    '.foot .st{margin-left:auto;color:#8a8f98}.foot .st.ok{color:#7bd88f}',
    'button.go{border:0;font:inherit;font-size:12px;font-weight:650;color:#fff;padding:4px 13px;border-radius:9px;cursor:pointer;',
    'background:linear-gradient(180deg,#ff5a5f,#d6232d);box-shadow:0 2px 8px rgba(214,35,45,.35)}',
    'button.go:hover{filter:brightness(1.1)}button.go:disabled{opacity:.5;cursor:default}'
  ].join('');
  root.appendChild(style);

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  }
  // The Fragua icon (packaging/icon.svg): dark squircle with the two interlocking red corners.
  function logo(withBg) {
    var NS = 'http://www.w3.org/2000/svg';
    function s(tag, attrs, kids) {
      var n = document.createElementNS(NS, tag);
      for (var k in attrs) n.setAttribute(k, attrs[k]);
      (kids || []).forEach(function (c) { n.appendChild(c); });
      return n;
    }
    function grad(id, a, b) {
      return s('linearGradient', { id: id, x1: '0', y1: '0', x2: '1', y2: '1' }, [s('stop', { offset: '0', 'stop-color': a }), s('stop', { offset: '1', 'stop-color': b })]);
    }
    var kids = [s('defs', {}, [grad('jtr', '#ff5a5f', '#e0101e'), grad('jtr2', '#ff8a8d', '#ff3b42'), s('linearGradient', { id: 'jtbg', x1: '0', y1: '0', x2: '0', y2: '1' }, [s('stop', { offset: '0', 'stop-color': '#1c1c1f' }), s('stop', { offset: '1', 'stop-color': '#060607' })])])];
    if (withBg) {
      kids.push(s('rect', { x: '100', y: '100', width: '824', height: '824', rx: '185', fill: 'url(#jtbg)' }));
      kids.push(s('rect', { x: '101.5', y: '101.5', width: '821', height: '821', rx: '183.5', fill: 'none', stroke: '#fff', 'stroke-opacity': '.1', 'stroke-width': '3' }));
    }
    kids.push(s('path', { d: 'M300 300 H620 V420 H420 V620 H300 Z', fill: 'url(#jtr2)', stroke: 'url(#jtr2)', 'stroke-width': '16', 'stroke-linejoin': 'round' }));
    kids.push(s('path', { d: 'M724 724 H404 V604 H604 V404 H724 Z', fill: 'url(#jtr)', stroke: 'url(#jtr)', 'stroke-width': '16', 'stroke-linejoin': 'round' }));
    return s('svg', { viewBox: withBg ? '100 100 824 824' : '280 280 464 464' }, kids);
  }

  var fab = el('div', 'fab');
  fab.appendChild(logo(true));
  fab.title = 'Pedir a Claude (Fragua)';

  var back = el('div', 'back');
  var panel = el('div', 'panel');

  var top = el('div', 'top');
  var mark = el('div', 'logo');
  mark.appendChild(logo(false));
  var ta = document.createElement('textarea');
  ta.rows = 1;
  ta.placeholder = 'Pedir a Claude…';
  top.appendChild(mark); top.appendChild(ta);

  var quote = el('div', 'quote');
  var qLabel = document.createElement('label');
  var qBox = document.createElement('input');
  qBox.type = 'checkbox'; qBox.checked = true;
  var qTitle = el('span');
  qLabel.appendChild(qBox); qLabel.appendChild(qTitle);
  var qText = el('div', 't');
  quote.appendChild(qLabel); quote.appendChild(qText);

  var chips = el('div', 'chips');
  var seg = el('div', 'seg');
  var segBtns = {};
  MODELS.forEach(function (m) {
    var b = el('button', 'chip', m[1]);
    b.type = 'button';
    b.addEventListener('click', function () {
      model = m[0];
      paintModel();
      window.__jtOut.push({ t: 'model', model: model });
      ta.focus();
    });
    segBtns[m[0]] = b;
    seg.appendChild(b);
  });
  function paintModel() {
    MODELS.forEach(function (m) { segBtns[m[0]].className = m[0] === model ? 'chip on' : 'chip'; });
  }
  paintModel();
  var sel = el('select', 'chip');
  var none = el('option', '', 'Sin proyecto');
  none.value = '';
  sel.appendChild(none);
  cfg.projects.forEach(function (p) {
    var o = el('option', '', p.name);
    o.value = p.id;
    sel.appendChild(o);
  });
  var hostChip = el('span', 'host');
  chips.appendChild(seg); chips.appendChild(sel); chips.appendChild(el('span', 'sp')); chips.appendChild(hostChip);

  var foot = el('div', 'foot');
  function hint(k, t) { var s = el('span'); s.appendChild(el('kbd', '', k)); s.appendChild(document.createTextNode(t)); return s; }
  var status = el('span', 'st');
  var go = el('button', 'go', 'Enviar');
  foot.appendChild(hint('↵', 'enviar')); foot.appendChild(hint('⇧↵', 'nueva línea')); foot.appendChild(hint('esc', 'cerrar'));
  foot.appendChild(status); foot.appendChild(go);

  panel.appendChild(top); panel.appendChild(quote); panel.appendChild(chips); panel.appendChild(foot);
  root.appendChild(fab); root.appendChild(back); root.appendChild(panel);

  function ruleProject() {
    var h = location.hostname.toLowerCase();
    for (var i = 0; i < cfg.rules.length; i++) {
      var d = cfg.rules[i].d.toLowerCase();
      if (h === d || h.slice(-(d.length + 1)) === '.' + d) return cfg.rules[i].p;
    }
    return '';
  }
  function clamp(v, lo, hi) { return Math.max(lo, Math.min(hi, v)); }
  var pos = cfg.pos || { x: window.innerWidth - SIZE - 20, y: window.innerHeight - SIZE - 90 };
  function place() {
    pos.x = clamp(pos.x, 4, Math.max(4, window.innerWidth - SIZE - 4));
    pos.y = clamp(pos.y, 4, Math.max(4, window.innerHeight - SIZE - 4));
    fab.style.left = pos.x + 'px';
    fab.style.top = pos.y + 'px';
  }
  function autosize() {
    ta.style.height = 'auto';
    ta.style.height = Math.min(260, Math.max(26, ta.scrollHeight)) + 'px';
  }
  ta.addEventListener('input', autosize);

  var selection = '';
  function isOpen() { return panel.classList.contains('open'); }
  function open() {
    quote.className = selection ? 'quote on' : 'quote';
    qTitle.textContent = 'Incluir selección · ' + selection.length + ' caracteres';
    qText.textContent = selection;
    hostChip.textContent = location.hostname;
    if (!sel.dataset.touched) sel.value = ruleProject();
    back.classList.add('open');
    panel.classList.add('open');
    autosize();
    ta.focus();
  }
  function close() {
    panel.classList.remove('open');
    back.classList.remove('open');
  }
  function submit() {
    var text = ta.value.trim();
    if (!text) { ta.focus(); return; }
    window.__jtOut.push({
      t: 'send', project: sel.value, model: model, text: text, url: location.href, title: document.title,
      sel: selection && qBox.checked ? selection.slice(0, 20000) : ''
    });
    ta.value = '';
    go.disabled = true;
    status.textContent = 'Enviado a Fragua ✓';
    status.className = 'st ok';
    setTimeout(function () {
      go.disabled = false;
      status.textContent = '';
      status.className = 'st';
      autosize();
      close();
    }, 650);
  }
  sel.addEventListener('change', function () { sel.dataset.touched = '1'; });
  go.addEventListener('click', submit);
  back.addEventListener('mousedown', function (e) { e.preventDefault(); close(); });
  panel.addEventListener('keydown', function (e) {
    if (e.key === 'Escape') { e.preventDefault(); close(); }
    else if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); submit(); }
  });
  // The page's own shortcuts must not see what is typed here.
  ['keydown', 'keyup', 'keypress'].forEach(function (t) {
    host.addEventListener(t, function (e) { e.stopPropagation(); });
  });

  // Drag to move; a click (no movement) opens the box.
  var drag = null;
  fab.addEventListener('mousedown', function (e) { e.preventDefault(); }); // keep the page's selection
  fab.addEventListener('pointerdown', function (e) {
    selection = (window.getSelection ? String(window.getSelection()) : '').trim();
    drag = { sx: e.clientX, sy: e.clientY, ox: pos.x, oy: pos.y, moved: false };
    fab.setPointerCapture(e.pointerId);
  });
  fab.addEventListener('pointermove', function (e) {
    if (!drag) return;
    var dx = e.clientX - drag.sx, dy = e.clientY - drag.sy;
    if (!drag.moved && Math.abs(dx) + Math.abs(dy) < 5) return;
    drag.moved = true;
    fab.classList.add('drag');
    pos.x = drag.ox + dx; pos.y = drag.oy + dy;
    place();
  });
  fab.addEventListener('pointerup', function (e) {
    if (!drag) return;
    var moved = drag.moved;
    drag = null;
    fab.classList.remove('drag');
    try { fab.releasePointerCapture(e.pointerId); } catch (_) {}
    if (moved) window.__jtOut.push({ t: 'pos', x: Math.round(pos.x), y: Math.round(pos.y) });
    else if (isOpen()) close();
    else open();
  });
  window.addEventListener('resize', place);

  window.__jtFabDestroy = function () {
    window.removeEventListener('resize', place);
    host.remove();
    window.__jtFabVer = null;
  };
  (document.body || document.documentElement).appendChild(host);
  place();
  window.__jtFabVer = cfg.ver;
  return '';
})()
