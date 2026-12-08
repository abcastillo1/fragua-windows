// Runs inside the preview page (WKWebView), injected at document start. It plays the part (its
// soundtrack drives window.__seek(t)), draws the overlay (safe zone, hover, marks) and reports to
// Fragua through webkit.messageHandlers.studio. Fragua drives it with window.__studio.*
(() => {
  if (window.__studio || location.protocol === 'about:') return
  const post = (o) => {
    try {
      webkit.messageHandlers.studio.postMessage(JSON.stringify(o))
    } catch (e) {}
  }
  const S = (window.__studio = {})
  const c = { dur: 0, W: 1080, H: 1920, k: 1, rate: 1, loop: null, safe: false }
  let audio = null
  let playing = false
  let loaded = false
  let t = 0
  let clockAt = 0
  let marks = []
  let hover = null
  let lastPost = 0
  let layer, svgBox, hoverBox, pill, dots

  const seekPage = (x) => {
    try {
      window.__seek && window.__seek(x)
    } catch (e) {
      post({ k: 'error', m: String((e && e.message) || e) })
    }
  }
  const report = (force) => {
    const now = performance.now()
    if (!force && now - lastPost < 60) return
    lastPost = now
    post({ k: 'time', t, playing })
  }

  // ── overlay ──
  const ui = () => 1 / c.k
  const el = (tag, css, parent) => {
    const e = document.createElement(tag)
    e.style.cssText = css
    parent && parent.appendChild(e)
    return e
  }
  const build = () => {
    const root = document.documentElement
    layer = el('div', 'position:fixed;left:0;top:0;width:100vw;height:100vh;z-index:2147483647;cursor:crosshair;user-select:none;-webkit-user-select:none;touch-action:none', root)
    svgBox = el('div', 'position:absolute;inset:0;pointer-events:none', layer)
    hoverBox = el('div', 'position:absolute;display:none;pointer-events:none;box-sizing:border-box', layer)
    dots = el('div', 'position:absolute;inset:0;pointer-events:none', layer)
    pill = el('div', 'position:absolute;left:50%;transform:translateX(-50%);display:none;pointer-events:none;background:rgba(0,0,0,.8);color:#ececf0;font:500 13px -apple-system,system-ui,sans-serif;padding:7px 14px;border-radius:99px;max-width:80%;white-space:nowrap;overflow:hidden;text-overflow:ellipsis', layer)
    layer.addEventListener('pointermove', (e) => {
      if (playing || !loaded) return setHover(null)
      setHover(describe(e.clientX, e.clientY))
    })
    layer.addEventListener('pointerleave', () => setHover(null))
    layer.addEventListener('click', (e) => {
      if (!loaded) return
      if (playing) return post({ k: 'pause' })
      const d = describe(e.clientX, e.clientY)
      post({ k: 'point', x: e.clientX, y: e.clientY, label: d ? d.label : null, selector: d ? d.selector : null })
    })
    layer.addEventListener('dblclick', () => post({ k: 'toggle' }))
    draw()
  }

  const name = (e) => {
    const tg = e.tagName.toLowerCase()
    if (e.id) return tg + '#' + e.id
    const cls = [...e.classList].slice(0, 2)
    return cls.length ? tg + '.' + cls.join('.') : tg
  }
  // What the element at (x, y) of the page is: a readable label and a short CSS path
  const describe = (x, y) => {
    let e = document.elementsFromPoint(x, y).find((n) => n !== layer && !layer.contains(n))
    if (!e) return null
    while (e.parentElement && e.parentElement !== document.body) {
      const r = e.getBoundingClientRect()
      if (r.width * r.height > 2500 && !['path', 'tspan', 'span', 'b', 'i', 'g'].includes(e.tagName.toLowerCase())) break
      e = e.parentElement
    }
    const tg = e.tagName.toLowerCase()
    if (tg === 'html' || tg === 'body') return null
    const r = e.getBoundingClientRect()
    const path = []
    for (let n = e; n && n !== document.body && path.length < 4; n = n.parentElement) {
      path.unshift(name(n))
      if (n.id) break
    }
    const text = (e.innerText || e.textContent || '').replace(/\s+/g, ' ').trim()
    const kind = tg === 'canvas' ? 'el fondo (canvas)' : tg === 'img' ? 'la imagen' : tg === 'svg' ? 'el gráfico' : text ? 'el texto' : 'el elemento ' + name(e)
    return { x: r.left, y: r.top, w: r.width, h: r.height, label: text ? kind + ' «' + text.slice(0, 80) + (text.length > 80 ? '…' : '') + '»' : kind, selector: path.join(' > ') }
  }
  const setHover = (h) => {
    hover = h
    if (!h) {
      hoverBox.style.display = 'none'
      pill.style.display = 'none'
      return
    }
    const u = ui()
    hoverBox.style.cssText = `position:absolute;pointer-events:none;box-sizing:border-box;display:block;left:${h.x - 6 * u}px;top:${h.y - 6 * u}px;width:${h.w + 12 * u}px;height:${h.h + 12 * u}px;border:${3 * u}px solid #0a84ff;background:rgba(10,132,255,.1);border-radius:${6 * u}px`
    pill.textContent = 'Clic para señalar ' + h.label
    pill.style.cssText += `;display:block;font-size:${13 * u}px;bottom:${16 * u}px`
  }

  const draw = () => {
    if (!layer) return
    const { W, H } = c
    const u = ui()
    const shade = (x, y, w, h) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" fill="rgba(255,69,58,.2)"/>`
    const rect = (x, y, w, h, col, dash) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" fill="none" stroke="${col}" stroke-width="${4}"${dash ? ` stroke-dasharray="${dash}"` : ''}/>`
    let svg = ''
    if (c.safe) {
      svg =
        H > W
          ? shade(0, 0, W, 250) + shade(0, 1440, W, H - 1440) + shade(940, 250, W - 940, 1190) + shade(0, 250, 60, 1190) + rect(60, 250, 880, 1190, '#30d158') + rect(0, 285, 1080, 1350, '#ffd60a', '18 12')
          : shade(0, H * 0.85, W, H * 0.15) + rect(192, 108, 1536, 810, '#30d158') + rect((W - 1080) / 2, 0, 1080, 1080, '#ffd60a', '18 12')
      svg = `<svg width="${W}" height="${H}" viewBox="0 0 ${W} ${H}" style="position:absolute;left:0;top:0">${svg}</svg>`
    }
    svgBox.innerHTML = svg
    // marks of this moment
    dots.innerHTML = ''
    for (const m of marks) {
      if (m.x == null || t < m.from - 0.4 || t > (m.to == null ? m.from : m.to) + 0.4) continue
      const s = 68
      const d = el(
        'div',
        `position:absolute;left:${m.x - s / 2}px;top:${m.y - s / 2}px;width:${s}px;height:${s}px;border-radius:50%;box-sizing:border-box;display:grid;place-items:center;font:700 30px -apple-system,system-ui,sans-serif;color:#000;pointer-events:auto;cursor:pointer;box-shadow:0 4px 18px rgba(0,0,0,.5);border:5px solid ${m.sel ? '#fff' : 'rgba(0,0,0,.4)'};background:${m.sel ? '#ff9f0a' : 'rgba(255,159,10,.9)'}`,
        dots,
      )
      d.textContent = m.n
      d.addEventListener('click', (e) => {
        e.stopPropagation()
        post({ k: 'mark', id: m.id })
      })
    }
  }

  // ── playback ──
  const now = () => (audio && !audio.error ? audio.currentTime : t)
  const frame = () => {
    if (!playing) return
    let x = audio && audio.readyState > 0 && !audio.error ? audio.currentTime : t + ((performance.now() - clockAt) / 1000) * c.rate
    clockAt = performance.now()
    if (c.loop && (x >= c.loop[1] || x < c.loop[0] - 0.1)) {
      x = c.loop[0]
      if (audio) audio.currentTime = x
    }
    if (x >= c.dur - 0.001) {
      t = c.dur
      seekPage(t)
      playing = false
      audio && audio.pause()
      draw()
      report(true)
      return post({ k: 'ended' })
    }
    t = x
    seekPage(t)
    draw()
    report(false)
    requestAnimationFrame(frame)
  }
  S.cfg = (o) => {
    Object.assign(c, o)
    if (audio) audio.playbackRate = c.rate
    draw()
    hover && setHover(hover)
  }
  S.seek = (x) => {
    t = Math.max(0, Math.min(c.dur || x, x))
    if (audio && audio.readyState > 0) audio.currentTime = t
    seekPage(t)
    draw()
    report(true)
  }
  S.play = () => {
    if (!loaded || playing) return
    if (t >= c.dur - 0.05) S.seek(c.loop ? c.loop[0] : 0)
    playing = true
    clockAt = performance.now()
    setHover(null)
    if (audio) {
      audio.playbackRate = c.rate
      audio.play().catch(() => {})
    }
    requestAnimationFrame(frame)
    report(true)
  }
  S.pause = () => {
    playing = false
    audio && audio.pause()
    report(true)
  }
  S.setMarks = (m) => {
    marks = m
    draw()
  }

  // ── boot: wait for the page, then for its soundtrack ──
  const boot = async () => {
    build()
    try {
      for (let i = 0; !window.__ready; i++) {
        if (i > 600) throw new Error('la página no definió __ready')
        await new Promise((r) => setTimeout(r, 25))
      }
      await window.__ready
      seekPage(0)
      const a = new Audio()
      a.preload = 'auto'
      a.src = new URL('out/soundtrack.wav', location.href).href
      await new Promise((ok) => {
        const done = () => ok()
        a.onloadedmetadata = done
        a.onerror = done
        setTimeout(done, 30000)
      })
      audio = a.error ? null : a
      if (!audio) post({ k: 'log', m: 'sin música (out/soundtrack.wav no cargó)' })
      loaded = true
      post({ k: 'loaded', audio: !!audio })
    } catch (e) {
      post({ k: 'error', m: String((e && e.message) || e) })
    }
  }
  const start = () => boot()
  if (document.readyState === 'complete') start()
  else window.addEventListener('load', start)
})()
