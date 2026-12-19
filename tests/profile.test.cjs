const test = require("node:test");
const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const { mkdtempSync, readFileSync, rmSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
const { gzipSync } = require("node:zlib");
require("../web/profile.js");
const { decode, aggregate, compare, format } = Pprof;

test("real Go CPU, heap, block and mutex totals match go tool pprof for every sample type", async t => {
  const dir = mkdtempSync(join(tmpdir(), "profiler test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const kinds = ["cpu", "mem", "block", "mutex"];
  const filename = kind => join(dir, `${kind}.pprof`);
  execFileSync("go", ["test", "-count=1", "-o", process.platform === "win32" ? "NUL" : "/dev/null",
    "-bench=BenchmarkEncode", "-run=^$", "-benchtime=500ms",
    ...kinds.map(k => `-${k}profile=${filename(k)}`), "."], { cwd: join(__dirname, "workload") });
  for (const kind of kinds) {
    const raw = execFileSync("go", ["tool", "pprof", "-raw", filename(kind)], { encoding: "utf8" });
    const values = raw.split("Samples:\n")[1].split("Locations")[0].split("\n")
      .filter(s => /^\s*\d+(\s+\d+)*:/.test(s))
      .map(s => s.split(":")[0].trim().split(/\s+/).map(Number));
    const profile = await decode(readFileSync(filename(kind)));
    assert.equal(profile.samples.length, values.length, kind);
    if (values.length) assert.equal(profile.metrics.length, values[0].length);
    for (const [i, metric] of profile.metrics.entries()) {
      const { root, functions } = aggregate(profile, i);
      assert.equal(root.total, values.reduce((n, row) => n + row[i], 0), `${kind}: ${metric.name}`);
      assert.equal(root.total, [...functions.values()].reduce((n, row) => n + row.self, 0));
    }
    if (kind === "cpu") {
      assert.equal(profile.metrics[profile.selected].name, "cpu");
      assert.ok(profile.labels.includes("operation=encode"));
      assert.ok(aggregate(profile, 1, "operation=encode").root.total > 0);
    }
  }
});

// Small, uncompressed profile.proto fixture; every integer here fits in one byte.
const bytes = (tag, data) => [tag * 8 + 2, data.length, ...data];
const string = text => bytes(6, Buffer.from(text));
const fixture = Uint8Array.from([
  ...bytes(1, [8, 1, 16, 2]),
  ...bytes(2, [...bytes(1, [1, 2]), ...bytes(2, [7])]),
  ...bytes(2, [8, 2, 16, 3]),
  ...bytes(4, [8, 1, ...bytes(4, [8, 1, 16, 7]), ...bytes(4, [8, 2, 16, 6])]),
  ...bytes(4, [8, 2, ...bytes(4, [8, 1, 16, 2])]),
  ...bytes(5, [8, 1, 16, 3, 32, 5]), ...bytes(5, [8, 2, 16, 4]),
  ...["", "cpu", "nanoseconds", "A", "B", "a.go"].flatMap(string),
]);

test("inline frames run caller to leaf; recursion counts once per function", async () => {
  for (const data of [fixture, gzipSync(fixture)]) {
    const { root, functions } = aggregate(await decode(data), 0);
    assert.equal(root.children.get("A").children.get("B").children.get("A").self, 7);
    assert.equal(functions.get("A").self, 10);
    assert.equal(functions.get("A").total, 10);
    assert.equal(functions.get("A").frame.line, 7);
    assert.equal(functions.get("B").total, 7);
    assert.equal(functions.get("B").self, 0);
    const decoded = await decode(data);
    const rows = Pprof.lines(decoded, 0, "");
    assert.deepEqual(rows.map(r => [r.frame.line, r.self, r.total]), [[2, 3, 10], [7, 7, 7]]);
    const edge = [{ name: "B", total: 7 }];
    assert.deepEqual(Pprof.neighbors(decoded, 0, "", "A"), [edge, edge]);
    assert.deepEqual(Pprof.neighbors(decoded, 0, "missing", "A"), [[], []]);
  }
});

test("comparison retains removed functions and distinguishes share from raw cost", () => {
  const input = values => aggregate({ samples: Object.entries(values).map(([name, n]) =>
    ({ stack: [{ name }], values: [n] })) }, 0);
  const rows = compare(input({ a: 10, b: 10 }), input({ a: 5, c: 5 }));
  assert.deepEqual(rows.map(x => [x.name, x.delta, x.change]), [["a", 5, 0], ["b", 10, 50], ["c", -5, -50]]);
  assert.equal(format(-1200000, "nanoseconds"), "-1.2 ms");
  assert.equal(format(1048576, "bytes"), "1 MiB");
});

test("rejects malformed, truncated and oversized input", async () => {
  for (const data of [[], [0], [8, 128], [10, 100, 8], [31, 139, 0], fixture.slice(0, -1), [...fixture, ...bytes(4, [8, 1])]]) {
    await assert.rejects(() => decode(Uint8Array.from(data)));
  }
  await assert.rejects(() => decode(new Uint8Array(16 * 1024 * 1024 + 1)), /too large/);
  await assert.rejects(() => decode(gzipSync(Buffer.alloc(49 * 1024 * 1024))), /too large/);
});

test("merged and path graphs retain recursive edges and apply thresholds", async () => {
  require("../web/graph.js");
  const p = await decode(fixture), summary = aggregate(p, 0);
  const draw = options => profileGraph(p, summary, 0, "", { limit: 20, nodePercent: 0, edgePercent: 0, ...options });
  const merged = draw({});
  assert.deepEqual(merged.nodes.map(n => n.item.name), ["A", "B"]);
  assert.deepEqual(merged.edges.map(e => [e.from.item.name, e.to.item.name, e.total]), [["A","B",7],["B","A",7]]);
  assert.equal(draw({ nodePercent: 75 }).nodes.length, 1);
  assert.equal(draw({ edgePercent: 75 }).edges.length, 0);
  assert.equal(draw({ limit: 1 }).nodes.length, 1);
  assert.deepEqual(draw({ paths: true }).nodes.map(n => [n.item.name, n.depth]), [["A",0],["B",1],["A",2]]);
});
