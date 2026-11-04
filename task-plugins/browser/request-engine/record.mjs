#!/usr/bin/env node
// Authorized Playwright traffic recorder: saves only redacted request SHAPES.
// No cookies, tokens, query values, request bodies or response payloads.
import { writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { createInterface } from "node:readline/promises";

function parseArgs(argv) {
  const args = { manual: false, allowWrite: false };
  for (let i = 0; i < argv.length; i++) {
    const part = argv[i];
    if (part === "--manual") args.manual = true;
    else if (part === "--allow-write") args.allowWrite = true;
    else if (["--origin", "--journey", "--out"].includes(part)) args[part.slice(2)] = argv[++i];
    else throw new Error("unknown option");
  }
  if (!args.origin || !args.out || (!args.journey && !args.manual)) {
    throw new Error("usage: --origin URL --out FILE [--journey FILE.mjs | --manual]");
  }
  return args;
}

function redactPathname(pathname) {
  return pathname.split("/").map(segment => {
    const decoded = (() => { try { return decodeURIComponent(segment); } catch { return segment; } })();
    if (decoded.includes("@") || /^[0-9]{4,}$/.test(decoded)
      || /^[a-f0-9]{8}-[a-f0-9-]{20,}$/i.test(decoded)
      || /^[A-Za-z0-9_-]{12,}$/.test(decoded)) return ":param";
    return segment;
  }).join("/");
}

async function main() {
  const a = parseArgs(process.argv.slice(2));
  const origin = new URL(a.origin);
  if (!["http:", "https:"].includes(origin.protocol) || origin.username
    || origin.password || origin.search || origin.hash
    || !["", "/"].includes(origin.pathname)) {
    throw new Error("origin must be explicit HTTP(S) origin without credentials or path");
  }
  const { chromium } = await import("playwright");
  const browser = await chromium.launch({ headless: !a.manual });
  const entries = [];
  const seen = new Map();
  try {
    const context = await browser.newContext({ acceptDownloads: false });
    await context.route("**/*", async route => {
      const req = route.request();
      const sameOrigin = new URL(req.url()).origin === origin.origin;
      const safe = ["GET", "HEAD"].includes(req.method());
      if (!sameOrigin || (!safe && !a.allowWrite)) {
        await route.abort("blockedbyclient");
      } else {
        await route.continue();
      }
    });
    context.on("request", req => {
      const url = new URL(req.url());
      if (url.origin !== origin.origin) return;
      const item = {
        method: req.method(),
        path_template: redactPathname(url.pathname),
        query_keys: [...url.searchParams.keys()].sort(),
        resource_type: req.resourceType(),
        // Header NAMES only. Never persist values.
        header_names: Object.keys(req.headers()).filter(k => !["authorization", "cookie", "set-cookie"].includes(k.toLowerCase())).sort(),
        status: null,
        count: 1
      };
      const key = JSON.stringify([item.method, item.pathname, item.query_keys]);
      const previous = seen.get(key);
      if (previous) previous.count++;
      else {
        seen.set(key, item);
        entries.push(item);
      }
    });
    context.on("response", response => {
      const req = response.request();
      const url = new URL(req.url());
      const key = JSON.stringify([req.method(), url.pathname, [...url.searchParams.keys()].sort()]);
      const entry = seen.get(key);
      if (entry) entry.status = response.status();
    });
    const page = await context.newPage();
    await page.goto(origin.origin, { waitUntil: "domcontentloaded", timeout: 30000 });
    if (a.manual) {
      const rl = createInterface({ input: process.stdin, output: process.stderr });
      try {
        await rl.question("Perform your authorized workflow in Chromium, then press Enter to finish capture. ");
      } finally {
        rl.close();
      }
    } else {
      const module = await import(pathToFileURL(a.journey).href);
      if (typeof module.default !== "function") throw new Error("journey must export default function");
      await module.default(page, {});
    }
    const capture = {
      schema_version: 1, origin: origin.origin,
      recorded_at: new Date().toISOString(), redacted: true,
      note: "Metadata only. Review, parameterize and verify a replay recipe before executing.",
      requests: entries
    };
    writeFileSync(a.out, JSON.stringify(capture, null, 2) + "\n", { mode: 0o600 });
    process.stdout.write(JSON.stringify({
      status: "CAPTURED", request_types: entries.length, output: a.out,
      redacted: true, model_calls: 0
    }) + "\n");
  } finally {
    await browser.close();
  }
}
main().catch(err => {
  process.stderr.write("recorder: " + (err.code || err.name || "Error") + "\n");
  process.exitCode = 1;
});
