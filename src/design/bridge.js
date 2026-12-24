// Runs in a design's page ahead of the page's own code, and says to `live.rs` what a person does
// in it. Called with the name it answers to, which the page isn't told, and how to begin.
//
// It speaks by `next`, a promise of the next events as JSON. `live.rs` believes none of it: a page
// that finds this can only lie about itself.
(function (key, start) {
  'use strict'
  const me = document.currentScript
  me.previousElementSibling?.remove()
  me.remove()

  // The engine's scroll bars would take their width from the page. In a layer, so that ones the
  // page styles itself win.
  const bars = new CSSStyleSheet()
  bars.replaceSync('@layer molly { ::-webkit-scrollbar { display: none } }')
  document.adoptedStyleSheets = [bars]

  const [later, frame, every] = [setTimeout.bind(window), requestAnimationFrame.bind(window), setInterval.bind(window)]
  const listen = (type, f, capture = true) => window.addEventListener(type, f, { capture, passive: false })
  const nap = (ms) => new Promise((done) => later(done, ms))
  // A page that isn't drawn gets no frames.
  const drawn = () => Promise.race([new Promise((done) => frame(done)), nap(200)])

  // What's said.
  const said = []
  let waiting = null
  const take = () => JSON.stringify(said.splice(0, 32))
  const say = (event) => {
    // Only the newest of these counts.
    const same = ['at', 'scroll', 'typing'].includes(event.t) ? said.findIndex((e) => e.t === event.t) : -1
    if (same >= 0) said.splice(same, 1)
    if (said.length < 64) said.push(event)
    const done = waiting
    waiting = null
    done?.(take())
  }

  // What went wrong while it loaded, and what has since: a key that fails, a timer.
  const lines = []
  const since = []
  let loading = true
  const clean = (text) => String(text).replace(/\s+/g, ' ').trim().slice(0, 200)
  const wrong = (text) => {
    const line = clean(text)
    const to = loading ? lines : since
    // The engine's own note that it caught up a frame late: nothing is wrong with the page.
    if (to.length >= 5 || lines.includes(line) || since.includes(line) || line.startsWith('ResizeObserver loop')) return
    to.push(line)
    if (!loading) say({ t: 'wrong', line })
  }
  const outside = (url) => /^(https?|wss?):/i.test(url)
  listen('error', (e) => {
    const el = e.target
    if (el instanceof Element) {
      const url = el.currentSrc || el.src || el.href?.baseVal || el.href || ''
      if (!outside(url)) wrong(`<${el.localName}> couldn't load ${el.getAttribute('src') ?? el.getAttribute('href') ?? 'its file'}: a design is one file.`)
    } else if (e.message) wrong(`${e.message}${e.lineno > start.lines ? ` (line ${e.lineno - start.lines})` : ''}`)
  })
  listen('unhandledrejection', (e) => wrong(`Unhandled rejection: ${e.reason?.message ?? e.reason}`))
  listen('securitypolicyviolation', (e) => {
    if (outside(e.blockedURI)) wrong(`Refused ${e.blockedURI}: a design can't use the network.`)
    else if (e.blockedURI === 'eval') wrong("Refused eval: a design can't make code from text.")
  })
  let busy = 0
  try {
    new PerformanceObserver((list) => { for (const task of list.getEntries()) busy += task.duration }).observe({ entryTypes: ['longtask'] })
  } catch {}

  // Where it's scrolled: '' is the page, a number the element.
  const scrolled = new Map()
  let resting = 0
  const number = (el) => (/^\d{1,7}$/.test(el.getAttribute?.('data-m') ?? '') ? Number(el.getAttribute('data-m')) : null)
  const numbered = (n) => document.querySelectorAll(`[data-m="${Number(n)}"]`)
  listen('scroll', (e) => {
    follow()
    const page = e.target === document
    const el = page ? document.scrollingElement : e.target
    const name = page ? '' : number(el)
    if (!el || name === null) return
    scrolled.delete(name)
    if (el.scrollLeft || el.scrollTop) scrolled.set(name, [el.scrollLeft, el.scrollTop])
    clearTimeout(resting)
    resting = later(() => say({ t: 'scroll', at: [...scrolled].slice(-8).map(([name, at]) => [name, ...at]) }), 120)
  })
  const scroll = () => {
    for (const [name, left, top] of start.scroll) {
      const el = name === '' ? window : numbered(name)[0]
      el?.scrollTo({ left, top, behavior: 'instant' })
    }
  }

  // The element that's picked, and the one under the pointer.
  let { mode, ink, px } = start
  let over = null
  let picked = null
  let editing = null
  let told = ''
  let next = 0
  const host = document.createElement('molly-outline')
  host.popover = 'manual'
  const root = host.attachShadow({ mode: 'closed' })
  const sheet = new CSSStyleSheet()
  sheet.replaceSync(`:host { all: initial !important; position: fixed !important; inset: 0 !important; pointer-events: none !important; }
    div { position: absolute; box-sizing: border-box; border: solid; border-radius: 2px; }`)
  root.adoptedStyleSheets = [sheet]
  const [light, strong] = [root.appendChild(document.createElement('div')), root.appendChild(document.createElement('div'))]

  const place = (line, el, width) => {
    line.hidden = !el
    line.style.display = el ? '' : 'none'
    if (!el) return
    const r = el.getBoundingClientRect()
    // Just outside the element, and still on the page where the element fills it.
    const [w, out] = [width * px, 2 * px]
    const [x, y] = [Math.max(r.left - out, 0), Math.max(r.top - out, 0)]
    const [right, foot] = [Math.min(r.right + out, innerWidth), Math.min(r.bottom + out, innerHeight)]
    Object.assign(line.style, { left: `${x}px`, top: `${y}px`, width: `${right - x}px`, height: `${foot - y}px`, borderWidth: `${w}px`, borderColor: ink })
    if (right <= x || foot <= y) line.style.display = 'none'
  }
  const draw = (raise) => {
    if (mode !== 'edit' || !(over || picked)) return host.remove()
    if (!host.isConnected) document.documentElement.append(host)
    if (raise && host.matches(':popover-open')) host.hidePopover()
    if (!host.matches(':popover-open')) host.showPopover()
    place(light, over === picked ? null : over, 1)
    place(strong, picked, 1.5)
  }

  const plain = (el) =>
    el instanceof HTMLElement && !el.matches('script, style, textarea, input, select, option') && el.childNodes.length < 200 &&
    [...el.childNodes].every((n) => n.nodeType === 3 || n.nodeType === 8 || n.localName === 'br') && el.textContent.trim() !== ''
  const look = (el) => {
    const css = getComputedStyle(el)
    const size = (value) => parseFloat(value) || 0
    const corners = ['TopLeft', 'TopRight', 'BottomRight', 'BottomLeft'].map((at) => css[`border${at}Radius`])
    const corner = corners[0].endsWith('%') ? (size(corners[0]) / 100) * Math.min(el.offsetWidth, el.offsetHeight) : size(corners[0])
    const ends = css.direction === 'rtl' ? { start: 'right', end: 'left' } : { start: 'left', end: 'right' }
    const lines = /flex|grid/.test(css.display) && el.childElementCount > 1
    return {
      font: parseFloat(css.fontSize), weight: Number(css.fontWeight), color: css.color.slice(0, 64), back: css.backgroundColor.slice(0, 64), words: plain(el),
      align: ends[css.textAlign] ?? css.textAlign.replace('-webkit-', ''),
      corner: corners.every((c) => c === corners[0]) ? corner : -1,
      inside: ['Top', 'Right', 'Bottom', 'Left'].map((side) => size(css[`padding${side}`])),
      between: lines ? size(/flex/.test(css.display) && !css.flexDirection.startsWith('column') ? css.columnGap : css.rowGap) : -1,
      // What has no box of its own, or shows a picture in it.
      run: css.display === 'inline', art: !(el instanceof HTMLElement) || el.matches('img, video, canvas, iframe, hr, br'),
    }
  }
  const box = (r) => [r.left, r.top, r.width, r.height]
  const path = (el) => {
    const steps = []
    for (let at = el; at && at !== document.body && at !== document.documentElement && steps.length < 4; at = at.parentElement) {
      if (at.id) { steps.unshift(`#${CSS.escape(at.id)}`); break }
      const like = [...(at.parentElement?.children ?? [])].filter((e) => e.localName === at.localName)
      const name = at.classList.length ? `.${CSS.escape(at.classList[0])}` : ''
      steps.unshift(`${at.localName}${name}${like.length > 1 ? `:nth-of-type(${like.indexOf(at) + 1})` : ''}`)
    }
    return steps.join(' > ').slice(0, 200)
  }
  const brief = (el) => [...(plain(el) ? read(el) : el.textContent ?? '').slice(0, 2000).replace(/\s+/g, ' ').trim()].slice(0, 200).join('')
  const tell = () => {
    if (!picked) return
    if (!picked.isConnected) return pick(null)
    const at = { rect: box(picked.getBoundingClientRect()), look: look(picked) }
    if (JSON.stringify(at) === told) return
    told = JSON.stringify(at)
    say({ t: 'at', ...at })
  }
  const follow = () => {
    if (mode !== 'edit' || next) return
    next = frame(() => { next = 0; draw(); tell() })
  }
  // What it stands in and beside.
  const around = (el) => (el?.parentElement && !el.parentElement.matches('body, html') ? el.parentElement : null)
  const beside = (el, way) => {
    let at = el[way]
    while (at && (number(at) === null || !at.getClientRects().length)) at = at[way]
    return at
  }
  const across = (el, other) => {
    const [a, b] = [el.getBoundingClientRect(), other.getBoundingClientRect()]
    return Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > Math.min(a.height, b.height) / 2
  }
  const pick = (el) => {
    if (el === picked) return
    picked = el
    told = ''
    const [before, after] = el ? [beside(el, 'previousElementSibling'), beside(el, 'nextElementSibling')] : []
    say({
      t: 'picked',
      el: el && {
        n: number(el), tag: el.localName.slice(0, 40), text: brief(el), rect: box(el.getBoundingClientRect()), path: path(el), look: look(el),
        around: !!around(el), before: before && number(before), after: after && number(after), across: !!(before || after) && across(el, before ?? after),
      },
    })
    draw(true)
  }
  // The parts of the page in the order they're read, for the keys. One that only holds another is
  // left out: `out` still reaches it.
  const parts = () => [...document.body.querySelectorAll('[data-m]')].filter((el) => {
    if (el.ownerSVGElement || el.localName === 'br' || !el.checkVisibility({ visibilityProperty: true })) return false
    return el.children.length !== 1 || number(el.children[0]) === null || [...el.childNodes].some((n) => n.nodeType === 3 && n.data.trim())
  })
  const step = (way) => {
    const all = parts()
    const at = all.indexOf(picked)
    const follows = (el) => !!(picked.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING)
    const to = way === 'out' ? around(picked)
      : !picked ? all.at(way === 'next' ? 0 : -1)
        : at >= 0 ? all[at + (way === 'next' ? 1 : -1)]
          : way === 'next' ? all.find(follows) : all.findLast((el) => !follows(el))
    if (!to) return
    pick(to)
    to.scrollIntoView({ block: 'nearest', inline: 'nearest' })
  }
  const under = (e) => {
    const el = e.target instanceof Element && e.target !== host ? e.target : null
    return el === document.documentElement || el === document.body ? null : el
  }

  // Words changed in place. The element holds them as its source would, so a space is a space.
  const collapses = (el) => getComputedStyle(el).whiteSpaceCollapse === 'collapse'
  const tidy = (text, collapse) => {
    const kept = text.replace(/\r/g, '').slice(0, 20000)
    return collapse ? kept.replace(/[ \t\f\u00a0]+/g, ' ').replace(/ ?\n ?/g, '\n').trim() : kept.replace(/\n$/, '')
  }
  const nodes = (text) => text.split('\n').flatMap((line, i) => [...(i ? [document.createElement('br')] : []), ...(line ? [line] : [])])
  const read = (node) => [...node.childNodes].map((n) => (n.localName === 'br' ? '\n' : n.nodeType === 3 ? n.data : n.nodeType === 1 ? read(n) : '')).join('')
  const caret = () => {
    const range = getSelection().rangeCount ? getSelection().getRangeAt(0) : null
    const r = range?.getClientRects()[0] ?? (editing?.el ?? document.activeElement ?? document.body).getBoundingClientRect()
    return [r.left, r.top, Math.min(r.width, 2), r.height]
  }
  const edit = (el) => {
    if (!el || editing?.el === el || number(el) === null || !plain(el)) return
    finish(true)
    const collapse = collapses(el)
    const was = tidy([...el.childNodes].map((n) => (n.nodeType === 3 ? (collapse ? n.data.replace(/\s+/g, ' ') : n.data) : n.localName === 'br' ? '\n' : '')).join(''), collapse)
    editing = {
      el, was, collapse, n: number(el), kept: [...el.childNodes], breaks: el.querySelectorAll('br').length,
      attributes: ['contenteditable', 'spellcheck', 'style'].map((name) => [name, el.getAttribute(name)]),
    }
    el.replaceChildren(...nodes(was))
    el.setAttribute('contenteditable', 'plaintext-only')
    el.setAttribute('spellcheck', 'false')
    for (const [name, value] of [['white-space-collapse', 'preserve'], ['outline', 'none'], ['user-select', 'text'], ['-webkit-user-select', 'text']]) {
      el.style.setProperty(name, value, 'important')
    }
    el.focus({ preventScroll: true })
    getSelection().selectAllChildren(el)
    say({ t: 'typing', on: true, place: true, caret: caret() })
    follow()
  }
  const finish = (keep) => {
    if (!editing) return
    const { el, was, collapse, n, kept, breaks, attributes } = editing
    const text = tidy(read(el), collapse)
    editing = null
    for (const [name, value] of attributes) {
      if (value === null) el.removeAttribute(name)
      else el.setAttribute(name, value)
    }
    const changed = keep && text !== was
    el.replaceChildren(...(changed ? nodes(text) : kept))
    el.blur()
    getSelection().removeAllRanges()
    if (changed) {
      typed = { el, n, went: breaks, came: text.split('\n').length - 1 }
      say({ t: 'typed', n, was, text })
    }
    say({ t: 'typing', on: false })
    follow()
  }
  // A line break is an element, so once the page's source has the new words, all after them are
  // numbered as the source now has them.
  let typed = null
  const renumber = () => {
    if (!typed) return
    const { el, n, went, came } = typed
    typed = null
    const all = (from) => [...from.querySelectorAll('[data-m]')].flatMap((e) => (e.localName === 'template' ? [e, ...all(e.content)] : [e]))
    if (came !== went) for (const e of all(document)) if (number(e) > n + went) e.setAttribute('data-m', number(e) + came - went)
    el.querySelectorAll('br').forEach((br, i) => br.setAttribute('data-m', n + 1 + i))
  }

  // What the pointer and the keys do.
  const held = ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'click', 'auxclick', 'dblclick', 'contextmenu', 'dragstart', 'touchstart', 'touchend', 'submit']
  for (const type of held) {
    listen(type, (e) => {
      if (mode !== 'edit') return
      e.stopImmediatePropagation()
      const inside = editing?.el.contains(e.target)
      // The press that puts the caret down is the element's own; a link in it still goes nowhere.
      if (!inside || type === 'click') e.preventDefault()
      if (!e.isTrusted || inside) return
      if (type === 'pointerdown' && e.button === 0) { finish(true); pick(under(e)) }
      if (type === 'dblclick') edit(picked)
    })
  }
  for (const type of ['pointermove', 'pointerover', 'mousemove', 'mouseover', 'mouseout']) {
    listen(type, (e) => {
      if (mode !== 'edit') return
      e.stopImmediatePropagation()
      const el = type === 'mouseout' && !e.relatedTarget ? null : type === 'mouseout' ? over : under(e)
      if (el !== over) { over = el; follow() }
    })
  }
  for (const type of ['keydown', 'keypress', 'keyup']) {
    listen(type, (e) => {
      if (mode !== 'edit') return
      e.stopImmediatePropagation()
      if (!editing) return e.preventDefault()
      if (type !== 'keydown' || e.isComposing || e.keyCode === 229) return
      const does = {
        Enter: () => (e.shiftKey ? document.execCommand('insertLineBreak') : finish(true)),
        Escape: () => finish(false),
        Tab: () => finish(true),
        // A button would take it for a press.
        ' ': editing.el.closest('button, summary') && (() => document.execCommand('insertText', false, ' ')),
      }[e.key]
      if (does) { e.preventDefault(); does() }
    })
  }
  document.addEventListener('selectionchange', () => { if (editing) say({ t: 'typing', on: true, place: true, caret: caret() }) })
  const writes = (el) => el instanceof HTMLElement && (el.isContentEditable || el.matches('textarea, input:not([type=button], [type=checkbox], [type=radio], [type=range], [type=submit], [type=reset], [type=color], [type=file], [type=image])'))
  for (const type of ['focusin', 'focusout']) {
    listen(type, (e) => {
      if (mode !== 'try') return
      const on = type === 'focusin' && writes(e.target)
      say(on ? { t: 'typing', on, place: false, caret: box(e.target.getBoundingClientRect()) } : { t: 'typing', on })
    })
  }
  // There's no other page to go to. Registered first, so it runs before a page's own on `window`,
  // and after every one on what was pressed.
  listen('click', (e) => {
    const link = e.composedPath().find((el) => el instanceof Element && el.matches('a[href], area[href]'))
    if (!link || e.defaultPrevented) return
    const [to, here] = [new URL(link.href.baseVal ?? link.href, location.href), new URL(location.href)]
    if (!to.hash || to.href.split('#')[0] !== here.href.split('#')[0]) e.preventDefault()
  }, false)
  listen('submit', (e) => e.preventDefault(), false)
  listen('resize', () => follow())
  // What moves without a scroll: a menu that opens, a picture that lands, the page's own code.
  every(() => { if (picked && !next) { draw(); tell() } }, 250)

  // What stays put as the page scrolls, and whether that's low down.
  const stays = []
  // A preview of one property, and what was there before it.
  const before = new Map()
  Object.defineProperty(window, key, {
    value: Object.freeze({
      next: () => {
        waiting?.('[]')
        waiting = null
        return said.length ? take() : new Promise((done) => { waiting = done })
      },
      beat: () => {
        const was = busy
        busy = 0
        return JSON.stringify([performance.memory?.usedJSHeapSize ?? 0, document.getElementsByTagName('*').length, was])
      },
      set: (to) => {
        if (to.mode !== mode && mode === 'edit') { finish(true); over = null; pick(null) }
        if (to.mode !== mode && mode === 'try') { document.activeElement?.blur(); say({ t: 'typing', on: false }) }
        ;({ mode, ink, px } = to)
        draw()
      },
      token: (name, value) => {
        const css = document.documentElement.style
        if (value === '') css.removeProperty(name)
        else css.setProperty(name, value)
        follow()
      },
      style: (n, name, value) => {
        for (const el of numbered(n)) {
          const id = `${n} ${name}`
          if (!before.has(id)) before.set(id, el.style.getPropertyValue(name))
          const to = value ?? before.get(id)
          if (to === '') el.style.removeProperty(name)
          else el.style.setProperty(name, to)
        }
        follow()
      },
      edit: () => edit(picked),
      step: (way) => { finish(true); step(way) },
      leave: () => { finish(true); document.activeElement?.blur() },
      unpick: () => { finish(true); pick(null) },
      became: () => { renumber(); before.clear() },
      // Stands the page at its `n`th screenful for a picture of all of it, and says where that is
      // and whether it's the last. First it goes through the page, so what waits to be seen comes in.
      all: async (n) => {
        const page = document.scrollingElement
        const to = (top) => { scrollTo({ top, behavior: 'instant' }); return drawn() }
        if (n === 0) {
          page.style.setProperty('scroll-snap-type', 'none', 'important')
          for (const el of document.body.querySelectorAll('*')) {
            const { position } = getComputedStyle(el)
            const { top, height } = el.getBoundingClientRect()
            if (position === 'sticky') for (const [name, value] of [['position', 'relative'], ['inset', 'auto']]) el.style.setProperty(name, value, 'important')
            // What stays put would be in every screenful, unless it's behind the whole page.
            if (position === 'fixed' && height < innerHeight * 0.8) stays.push([el, top + height / 2 > innerHeight / 2])
          }
          for (let top = 0, end = performance.now() + 2500; top < page.scrollHeight && performance.now() < end; top += innerHeight / 2) await to(top)
          for (let i = 0; i < 3; i++) {
            for (const a of moving()) a.finish()
            await nap(30)
          }
        }
        await to(n * innerHeight)
        const last = page.scrollTop + innerHeight >= page.scrollHeight - 1
        for (const [el, low] of stays) {
          if (low ? last : n === 0) el.style.removeProperty('clip-path')
          else el.style.setProperty('clip-path', 'inset(100%)', 'important')
        }
        await drawn()
        return JSON.stringify([page.scrollTop, last])
      },
    }),
  })

  // How far it is. `drawn`: it can be shown. `settled`: it looks as it's going to.
  const moving = () => document.getAnimations().filter((a) => a.playState === 'running' && Number.isFinite(a.effect?.getComputedTiming().endTime))
  ;(async () => {
    await Promise.race([new Promise((done) => listen('load', done)), nap(6000)])
    await Promise.race([document.fonts.ready, nap(1500)])
    scroll()
    await drawn()
    await drawn()
    // It takes the place of what looked finished, so it doesn't come in again.
    for (let i = 0; start.quick && i < 3; i++) {
      for (const a of moving()) a.finish()
      await nap(30)
    }
    // It takes the place of a page someone had something picked in.
    const again = start.pick && mode === 'edit' && !picked ? numbered(start.pick.n)[0] : null
    if (again && again.localName === start.pick.tag && (start.pick.text === undefined || brief(again) === start.pick.text)) pick(again)
    say({ t: 'drawn' })
    await nap(400)
    for (const end = performance.now() + 2500; moving().length && performance.now() < end;) await nap(100)
    await drawn()
    loading = false
    say({ t: 'settled', lines })
  })()
})
