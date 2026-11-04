# Browser Request Engine V1: first verified smoke benchmark

Date: 2026-11-04
Source: GitHub Actions run https://github.com/metheharrykingston/codex-velocity/actions/runs/41803440524

This is an **isolated, synthetic local order-report workflow**, not a production
marketplace portal or a general speedup claim. The workflow performs a two-step
HTTP dependency lookup and verifies an order summary (17 orders, net 882000
minor currency units). Browser mode uses Chromium and reads the same summary
through a UI, API mode uses a Python HTTP client, and hybrid selects the API
path when it succeeds.

| Mode | Wall time run A | Wall time run B | Median |
| --- | ---: | ---: | ---: |
| Browser (Playwright + Chromium) | 1463.29 ms | 872.51 ms | 1167.90 ms |
| API (Python HTTP) | 61.64 ms | 60.37 ms | 61.00 ms |
| Hybrid (API successful) | 60.44 ms | 62.10 ms | 61.27 ms |

- Both rounds in **all three modes** passed result verification.
- All six results had evidence SHA-256
  `3e5754e95bbfe057158614f3c1c137a495b9af3c90a92293d5b287f1dc13944f`.
- Approximate wall-time ratio was **19.1x faster for API vs full browser**
  on this narrow fixture; the difference largely includes Chromium startup.
- The capture step also succeeded and reported 3 redacted request shapes.
- No model calls occurred **inside the plugin execution**.
- Process-tree CPU, RAM, cross-machine variance, service latency and
  reliability under authentication/session changes were **not measured**.
- Additional real-world authorized workflows and many more repetitions are
  necessary before making a broad efficiency claim.

The plugin code and CI smoke-test workflow live on the repository's main
branch. This report records observed CI output, not invented numbers.
