const test = require("node:test");
const assert = require("node:assert/strict");
const { execFileSync, spawnSync } = require("node:child_process");
const { mkdtempSync, writeFileSync, rmSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
require("../web/profile.js");
require("../web/leaks.js");
const { parse, profile, compare, supports, advice } = LeakDetective;

const decode = async c => profile(await Pprof.decode(Buffer.from(c.binary, "base64")), 0);

test("binary, debug=1 and debug=2 profiles agree on worker growth and shutdown", async () => {
  const captures = JSON.parse(execFileSync("go", ["run", join(__dirname, "fixtures/goroutines.go")], {
    env:{ ...process.env, GODEBUG:"tracebacklabels=1" },
  }));
  const text = captures.map(c => parse(c.dump));
  const binary = await Promise.all(captures.map(decode));
  assert.ok(binary[0].time > 0);
  assert.equal(compare(binary[2], binary[0], binary[1]).outOfOrder, false);
  assert.equal(compare({ ...binary[0], time:1 }, binary[1]).outOfOrder, true);
  const counts = captures.map(c => parse(c.counts));
  for (const [before, after, drained] of [text, binary, counts]) {
    const result = compare(after, before);
    const worker = result.rows.find(r => r.frame.name === "main.worker");
    assert.deepEqual([worker.before.count, worker.after.count, worker.growth], [1, 3, 2]);
    assert.equal(result.rows[0], worker);
    assert.ok(worker.frame.file.endsWith("goroutines.go"));
    if (after === text[1]) {
      assert.deepEqual([...worker.after.waits], [["chan receive", 3]]);
      assert.equal(worker.after.ids.length, 3);
      assert.equal(worker.after.stack.at(-1).created, true);
      assert.equal(worker.after.parents.size, 1);
      assert.equal(result.ids.after.get([...worker.after.parents][0]).group, result.rows.find(r => r.frame.name === "main.main").after);
    } else assert.equal(worker.after.waits.size, 0);
    const end = compare(drained, after);
    const cleared = end.rows.find(r => r.frame.name === "main.worker");
    assert.deepEqual([cleared.before.count, cleared.after, cleared.growth], [3, undefined, -3]);
    const series = compare(drained, before, after);
    const collected = series.rows.find(r => r.frame.name === "main.worker");
    assert.deepEqual([collected.before.count, collected.during.count, collected.after, collected.growth], [1, 3, undefined, -1]);
    assert.deepEqual([series.before, series.during, series.after], [2, 4, 1]);
    assert.equal(series.marked, 0);
  }
  assert.throws(() => compare(text[1], counts[0]), /same (kind|format)/);
  assert.throws(() => compare(text[2], text[0], binary[1]), /same (kind|format)/);
  const labeled = await Pprof.decode(Buffer.from(captures[1].binary, "base64"));
  assert.equal(profile(labeled, 0, "pool=books").total, 3);
});

test("Go's leak-only profiles differ from a full dump with a runtime marker", async t => {
  const version = execFileSync("go", ["env", "GOVERSION"], { encoding:"utf8" });
  const minor = Number(version.match(/go1\.(\d+)/)?.[1]);
  const experimental = minor === 26 || process.env.GO_PROFILER_LEAK_EXPERIMENT === "1";
  if (!experimental && !(minor >= 27)) {
    t.skip("Requires Go 1.26 with the leak experiment or Go 1.27+");
    return;
  }
  const captures = JSON.parse(execFileSync("go", ["run", join(__dirname, "fixtures/leakprofile/main.go")], {
    env:experimental ? { ...process.env, GOEXPERIMENT:"goroutineleakprofile" } : process.env, timeout:90000,
  }));
  const binary = await Promise.all(captures.map(decode));
  const counts = captures.map(c => parse(c.counts));
  const text = captures.map(c => parse(c.dump));
  for (const [before, after] of [binary, counts, text]) {
    const view = compare(after, before);
    const row = view.rows.find(r => r.frame.name === "main.stranded");
    assert.equal(row.after.marked, 1);
    assert.equal(view.marked, 1);
    if (after === text[1]) {
      assert.deepEqual([view.before, view.after], [1, 2]);
      assert.equal(row.after.waits.get("chan receive"), 1);
      assert.equal(view.leakOnly, false);
    } else {
      assert.deepEqual([view.before, view.after], [0, 1]);
      assert.equal(row.after.waits.size, 0);
      assert.equal(view.leakOnly, true);
    }
  }
  assert.throws(() => compare(counts[1], parse("goroutine profile: total 0\n")), /same (kind|format)/);
});

test("go test timeout output includes the blocked test and ignores surrounding diagnostics", t => {
  const cwd = mkdtempSync(join(tmpdir(), "profiler timeout-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  writeFileSync(join(cwd, "slow_test.go"), `package slow
import ("testing"; "time")
func TestSlow(t *testing.T) { time.Sleep(10*time.Second) }
`);
  for (const extra of [[], ["-json"]]) {
    const run = spawnSync("go", ["test", ...extra, "-timeout=200ms", "slow_test.go"], { cwd, encoding:"utf8", timeout:60000 });
    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stdout, /panic: test timed out/);
    const result = compare(parse(run.stdout));
    assert.equal(result.signal, "timeout");
    const row = result.rows.find(r => r.after.stack.some(f => f.name.endsWith(".TestSlow")));
    assert.equal(row.after.waits.get("sleep"), 1);
    assert.equal(row.growth, null);
  }
});

test("a real runtime deadlock identifies nil channels and empty selects without claiming leak markers", t => {
  const cwd = mkdtempSync(join(tmpdir(), "profiler deadlock-"));
  t.after(() => rmSync(cwd, { recursive:true, force:true }));
  writeFileSync(join(cwd, "main.go"), `package main
func receive(ready chan<- struct{}) { var ch <-chan struct{}; close(ready); <-ch }
func main() { ready := make(chan struct{}); go receive(ready); <-ready; select {} }
`);
  const run = spawnSync("go", ["run", "main.go"], {
    cwd, encoding:"utf8", timeout:60000, env:{ ...process.env, GOTRACEBACK:"all" },
  });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /all goroutines are asleep - deadlock!/);
  const result = compare(parse(run.stderr));
  assert.equal(result.signal, "deadlock");
  assert.equal(result.marked, 0);
  const receiver = result.rows.find(r => r.frame.name === "main.receive");
  const main = result.rows.find(r => r.frame.name === "main.main");
  assert.equal(result.ids.after.get([...receiver.after.parents][0]).group, main.after);
  assert.match(advice(receiver.after), /nil channel/);
  assert.match(advice(main.after), /select \{\}/);
});

const stack = (id, wait, line = 23, parent = "spawn") => `goroutine ${id} [${wait}]:
example.org/q.(*Queue[...]).Next(0x${id}, {0x1, 0xa})
\tC:\\dev root\\queue.go:${line} +0x${id}
created by example.org/q.${parent} in goroutine ${id + 1}
\tC:\\dev root\\queue.go:50 +0x4

`;

test("full stacks keep call sites apart; IDs, arguments, offsets, durations and states do not split groups", () => {
  const before = parse(stack(1, "chan send, 5 minutes") + stack(2, "sleep", 21) + stack(3, "sleep", 22));
  const after = parse((stack(7, "select") + stack(8, "chan send, 1 minutes, locked to thread") +
    stack(9, "sleep", 22) + stack(10, "select", 23, "other")).replaceAll("\n", "\r\n"));
  const { rows } = compare(after, before);
  assert.deepEqual(rows.map(r => [r.before?.count || 0, r.after?.count || 0, r.growth]), [[1,2,1], [0,1,1], [1,1,0], [1,0,-1]]);
  assert.equal(rows[0].frame.name, "example.org/q.(*Queue[...]).Next");
  assert.equal(rows[0].frame.file, "C:\\dev root\\queue.go");
  assert.deepEqual([...rows[0].after.waits], [["select",1], ["chan send",1]]);
  assert.equal(rows[0].after.longest, 1);
  assert.equal(rows[0].before.longest, 5);
  assert.equal(rows.at(-1).frame.line, 21);
  assert.equal(rows.at(-1).after, undefined);
});

test("runtime evidence survives grouping and temporary stacks remain visible after drain", () => {
  const before = parse(stack(1, "sleep"));
  const during = parse(stack(2, "sleep") + stack(3, "chan send", 91));
  const after = parse(stack(4, "chan send (leaked) (scan)") + stack(8, "chan send, 9 minutes labels:{\"request\": \"(leaked)\"}"));
  const result = compare(after, before, during);
  assert.deepEqual([result.marked, result.rows.length, result.rows[0].after.marked], [1, 2, 1]);
  assert.equal(result.rows[0].after.longest, 9);
  assert.equal(result.rows[1].frame.line, 91);
  assert.equal(result.rows[1].growth, 0);
  assert.equal(result.rows[1].during.count, 1);
  const missing = parse("goroutine 68 [running]:\n\tgoroutine running on other thread; stack unavailable\n");
  assert.equal(compare(missing).incomplete, true);
  const traces = stack(6, "semacquire").replace("created by", "...92 frames elided...\ncreated by");
  assert.equal(compare(parse(traces)).incomplete, true);
});

test("creator totals show wait sites shifting without inflating the owner count", () => {
  const before = parse(stack(1, "sleep", 21) + stack(2, "sleep", 21));
  const during = parse(stack(3, "sleep", 21) + stack(4, "select", 22) + stack(5, "running", 23));
  const after = parse(stack(9, "select", 22) + stack(10, "select", 22) + stack(11, "select", 22, "other")
    + stack(12, "sleep", 21).replace("queue.go:50", "queue.go:51"));
  const { rows } = compare(after, before, during);
  const owner = rows[0].creator;
  assert.equal(rows[0].growth, 2);
  assert.equal(owner.frame.name, "example.org/q.spawn");
  assert.deepEqual([owner.before, owner.during, owner.after, owner.stacks], [2,3,2,3]);
  assert.equal(rows.filter(row => row.creator === owner).length, 3);
  const unknown = compare(parse("goroutine 8 [sleep]:\nmain.run()\n\tq.go:2\n"));
  assert.equal(unknown.rows[0].creator, undefined);
});

test("a creator ID links only within the dump that reported it, including grouped workers", () => {
  const before = parse(stack(1, "chan send") + stack(2, "sleep", 44));
  const after = parse(stack(1, "chan receive") + stack(8, "chan receive") + stack(9, "running", 55));
  const row = compare(after, before).rows.find(r => r.frame.line === 23);
  assert.deepEqual([...row.before.parents], ["2"]);
  assert.equal(before.ids.get("2").group.stack[0].line, 44);
  assert.deepEqual([...row.after.parents], ["2", "9"]);
  assert.equal(after.ids.get("2"), undefined);
  assert.equal(after.ids.get("9").group.stack[0].line, 55);
  const legacy = parse(stack(1, "select").replace(" in goroutine 2", ""));
  assert.equal(compare(legacy).rows[0].after.parents, undefined);
  const many = parse(Array.from({length:9}, (_, i) => stack(i + 1, "sleep")).join(""));
  const group = compare(many).rows[0].after;
  assert.equal(group.parents.size, 5);
  assert.equal(group.moreParents, true);
  assert.equal(group.count, 9);
  assert.doesNotThrow(() => JSON.stringify(compare(many)));
});

test("an exact goroutine search can inspect unsampled IDs in the last dump only", () => {
  const before = parse(stack(19, "chan send", 42) + stack(21, "select"));
  const after = parse(Array.from({length:8}, (_, i) => stack(i + 1, "sleep")).join("") +
    stack(19, "chan receive (leaked)") + stack(20, "select, 17 minutes", 42));
  const result = compare(after, before);
  const group = result.rows.find(r => r.frame.line === 23).after;
  assert.equal(group.ids.length, 5);
  assert.equal(result.ids.after.get("19").group, group);
  assert.equal(result.ids.after.get("19").wait, "chan receive");
  assert.equal(result.ids.after.get("19").marked, true);
  assert.equal(result.ids.after.get("19").parent, "20");
  assert.equal(result.ids.after.get("20").minutes, 17);
  assert.equal(result.ids.before.get("19").wait, "chan send");
  assert.equal(result.ids.after.has("21"), false);
  assert.equal(compare(parse("goroutine profile: total 0\n")).ids, undefined);
});

test("wait guidance distinguishes synchronization and terminal blocks from ordinary channels", () => {
  for (const [wait, pattern] of [
    ["chan send (nil chan)", /nil channel/], ["chan receive (nil chan) (leaked)", /nil channel/],
    ["select (no cases)", /select \{\}/], ["sync.Cond.Wait", /Signal.*Broadcast/],
    ["sync.WaitGroup.Wait", /Done/], ["sync.RWMutex.RLock", /lock/i],
    ["chan receive (durable)", /producer/], ["chan send", /receiver/], ["IO wait", /deadline/],
  ]) {
    const report = compare(parse(stack(1, wait)));
    assert.match(advice(report.rows[0].after), pattern, wait);
  }
  const fake = stack(1, "running").replace("]:", '] {"message":"panic: test timed out after 1s"}:');
  const earlier = parse("fatal error: all goroutines are asleep - deadlock!\n\n" + stack(1, "chan send"));
  assert.equal(compare(parse(fake), earlier).signal, undefined);
  assert.equal(compare(parse(stack(1, "running") + "panic: test timed out after 1s")).signal, undefined);
});

test("Go 1.26 and 1.27 traceback labels cannot change wait states or leak evidence", () => {
  const labels = `{"request": "secret ] (leaked), 99 minutes", pool: books}`;
  const first = stack(1, `chan receive, 2 minutes labels:${labels}`);
  const second = stack(2, "chan receive").replace("]:", `] ${labels}:`);
  const marked = stack(3, "chan receive (leaked)").replace("]:", `] ${labels}:`);
  const result = compare(parse(first + second + marked));
  assert.equal(result.rows.length, 1);
  assert.equal(result.marked, 1);
  assert.deepEqual([...result.rows[0].after.waits], [["chan receive", 3]]);
  assert.equal(result.rows[0].after.longest, 2);
  assert.doesNotMatch(JSON.stringify(result), /secret/);
  assert.throws(() => parse(stack(1, "sleep").replace("]:", "] {truncated:")));
});

test("debug=1 counts keep spaced paths, symbols and opaque labels separate from frame names", () => {
  const frame = "#\t0x15\tq.(*Queue[...]).Next+0x4\tC:\\dev root\\file.go:3\n";
  const input = `goroutine profile: total 8\n5 @ 0x13 0x14 0x15\n# labels: {"customer":"ignored"}\n${frame}\n3 @ 0x5\n${frame}\n`;
  const { rows, after } = compare(parse(input.replaceAll("\n", "\r\n")));
  assert.equal(rows.length, 1);
  assert.equal(after, 8);
  assert.equal(rows[0].frame.name, "q.(*Queue[...]).Next");
  assert.equal(rows[0].frame.file, "C:\\dev root\\file.go");
  assert.equal(rows[0].after.ids.length, 0);
  assert.equal(JSON.stringify(rows).includes("ignored"), false);
  for (const bad of [input.replace("total 8", "total 7"), input.trimEnd() + "\n# invalid", input + input,
    input + stack(1, "running"), stack(1, "running") + input, input.replace("5 @", "0 @"),
    input.replace("file.go:3", "file.go"), input.replace("5 @", "9007199254740993 @")]) {
    assert.throws(() => parse(bad));
  }
});

test("go test JSON ignores unrelated packages and rejects multiple dumps", () => {
  const event = (pkg, output) => JSON.stringify({ Action:"output", Package:pkg, Output:output }) + "\n";
  const single = event("one", "goroutine 58 [running]:\n") + event("two", "test output\n") + event("one", "q.Run()\n\tq.go:8\n");
  assert.equal(compare(parse(single)).rows[0].frame.name, "q.Run");
  assert.throws(() => parse(single + event("two", stack(1, "running"))));
  assert.throws(() => parse(single + "{"));
});

test("count weights, label filters and callers survive grouping without guessing wait reasons", () => {
  const metric = { name:"goroutine", unit:"count" };
  const sample = (name, count, label) => ({ values:[count], labels:[label], stack:[
    { name, file:"q.go", line:8 }, { name:"runtime.gopark", file:"proc.go", line:3 },
  ] });
  const data = { metrics:[metric], samples:[sample("q.A", 4, "pool=a"), sample("q.A", 6, "pool=b"), sample("q.B", 3, "pool=a")] };
  assert.equal(supports(metric), true);
  assert.equal(supports({ name:"goroutine", unit:"bytes" }), false);
  assert.equal(supports({ name:"threadcreate", unit:"count" }), false);
  const { rows } = compare(profile(data, 0), profile(data, 0, "pool=a"));
  assert.deepEqual(rows.map(r => [r.frame.name, r.growth]), [["q.A", 6], ["q.B", 0]]);
  assert.equal(rows[0].after.stack[0].name, "runtime.gopark");
  assert.equal(data.samples[0].stack[0].name, "q.A");
  assert.equal(rows[0].after.waits.size, 0);
  assert.throws(() => profile({ ...data, metrics:[{ name:"cpu", unit:"nanoseconds" }] }, 0));
  assert.throws(() => compare(profile(data, 0), profile({ ...data, metrics:[{ name:"goroutineleak", unit:"count" }] }, 0)));
  assert.throws(() => profile({ ...data, samples:[sample("q.A", Number.MAX_SAFE_INTEGER), sample("q.A", 1)] }, 0));
});

test("malformed, incomplete and oversized dumps fail without partial results", () => {
  for (const dump of ["", "goroutine profile: total 2\n", "panic: timeout\n", "goroutine 8 [IO wait]:\n",
    "goroutine 1 [running]:\nmain.main()\n\t/main.go:not-a-line", stack(1, "select") + stack(1, "select"),
    stack(2, "sleep") + "goroutine 3 [chan receive]:\nmain.worker()\n", stack(2, "sleep") + "goroutine 9 [chan",
    "goroutine 1 [select]:\n" + "main.main()\n\t/main.go:1\n".repeat(1025), "x".repeat(2 * 1024 ** 2 + 1),
    "∀".repeat(800000), "\n".repeat(100001) + stack(1, "sleep")]) assert.throws(() => parse(dump));
});
