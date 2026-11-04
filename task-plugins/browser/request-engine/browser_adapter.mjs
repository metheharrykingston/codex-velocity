#!/usr/bin/env node
// Optional Playwright executor. Called only by browser / hybrid-fallback mode.
// Install Playwright and its Chromium once in the developer/runtime environment.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

function args(argv) {
  const out = { allowWrite: false };
  for (let i = 0; i < argv.length;) {
    if (argv[i] === "--allow-write") {
      out.allowWrite = true;
      i++;
      continue;
    }
    if (!["--origin", "--journey"].includes(argv[i]) || !argv[i + 1]) {
      throw new Error("expected --origin and --journey");
    }
    out[argv[i].slice(2)] = argv[i + 1];
    i += 2;
  }
  if (!out.origin || !out.journey) throw new Error("missing origin or journey");
  return out;
}

async function readStdin() {
  const chunks = [];
  for await (const chunk of process.stdin) chunks.push(chunk);
  const json = Buffer.concat(chunks).toString("utf8");
  if (json.length > 65536) throw new Error("inputs exceed 64 KiB");
  return JSON.parse(json);
}

async function main() {
  const { origin, journey, allowWrite } = args(process.argv.slice(2));
  const url = new URL(origin);
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password
    || url.search || url.hash || !["", "/"].includes(url.pathname)) {
    throw new Error("invalid authorized origin");
  }
  const inputs = await readStdin();
  // Playwright is deliberately optional: API execution has no browser dependency.
  const { chromium } = await import("playwright");
  const browser = await chromium.launch({ headless: true });
  try {
    const context = await browser.newContext({ acceptDownloads: false });
    context.setDefaultTimeout(15000);
    // Prevent any destination outside the explicitly authorized origin.
    await context.route("**/*", async route => {
      const req = route.request();
      if (new URL(req.url()).origin === url.origin
        && (allowWrite || ["GET", "HEAD"].includes(req.method()))) {
        await route.continue();
      } else {
        await route.abort("blockedbyclient");
      }
    });
    const page = await context.newPage();
    await page.goto(url.origin, { waitUntil: "domcontentloaded", timeout: 30000 });
    const module = await import(pathToFileURL(journey).href);
    if (typeof module.default !== "function") {
      throw new Error("journey module must export a default async function");
    }
    const result = await module.default(page, inputs);
    if (!result || typeof result !== "object" || Array.isArray(result)) {
      throw new Error("journey result must be an object");
    }
    process.stdout.write(JSON.stringify(result) + "\n");
  } finally {
    await browser.close();
  }
}

main().catch(err => {
  // Avoid echoing credentials, request bodies, or browser page content.
  process.stderr.write("browser_adapter: " + (err.code || err.name || "Error") + "\n");
  process.exitCode = 1;
});
