#!/usr/bin/env python3
"""Local, read-only order-report portal for request-engine integration tests."""
from __future__ import annotations
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from urllib.parse import urlsplit

BATCH_ID = "batch_oct2026"
SUMMARY = {"data": {"batch_id": BATCH_ID, "orders": 17,
                    "gross_cents": 923000, "refund_cents": 41000,
                    "net_cents": 882000}}

HTML = """<!doctype html>
<html><head><meta charset="utf-8"><title>Order Report Fixture</title></head>
<body><main><h1>October Order Summary</h1>
<button id="fetch-report">Fetch order summary</button>
<pre id="summary">Pending</pre></main>
<script>
document.getElementById("fetch-report").addEventListener("click", async () => {
  const batch = await (await fetch("/api/batches/2026-10")).json();
  const report = await (await fetch("/api/batches/" + encodeURIComponent(batch.data.batch_id) + "/summary")).json();
  document.getElementById("summary").textContent = JSON.stringify(report.data);
});
</script></body></html>"""


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/":
            body = HTML.encode()
            content_type = "text/html; charset=utf-8"
            status = 200
        elif path == "/api/batches/2026-10":
            body = json.dumps({"data": {"month": "2026-10", "batch_id": BATCH_ID}}).encode()
            content_type = "application/json"
            status = 200
        elif path == f"/api/batches/{BATCH_ID}/summary":
            body = json.dumps(SUMMARY).encode()
            content_type = "application/json"
            status = 200
        else:
            body = b'{"error":"not_found"}'
            content_type = "application/json"
            status = 404
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, format, *args):
        pass


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    if args.host not in {"127.0.0.1", "::1", "localhost"}:
        parser.error("fixture only binds loopback")
    print(f"fixture: http://{args.host}:{args.port}", flush=True)
    ThreadingHTTPServer((args.host, args.port), Handler).serve_forever()
