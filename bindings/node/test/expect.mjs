import assert from 'node:assert/strict'
import { once } from 'node:events'
import http from 'node:http'
import { createRequire } from 'node:module'
import fluxwright, { chromium, expect } from '../addon.js'

const require = createRequire(import.meta.url)
const { createExpect, setSoftErrorCollector, isFatalError, resolveUrl } = require('../expect.js')

assert.equal(fluxwright.expect, expect)

const server = http.createServer((req, res) => {
  res.setHeader('Content-Type', 'text/html')
  if (req.url === '/done') {
    return res.end('<title>Done Title</title><p id="done">Finished</p>')
  }
  res.end(`<!doctype html>
    <title>Start Title</title>
    <div id="vis" style="display:none">Hidden</div>
    <div id="hide">Visible</div>
    <button id="btn" disabled>Go</button>
    <input id="chk" type="checkbox">
    <input id="edt" readonly value="before">
    <p id="txt">  Loading   data  </p>
    <div id="cls" class="pill idle">Idle</div>
    <ul id="items"><li>One</li></ul>
    <div class="dup">First</div><div class="dup">Second</div>
    <div id="swap-host"><span id="swap">NotAnInput</span></div>
  `)
})
server.listen(0, '127.0.0.1')
await once(server, 'listening')
server.unref()
const base = `http://127.0.0.1:${server.address().port}`

// Option & argument validation before/without hitting browser.
assert.throws(() => expect(null), TypeError)
assert.throws(() => expect({}), TypeError)
assert.throws(() => expect.soft(null), TypeError)
assert.throws(() => expect.configure({ timeout: -1 }), TypeError)
assert.throws(() => expect.configure({ bogus: true }), TypeError)

// Regression: resolveUrl handles protocol-relative URLs and dot-segments via new URL().
{
  const fakePage = { _baseUrl: () => 'http://127.0.0.1:8080/app/index.html' }
  assert.equal(resolveUrl(fakePage, '/done'), 'http://127.0.0.1:8080/done')
  assert.equal(resolveUrl(fakePage, '//cdn.example.com/assets'), 'http://cdn.example.com/assets')
  assert.equal(resolveUrl(fakePage, '/a/../b'), 'http://127.0.0.1:8080/b')
  assert.equal(resolveUrl(fakePage, 'sub'), 'http://127.0.0.1:8080/app/sub')
}

// Regression: expanded isFatalError covers engine/CDP disconnect messages.
for (const msg of [
  'devtools websocket: closed',
  'engine is shut down',
  'browser context is closed',
  'Target closed',
  'Session with given id not found',
]) {
  assert.equal(isFatalError(new Error(msg)), true, `isFatalError should match: ${msg}`)
}

// Regression: count() and title() probes are bounded by timeout (never hang 30s).
{
  class FakePage {
    isClosed() { return false }
    title() { return new Promise(() => {}) }
    url() { return 'http://127.0.0.1/' }
  }
  class FakeLocator {
    _frames() { return [] }
    _query() { return '#hung' }
    count() { return new Promise(() => {}) }
  }
  const fakeExpect = createExpect(FakePage, FakeLocator, 5000)
  const t1 = Date.now()
  await assert.rejects(() => fakeExpect(new FakePage()).toHaveTitle('Hi', { timeout: 150 }), /Timed out 150ms/)
  assert.ok(Date.now() - t1 < 1500, 'toHaveTitle hung beyond bounded timeout')

  const t2 = Date.now()
  await assert.rejects(() => fakeExpect(new FakeLocator()).toHaveCount(1, { timeout: 150 }), /Timed out 150ms/)
  assert.ok(Date.now() - t2 < 1500, 'toHaveCount hung beyond bounded timeout')
}

// expect.poll retries a plain sync or async function; no browser needed.
{
  let calls = 0
  await expect.poll(() => ++calls, { intervals: [10] }).toBe(3)
  assert.equal(calls, 3, 'passes on the third call')

  let ready = 0
  await expect.poll(async () => (++ready < 3 ? 'loading' : 'ready'), { intervals: [10] }).not.toBe('loading')
  await expect.poll(async () => ({ status: 200, items: [1, 2] })).toEqual({ status: 200, items: [1, 2] })
  await expect.poll(() => 'fluxwright').toMatch(/^flux/)
  await expect.poll(() => 7).toBeGreaterThan(5)

  // Errors are retried like a locator probe's; the last one is reported.
  let flaky = 0
  await expect.poll(() => {
    if (++flaky < 3) throw new Error('not up yet')
    return 'up'
  }, { intervals: [10] }).toBe('up')
  await assert.rejects(
    () => expect.poll(() => { throw new Error('boom') }, { timeout: 100, intervals: [20] }).toBe(1),
    /Received: error: boom/,
  )
  await assert.rejects(() => expect.poll(() => { throw new Error('page is closed') }).toBe(1), /page is closed/)

  await assert.rejects(
    () => expect.poll(() => 1, { timeout: 150, intervals: [20], message: 'status check' }).toBe(2),
    (err) => {
      assert.match(err.message, /^status check\nexpect\.poll\(fn\)\.toBe: Timed out 150ms waiting for assertion\./)
      assert.match(err.message, /Expected: 2\nReceived: 1/)
      return true
    },
  )
  await assert.rejects(() => expect.poll(() => 3, { timeout: 100, intervals: [20] }).not.toBe(3), /Expected: not 3/)
  await assert.rejects(() => expect.configure({ timeout: 100 }).poll(() => 0, { intervals: [20] }).toBe(1), /Timed out 100ms/)

  const softErrors = []
  const prev = setSoftErrorCollector((err) => softErrors.push(err))
  try {
    await expect.soft.poll(() => 1, { timeout: 60, intervals: [20] }).toBe(2)
  } finally {
    setSoftErrorCollector(prev)
  }
  assert.equal(softErrors.length, 1)
  assert.match(softErrors[0].message, /expect\.poll\(fn\)\.toBe: Timed out 60ms/)

  assert.throws(() => expect.poll(1), TypeError)
  assert.throws(() => expect.poll(() => 1, { intervals: [] }), TypeError)
  assert.throws(() => expect.poll(() => 1, { intervals: [-1] }), TypeError)
  assert.throws(() => expect.poll(() => 1, { bogus: true }), TypeError)
  assert.throws(() => expect.soft.poll(() => 1, { message: 3 }), TypeError)

  const { expect: runnerExpect } = require('../test_runner.js')
  await runnerExpect.poll(async () => [1, 2]).toContain(2)
  assert.equal(runnerExpect.soft.poll, expect.soft.poll)

  // Shared value matchers: toHaveProperty and toThrow on expect.poll (VIR-47).
  let propAttempt = 0
  await expect.poll(() => (++propAttempt < 2 ? { a: {} } : { a: { b: 42 } }), { intervals: [10] }).toHaveProperty('a.b', 42)
  await expect.poll(() => ({ a: { b: undefined } })).toHaveProperty(['a', 'b'], undefined)
  await expect.poll(() => ({ a: {} })).not.toHaveProperty('a.b')
  let throwAttempt = 0
  await expect.poll(
    () => {
      const n = ++throwAttempt
      return () => {
        if (n >= 2) throw new RangeError('out of bounds')
      }
    },
    { intervals: [10] },
  ).toThrow(RangeError)
  await expect.poll(() => () => { throw new Error('boom') }).toThrow(/boom/)
  await expect.poll(() => () => 'ok').not.toThrow()
  await assert.rejects(
    () => expect.poll(() => () => 'ok', { timeout: 80, intervals: [20] }).toThrow('boom'),
    /Received: did not throw/,
  )

  // Hung async callback is cut off at the timeout (VIR-47).
  const tHang = Date.now()
  await assert.rejects(
    () => expect.poll(() => new Promise(() => {}), { timeout: 100, intervals: [10] }).toBe(1),
    /Received: no value in time/,
  )
  assert.ok(Date.now() - tHang < 1000, 'expect.poll hung beyond timeout')

  // Late rejection after a hung callback cuts off must not cause an unhandled rejection.
  await assert.rejects(
    () => expect.poll(() => new Promise((_, rej) => setTimeout(() => rej(new Error('late')), 180)), { timeout: 60 }).toBe(1),
    /Received: no value in time/,
  )

  // Prior observed value is preserved when a later callback hangs.
  let hangAfter = 0
  await assert.rejects(
    () => expect.poll(() => (++hangAfter === 1 ? Promise.resolve(1) : new Promise(() => {})), { timeout: 100, intervals: [10] }).toBe(2),
    /Received: 1/,
  )
  assert.equal(hangAfter, 2)

  // Prior transient error is preserved when a later callback hangs at the deadline.
  let errThenHang = 0
  await assert.rejects(
    () =>
      expect
        .poll(
          async () => {
            if (++errThenHang === 1) throw new Error('service 503')
            return new Promise(() => {})
          },
          { timeout: 100, intervals: [10] },
        )
        .toBe(200),
    /Received: error: service 503/,
  )
  assert.equal(errThenHang, 2)

  // timeout: 0 (unlimited) and > 2^31-1 ms (MAX_TIMER_MS) still await async callbacks beyond 1ms.
  let unlimitedCalls = 0
  await expect
    .poll(() => new Promise((r) => setTimeout(() => r(++unlimitedCalls), 30)), { timeout: 0, intervals: [10] })
    .toBe(2)
  assert.equal(unlimitedCalls, 2)
  await expect
    .poll(() => new Promise((r) => setTimeout(() => r('overflow-safe'), 30)), { timeout: 2 ** 31 })
    .toBe('overflow-safe')

  // A callback throwing an error with message "no value in time" before deadline is still retried.
  let sameMsgCalls = 0
  await expect.poll(
    async () => {
      if (++sameMsgCalls === 1) throw new Error('no value in time')
      return 'ok'
    },
    { timeout: 500, intervals: [10] },
  ).toBe('ok')
  assert.equal(sameMsgCalls, 2)

  // Slow async callback exceeding MAX_PROBE_TIMEOUT_MS (500ms) still succeeds within timeout.
  await expect.poll(() => new Promise((r) => setTimeout(() => r(42), 600)), { timeout: 2000, intervals: [10] }).toBe(42)
}

// Regression (VIR-55): transient timeout on a later probe does not clobber last observed state.
{
  let missingCalls = 0
  class FlakyMissingLocator {
    _frames() { return [] }
    _query() { return '#missing' }
    count() {
      missingCalls++
      return missingCalls === 1 ? Promise.resolve(0) : new Promise(() => {})
    }
  }
  let titleCalls = 0
  class FlakyTitlePage {
    isClosed() { return false }
    url() { return 'http://127.0.0.1/' }
    title() {
      titleCalls++
      return titleCalls === 1 ? Promise.resolve('Old Title') : new Promise(() => {})
    }
  }
  class AlwaysHangingPage {
    isClosed() { return false }
    url() { return 'http://127.0.0.1/' }
    title() { return new Promise(() => {}) }
  }
  const flakyExpect = createExpect(FlakyTitlePage, FlakyMissingLocator, 5000)
  await assert.rejects(
    () => flakyExpect(new FlakyMissingLocator()).not.toHaveText('anything', { timeout: 150 }),
    /Received: element not found \(count: 0\)/,
  )
  assert.ok(missingCalls >= 2, `expected at least 2 probes, got ${missingCalls}`)

  await assert.rejects(
    () => flakyExpect(new FlakyTitlePage()).toHaveTitle('New Title', { timeout: 150 }),
    /Received: "Old Title"/,
  )
  assert.ok(titleCalls >= 2, `expected at least 2 probes, got ${titleCalls}`)

  const hangingExpect = createExpect(AlwaysHangingPage, FlakyMissingLocator, 5000)
  await assert.rejects(
    () => hangingExpect(new AlwaysHangingPage()).toHaveTitle('New Title', { timeout: 150 }),
    /Received: error: page\.title: timed out/,
  )
}

const browser = await chromium.launch({ maxBrowsers: 1 })
try {
  const page = await browser.newPage({ baseURL: base })
  page.setDefaultTimeout(10_000)
  await page.goto('/start')

  // Immediate assertions prior to delayed mutation.
  await expect(page.locator('#vis')).toBeHidden()
  await expect(page.locator('#btn')).toBeDisabled()
  await expect(page.locator('#chk')).not.toBeChecked()
  await expect(page.locator('#chk')).toBeChecked({ checked: false })
  await expect(page.locator('#edt')).not.toBeEditable()
  await expect(page.locator('#late')).not.toBeAttached()
  await expect(page).not.toHaveURL('/done')

  // Schedule delayed async DOM mutations after immediate checks.
  await page.evaluate(() => {
    setTimeout(() => {
      document.title = 'Updated   Title'
      history.pushState({}, '', '/done')
      document.getElementById('vis').style.display = 'block'
      document.getElementById('hide').style.display = 'none'
      const btn = document.getElementById('btn')
      btn.disabled = false
      btn.setAttribute('data-status', 'ready-42')
      document.getElementById('chk').checked = true
      const edt = document.getElementById('edt')
      edt.readOnly = false
      edt.value = 'after'
      document.getElementById('txt').textContent = '  Loaded\n  42   items  '
      document.getElementById('cls').className = 'pill active primary'
      const li = document.createElement('li')
      li.textContent = 'Two'
      document.getElementById('items').appendChild(li)
      const late = document.createElement('div')
      late.id = 'late'
      late.style.display = 'none'
      document.body.appendChild(late)
      const dups = document.querySelectorAll('.dup')
      if (dups.length > 1) dups[1].remove()
      const inp = document.createElement('input')
      inp.id = 'swap'
      inp.value = 'swapped'
      document.getElementById('swap-host').replaceChildren(inp)
    }, 120)
  })

  // Delayed async assertions.
  await expect(page).toHaveTitle('Updated Title')
  await expect(page).toHaveTitle(/Updated\s+Title/g)
  await expect(page).not.toHaveTitle('Start Title')
  await expect(page).toHaveURL('/done')
  await expect(page).toHaveURL(`${base}/done`)
  await expect(page).toHaveURL(/\/done$/g)

  await expect(page.locator('#vis')).toBeVisible()
  await expect(page.locator('#vis')).not.not.toBeVisible()
  await expect(page.locator('#hide')).toBeHidden()
  await expect(page.locator('#hide')).not.toBeVisible()
  await expect(page.locator('#late')).toBeAttached()
  await expect(page.locator('#late')).toBeHidden()

  await expect(page.locator('#btn')).toBeEnabled()
  await expect(page.locator('#btn')).not.toBeDisabled()
  await expect(page.locator('#btn')).toHaveAttribute('data-status', 'ready-42')
  await expect(page.locator('#btn')).toHaveAttribute('data-status', /^ready-\d+$/)
  await expect(page.locator('#btn')).not.toHaveAttribute('data-status', 'pending')
  await expect(page.locator('#btn')).not.toHaveAttribute('data-missing', 'any')

  await expect(page.locator('#chk')).toBeChecked()
  await expect(page.locator('#edt')).toBeEditable()
  await expect(page.locator('#edt')).toHaveValue('after')
  await expect(page.locator('#edt')).toHaveValue(/^aft/)
  await expect(page.locator('#edt')).not.toHaveValue('before')

  await expect(page.locator('#txt')).toHaveText('Loaded 42 items')
  await expect(page.locator('#txt')).toHaveText(/Loaded \d+ items/g)
  await expect(page.locator('#txt')).toContainText('42 items')
  await expect(page.locator('#txt')).toContainText(/\d+ items/)
  await expect(page.locator('#txt')).not.toHaveText('Loading data')
  await expect(page.locator('#txt')).not.toContainText('Loading')

  await expect(page.locator('#cls')).toHaveClass('pill active primary')
  await expect(page.locator('#cls')).toHaveClass(/\bactive\b/)
  await expect(page.locator('#cls')).not.toHaveClass('pill idle')

  await expect(page.locator('#items li')).toHaveCount(2)
  await expect(page.locator('#items li')).not.toHaveCount(1)
  await expect(page.locator('#never')).toHaveCount(0)

  // Transient locator errors (strict violation & wrong element tag) are ignored until resolved.
  await expect(page.locator('.dup')).toHaveText('First')
  await expect(page.locator('#swap')).toHaveValue('swapped')

  // Positive toBeDisabled after delayed toggle.
  await page.evaluate(() => setTimeout(() => { document.getElementById('btn').disabled = true }, 100))
  await expect(page.locator('#btn')).toBeDisabled()

  // Validation errors on matcher arguments/options.
  await assert.rejects(() => expect(page.locator('#txt')).toHaveText(123), TypeError)
  await assert.rejects(() => expect(page.locator('#items li')).toHaveCount(-1), TypeError)
  await assert.rejects(() => expect(page.locator('#txt')).toHaveText('x', { bogus: 1 }), TypeError)
  await assert.rejects(() => expect(page.locator('#txt')).toHaveText('x', { timeout: NaN }), TypeError)

  // expect.configure({ timeout }) + per-call override + diagnostics.
  const shortExpect = expect.configure({ timeout: 200 })
  const inheritedExpect = shortExpect.configure({})
  const started = Date.now()
  await assert.rejects(
    () => inheritedExpect(page.locator('#txt')).toHaveText('Never'),
    (err) => {
      assert.match(err.message, /toHaveText/)
      assert.match(err.message, /200ms/)
      assert.match(err.message, /Expected: "Never"/)
      assert.match(err.message, /Received: "Loaded 42 items"/)
      return true
    },
  )
  assert.ok(Date.now() - started < 3000, `configured timeout took too long: ${Date.now() - started}ms`)

  // .not on missing element must fail rather than falsely pass.
  await assert.rejects(
    () => expect(page.locator('#missing')).not.toHaveText('anything', { timeout: 600 }),
    /element not found/,
  )

  await assert.rejects(
    () => expect(page).toHaveURL('/never', { timeout: 600 }),
    /Expected:.*\/never[\s\S]*Received:/,
  )

  // Regression: sticky /y RegExp semantics preserved (matches at index 0 only); /g does not mutate caller lastIndex.
  await expect(page.locator('#txt')).toHaveText(/Loaded/y)
  await expect(page.locator('#txt')).not.toHaveText(/42/y)
  const globalRe = /Loaded/g
  globalRe.lastIndex = 5
  await expect(page.locator('#txt')).toHaveText(globalRe)
  assert.equal(globalRe.lastIndex, 5, 'caller RegExp lastIndex must not be mutated')

  // Regression: expect.soft records failures without throwing and continues execution.
  const collectedSoft = []
  const prevCollector = setSoftErrorCollector((err) => collectedSoft.push(err))
  try {
    await expect.soft(page.locator('#txt')).toHaveText('SoftMismatch', { timeout: 120 })
    await expect.configure({ timeout: 120 }).soft(page).toHaveTitle('WrongSoftTitle')
    await expect.soft(page.locator('#txt')).toHaveText('Loaded 42 items', { timeout: 1000 })
  } finally {
    setSoftErrorCollector(prevCollector)
  }
  assert.equal(collectedSoft.length, 2, `expected 2 soft errors, got ${collectedSoft.length}`)
  assert.match(collectedSoft[0].message, /SoftMismatch/)
  assert.match(collectedSoft[1].message, /WrongSoftTitle/)

  await page.close()
} finally {
  await browser.close()
  server.close()
}
console.log('expect ok')
