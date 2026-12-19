# Matched Chromium loopback trial

Use one checkout for all trials. Copy local_compare.rs to crates/fluxwright/examples and run `cargo build --release --locked -p fluxwright --example local_compare`. Set FLUX_DRIVER to that executable, FLUXWRIGHT_CHROMIUM to the explicit Chromium executable and CHROMEDRIVER to the exact matching local driver. Use a Python environment with psutil, Selenium and Playwright. No Playwright browser download is necessary. Run `python3 compare.py <new-results-directory> 100` on Linux. Use a child subreaper on containers where PID 1 cannot reap.

Three rounds rotate tool order. Each fresh driver/browser process uses one tab sequentially, ten validated warm-ups and 100 measured requests per round. A job navigates to a unique loopback HTML URL, waits for load, evaluates the same DOM expression and checks the returned sequence value. No retries. Timings exclude initial browser launch and final shutdown. Success throughput equals validated jobs divided by total measured time including failed jobs. Percentiles use nearest rank over successful attempts. The separate monitor sums process RSS for the driver, descendants and browser about every 50 ms after warm-up. This counts shared memory repeatedly, can miss short peaks, and is not private memory. The fixture server and monitor are outside those trees. All runs share the same CPU and memory limit and explicit browser binary. Rust and Python client overhead, built-in launch switches and protocol transports remain distinct. Do not generalize this small workload to concurrent or fresh-context jobs.

## Memory profiles

Pass `--memory-profiles` to include two opt-in Fluxwright configurations.
The runner rotates five drivers over five rounds, so each runs once in each
position. The original three-tool mode still runs three rounds. Use a fresh
output directory and rebuild the Rust example before each comparison.

* `fluxwright` uses the default headless settings.
* `fluxwright-windowless` adds only `--no-startup-window`. The measured page
  still runs in a fresh isolated context, using the normal renderer.
* `fluxwright-low` uses the low-memory preset. It also disables GPU and software
  rasterization and limits V8 old space. It is suitable for this text fixture
  only. Do not extrapolate to graphics workloads.

The headline comparison uses the default configurations. Report all profiles
separately, including failed validations, peak RSS and p95 latency. Summed
RSS can double count shared pages. An optimization must preserve the DOM
result and cleanup, and its resource tradeoffs should be visible.
