// The renderer frame's own page scripts, which src/web.rs calls. They live
// in a file served from the page's origin because the page's policy
// (stage.py) allows no eval: the frames draw uploaded designs, and
// `script-src` without 'unsafe-eval' stops `new Function` and `eval`.

// The body measured as `v3::Drawn` trees, as JSON (S-6). The body and root
// element's own paint is the page's background, not the design's.
window.design_frame_measure = () => {
  const clear = c => c === 'transparent' || c === 'rgba(0, 0, 0, 0)'
  const media = ['IMG','SVG','VIDEO','CANVAS','INPUT','TEXTAREA','SELECT','IFRAME']
  const walk = el => {
    const style = getComputedStyle(el)
    if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity) === 0) return {hidden: true}
    const box = el.getBoundingClientRect()
    const text = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())
    const painted = el !== document.body && (!clear(style.backgroundColor) || style.backgroundImage !== 'none' || style.boxShadow !== 'none' ||
      ['Top','Right','Bottom','Left'].some(k => parseFloat(style['border' + k + 'Width']) > 0 && !clear(style['border' + k + 'Color'])))
    return {width: box.width, height: box.height, content: text || media.includes(el.tagName.toUpperCase()) || painted,
      children: [...el.children].map(walk)}
  }
  return JSON.stringify(walk(document.body))
}

// Calls `report` once the page has drawn, and again whenever an image or
// other resource finishes loading (its size is then known). `report` is the
// same function on every call, so it listens once.
window.design_frame_after_draw = report => {
  const run = () => requestAnimationFrame(() => requestAnimationFrame(report))
  if (!report.listening) { report.listening = true; document.addEventListener('load', run, true) }
  run()
}

// The paper behind a drawing. `colour` is the theme's page colour as a CSS
// variable, so a mode or theme switch repaints it.
window.design_frame_paper = colour => {
  document.body.style.background = colour
}

// A navigation in a frame, handed to the page that owns the current route, so
// every frame and the route picker move together. False when no page takes it
// (the drop page), and the frame goes there itself. Sent once the click has
// returned, because the page calls back into this frame.
window.design_frame_ask_route = id => {
  if (typeof parent.design_event !== 'function') return false
  queueMicrotask(() => parent.design_event(window, JSON.stringify({navigate: id})))
  return true
}
