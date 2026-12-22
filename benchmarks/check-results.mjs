// A failed adapter used to produce a green but incomplete comparison.
import { readFileSync } from "node:fs";

const rows = JSON.parse(readFileSync(process.argv[2], "utf8"));
const tools = process.env.REQUESTED?.trim()
  ? process.env.REQUESTED.split(",").map((s) => s.trim().toLowerCase())
  : ["fluxwright", "playwright", "puppeteer", "puppeteer-cluster", "crawlee", "selenium"];
const scenarios = new Map([
  ["1-browser-10-pages", 100], ["10-concurrent-browsers", 40], ["100-concurrent", 100],
  ["500-concurrent", 500], ["1000-queued", 1000], ["100-pdfs", 100], ["scraping-200", 200],
]);
if (process.env.CHAOS_ENABLED === "true") scenarios.set("chaos-1000-queued", 1000);
const missing = [];
for (const tool of tools) {
  for (const [scenario, jobs] of scenarios) {
    const matches = rows.filter((r) => r.tool === tool && r.scenario === scenario);
    if (matches.length !== 1 || matches[0].jobs !== jobs) missing.push(`${tool}/${scenario}`);
  }
}
if (missing.length) throw new Error(`Missing, duplicate or incomplete rows: ${missing.join(", ")}`);
