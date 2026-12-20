const test = require("node:test");
const assert = require("node:assert/strict");
const { execFileSync, spawn } = require("node:child_process");
const { once } = require("node:events");
const { mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } = require("node:fs");
const { watch } = require("node:fs/promises");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
require("../web/profile.js");
require("../web/leaks.js");

test("a failed heartbeat releases the application's CPU profiler", () => {
  const cpu = process.platform === "win32" ? "cpu_windows.go" : "cpu_unix.go";
  execFileSync("go", ["test", "-tags=integration", "-timeout=15s", "live.go", cpu, "live_test.go"],
    { cwd: join(__dirname, "../tools"), timeout: 90000 });
});

test("overlay adds live metrics, concurrent CPU and heap capture, and goroutine snapshots", { timeout: 90000 + Number(process.env.PROFILER_STRESS_SECONDS || 0) * 1000 }, async t => {
  const dir = mkdtempSync(join(tmpdir(), "go profiler-"));
  const cwd = join(__dirname, "workload");
  const base = join(dir, "run");
  const overlay = join(dir, "overlay.json");
  const binary = join(dir, process.platform === "win32" ? "sample.exe" : "sample");
  const files = readdirSync(join(cwd, "cmd/sample"));
  let changes, app;
  t.after(async () => {
    await changes?.return();
    if (app && app.exitCode === null && app.signalCode === null) {
      const done = once(app, "exit");
      app.kill();
      await done;
    }
    rmSync(dir, { recursive: true, force: true });
  });
  const Replace = {};
  for (const file of ["live.go", "cpu_unix.go", "cpu_windows.go"]) {
    Replace[`./cmd/sample/zz_openidea_profiler_${file}`] = join(__dirname, "../tools", file);
  }
  writeFileSync(overlay, JSON.stringify({ Replace }));
  execFileSync("go", ["build", `-overlay=${overlay}`, "-o", binary, "./cmd/sample"], { cwd, timeout: 60000 });
  changes = watch(dir, { signal: t.signal });
  const rates = { Memory: 65536, Block: 20000, Mutex: 5 };
  writeFileSync(base + ".rates", JSON.stringify(rates));
  app = spawn(binary, { cwd, env: { ...process.env, OPENIDEA_GO_PROFILER_SESSION: base } });
  let sequence = 0;
  async function next(action) {
    if (action) {
      writeFileSync(base + ".new", action);
      renameSync(base + ".new", base + ".cmd");
      sequence++;
    }
    for (;;) {
      const { value } = await changes.next();
      if (value.filename !== "run.state") continue;
      const state = JSON.parse(readFileSync(base + ".state"));
      if (state.Sequence < sequence) continue;
      assert.equal(state.Error, "");
      assert.equal(state.PID, app.pid);
      assert.deepEqual(state.Rates, rates);
      assert.ok(state.Time > 0 && state.Version.startsWith("go"));
      assert.equal(typeof state.Leaks, "boolean");
      assert.ok(state.Heap > 0 && state.Goroutines > 1 && state.CPU >= 0);
      return state;
    }
  }
  assert.equal((await next()).Recording, false);
  assert.equal((await next("record")).Recording, true);
  const during = await next("heapgc");
  assert.equal(during.Recording, true);
  assert.ok(during.RecordingMs > 0 && during.RecordingMs < 30000);
  const heap = await Pprof.decode(readFileSync(base + ".snapshot"));
  assert.ok(heap.metrics.some(m => m.name === "inuse_space"));
  const finished = await next("finish");
  assert.equal(finished.Recording, false);
  assert.equal(finished.RecordingMs, 0);
  const cpu = await Pprof.decode(readFileSync(base + ".cpu"));
  assert.ok(Pprof.aggregate(cpu, cpu.selected).root.total > 0);
  await next("goroutine");
  const goroutines = await Pprof.decode(readFileSync(base + ".snapshot"));
  assert.ok(Pprof.aggregate(goroutines, goroutines.selected).root.total > 1);
  const state = await next("goroutinedump");
  const raw = readFileSync(base + ".snapshot", "utf8");
  const dump = LeakDetective.compare(LeakDetective.parse(raw));
  assert.ok(dump.waits && dump.after > 1);
  assert.ok(dump.rows.some(r => r.after.stack.some(f => f.name === "main.main")));
  if (state.Leaks) {
    await next("goroutineleak");
    const data = await Pprof.decode(readFileSync(base + ".snapshot"));
    const view = LeakDetective.compare(LeakDetective.profile(data, data.selected));
    assert.ok(view.leakOnly);
    assert.equal(view.after, view.marked);
  }
  for (const kind of ["heap", "allocs", "block", "mutex", "threadcreate"]) {
    await next(kind);
    assert.ok((await Pprof.decode(readFileSync(base + ".snapshot"))).metrics.length);
  }
  if (process.env.PROFILER_STRESS_SECONDS) {
    const start = Date.now(), end = start + Number(process.env.PROFILER_STRESS_SECONDS) * 1000;
    let last = 0, samples = 0, gap = 0, cycles = 0;
    while (Date.now() < end) {
      const action = samples % 20 === 0 ? "record" : samples % 20 === 6 ? "heapgc" : samples % 20 === 10 ? "finish" : undefined;
      const state = await next(action);
      if (state.Time === last) continue;
      assert.ok(state.Time > last);
      if (last) gap = Math.max(gap,state.Time-last);
      last = state.Time;
      samples++;
      if (action === "finish") {
        assert.equal(state.Recording,false);
        const snapshot = await Pprof.decode(readFileSync(base + ".cpu"));
        assert.ok(Pprof.aggregate(snapshot,snapshot.selected).root.total > 0);
        cycles++;
      }
    }
    t.diagnostic(JSON.stringify({ elapsedMs:Date.now()-start,samples,maxGapMs:gap,cycles }));
  }
  assert.deepEqual(readdirSync(join(cwd, "cmd/sample")), files);
});
