// Binding methods and page options that no other test calls, each run once against Chrome.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import http from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import fluxwright from '../addon.js'

const server = http.createServer((req, res) => {
  if (req.url === '/teapot') {
    res.statusCode = 418
    res.statusMessage = 'Short And Stout'
    return res.end('tea')
  }
  if (req.url === '/api') {
    res.setHeader('Content-Type', 'application/json')
    res.setHeader('X-Gaps', 'one')
    return res.end(JSON.stringify({ method: req.method }))
  }
  res.setHeader('Content-Type', 'text/html')
  res.end('<title>gaps</title>')
})
server.listen(0, '127.0.0.1')
await once(server, 'listening')
server.unref()
const base = `http://127.0.0.1:${server.address().port}`

const browser = await fluxwright.chromium.launch({ maxBrowsers: 1 })
try {
  // setDefaultNavigationTimeout, setViewportSize, getByText, nth, dragTo, mouse and keyboard down/up.
  const page = await browser.newPage()
  page.setDefaultNavigationTimeout(15_000)
  await page.setViewportSize({ width: 640, height: 480 })
  assert.deepEqual(await page.evaluate(() => [innerWidth, innerHeight]), [640, 480])
  await page.goto(
    'data:text/html,<body style="margin:0"><p>first</p><p>second</p><span>Unique Label</span>' +
      '<div id="src" style="position:absolute;left:20px;top:100px;width:30px;height:30px"></div>' +
      '<div id="dst" style="position:absolute;left:200px;top:100px;width:30px;height:30px"></div>' +
      '<div id="pad" style="position:absolute;left:20px;top:200px;width:50px;height:50px"></div>' +
      '<input id="k" style="position:absolute;left:20px;top:300px"></body>',
  )
  await page.evaluate(() => {
    window.__events = []
    const log = (e) => window.__events.push(`${e.target.id}:${e.type}`)
    document.getElementById('src').addEventListener('mousedown', log)
    document.getElementById('dst').addEventListener('mouseup', log)
    document.getElementById('pad').addEventListener('mousedown', log)
    document.getElementById('pad').addEventListener('mouseup', log)
    const k = document.getElementById('k')
    k.addEventListener('keydown', (e) => window.__events.push(`k:keydown:${e.key}`))
    k.addEventListener('keyup', (e) => window.__events.push(`k:keyup:${e.key}`))
  })
  assert.equal(await page.getByText('Unique Label').textContent(), 'Unique Label')
  assert.equal(await page.locator('p').nth(1).textContent(), 'second')
  await page.locator('#src').dragTo(page.locator('#dst'))
  await page.mouse.move(45, 225)
  await page.mouse.down()
  await page.mouse.up()
  await page.click('#k')
  await page.keyboard.down('Shift')
  await page.keyboard.up('Shift')
  assert.deepEqual(await page.evaluate(() => window.__events), [
    'src:mousedown',
    'dst:mouseup',
    'pad:mousedown',
    'pad:mouseup',
    'k:keydown:Shift',
    'k:keyup:Shift',
  ])

  // Dialog.defaultValue: a prompt's preset text.
  let seen = null
  page.on('dialog', async (dialog) => {
    seen = [dialog.type(), dialog.message(), dialog.defaultValue()]
    await dialog.accept('typed')
  })
  assert.equal(await page.evaluate(() => prompt('Name?', 'preset')), 'typed')
  assert.deepEqual(seen, ['prompt', 'Name?', 'preset'])

  // Request.resourceType and Response.statusText on a navigation (goto itself returns nothing).
  const types = []
  page.on('request', (request) => types.push(request.resourceType()))
  const [res] = await Promise.all([
    page.waitForResponse((r) => r.url().endsWith('/teapot')),
    page.goto(`${base}/teapot`),
  ])
  assert.equal(res.status(), 418)
  assert.equal(res.statusText(), 'Short And Stout')
  assert.ok(types.includes('document'), JSON.stringify(types))
  await page.close()

  // APIRequestContext head/patch/dispose; APIResponse statusText/headersArray/dispose.
  const ctx = await browser.newContext()
  try {
    const head = await ctx.request.head(`${base}/api`)
    assert.equal(head.status(), 200)
    assert.equal(head.statusText(), 'OK')
    assert.ok(
      head.headersArray().some((h) => h.name.toLowerCase() === 'x-gaps' && h.value === 'one'),
      JSON.stringify(head.headersArray()),
    )
    await head.dispose()
    const patched = await ctx.request.patch(`${base}/api`, { data: { a: 1 } })
    assert.deepEqual(await patched.json(), { method: 'PATCH' })
    await patched.dispose()
    await ctx.request.dispose()
  } finally {
    await ctx.close()
  }

  // Page options: offline, javaScriptEnabled, geolocation with permissions, isMobile.
  const offline = await browser.newPage({ offline: true })
  await offline.goto('data:text/html,<title>t</title>')
  assert.equal(await offline.evaluate(() => navigator.onLine), false)
  await assert.rejects(offline.goto(`${base}/`))
  await offline.close()

  const noJs = await browser.newPage({ javaScriptEnabled: false })
  await noJs.goto("data:text/html,<title>static</title><script>document.title = 'ran'</script>")
  assert.equal(await noJs.title(), 'static')
  await noJs.close()

  const located = await browser.newPage({
    geolocation: { latitude: 35.68, longitude: 139.69 },
    permissions: ['geolocation'],
  })
  await located.goto(`${base}/`)
  const coords = await located.evaluate(
    () =>
      new Promise((ok, err) =>
        navigator.geolocation.getCurrentPosition((p) => ok([p.coords.latitude, p.coords.longitude]), err),
      ),
  )
  assert.deepEqual(coords, [35.68, 139.69])
  await located.close()

  const mobile = await browser.newPage({ isMobile: true, viewport: { width: 390, height: 800 } })
  await mobile.goto("data:text/html,<meta name=viewport content='width=device-width'><title>m</title>")
  assert.equal(await mobile.evaluate(() => innerWidth), 390)
  await mobile.close()
} finally {
  await browser.close()
  server.close()
}

// connectOverCDP to a Chrome started elsewhere, as a remote browser is: only its error path
// was tested. Chrome writes its debugging address to DevToolsActivePort in its profile.
{
  const profile = await mkdtemp(join(tmpdir(), 'fluxwright-node-cdp-'))
  const args = ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`]
  args.push('--no-first-run', '--no-default-browser-check', 'about:blank')
  if (process.env.FLUXWRIGHT_NO_SANDBOX) args.unshift('--no-sandbox')
  const chrome = spawn(findChrome(), args, { stdio: 'ignore' })
  try {
    let wsUrl = null
    for (let i = 0; i < 200 && !wsUrl; i++) {
      try {
        const [port, path] = (await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).split('\n')
        if (port && path) wsUrl = `ws://127.0.0.1:${port.trim()}${path.trim()}`
      } catch {}
      if (!wsUrl) await new Promise((r) => setTimeout(r, 100))
    }
    assert.ok(wsUrl, 'Chrome wrote no DevToolsActivePort within 20 s')
    const remote = await fluxwright.chromium.connectOverCDP(wsUrl)
    try {
      const page = await remote.newPage()
      await page.goto('data:text/html,<title>over-cdp</title>')
      assert.equal(await page.title(), 'over-cdp')
      await page.close()
    } finally {
      await remote.close()
    }
  } finally {
    chrome.kill()
    await new Promise((r) => setTimeout(r, 500))
    await rm(profile, { recursive: true, force: true }).catch(() => {})
  }
}
console.log('api_gaps ok')

/** Chrome's path: FLUXWRIGHT_CHROMIUM, else where the CI runners (and most machines) have it. */
function findChrome() {
  if (process.env.FLUXWRIGHT_CHROMIUM) return process.env.FLUXWRIGHT_CHROMIUM
  const candidates = {
    win32: [
      'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
      'C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe',
    ],
    darwin: ['/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'],
  }[process.platform] ?? ['/usr/bin/google-chrome', '/usr/bin/google-chrome-stable', '/usr/bin/chromium', '/usr/bin/chromium-browser']
  const found = candidates.find((p) => existsSync(p))
  assert.ok(found, `no Chrome in ${candidates.join(', ')}; set FLUXWRIGHT_CHROMIUM`)
  return found
}
