const $ = selector => document.querySelector(selector)
const stage = $('#stage')
let width = '100%', revision = 0
for (const button of document.querySelectorAll('[data-width]')) {
  button.onclick = () => {
    width = button.dataset.width
    for (const item of document.querySelectorAll('[data-width]')) item.setAttribute('aria-pressed', item === button)
    if ($('iframe')) $('iframe').style.width = width
  }
}
function clear() {
  ++revision
  stage.replaceChildren()
  $('#empty').hidden = $('details').hidden = true
  $('output').textContent = ''
  return revision
}
async function openFile(files) {
  const current = clear()
  try {
    if (files.length !== 1 || files[0].size > 4194304) throw Error('Choose one JSON file up to 4 MiB.')
    const source = await files[0].text()
    if (current === revision) await draw({source})
  } catch (e) {
    if (current === revision) $('output').textContent = e.message
  }
}
$('#file').onchange = e => { openFile(e.target.files); e.target.value = '' }
window.ondragover = e => e.preventDefault()
window.ondrop = e => { e.preventDefault(); openFile(e.dataTransfer.files) }

async function draw(request) {
  const current = clear()
  try {
    window.designRequest = JSON.stringify(request)
    const frame = document.createElement('iframe')
    frame.title = 'Live design'
    frame.style.width = width
    const data = await new Promise((resolve,reject) => {
      const timer = setTimeout(() => reject(Error('Renderer timed out. Check the installed kit.')),30000)
      window.mounted = (child, metadata, inspect) => {
        if (child !== frame.contentWindow) return
        clearTimeout(timer)
        const info = JSON.parse(metadata)
        if (info.error) return reject(Error(info.error))
        child.requestAnimationFrame(() => child.requestAnimationFrame(() => {
          try { resolve({...info, ...JSON.parse(inspect()), text:child.document.body.innerText}) }
          catch (e) { reject(e) }
        }))
      }
      frame.src = 'render.html'
      stage.append(frame)
    })
    if (current !== revision) return
    $('details').hidden = false
    $('summary').textContent = data.title
    $('pre').textContent = data.notes.join('\n')
    return data
  } catch(e) {
    if (current !== revision) return
    stage.replaceChildren()
    $('output').textContent = e.message
    return {error:e.message}
  }
}

// CDP uses the same renderer with the file controls outside the screenshot.
window.preview = async request => {
  document.body.className = 'still'
  const data = await draw(request)
  if (data.error) return data
  const lines = [data.title, data.text, ...data.nodes, ...data.notes]
  return {outline:lines.join('\n')}
}
window.design_input = () => window.designRequest
window.design_ready = (child, metadata, inspect) => window.mounted(child, metadata, inspect)
