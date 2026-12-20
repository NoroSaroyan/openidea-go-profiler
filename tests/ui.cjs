// Smoke-test the packaged page with OpenIDEA's actual iframe bridge in an isolated Chromium.
const { chromium } = require("playwright-core");
const { readFileSync, mkdtempSync, rmSync } = require("node:fs");
const { join } = require("node:path");
const { tmpdir } = require("node:os");
const { execFileSync, spawnSync } = require("node:child_process");
const assert = require("node:assert/strict");

async function run(browser, dir) {
  const project = join(__dirname, "workload");
  const path = join(dir, "run.pprof");
  execFileSync("go", ["test", "-o", process.platform === "win32" ? "NUL" : "/dev/null", "-bench=.",
    "-benchtime=500ms", `-cpuprofile=${path}`, `-memprofile=${path}.mem`, "."], { cwd: project });
  const cpu = readFileSync(path).toString("base64"), heap = readFileSync(path + ".mem").toString("base64");
  const goroutines = JSON.parse(execFileSync("go", ["run", join(__dirname, "fixtures/goroutines.go")]));
  const compiler = spawnSync("go", ["build", "-o", process.platform === "win32" ? "NUL" : "/dev/null", "-gcflags=-m=2", "."], { cwd: project, encoding: "utf8" });
  assert.equal(compiler.status, 0, compiler.stderr);
  const helper = name => JSON.parse(execFileSync("go", ["run", "../../tools/" + name + ".go", "."], { cwd: project }));
  const {functions, revisions} = JSON.parse(execFileSync("go",
    ["run", "../../tools/functions.go", ".", join(dir, "go-events-empty"), ""], { cwd: project }));
  const layout = helper("layout");
  for (const row of layout.rows) {
    row.File = row.File.split(/[\\/]/).at(-1);
    row.Editable = !!row.Edit;
    delete row.Edit;
  }
  const sdk = process.env.OPENIDEA_SOURCE;
  const bridge = readFileSync(join(sdk, "src/features/plugins/views/frame-bridge.js"), "utf8").trim().replace(/;$/, "");
  const page = await browser.newPage({ viewport: { width: 1080, height: 440 } });
  if (process.env.GO_PROFILER_AXE) await page.addInitScript({ path: require.resolve("axe-core/axe.min.js") });
  page.setDefaultTimeout(5000);
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  page.on("console", msg => { if (msg.type() === "error") errors.push(msg.text()); });
  await page.route("http://openidea-plugin.localhost/**", route => {
    const file = new URL(route.request().url()).pathname.split("/").at(-1);
    if (file !== "index.html") return route.fulfill({ path: join(__dirname, "../web", file) });
    const html = readFileSync(join(__dirname, "../web/index.html"), "utf8");
    return route.fulfill({ contentType: "text/html",
      headers: { "Content-Security-Policy": "sandbox allow-scripts; default-src 'none'; script-src http://openidea-plugin.localhost 'unsafe-inline'; style-src http://openidea-plugin.localhost 'unsafe-inline'" },
      body: html.replace("<head>", () => `<head><script>(${bridge})(null)</script>`) });
  });
  await page.setContent(`<style>body{margin:0}iframe{width:100%;height:100%;border:0}</style>`);
  const frame = page.frameLocator("iframe");
  await page.evaluate(({ cpu, heap, goroutines, root, log, functions, revisions, layout }) => {
    const send = msg => document.querySelector("iframe").contentWindow.postMessage({ tag: "openidea-view", ...msg }, "*");
    const file = (name, data) => ({ name, data: Uint8Array.from(atob(data), c => c.charCodeAt(0)) });
    window.dark = () => send({ theme: { dark: true, vars: {} } });
    window.light = () => send({ theme: { dark: false, vars: {} } });
    const reply = v => send({ text: JSON.stringify(v) });
    window.inject = reply;
    window.catalog = { root, modules:["example.org/workload"], configurations: [
      { config: ".openidea/run.local.toml:user:local", label: "Local API", package: "./cmd/api", files: 1, variables: 2 },
      { label: "go build example.org/workload/cmd/api", package: "./cmd/api" },
      { label: "go build example.org/workload/cmd/sample", package: "./cmd/sample" },
    ], selected: "./cmd/sample", file: "cmd/sample/main.go", files: ["record.go", "escapes.go", "cmd/sample/main.go"] };
    window.selectGoFile = target => reply({ package: target });
    let active = false, tick = 0, recording = false;
    function sample(restored = false) {
      tick++;
      const output = "Sample running\n" + (window.moreOutput || "");
      reply({ live: { target: window.launch.package, variables: window.launch.config ? 3 : 0,
        restored, position:output.length, output: restored || tick === 1 ? output : "", exit: null,
        waiting: false, stalled:!!window.stalled, stats: { time:Date.now() - Math.max(0, 50-tick) * 5000, pid: 1234, cpu: 51 + 14 * Math.sin(tick), heap: 65536 * (180 + tick % 7),
          goroutines: 8 + tick % 3, recording, recordingMs: restored && recording ? 43000 : undefined } } });
    }
    window.drop = () => send({ fileDrop: [file("first", cpu), file("second", cpu)] });
    window.dropGoroutines = (first = 0, count = 2) => send({ fileDrop: goroutines.slice(first, first + count).map((c, i) => file(`workers-${first+i}.pprof`, c.binary)) });
    window.dropMixed = () => send({ fileDrop: [file("one", goroutines[0].binary), file("two", heap), file("three", goroutines[2].binary)] });
    window.dropDumps = (format, count) => send({ fileDrop: goroutines.slice(0, count).map((c, i) => ({
      name:`workers-${i}.txt`, data:new TextEncoder().encode(c[format]),
    })) });
    window.bad = () => send({ fileDrop: [file("invalid", "AAAA")] });
    window.addEventListener("message", ({ data: m }) => {
      if (m.op === "openFile") send({ reply: m.call, value: file(window.nextFile || "heap.pprof", heap) });
      if (m.op === "saveFile") {
        window.saved = m.args.bytes.length;
        send({ reply: m.call, value: "saved" });
      }
      if (m.text) {
        window.last = JSON.parse(m.text);
        if (last.op === "source") window.sourceClicks = (window.sourceClicks || 0) + 1;
        window.requestToken = last.token;
        delete last.token;
        if (last.op === "discover") reply(window.catalog);
        if (last.op === "history") reply({history:window.historyItems || [], retaining:!!window.retain});
        if (last.op === "import") {
          if (window.holdImports) {
            holdImports.push({token:window.requestToken, name:last.name});
            return;
          }
          window.incoming ||= [];
          window.incoming.push(last.data);
          if (last.index + 1 === last.count) {
            const entry = {id:"stored",name:last.name,time:Date.now()};
            window.historyItems = [entry];
            reply({token:window.requestToken, imported:entry});
          }
        }
        if (last.op === "reopen") reply({token:window.requestToken,index:0,count:1,name:window.historyItems[0].name,entry:window.historyItems[0],data:window.incoming[0]});
        if (last.op === "hide") {
          window.historyItems[0].hidden = true;
          reply({history:window.historyItems,retaining:true});
        }
        if (last.op === "purge") { window.historyItems=[]; reply({history:[],retaining:true}); }
        if (last.op === "test") {
          reply({token:window.requestToken-1, error:"Stale reply"});
          const kinds = [last.kind, ...(last.also || [])];
          kinds.forEach((kind,i) => reply({token:window.requestToken,data:kind === "cpu" ? cpu : heap,index:0,count:1,
            name:i ? "extra-" + kind + ".pprof" : "test.pprof",
            workload:{index:i,count:kinds.length,package:last.package,filter:last.filter,rates:{Memory:524288,Block:10000,Mutex:10},output:"BenchmarkEncode 100 2.50 ns/op"}}));
        }
        if (last.kind === "goroutinedump" && ["service","snapshot"].includes(last.op)) {
          window.dumpRequests = (window.dumpRequests || 0) + 1;
          const index = (window.dumpRequests - 1) % 3;
          reply({ token:window.requestToken - 1, session:last.session, dump:"unexpected stale text" });
          reply({ token:window.requestToken, session:"another session", dump:"unexpected other text" });
          reply({ session:last.session, dump:"unexpected untagged text" });
          const result = { token:window.requestToken, session:last.session, dump:goroutines[index].dump };
          if (window.holdDump) {
            window.holdDump = false;
            window.heldToken = result.token;
            window.releaseDump = () => reply(result);
            return;
          }
          if (window.finishOnDump) {
            window.finishOnDump = false;
            reply({ live:{ id:last.session, target:"./other", exit:0, waiting:false,
              stats:{ pid:2345, cpu:4, heap:1024, goroutines:3, leaks:false, recording:false } } });
          }
          reply(result);
          return;
        }
        if (last.op === "service") send({ text: JSON.stringify({ error: "Permission denied", denied: true }) });
        if (last.op === "analyze") {
          window.analyzed = last;
          const result = last.kind === "escape" ? log.split("\n").filter(l => !last.file || l.startsWith("./" + last.file + ":")).join("\n")
            : window.failSecond ? { ...layout, rows: [layout.rows[0], { ...layout.rows[0], File:"second.go", Name:"second" }] } : layout;
          reply({ analysis: last.kind, target: last.file || last.package || "Whole project", report: last.kind === "layout" ? "sample" : undefined, functions, revisions, result });
        }
        if (last.op === "inspect") reply({ inspection: { enabled: last.enabled, threshold: last.threshold } });
        if (last.op === "apply") {
          window.batch = last;
          reply(window.failSecond ? { applied:1, error:"Updated record.go. Stopped at second.go: read-only." }
            : { applied: last.rows.length });
        }
        if (last.op === "launch") {
          window.launch = last;
          window.moreOutput = "";
          if (last.package === "./cmd/broken") {
            reply({ live: { target: last.package, output: "missing application settings", exit: 1, waiting: false, stats: null } });
            return;
          }
          active = true;
          tick = 0;
          for (let i = 0; i < 50; i++) sample();
        }
        if (last.op === "poll" && active) {
          window.pollCapture = last.capture;
          window.known = last.known;
          sample(last.restore || last.known?.local !== "Sample running\n".length + moreOutput.length);
        }
        if (last.op === "annotate" && last.items.length) {
          window.hints = last.items;
          reply({annotated:last.items.length,functions:last.items.filter(i=>i.declaration).length,skipped:0});
        }
        if (last.op === "snapshot") {
          if (last.kind === "record" || last.kind === "finish") recording = last.kind === "record";
          sample();
          if (last.kind !== "record") {
            reply({ session:last.session, index:0, count:1, data:"stale", name:"stale.pprof" });
            reply({ token:window.requestToken, session:last.session, index:0, count:1, data:last.kind === "finish" ? cpu : heap,
              name:`app-${last.kind === "finish" ? "cpu" : last.kind}-1.pprof` });
          }
        }
        if (last.op === "stop") { active = recording = false; reply({ ended: true }); }
      }
    });
  }, { cpu, heap, goroutines, root:join(__dirname, "fixtures"), log: compiler.stderr, functions, revisions, layout });
  await page.evaluate(() => {
    const iframe = document.createElement("iframe");
    iframe.sandbox = "allow-scripts";
    iframe.src = "http://openidea-plugin.localhost/web/index.html";
    document.body.append(iframe);
  });
  const click = selector => frame.locator(selector).first().click();
  const picker = frame.locator("#configuration");
  const preview = async name => {
    if (!process.env.PREVIEW) return;
    await page.mouse.move(0, 0);
    await frame.locator("body").evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
    await page.screenshot({ path: `${process.env.PREVIEW}-${name}.png` });
  };
  const fits = async () => assert.equal(await frame.locator("body").evaluate(b => b.scrollWidth <= b.clientWidth), true);
  const inDock = async selector => {
    const clipped = await frame.locator(selector).evaluateAll(items => items.filter(el => {
      const {top, bottom, height} = el.getBoundingClientRect();
      return top < 0 || bottom > innerHeight || height < 16;
    }).map(el => el.id || el.parentElement.id));
    assert.deepEqual(clipped, [], "Controls and plots should fit in the default bottom dock");
  };
  const auditLeaks = async () => {
    if (!process.env.GO_PROFILER_AXE) return;
    const errors = await frame.locator("#leaks-setup:visible, #content .leak-result:visible").evaluate(async el => {
      // The IDE sandbox prevents fetching the stylesheet again.
      const { violations } = await axe.run(el, { preload:false, resultTypes:["violations"],
        runOnly:{ type:"tag", values:["wcag2a","wcag2aa","wcag21a","wcag21aa","wcag22aa"] } });
      return violations.map(v => [v.id, v.nodes.slice(0, 3).map(n => [n.target, n.failureSummary])]);
    });
    assert.deepEqual(errors, []);
  };
  const themes = async (name, selector, last = "light") => {
    const colors = [];
    for (const theme of last === "light" ? ["dark", "light"] : ["light", "dark"]) {
      await page.evaluate(t => window[t](), theme);
      await frame.locator(`html[data-theme=${theme}]`).waitFor();
      const item = frame.locator(selector).first();
      await item.waitFor();
      colors.push(await item.evaluate(el => {
        const style = getComputedStyle(el);
        return [style.color, style.backgroundColor, style.stroke];
      }));
      await fits();
      if (name.startsWith("leaks-")) await auditLeaks();
      await preview(`${name}-${theme}`);
    }
    assert.notDeepEqual(colors[0], colors[1], `${name} follows the IDE theme`);
  };
  await frame.locator("#configuration:enabled").waitFor().catch(async error => {
    console.error(errors, await frame.locator("body").innerText(), await page.evaluate(() => window.last));
    throw error;
  });
  assert.equal(await picker.inputValue(), "./cmd/sample");
  assert.equal(await frame.locator("#package").isHidden(), true);
  assert.equal(await frame.locator("#tools-tab").getAttribute("aria-selected"), "true");
  await page.evaluate(() => inject({ tool:"leaks" }));
  await frame.locator("#dump-before").waitFor();
  await click("[data-tool=pprof]");
  await page.evaluate(() => inject({ tool:"leaks" }));
  await frame.locator("#dump-before:focus").waitFor();
  await click("[data-tool=pprof]");
  await frame.locator("[data-tool=leaks]").press("Enter");
  await themes("leaks-input", "#dump-before");
  await page.setViewportSize({width:1360,height:240});
  await inDock("#dump-before, #dump-after, #run-leaks, #import-goroutines");
  await preview("leaks-docked");
  await page.setViewportSize({width:1080,height:440});
  await frame.locator("#dump-before").fill(goroutines[0].dump);
  await frame.locator("#dump-after").fill("goroutine 2 [running]:");
  await click("#run-leaks");
  await frame.locator("#dump-error").filter({hasText:"After:"}).waitFor();
  assert.equal(await frame.locator(".leak-result").count(), 0);
  await frame.locator("#dump-after").fill(goroutines[1].dump);
  await frame.locator("#dump-after").press("Control+Enter");
  const firstStack = frame.locator(".leak-list tbody tr").first();
  const workerCounts = async () => assert.deepEqual((await firstStack.locator("td").allTextContents()).slice(1), ["1","3","+2"]);
  await firstStack.filter({hasText:"main.worker"}).waitFor();
  await workerCounts();
  await frame.locator(".leak-detail").filter({hasText:"chan receive ×3"}).waitFor();
  assert.match(await frame.locator(".leak-note").textContent(), /doesn’t prove a leak/);
  await themes("leaks-dumps", ".leak-result");
  const stackButton = firstStack.locator("button");
  await stackButton.press("ArrowDown");
  assert.equal(await frame.locator(".leak-list tbody tr").nth(1).locator("button").getAttribute("aria-current"), "true");
  await frame.locator(".leak-list button:focus").press("Home");
  await stackButton.press("Enter");
  assert.ok(await frame.locator(".leak-detail").evaluate(el => el === document.activeElement));
  await click(".leak-detail .link");
  await page.waitForFunction(() => window.last?.op === "source" && last.symbol === "main.worker" && last.path.endsWith("goroutines.go"));
  await frame.locator(".leak-filter").selectOption("growing");
  assert.equal(await frame.locator(".leak-list tbody tr").count(), 1);
  const oldLink = await frame.locator(".leak-detail .link").first().elementHandle();
  await frame.locator(".leak-search").fill("no matching frame");
  assert.equal(await frame.locator(".leak-detail .link").count(), 0);
  await oldLink.evaluate(button => button.click());
  await frame.locator(".leak-search").fill("chan receive");
  await workerCounts();
  const parent = frame.getByRole("button", { name:/Show parent #1.*main.main/ });
  await parent.press("Enter");
  await frame.locator(".stack-name:focus").filter({hasText:"main.main"}).waitFor();
  await frame.getByRole("button", { name:"Back to child stack" }).press("Enter");
  await frame.locator(".stack-name:focus").filter({hasText:"main.worker"}).waitFor();
  assert.equal(await frame.locator(".leak-search").inputValue(), "chan receive");
  assert.equal(await frame.locator(".leak-filter").inputValue(), "growing");
  await workerCounts();
  await frame.locator(".leak-filter").selectOption("all");
  await frame.locator(".leak-search").fill("#1");
  await firstStack.filter({hasText:"main.main"}).waitFor();
  assert.equal(await frame.locator(".leak-list tbody tr").count(), 1);
  assert.match(await frame.locator(".leak-detail").innerText(), /After: #1 · running/);
  await frame.locator(".leak-search").fill("chan receive");
  await frame.locator(".leak-filter").selectOption("growing");
  assert.equal(await page.evaluate(() => window.sourceClicks), 1);
  await page.setViewportSize({width:360,height:560});
  await fits();
  await preview("leaks-narrow");
  await click(".edit-dumps");
  assert.equal(await frame.locator(".leak-detail").count(), 0);
  await click("#include-drain");
  await frame.locator("#dump-drain").fill(goroutines[2].counts);
  await click("#run-leaks");
  await frame.locator("#dump-error").filter({hasText:"same format"}).waitFor();
  await frame.locator("#dump-drain").fill(goroutines[2].dump);
  await frame.locator("#dump-drain").press("Control+Enter");
  await frame.locator(".leak-filter").selectOption("cleared");
  assert.deepEqual((await firstStack.locator("td").allTextContents()).slice(1), ["1","3","0","-1"]);
  assert.match(await frame.locator(".leak-detail").innerText(), /After drain: 0/);
  assert.match(await frame.locator(".leak-detail").innerText(), /returned to|absent/i);
  await fits();
  await auditLeaks();
  await preview("leaks-drain-narrow");
  await frame.locator(".leak-filter").selectOption("sustained");
  await frame.locator(".leak-empty").filter({hasText:"No stacks stayed above baseline"}).waitFor();
  await frame.locator(".leak-filter").selectOption("growing");
  await frame.locator(".leak-empty").filter({hasText:"No stacks grew"}).waitFor();
  await click(".edit-dumps");
  await click("#clear-dumps");
  assert.equal(await frame.locator("#dump-after").inputValue(), "");
  assert.equal(await frame.locator("#dump-drain").inputValue(), "");
  assert.equal(await frame.locator("#dump-drain").isHidden(), true);
  await page.evaluate(() => dropDumps("counts", 2));
  await firstStack.filter({hasText:"main.worker"}).waitFor();
  await workerCounts();
  assert.match(await frame.locator(".leak-note").textContent(), /debug=2/);
  assert.equal(await frame.locator("#documents .tab:not([hidden])").count(), 0);
  await click(".edit-dumps");
  await click("#clear-dumps");
  await frame.locator("#dump-before").fill("goroutine 8 [IO wait]:\nnet/http.(*Conn).Read()\n\tnet/http/conn.go:28\nexample.org/workload.Fetch()\n\texample.org/workload/record.go:7\ncreated by example.org/workload.Start in goroutine 1\n\texample.org/workload/record.go:13");
  await click("#run-leaks");
  await firstStack.filter({hasText:"example.org/workload.Fetch"}).waitFor();
  assert.equal(await frame.locator(".leak-detail .link").count(), 2);
  await click(".leak-detail .link");
  await page.waitForFunction(() => window.last?.op === "source" && last.symbol === "example.org/workload.Fetch" && last.path === "example.org/workload/record.go");
  await click(".edit-dumps");
  await click("#clear-dumps");
  const launched = (id, name, line) => `goroutine ${id} [chan receive]:\nmain.${name}()\n\tworker.go:9\ncreated by main.start in goroutine 1\n\tworker.go:${line}\n\n`;
  await frame.locator("#dump-before").fill(launched(1,"old",40));
  await frame.locator("#dump-after").fill(launched(2,"next",40) + launched(3,"other",90));
  await click("#run-leaks");
  await frame.locator(".leak-detail").filter({hasText:"1 → 1 across 2 stacks"}).waitFor();
  await click(".creator-only");
  assert.equal(await frame.locator(".leak-list tbody tr").count(), 2);
  await frame.locator(".leak-search").fill("no match");
  await click(".clear-creator");
  await frame.locator(".leak-search").fill("");
  assert.equal(await frame.locator(".leak-list tbody tr").count(), 3);
  await frame.locator(".leak-search").fill("#1");
  await frame.locator(".leak-empty").filter({hasText:"Goroutine #1 is absent from the last dump"}).waitFor();
  await click(".edit-dumps");
  await click("#clear-dumps");
  await frame.locator("#dump-before").fill("goroutine 8 [chan send (leaked)]:\nmain.stranded()\n\tpkg/file.go:12\n\ngoroutine 9 [select, 18 minutes]:\nmain.other()\n\tpkg/file.go:7");
  await click("#run-leaks");
  await frame.locator(".leak-summary").filter({hasText:"1 marked by Go"}).waitFor();
  await frame.locator(".leak-filter").selectOption("marked");
  await firstStack.filter({hasText:"main.stranded"}).waitFor();
  assert.equal(await frame.locator(".leak-list tbody tr").count(), 1);
  await frame.locator(".leak-filter").selectOption("all");
  await frame.locator(".leak-filter").selectOption("minutes");
  assert.equal(await frame.locator(".leak-list tbody tr").count(), 1);
  await firstStack.filter({hasText:"main.other"}).waitFor();
  await frame.locator(".leak-search").fill("other");
  assert.match(await frame.locator(".leak-detail").innerText(), /18 min/);
  await click(".edit-dumps");
  await click("#clear-dumps");
  const nested = (n, name, parent, wait) => `goroutine ${n} [${wait}]:\nmain.${name}()\n\tq.go:8\n` +
    (parent ? `created by main.start in goroutine ${parent}\n\tq.go:5\n` : "") + "\n";
  await frame.locator("#dump-before").fill(Array.from({length:7}, (_, i) => nested(i+4, "work", i+20, "chan send")).join("") +
    nested(11, "work", 2, "chan receive (leaked)") + nested(2, "start", 1, "select, 9 minutes") + nested(1, "main", 0, "running"));
  await click("#run-leaks");
  await frame.locator(".leak-search").fill("goroutine 11");
  await frame.locator(".leak-detail").filter({hasText:"#11 · chan receive · marked by Go"}).waitFor();
  await frame.getByRole("button", {name:/Show parent #2 · main.start/}).click();
  await frame.locator(".leak-detail").filter({hasText:"#2 · select · ≥9 min"}).waitFor();
  await frame.getByRole("button", {name:/Show parent #1 · main.main/}).click();
  await frame.getByRole("button", {name:"Back to child stack"}).click();
  await frame.getByRole("button", {name:"Back to child stack"}).click();
  assert.equal(await frame.locator(".leak-search").inputValue(), "goroutine 11");
  await frame.locator(".stack-name:focus").filter({hasText:"main.work"}).waitFor();
  await click(".edit-dumps");
  await click("#clear-dumps");
  await frame.locator("#dump-before").fill(nested(7, "work", 2, "chan send") + nested(2, "start", 1, "sleep") + nested(1, "main", 0, "running"));
  await frame.locator("#dump-after").fill(nested(2, "unrelated", 0, "select") + nested(5, "start", 9, "running"));
  await click("#run-leaks");
  await frame.locator(".leak-search").fill("main.work");
  await frame.getByRole("button", {name:/Show parent #2 · main.start/}).click();
  await frame.locator(".leak-detail").filter({hasText:"Before: #2 · sleep"}).waitFor();
  await frame.getByRole("button", {name:/Show parent #1 · main.main/}).click();
  await frame.locator(".leak-detail").filter({hasText:"Before: #1 · running"}).waitFor();
  await click(".edit-dumps");
  await click("#clear-dumps");
  const deadlock = "fatal error: all goroutines are asleep - deadlock!\n\n" +
    "goroutine 8 [chan receive (nil chan)]:\nmain.stranded()\n\tpkg/file.go:12\n" +
    "created by main.start in goroutine 42\n\tpkg/file.go:30\n\n";
  await frame.locator("#dump-before").fill(deadlock);
  await click("#run-leaks");
  await frame.locator(".leak-summary").filter({hasText:"Go reported a deadlock"}).waitFor();
  await frame.locator(".leak-detail").filter({hasText:"nil channel"}).waitFor();
  assert.match(await frame.locator(".leak-detail").innerText(), /Parent #42.*absent/);
  assert.equal(await frame.locator(".leak-parent").count(), 0);
  await fits();
  await click(".edit-dumps");
  await click("#clear-dumps");
  const worker = n => `goroutine ${n} [chan receive]:\nmain.worker()\n\tpkg/file.go:12\n\n`;
  const base = "goroutine 1 [running]:\nmain.main()\n\tpkg/file.go:5\n\n";
  await frame.locator("#dump-before").fill(base + worker(2));
  await frame.locator("#dump-after").fill(base + worker(3) + worker(4) + worker(5));
  await click("#include-drain");
  await frame.locator("#dump-drain").fill(base + worker(6) + worker(7) + "goroutine 8 [sleep]:\nmain.later()\n\tpkg/file.go:7\n");
  await click("#run-leaks");
  await frame.locator(".leak-filter").selectOption("sustained");
  assert.equal(await frame.locator(".leak-list tbody tr").count(), 1);
  assert.deepEqual((await firstStack.locator("td").allTextContents()).slice(1), ["1","3","2","+1"]);
  assert.match(await frame.locator(".leak-detail").innerText(), /above baseline/);
  await fits();
  await click(".edit-dumps");
  await click("#clear-dumps");
  await frame.locator("#dump-before").fill(Array.from({length:105}, (_, i) =>
    `goroutine ${i + 1} [select]:\nmain.f${i}()\n\tpkg/file.go:${i + 1}\n`).join("\n"));
  await click("#run-leaks");
  await frame.locator(".leak-search").press("Enter");
  await frame.locator(".stack-name:focus").press("End");
  await frame.locator(".stack-name:focus").press("ArrowDown");
  await frame.locator(".stack-name:focus").filter({hasText:"main.f100"}).waitFor();
  await frame.locator(".stack-name:focus").press("ArrowUp");
  await frame.locator(".stack-name:focus").filter({hasText:"main.f99"}).waitFor();
  await frame.locator(".stack-name:focus").press("Enter");
  await frame.locator(".leak-detail").press("Escape");
  await frame.locator(".stack-name:focus").filter({hasText:"main.f99"}).waitFor();
  await frame.locator(".stack-name:focus").press("/");
  assert.equal(await frame.locator(".leak-search:focus").count(), 1);
  await click(".edit-dumps");
  await click("#clear-dumps");
  await frame.locator("#dump-before").fill("goroutine 8 [select]:\nmain.<script>()\n\tpkg/file.go:12");
  await click("#run-leaks");
  assert.match(await firstStack.textContent(), /main\.<script>/);
  assert.equal(await firstStack.locator("script").count(), 0);
  assert.equal(await firstStack.locator("td").count(), 2);
  await click(".edit-dumps");
  await click("#clear-dumps");
  await page.setViewportSize({width:1080,height:440});
  await page.evaluate(() => dropGoroutines());
  await frame.locator("[data-view=leaks][aria-pressed=true]").waitFor();
  await workerCounts();
  assert.equal(await frame.locator("#content .leak-detail .link").count(), 1);
  await frame.locator("#content .leak-focus .link").filter({hasText:"goroutines.go"}).waitFor();
  await themes("leaks-pprof", ".leak-result");
  await click("#clear");
  assert.equal(await firstStack.locator("td").count(), 2);
  assert.equal(await frame.locator(".leak-filter").isHidden(), true);
  await frame.locator(".leak-search").fill("worker");
  await click("[data-view=functions]");
  await click("[data-view=leaks]");
  assert.equal(await frame.locator(".leak-search").inputValue(), "worker");
  await page.evaluate(() => dropGoroutines(1));
  await frame.locator("#results[aria-label='workers-2.pprof']").waitFor();
  await frame.locator(".leak-filter").selectOption("gone");
  assert.deepEqual((await firstStack.locator("td").allTextContents()).slice(1), ["3","0","-3"]);
  await frame.locator(".leak-filter").selectOption("all");
  await frame.locator(".leak-list thead button").filter({hasText:"Before"}).click();
  await firstStack.filter({hasText:"main.worker"}).waitFor();
  await frame.locator(".leak-list thead button").filter({hasText:"Before"}).click();
  assert.doesNotMatch(await firstStack.textContent(), /main.worker/);
  await page.evaluate(() => dropMixed());
  await frame.locator("#status").filter({hasText:"three matching goroutine"}).waitFor();
  assert.equal(await frame.locator("#results").getAttribute("aria-label"), "workers-2.pprof");
  assert.equal(await frame.locator("#documents [role=tab]").filter({hasText:"two"}).count(), 0);
  await click("#dismiss");
  await page.evaluate(() => dropGoroutines(0, 3));
  await frame.locator(".leak-summary").filter({hasText:"2 → 4 → 1"}).waitFor();
  await frame.locator(".leak-filter").selectOption("cleared");
  assert.deepEqual((await firstStack.locator("td").allTextContents()).slice(1), ["1","3","0","-1"]);
  await frame.locator("#labels").selectOption("pool=books");
  await frame.locator(".leak-summary").filter({hasText:"1 → 3 → 0"}).waitFor();
  assert.match(await frame.locator(".leak-note").textContent(), /label.*after drain/i);
  await frame.locator("#labels").selectOption("");
  await preview("leaks-binary-drain");
  await click("#during");
  await frame.locator(".leak-summary").filter({hasText:"2 → 1"}).waitFor();
  await page.evaluate(() => dropGoroutines(0, 2));
  await frame.locator("#results[aria-label='workers-1.pprof']").waitFor();
  await click("#during");
  await frame.locator(".leak-note").filter({hasText:"after work drains"}).waitFor();
  await page.evaluate(() => dropGoroutines(2, 1));
  await frame.locator(".leak-summary").filter({hasText:"2 → 4 → 1"}).waitFor();
  assert.match(await frame.locator("#comparison").textContent(), /workers-1\.pprof/);
  await click("#clear");
  assert.equal(await frame.locator("#during").isHidden(), true);
  assert.equal(await frame.locator("#labels").isHidden(), true);
  assert.equal(await frame.locator(".leak-list th").count(), 2);
  await click("#pin");
  await page.evaluate(() => drop());
  await frame.locator("#results[aria-label=second]").waitFor();
  assert.equal(await frame.locator("[data-view=leaks]").isHidden(), true);
  assert.equal(await frame.locator("#content .leak-detail").count(), 0);
  assert.deepEqual(errors, []);
  await page.evaluate(() => new Promise(resolve => {
    const iframe = document.querySelector("iframe");
    iframe.onload = () => resolve();
    iframe.src = iframe.src;
  }));
  await frame.locator("#configuration:enabled").waitFor();
  await themes("new", "#chooser");
  assert.equal(await frame.locator("#chooser span").evaluate(el => el.scrollWidth <= el.clientWidth), true);
  await page.setViewportSize({ width: 360, height: 560 });
  await fits();
  await preview("small");
  await page.setViewportSize({ width: 1080, height: 440 });
  await picker.selectOption("benchmark");
  await frame.locator("#package").fill(".");
  await themes("bench", "#kind");
  await click("#test-options summary");
  await click("#test-options [value=heap]");
  await frame.locator("#filter").fill("^BenchmarkEncode$");
  await frame.locator("#filter").blur();
  await preview("benchmark-example");
  await click("#start");
  await frame.locator(".graph button").first().waitFor().catch(async error => {
    console.error(errors, await frame.locator("body").innerText(), await page.evaluate(() => window.last));
    throw error;
  });
  assert.deepEqual(await page.evaluate(() => last), { op: "test", kind: "cpu", benchmark: true, package: ".", filter: "^BenchmarkEncode$",also:["heap"] });
  assert.ok(await frame.locator("#tabs [title^='extra-heap']").count());
  await click("#test-log summary");
  assert.match(await frame.locator("#test-log pre").textContent(), /BenchmarkEncode/);
  await click("#test-log summary");
  await frame.locator("#labels").selectOption("operation=encode");
  await click(".graph button:nth-child(2)");
  assert.equal(await frame.locator("#reset").isEnabled(), true);
  await click("#orient");
  assert.ok(await frame.locator(".graph button").first().evaluate(el => el.style.bottom));
  await click("#orient");
  await click("#png");
  await page.waitForFunction(() => window.saved > 100);
  await click("#reset");
  await click("[data-view=functions]");
  await themes("top", "th");
  assert.match(await frame.locator("thead").innerText(), /Sum %/);
  await click(".jump");
  await frame.locator(".call-map path").first().waitFor();
  const funcs = frame.locator("select[aria-label='Focus function']");
  const names = await funcs.locator("option").allTextContents();
  const focus = names.find(name => name === "runtime.mallocgc") ?? names.find(name => name === "encoding/json.Marshal");
  if (focus) await funcs.selectOption({ label: focus });
  await themes("graph", ".selected-node");
  await click(".edges button");
  await frame.locator("#network-mode").selectOption("merged");
  assert.ok(await frame.locator(".network .arc").first().evaluate(path => path.getTotalLength() > 0 && getComputedStyle(path).stroke !== "none"));
  await click("#larger");
  await preview("call-graph");
  await frame.locator("#network-mode").selectOption("paths");
  await frame.locator(".network .node").first().waitFor();
  await frame.locator("#network-mode").selectOption("focus");
  await click("[data-view=lines]");
  await frame.locator("#search").fill("workload_test.go");
  await frame.locator("td .link").first().waitFor();
  await themes("lines", "td .link");
  await frame.locator("#search").fill("");
  await click("[data-view=tree]");
  await click(".branch");
  assert.ok(await frame.locator("tbody tr").count() > 1);
  await themes("tree", ".branch");
  assert.match(await frame.locator("thead").innerText(), /Parent %/);
  await click("#mark-lines");
  await page.waitForFunction(() => last.op === "annotate" && last.items.length > 0);
  await click("#mark-lines");
  await click("#pin");
  await click("#open");
  await frame.locator("#comparison").filter({ hasText: "No matching" }).waitFor();
  await click("#clear");
  await page.evaluate(() => {window.nextFile="new-heap.pprof";});
  const defaultHeap = await frame.locator("#metric option:checked").textContent();
  await frame.locator("#metric").selectOption({ label: "alloc_objects" });
  await click("#open");
  await frame.locator("#metric option:checked").filter({hasText: defaultHeap}).waitFor({state:"attached"});
  await frame.locator("#tabs [aria-selected=true]").press("Delete");
  await frame.locator("#results[aria-label='heap.pprof']").waitFor();
  assert.equal(await frame.locator("#metric option:checked").textContent(), "alloc_objects");
  await frame.locator("#search").fill("BenchmarkEncode");
  await click("td .link");
  await page.waitForFunction(() => window.last?.op === "source");
  assert.match(await page.evaluate(() => last.path), /workload_test\.go$/);
  await frame.locator("#search").fill("");
  await click("#save");
  await page.waitForFunction(() => window.saved);
  assert.equal(await page.evaluate(() => saved), Buffer.from(heap, "base64").length);
  await page.evaluate(() => dark());
  await click("[data-view=flame]");
  await frame.locator("#metric").selectOption({ label: "alloc_space" });
  await frame.locator(".graph button").first().waitFor();
  await page.mouse.move(0, 0);
  await page.setViewportSize({ width: 1200, height: 610 });
  await themes("flame", ".graph button:nth-child(2)", "dark");
  await frame.locator(".graph button:nth-child(2)").hover();
  await frame.locator("#tooltip").waitFor();
  await page.mouse.move(0, 0);
  await page.setViewportSize({ width: 375, height: 520 });
  await fits();
  await preview("compact");
  await page.setViewportSize({ width: 1080, height: 440 });
  await page.evaluate(() => drop());
  await frame.locator("th").filter({ hasText: "Δ self" }).waitFor();
  assert.match(await frame.locator("tbody tr:first-child td").nth(5).textContent(), /^0 /);
  await themes("diff", "#baseline", "dark");
  await click("#changed-only");
  await frame.locator("#content p").filter({ hasText: "No matching changes" }).waitFor();
  await click("#clear");
  await click("#tabs [title^='heap.pprof']");
  await frame.locator("#results[aria-label='heap.pprof']").waitFor();
  assert.equal(await frame.locator("#metric option:checked").textContent(), "alloc_space");
  await frame.locator("#search").fill("encode");
  await frame.locator("#tabs [aria-selected=true]").press("Delete");
  assert.equal(await frame.locator("#tabs [title^='heap.pprof']").count(), 0);
  await frame.locator("#results[aria-label='first']").waitFor();
  assert.equal(await frame.locator("#tabs [aria-selected=true]:focus").count(), 1);
  await click("#tools-tab");
  await click("#recent [title='heap.pprof']");
  await frame.locator("#results[aria-label='heap.pprof']").waitFor();
  assert.equal(await frame.locator("#search").inputValue(), "encode");
  await page.evaluate(() => bad());
  await frame.locator("#status").filter({ hasText: "binary" }).waitFor();
  await click("#tools-tab");
  await picker.selectOption("service");
  await themes("service", "#port", "dark");
  await click("#start");
  await click("#permissions");
  await page.waitForFunction(() => window.last?.op === "permissions");
  await click("#dismiss");
  await frame.locator("#kind").selectOption("goroutineleak");
  assert.match(await frame.locator("#hint").textContent(), /garbage collection/);
  await frame.locator("#kind").selectOption("goroutinedump");
  assert.match(await frame.locator("#hint").textContent(), /argument/);
  const initialTabs = await frame.locator("#tabs .close").count();
  await click("#start");
  await frame.locator("#dump-results .leak-summary").filter({hasText:"2 goroutines"}).waitFor();
  await frame.locator(".next-dump").filter({hasText:"Capture again"}).click();
  await frame.locator(".leak-summary").filter({hasText:"2 → 4"}).waitFor();
  await workerCounts();
  await click(".next-dump");
  await frame.locator(".leak-summary").filter({hasText:"2 → 4 → 1"}).waitFor();
  assert.equal(await frame.locator(".next-dump").isHidden(), true);
  assert.equal(await frame.locator("#tabs .close").count(), initialTabs);
  await click("[data-tool=pprof]");
  await frame.locator("#port").fill("6061");
  await click("#start");
  await frame.locator("#status").filter({hasText:"Clear dumps"}).waitFor();
  assert.equal(await page.evaluate(() => dumpRequests), 3);
  await click("#dismiss");
  await click(".edit-dumps");
  assert.equal(await frame.locator("#dump-before").inputValue(), goroutines[0].dump);
  await click("#clear-dumps");
  await click("[data-tool=pprof]");
  const openProfiles = frame.locator("#tabs .close");
  for (let count = await openProfiles.count(); count > 0; count--) await openProfiles.first().click();
  assert.ok(await frame.locator("#tools-tab").getAttribute("aria-selected") === "true");
  await click("[data-tool=escape]");
  await page.setViewportSize({ width: 1600, height: 414 });
  await themes("escape-setup", "#escape-package", "dark");
  assert.equal(await frame.locator("#escape-file").inputValue(), "cmd/sample/main.go");
  assert.equal(await frame.locator("#categories input:checked").count(), 3);
  assert.equal(await frame.locator("#history").isHidden(), true);
  await frame.locator("#escape-package").fill(".");
  await click("#escape-environment summary");
  await frame.locator("#escape-env").fill("FOO=A;BAR=B");
  await click("#run-escape");
  await frame.locator(".compiler-tree .decision").first().waitFor();
  assert.equal(await frame.locator(".compiler-tree .decision").count(), 7);
  assert.equal(await page.evaluate(() => analyzed.env), "FOO=A;BAR=B");
  assert.equal(await frame.locator("#report-count").textContent(), "7 of 12");
  await frame.locator("#report-note").filter({hasText:"Hover over a function"}).waitFor();
  const decision = await page.evaluate(() => hints.find(i => i.path === "record.go" && i.line === 10));
  assert.deepEqual(decision.declaration,{line:9,column:6,name:"NewRecord"});
  assert.equal(decision.revision, revisions["record.go"]);
  await preview("escape-tree");
  await click("#decision-types summary");
  await click("#decision-types input");
  await page.waitForFunction(() => last.op === "annotate" && last.items.length > 0);
  await click("#decision-types input");
  await click("#decision-types summary");
  await frame.locator('.decision[title*="escapes to heap in NewRecord"]').click();
  await page.waitForFunction(() => window.last?.op === "source" && last.path === "record.go" && last.line === 10 && last.column === 9);
  assert.equal(await page.evaluate(() => last.revision), revisions["record.go"]);
  assert.match(await frame.locator("#detail").innerText(), /flow:/);
  await page.setViewportSize({ width: 1320, height: 710 });
  await frame.locator("#report").evaluate(report => { report.scrollTop = 0; });
  await themes("escape", "#report summary", "dark");
  await click("#fold");
  assert.equal(await frame.locator("#report details[open]").count(), 0);
  await click("#fold");
  await frame.locator("#report-filter").selectOption("inline");
  assert.equal(await frame.locator(".decision").count(), 4);
  await frame.locator("#report-group").selectOption("type");
  await frame.locator("#report-search").fill("NewRecord");
  assert.equal(await frame.locator(".decision").count(), 1);
  await frame.locator("#report-search").fill("");
  await frame.locator("#report-view").selectOption("console");
  await frame.locator(".compiler-log .decision").first().waitFor();
  await click("#again");
  await frame.locator(".compiler-tree").waitFor();
  const reportTabs = frame.locator("#tabs [aria-controls=analysis]");
  assert.equal(await reportTabs.count(), 2);
  await reportTabs.first().click();
  await frame.locator(".compiler-log").waitFor();
  await click("#back");
  await frame.locator("#escape-file").fill("record.go");
  await click("#run-escape");
  await frame.locator(".compiler-tree").waitFor();
  assert.equal(await frame.locator(".decision").count(), 1);
  assert.equal(await page.evaluate(() => analyzed.scope), "file");
  await frame.locator("#tabs [aria-selected=true]").press("Delete");
  await click("#tools-tab");
  for (let count = await reportTabs.count(); count > 0; count--) await click("#tabs .close");
  assert.equal(await reportTabs.count(), 0);
  await click("[data-tool=layout]");
  await page.setViewportSize({ width: 1600, height: 460 });
  await themes("layout-setup", "#layout-file", "dark");
  await page.setViewportSize({ width: 360, height: 560 });
  await fits();
  await preview("layout-narrow");
  await click("[data-tool=escape]");
  await click("#escape-environment summary");
  await fits();
  await preview("escape-narrow");
  await click("[data-tool=layout]");
  await page.setViewportSize({ width: 1230, height: 440 });
  await click("#inspection-settings summary");
  await frame.locator("#threshold").fill("7");
  await click("#inspection");
  await page.waitForFunction(() => window.last?.op === "inspect" && last.enabled && last.threshold === 7);
  await click("#injected");
  await click("#run-layout");
  await frame.locator("#detail code").filter({ hasText: "Counter, Flag" }).waitFor();
  assert.equal(await page.evaluate(() => analyzed.scope), "project");
  assert.equal(await page.evaluate(() => analyzed.injected), true);
  await themes("layout", "#report .decrease", "dark");
  await page.setViewportSize({ width: 360, height: 560 });
  await fits();
  await preview("layout-report-narrow");
  assert.ok(await frame.locator("#report").evaluate(r => r.scrollWidth <= r.clientWidth));
  assert.ok(await frame.locator("#detail .decrease").evaluate(s =>
    s.getBoundingClientRect().bottom <= s.closest("#detail").getBoundingClientRect().bottom));
  await page.setViewportSize({ width: 1230, height: 440 });
  await click("#report tbody input");
  await click("#apply");
  await frame.locator("#report-note").filter({ hasText: "Updated" }).waitFor();
  assert.deepEqual(await page.evaluate(() => batch), {op: "apply", report: "sample", rows: [0]});
  await page.evaluate(() => window.failSecond = true);
  await click("#again");
  await click("#report thead input");
  await click("#apply");
  await frame.locator("#notice.error #status").filter({hasText:"Stopped at second.go"}).waitFor();
  assert.deepEqual(await page.evaluate(() => batch.rows), [0,1]);
  assert.ok(await frame.locator("#apply").isHidden());
  await click("#dismiss");
  assert.match(await frame.locator("#report-note").textContent(), /1 of 2.*Run again/);
  assert.equal(await frame.locator("#report tbody input").count(), 0);
  await page.evaluate(() => window.failSecond = false);
  await click("#again");
  await frame.locator("#report tbody input").waitFor();
  assert.ok(await frame.locator("#apply").isDisabled());
  await click("#back");
  await frame.locator("#custom-scope").selectOption("package");
  await frame.locator("#layout-package").fill("./cmd/sample");
  await click("#run-layout");
  await page.waitForFunction(() => analyzed.scope === "package" && analyzed.package === "./cmd/sample");
  await click("#back");
  await page.setViewportSize({ width: 1080, height: 440 });
  await click("[data-tool=pprof]");
  await page.evaluate(() => {
    catalog.configurations[0].runId = "user:local";
    catalog.configurations.push({config:"shared:second",runId:"user:second",package:"./cmd/api",label:"Second API"});
    inject({consoleConfig:"user:second"});
  });
  await frame.locator("#configuration option:checked").filter({hasText:"Second API"}).waitFor({state:"attached"});
  await page.evaluate(() => inject({consoleConfig:"user:deleted"}));
  await frame.locator("#status").filter({hasText:"No unique saved"}).waitFor();
  assert.equal(await picker.inputValue(), "app");
  assert.equal(await frame.locator("#package").inputValue(), "");
  await click("#dismiss");
  await page.evaluate(() => {catalog.configurations.pop();selectGoFile("./cmd/api");});
  await frame.locator("#configuration option:checked").filter({ hasText: "Local API" }).waitFor({ state: "attached" });
  await click("#options summary");
  assert.match(await frame.locator("#environment").textContent(), /2 variables/);
  await preview("options");
  await frame.locator("#dotenv").uncheck();
  await click("#start");
  await frame.locator("#console").filter({ hasText: "Sample running" }).waitFor({state:"attached"});
  assert.deepEqual(await page.evaluate(() => launch), { op: "launch", package: "./cmd/api",
    config: ".openidea/run.local.toml:user:local", skipDotenv: true, args: [] });
  assert.match(await frame.locator("#live-status").textContent(), /3 environment variables added/);
  assert.ok(await frame.locator("#console").isHidden());
  await click("#output-pane summary");
  assert.ok(await frame.locator("#console").isVisible());
  await click("#close-session");
  assert.equal(await frame.locator("#live-tab").isHidden(), true);
  assert.equal(await frame.locator("#tools-tab:focus").count(), 1);
  await click("#running");
  assert.match(await frame.locator("#console").textContent(), /Sample running/);
  await page.waitForFunction(() => window.known?.local === "Sample running\n".length);
  await click("#clear-log");
  await page.evaluate(() => { window.moreOutput = "Ready 🧪\n"; });
  await page.waitForFunction(() => window.known?.local === "Sample running\nReady 🧪\n".length);
  assert.equal(await frame.locator("#console").textContent(), "Ready 🧪\n");
  await click("#record");
  await frame.locator("#record.recording").waitFor();
  await page.evaluate(() => { window.stalled = true; });
  await frame.locator("#process").filter({hasText:"No runtime updates"}).waitFor();
  assert.equal(await frame.locator("#record.recording").count(), 0);
  assert.doesNotMatch(await frame.locator("#running").textContent(), /REC/);
  assert.ok(await frame.locator("#record").isDisabled());
  assert.ok(await frame.locator("#snapshot").isDisabled());
  assert.ok(await frame.locator("#stop").isEnabled());
  await click("#stop");
  await frame.locator("#stop").waitFor({ state: "hidden" });
  assert.equal(await frame.locator("#process").textContent(), "Stopped");
  await page.evaluate(() => { window.stalled = false; });
  await frame.locator("#rerun-app").waitFor();
  assert.equal(await frame.locator("#live-tab use").getAttribute("href"),"#i-profile");
  await click("#close-session");

  // Reopen the view: discovery runs again, with a fresh tab strip and history.
  await page.evaluate(() => new Promise(resolve => {
    const iframe = document.querySelector("iframe");
    iframe.onload = () => resolve();
    iframe.src = iframe.src;
  }));
  await frame.locator("#configuration:enabled").waitFor();
  assert.equal(await picker.inputValue(), "./cmd/sample");
  await click("#options summary");
  await frame.locator("#args").fill(`--name "foo bar" -n=1`);
  await click("#start");
  await frame.locator("#console").filter({ hasText: "Sample running" }).waitFor({state:"attached"});
  assert.deepEqual(await page.evaluate(() => launch), { op: "launch", package: "./cmd/sample",
    skipDotenv: false, args: ["--name", "foo bar", "-n=1"] });
  // Catch even short-lived banners between the click and the host reply.
  const watchCaptures = () => frame.locator("#notice").evaluate(notice => {
    window.captureBanners = [];
    new MutationObserver(() => {
      if (!notice.hidden) window.captureBanners.push(notice.innerText);
    }).observe(notice, {attributes:true,childList:true,subtree:true});
  });
  const banners = () => frame.locator("body").evaluate(() => window.captureBanners);
  const positions = () => frame.locator("#live-tools").evaluate(bar =>
    ["record","stop","snapshot","charts","cpu","heap","output-pane","snapshots"].map(id => {
      const el = document.getElementById(id);
      const {x,y,width,height} = el.getBoundingClientRect();
      return {id,x,y,width,height};
    }));
  const widths = [360, 800, 1080, 1440];
  await page.setViewportSize({width:1360,height:240});
  await inDock("#record, #stop, #cpu .plot, #heap .plot");
  await preview("live-docked");
  await page.setViewportSize({width:1440,height:520});
  await click("#snapshot");
  await click("#snapshot-type [data-capture=goroutinedump]");
  await frame.locator("#dump-results .leak-summary").filter({hasText:"2 goroutines"}).waitFor();
  await click(".next-dump");
  await frame.locator("#dump-results .leak-summary").filter({hasText:"2 → 4"}).waitFor();
  await page.evaluate(() => { window.holdDump = true; });
  await click(".next-dump");
  await page.waitForFunction(() => window.releaseDump && Number.isSafeInteger(window.heldToken) && window.pollCapture === window.heldToken);
  await click(".edit-dumps");
  await click("#clear-dumps");
  await page.evaluate(() => releaseDump());
  await frame.locator("#status").filter({hasText:/changed during capture/}).waitFor();
  await page.waitForFunction(() => window.pollCapture == null);
  assert.equal(await frame.locator("#dump-before").inputValue(), "");
  assert.equal(await frame.locator("#dump-results").isHidden(), true);
  await click("#dismiss");
  await click("[data-tool=pprof]");
  await click("#live-tab");
  assert.equal(await frame.locator("#session-files button.clip").count(), 0);
  await watchCaptures();
  await click("#live-tools > [data-capture=goroutine]");
  await frame.locator("#tabs [aria-selected=true]").filter({hasText:"-goroutine-"}).waitFor();
  await click("#live-tab");
  await frame.locator("#session-files button.clip").filter({hasText:"-goroutine-"}).waitFor();
  await frame.locator("#snapshots summary").click();
  assert.ok(await frame.locator("#session-files").isHidden());
  await frame.locator("#snapshots summary").click();
  const idle = new Map();
  for (const width of widths) {
    await page.setViewportSize({width,height:520});
    await frame.locator("body").evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.equal(await frame.locator("body").evaluate(() => innerWidth),width);
    await fits();
    const layout = await positions();
    const [cpu, heap] = layout.filter(r => ["cpu","heap"].includes(r.id));
    assert.equal(cpu.x,heap.x);
    assert.equal(cpu.width,heap.width);
    assert.ok(heap.y >= cpu.y + cpu.height && cpu.height > 70, "stacked charts at " + width);
    assert.equal(await frame.locator("#charts > div").count(), 2);
    assert.equal(await frame.locator("#goroutines").count(), 0);
    assert.equal(await frame.locator("#charts").evaluate(el => el.scrollWidth <= el.clientWidth), true);
    if (width > 820) {
      const [output, profiles] = layout.slice(-2);
      assert.ok(output.x + output.width <= cpu.x && profiles.x >= cpu.x + cpu.width);
    }
    idle.set(width, layout);
  }
  await page.evaluate(() => dark());
  await frame.locator("html[data-theme=dark]").waitFor();
  await frame.locator("#cpu .plot").hover({position:{x:425,y:42}});
  const labels = await frame.locator("#charts time:visible").allTextContents();
  assert.ok(labels.length === 2 && labels[0] === labels[1]);
  assert.match(await frame.locator("#heap strong").textContent(), /[\d.]+ \/ [\d.]+ MB/);
  if (process.env.PREVIEW) await page.screenshot({path:process.env.PREVIEW + "-linked.png"});
  await frame.locator("#charts").press("End");
  assert.notEqual(await frame.locator("#heap time").textContent(),labels[0]);
  await frame.locator("#charts").press("Escape");
  assert.equal(await frame.locator("#charts time:visible").count(),0);
  await click("#snapshot");
  await frame.locator("#snapshot-type button:focus").press("Escape");
  assert.ok(await frame.locator("#snapshot-type").isHidden());
  assert.deepEqual(await positions(), idle.get(1440));
  await preview("record-ready");
  await click("#record");
  await frame.locator("#record.recording").waitFor();
  assert.deepEqual(await banners(), []);
  for (const width of widths) {
    await page.setViewportSize({width,height:520});
    await frame.locator("body").evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    assert.equal(await frame.locator("body").evaluate(() => innerWidth),width);
    assert.deepEqual(await positions(), idle.get(width), "no recording layout shift at " + width);
    await fits();
  }
  assert.ok(await frame.locator("#live-tools button:visible").evaluateAll(buttons => buttons.every(b => {
    const css = getComputedStyle(b);
    return b.id === "stop" || (parseFloat(css.borderRadius) >= 4 && css.borderColor !== "rgba(0, 0, 0, 0)");
  })));
  await page.setViewportSize({width:1080,height:414});
  assert.equal(await frame.locator("#live-tab use").getAttribute("href"),"#i-live");
  await themes("session", "#heap polyline", "dark");
  await page.evaluate(() => new Promise(resolve => {
    const iframe = document.querySelector("iframe");
    iframe.onload = () => resolve();
    iframe.src = iframe.src;
  }));
  await frame.locator("#record.recording").filter({hasText:/0:4[3-9]/}).waitFor();
  assert.equal(await frame.locator("#console").textContent(),"Sample running\n");
  await page.evaluate(() => dark());
  await page.evaluate(() => inject({live:{id:"other", key:"./other", target:"./other",label:"Other application", output:"Second output", exit:null,waiting:false,
    stats:{pid:2345,cpu:4,heap:1024,goroutines:3,leaks:false,recording:false}}}));
  await frame.locator("#run-picker").selectOption("other");
  assert.equal(await frame.locator("#console").textContent(),"Second output");
  assert.equal(await frame.locator("#snapshot-type [data-capture=goroutineleak]").isDisabled(),true);
  await page.evaluate(() => { window.finishOnDump = true; });
  await click("#snapshot");
  await click("#snapshot-type [data-capture=goroutinedump]");
  await frame.locator("#dump-results .leak-summary").filter({hasText:"2 goroutines"}).waitFor();
  await click(".edit-dumps");
  await click("#clear-dumps");
  await click("[data-tool=pprof]");
  await click("#live-tab");
  await frame.locator("#run-picker").selectOption("local");
  assert.match(await frame.locator("#console").textContent(),/Sample running/);
  await watchCaptures();
  await page.evaluate(() => inject({ended:true,session:"other"}));
  await click("#snapshot");
  await click("#snapshot-type [data-capture=heapgc]");
  await frame.locator("#results").waitFor();
  await frame.locator("#tabs [aria-selected=true]").filter({ hasText: "heapgc" }).waitFor();
  await click("#tools-tab");
  assert.equal(await frame.locator("#start").isDisabled(), true);
  await click("#running");
  await frame.locator("#record.recording").waitFor();
  await click("#record");
  await frame.locator("#tabs [aria-selected=true]").filter({ hasText: "-cpu-" }).waitFor();
  assert.deepEqual(await banners(), []);
  await click("#tools-tab");
  assert.equal(await frame.locator("#options").getAttribute("open"), null);
  await page.setViewportSize({ width: 1600, height: 414 });
  await themes("running", "#chooser", "dark");
  await frame.locator("#tools-tab").press("ArrowRight");
  await frame.locator("#session").waitFor();
  await page.evaluate(() => light());
  await page.setViewportSize({ width: 360, height: 580 });
  await fits();
  await preview("run-narrow");
  await frame.locator("#live-tab").press("End");
  await frame.locator("#tabs [aria-selected=true]").filter({ hasText: "-cpu-" }).waitFor();
  assert.ok(await frame.locator("#documents").evaluate(el => el.scrollLeft > 0));
  assert.ok(await frame.locator("#tools-tab").evaluate(el => el.getBoundingClientRect().left >= 0));
  await frame.locator("#tabs [aria-selected=true]").press("Home");
  await click("#running");
  await click("#stop");
  await frame.locator("#stop").waitFor({ state: "hidden" });
  await click("#tools-tab");
  await page.setViewportSize({ width: 1600, height: 414 });
  await picker.focus();
  await themes("tools", "#chooser", "dark");
  await click("#close-session");
  await frame.locator("#no-process").waitFor();
  await page.setViewportSize({ width: 1080, height: 440 });
  await page.evaluate(() => { window.catalog = { configurations: [] }; });
  await click("#options summary");
  await click("#refresh");
  await frame.locator("#package").waitFor();
  assert.match(await frame.locator("#hint").textContent(), /No main package/);
  await frame.locator("#package").fill("./cmd/broken");
  await click("#start");
  await frame.locator("#console").filter({ hasText: "missing application settings" }).waitFor();
  await frame.locator("#status").filter({ hasText: "console" }).waitFor();
  await click("#close-session");
  assert.equal(await frame.locator("#start").isEnabled(), true);
  await page.evaluate(() => { window.catalog = { error: "Project access denied", denied: true, discovery: true }; });
  await click("#refresh");
  await frame.locator("#permissions").waitFor();
  await click("#import");
  await frame.locator("#results").waitFor();
  await page.evaluate(() => {
    window.retain=true;
    window.nextFile="persisted.pprof";
    window.catalog={ configurations:[] };
    inject({ history:[], retaining:true });
  });
  await frame.locator("#retention").filter({hasText:"Saved in this project"}).waitFor({state:"attached"});
  await click("#open");
  await page.waitForFunction(() => window.historyItems?.length === 1);
  await page.evaluate(() => new Promise(resolve => {
    const iframe = document.querySelector("iframe");
    iframe.onload = () => resolve();
    iframe.src = iframe.src;
  }));
  await click("#recent [title='persisted.pprof']");
  await frame.locator("#results[aria-label='persisted.pprof']").waitFor();
  await click("#tools-tab");
  await click("#recent button[title='Hide from recent profiles']");
  await page.waitForFunction(() => window.historyItems[0].hidden);
  assert.equal(await frame.locator("#tabs [title^='persisted.pprof']").count(),1);
  await click("#purge");
  await click("#purge");
  await page.waitForFunction(() => window.historyItems.length === 0);
  await page.evaluate(() => { window.holdImports = []; drop(); });
  await page.waitForFunction(() => window.holdImports.length === 2);
  const transfers = await page.evaluate(() => window.holdImports);
  assert.ok(transfers.every(t => Number.isSafeInteger(t.token)));
  assert.notEqual(transfers[0].token, transfers[1].token);
  await page.evaluate(() => {
    const [first, second] = holdImports;
    const entry = {id:"second-copy", name:second.name, time:Date.now()};
    window.historyItems = [entry];
    inject({token:second.token, imported:entry});
    inject({token:first.token, background:"import", error:"Import interrupted."});
    inject({token:first.token, background:"import", error:"Stale error"});
  });
  await frame.locator("#status").filter({hasText:"Import interrupted."}).waitFor();
  await click("#tools-tab");
  await frame.locator("#recent [title='second'] + button").click();
  await page.waitForFunction(() => window.last?.op === "hide" && last.id === "second-copy");
  assert.deepEqual(errors, []);
  const counts = await frame.locator("#report").evaluate(() => {
    return [299,300,301,10000].map(length => {
      const result = "# sample\n"+Array.from({length}, (_,i)=>"a.go:"+(i+1)+":1: x escapes to heap").join("\n");
      showReport({analysis:"escape",name:"large",target:".",categories:["heap"],result},()=>{},()=>{});
      return [document.querySelector(".package-name span").textContent, document.querySelector(".compiler-tree summary span").textContent];
    });
  });
  assert.deepEqual(counts, [299,300,301,10000].map(n => [n + " Escape to Heap",String(n)]));
  console.log("Passed: package discovery and environment controls, tabs, capture, filtering, zoom, profile views, Go Leak Detective, recent profiles, baseline, source, save, drop, errors, permissions, analysis, multiple sessions, saved history, narrow screens and themes.");
}

(async () => {
  const browser = await chromium.launch({ channel: "chrome" });
  const dir = mkdtempSync(join(tmpdir(), "profiler-ui-"));
  try { await run(browser, dir); }
  finally {
    await browser.close();
    rmSync(dir, { recursive: true, force: true });
  }
})().catch(err => { console.error(err); process.exitCode = 1; });
