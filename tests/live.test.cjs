const test = require("node:test");
const assert = require("node:assert/strict");
const { execFileSync, spawn } = require("node:child_process");
const { once } = require("node:events");
const { mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } = require("node:fs");
const { watch } = require("node:fs/promises");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
require("../web/profile.js");

test("overlay adds live metrics, concurrent CPU and heap capture, and goroutine snapshots", { timeout: 90000 }, async t => {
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
      assert.ok(state.Heap > 0 && state.Goroutines > 1 && state.CPU >= 0);
      return state;
    }
  }
  assert.equal((await next()).Recording, false);
  assert.equal((await next("record")).Recording, true);
  assert.equal((await next("heapgc")).Recording, true);
  const heap = await Pprof.decode(readFileSync(base + ".snapshot"));
  assert.ok(heap.metrics.some(m => m.name === "inuse_space"));
  assert.equal((await next("finish")).Recording, false);
  const cpu = await Pprof.decode(readFileSync(base + ".cpu"));
  assert.ok(Pprof.aggregate(cpu, cpu.selected).root.total > 0);
  await next("goroutine");
  const goroutines = await Pprof.decode(readFileSync(base + ".snapshot"));
  assert.ok(Pprof.aggregate(goroutines, goroutines.selected).root.total > 1);
  assert.deepEqual(readdirSync(join(cwd, "cmd/sample")), files);
});
