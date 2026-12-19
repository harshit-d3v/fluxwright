# Browser recovery checks

Run from the repository root. Outputs may contain local paths and diagnostic logs. Keep them outside source control. Use a fresh output directory or filename for each trial.

## Native tests

Set FLUXWRIGHT_CHROMIUM to a local browser executable. Set FLUXWRIGHT_FIREFOX to the native Firefox executable to include its native BiDi cases. Run the same command on each supported host. Cross compilation alone cannot validate browser launch or teardown.

    python3 tests/browser-recovery/native_repro.py --out native-results.jsonl

Use --package fluxwright for just the ten Firefox cases, including the shared Chromium contract. The default three rounds use exact test filters. The outer 210-second timeout leaves the HTTP tests time to report a failure from their own 180-second guard. Inspect each JSON line for the case, head, round, result, duration and logs.

On a Mac configured for remote automation, safari_check.py uses Selenium with Apple's safaridriver and a loopback fixture. It is a reference smoke test. It does not validate a Fluxwright Safari backend.

## One-CPU Chromium probe on Linux

Use an isolated machine where the benchmark can terminate its own browser processes. The short test checks recovery and cleanup. RSS growth needs a longer run with at least 90 post-warmup samples.

    cargo build --release --locked -p fluxwright-benchmarks --bin fluxwright-benchmarks
    export FLUXWRIGHT_CHROMIUM=/usr/bin/chromium
    d=tests/browser-recovery
    mkdir -p "$d/logs"
    python3 "$d/pressure.py" target/release/fluxwright-benchmarks "$d/logs/normal" 5 2
    python3 "$d/report.py" "$d/logs"
    python3 "$d/jobs.py" "$d/logs"
    python3 "$d/attempts.py" "$d/logs/normal"

The last two pressure arguments select zero or five competing workers and the duration in minutes. The harness pins itself and its descendants to the first available CPU. Use taskset to choose another. The benchmark selects browsers at least five seconds old at two-second intervals. A job in progress can finish after the deadline. Review context.json, latest.json and trace.log even when the health gate fails. If visible, context.json records cgroup v2 cpu.max and cpu.stat before and after each run. A rise in nr_throttled shows the shared group hit its quota. The counters include other workloads, even on separate CPUs. Run a separate isolated repeat before attributing a difference to a browser change. Use standard Python with assertions enabled for the audit scripts. jobs.py verifies normal worker priority, completed attempts, signal targets and cleanup. attempts.py assumes sequential acquisition and must be omitted when racing launches.

For current sequential runs, attempts.py checks launch retries within each
reservation and reports setup retries separately. A dead reused slot can force
a new reservation without a failed launch. The launch counter measures failed
Chrome starts tried again. Job retries count complete attempts retried by the
engine. Earlier 0a28ad6 traces combine setup and launch counts without the
reservation marker, so the two cannot be separated reliably from those logs.

For a separate CPU-rendering control, point FLUXWRIGHT_CHROMIUM at the installed browser binary, record its version, and pass --cpu-rendering to pressure.py. For example, on Debian with the packaged Chromium executable:

    FLUXWRIGHT_CHROMIUM=/usr/lib/chromium/chromium python3 "$d/pressure.py" target/release/fluxwright-benchmarks "$d/logs/cpu" 5 5 --cpu-rendering

The underlying benchmark option --soak-cpu-rendering selects headless mode with --no-startup-window, --disable-gpu and --disable-gpu-compositing. Its scenario name ends in -cpu-rendering. This changes rendering behavior. Record it separately from the default, even if a short run passes. The fault schedule, worker count, job retry limit and RSS threshold remain unchanged. This diagnostic mode does not guarantee forward progress under sustained contention.

The optional Linux wrappers use the Debian Chromium installation. no-window skips the startup window. windowless additionally disables GPU and software rasterization. direct-windowless bypasses the distribution wrapper. lose-first-two requires TRIAL_STATE pointing to an empty temporary directory and deliberately terminates its first two invocations. Keep these controls separate from the default launch. On the experimental acquisition branch alone, setting FLUXWRIGHT_PILOT=1 races three acquisitions, increasing resource use and changing per-browser capacity. Unset the variable to disable it.

audit_soak.py accepts a long-run directory containing progress.log, latest.json and exit.status. The comparison subdirectory contains a separate single-tab loopback benchmark.

## Public Firefox consumer

Use a fresh checkout and Python 3.12 or newer. The staging script reads
each package version and the target directory from Cargo metadata. The lock
template pins external dependencies and fills in the local versions at staging.

    d=tests/browser-recovery
    cargo package --locked --no-verify -p fluxwright-cdp -p fluxwright-core -p fluxwright
    python3 "$d/prepare_consumer.py"
    CHECK_LIVE_TIMEOUT=1 cargo run --locked --manifest-path "$d/consumer/Cargo.toml"

This exercises cancellation, a pending command deadline, a fresh job, event snapshots, trusted input, DOM evaluation, viewport and document PNG capture, and PDF printing. It does not verify registry installation.

## Native release checks

The Native Firefox workflow runs on pull requests and by manual dispatch.
Each Linux, Windows and macOS runner must find its installed Firefox and Google
Chrome executables. The job runs the feature-enabled unit suite, twenty
live executions and the standalone consumer. The final step checks for
leftover Firefox processes and profile directories on the dedicated runner.
On Unix we also check every recorded Firefox process group for live helpers.

Before distributing the Firefox feature, verify the following gates.

- Run the live tests on Linux, Windows and macOS on the release commit.
  Record browser versions, architecture and commit. Exercise cancellation,
  timeouts and subsequent reuse. Require clean process and profile inventories.
- Verify the public consumer from freshly extracted archives. Check dependency
  resolution without local overrides in the intended staging registry before
  distribution. Update the source-only availability notices in README.md
  and docs/FIREFOX.md in the release commit to name the approved version.
  Refresh consumer/Cargo.lock.in if packaged dependencies change.
- Document which public APIs work with Firefox, including unsupported pool,
  persistent profile, interception and CDP-specific operations. Require explicit
  errors or feature boundaries for unsupported behavior.
- Run Chromium cleanup and fixed-timing fault tests separately from rendering
  variants. Record failures and retries, inspect the two-hour RSS trace against
  50 MB/hour, and retain the logs.
- Require the normal CI matrix on the release head, independent reviews and
  explicit approval of the release destination. This workflow has read-only
  repository permissions and no publish step.

### Linux font cache on read-only hosts

The default local pool checks the nearest existing parent of the Fontconfig
cache under XDG_CACHE_HOME or HOME/.cache. If that location is unwritable,
the pool provides Chromium with an additional private font cache directory.
It includes /etc/fonts/fonts.conf and leaves existing FONTCONFIG_FILE,
FONTCONFIG_PATH and FONTCONFIG_SYSROOT settings alone. Chromium populates
the cache during ordinary launches. It is scoped to the engine and released
on shutdown. No browser profile is reused.

To reproduce, use the one-CPU commands on a Linux runner with a read-only
home, no writable global font cache and stale or missing font metadata.
Keep the initial cold launch in the measurement. Check that the engine's
fluxwright-<pid>-fonts-* directory disappears after shutdown.
