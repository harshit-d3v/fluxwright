'use strict'

const fs = require('node:fs/promises')
const path = require('node:path')

// Everything outside the XML 1.0 Char production, including lone surrogates.
const INVALID_XML_CHARS =
  /[^\t\n\r\u0020-\ud7ff\ue000-\ufffd\u{10000}-\u{10FFFF}]/gu

function escapeXml(value, attr = false) {
  const s = String(value ?? '')
    .replace(INVALID_XML_CHARS, '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;')
    .replace(/\r/g, '&#13;')
  // Parsers normalize raw whitespace in attribute values, so keep it as char refs.
  return attr ? s.replace(/\n/g, '&#10;').replace(/\t/g, '&#9;') : s
}

function seconds(ms) {
  return ((Number(ms) || 0) / 1000).toFixed(3)
}

function isFailure(r) {
  return r.status === 'failed' || r.status === 'timedOut'
}

function counts(results) {
  return {
    tests: results.length,
    failures: results.filter(isFailure).length,
    skipped: results.filter((r) => r.status === 'skipped').length,
    time: seconds(results.reduce((sum, r) => sum + (Number(r.durationMs) || 0), 0)),
  }
}

function formatTestCase(r) {
  const parts = r.titlePath && r.titlePath.length ? r.titlePath : [r.title]
  // titlePath starts with the file, which is already the classname.
  const name = (parts.length > 1 && parts[0] === r.file ? parts.slice(1) : parts).join(' › ')
  const open = `    <testcase name="${escapeXml(name, true)}" classname="${escapeXml(r.file, true)}" time="${seconds(r.durationMs)}"`
  const err = r.error || {}
  if (isFailure(r)) {
    const message = err.message || (r.status === 'timedOut' ? 'Test timed out' : 'Test failed')
    return `${open}>
      <failure message="${escapeXml(message, true)}" type="${r.status}">${escapeXml(err.stack || message)}</failure>
    </testcase>`
  }
  if (r.status === 'skipped') return `${open}>\n      <skipped/>\n    </testcase>`
  if (r.status === 'flaky') {
    // Flaky passed on a retry: report it as passed, keep the earlier failure as output.
    const detail = err.stack || err.message
    const out = `Flaky: passed on retry ${r.retries ?? 1}.${detail ? `\n${detail}` : ''}`
    return `${open}>\n      <system-out>${escapeXml(out)}</system-out>\n    </testcase>`
  }
  return `${open}/>`
}

/** Formats a fluxwright-test report ({ startedAt, durationMs, results }) as JUnit XML. */
function formatJunitReport(report) {
  const results = report.results || []
  const byFile = new Map()
  for (const r of results) {
    const file = String(r.file ?? '')
    if (!byFile.has(file)) byFile.set(file, [])
    byFile.get(file).push(r)
  }
  // Workers finish files in any order; sorting by file keeps the output deterministic.
  const files = [...byFile.keys()].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
  const total = counts(results)
  const timestamp = report.startedAt ? ` timestamp="${escapeXml(report.startedAt, true)}"` : ''
  const lines = [
    '<?xml version="1.0" encoding="UTF-8"?>',
    `<testsuites name="fluxwright-test" tests="${total.tests}" failures="${total.failures}" skipped="${total.skipped}" errors="0" time="${seconds(report.durationMs)}">`,
  ]
  for (const file of files) {
    const suite = byFile.get(file)
    const c = counts(suite)
    lines.push(
      `  <testsuite name="${escapeXml(file, true)}" tests="${c.tests}" failures="${c.failures}" skipped="${c.skipped}" errors="0" time="${c.time}"${timestamp}>`,
      ...suite.map(formatTestCase),
      '  </testsuite>',
    )
  }
  lines.push('</testsuites>', '')
  return lines.join('\n')
}

async function writeJunitReport(report, outputPath) {
  const resolved = path.resolve(outputPath)
  await fs.mkdir(path.dirname(resolved), { recursive: true })
  await fs.writeFile(resolved, formatJunitReport(report), 'utf8')
  return resolved
}

module.exports = {
  escapeXml,
  formatJunitReport,
  writeJunitReport,
}
