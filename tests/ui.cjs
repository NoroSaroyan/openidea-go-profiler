// Smoke-test the packaged page with OpenIDEA's actual iframe bridge in an isolated Chromium.
const { chromium } = require("playwright-core");
const { readFileSync, mkdtempSync, rmSync } = require("node:fs");
const { join } = require("node:path");
const { tmpdir } = require("node:os");
const { execFileSync } = require("node:child_process");
const assert = require("node:assert/strict");

async function run(browser, dir) {
  const project = join(__dirname, "workload");
  const path = join(dir, "run.pprof");
  execFileSync("go", ["test", "-o", process.platform === "win32" ? "NUL" : "/dev/null", "-bench=.",
    "-benchtime=500ms", `-cpuprofile=${path}`, `-memprofile=${path}.mem`, "."], { cwd: project });
  const cpu = readFileSync(path).toString("base64"), heap = readFileSync(path + ".mem").toString("base64");
  const sdk = process.env.OPENIDEA_SOURCE;
  const bridge = readFileSync(join(sdk, "src/features/plugins/views/frame-bridge.js"), "utf8").trim().replace(/;$/, "");
  const page = await browser.newPage({ viewport: { width: 1080, height: 440 } });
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
  await page.setContent(`<style>body{margin:0}iframe{width:100%;height:100%;border:0}</style>
    <iframe sandbox="allow-scripts" src="http://openidea-plugin.localhost/web/index.html"></iframe>`);
  const frame = page.frameLocator("iframe");
  await page.evaluate(({ cpu, heap }) => {
    const send = msg => document.querySelector("iframe").contentWindow.postMessage({ tag: "openidea-view", ...msg }, "*");
    const file = (name, data) => ({ name, data: Uint8Array.from(atob(data), c => c.charCodeAt(0)) });
    window.dark = () => send({ theme: { dark: true, vars: {} } });
    window.light = () => send({ theme: { dark: false, vars: {} } });
    const reply = v => send({ text: JSON.stringify(v) });
    let active = false, tick = 0, recording = false;
    function sample() {
      tick++;
      reply({ live: { target: "./cmd/sample", output: tick === 1 ? "Sample running\n" : "", exit: null,
        waiting: false, stats: { pid: 1234, cpu: 51 + 14 * Math.sin(tick), heap: 65536 * (180 + tick % 7),
          goroutines: 8 + tick % 3, recording } } });
    }
    window.drop = () => send({ fileDrop: [file("first", cpu), file("second", cpu)] });
    window.bad = () => send({ fileDrop: [file("invalid", "AAAA")] });
    window.addEventListener("message", ({ data: m }) => {
      if (m.op === "openFile") send({ reply: m.call, value: file("heap.pprof", heap) });
      if (m.op === "saveFile") {
        window.saved = m.args.bytes.length;
        send({ reply: m.call, value: "saved" });
      }
      if (m.text) {
        window.last = JSON.parse(m.text);
        if (last.op === "test") send({ text: JSON.stringify({ data: cpu, index: 0, count: 1, name: "test.pprof" }) });
        if (last.op === "service") send({ text: JSON.stringify({ error: "Permission denied", denied: true }) });
        if (last.op === "analyze") reply({ analysis: last.kind, target: last.package, result: last.kind === "escape"
          ? "./record.go:9:6: can inline NewRecord\n./record.go:10:9: &Record{...} escapes to heap\n"
          : { arch: "arm64", rows: [{ Name: "Record", File: "record.go", Line: 3, Size: 24, Proposed: 16,
            Padding: 14, Fields: ["Flag", "Counter", "Status"], Order: ["Counter", "Flag", "Status"] }] } });
        if (last.op === "launch") {
          window.launch = last;
          active = true;
          for (let i = 0; i < 50; i++) sample();
        }
        if (last.op === "poll" && active) sample();
        if (last.op === "snapshot") {
          if (last.kind === "record" || last.kind === "finish") recording = last.kind === "record";
          sample();
          if (last.kind !== "record") reply({ index: 0, count: 1, data: last.kind === "finish" ? cpu : heap, name: last.kind + ".pprof" });
        }
        if (last.op === "stop") { active = false; reply({ ended: true }); }
      }
    });
  }, { cpu, heap });
  const click = selector => frame.locator(selector).first().click();
  const preview = async name => {
    if (!process.env.PREVIEW) return;
    await page.mouse.move(0, 0);
    await frame.locator("body").evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
    await page.screenshot({ path: `${process.env.PREVIEW}-${name}.png` });
  };
  const fits = async () => assert.equal(await frame.locator("body").evaluate(b => b.scrollWidth <= b.clientWidth), true);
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
      await preview(`${name}-${theme}`);
    }
    assert.notDeepEqual(colors[0], colors[1], `${name} follows the IDE theme`);
  };
  await frame.locator("#start").waitFor();
  await themes("new", "#package");
  await page.setViewportSize({ width: 360, height: 560 });
  await fits();
  await preview("small");
  await page.setViewportSize({ width: 1080, height: 440 });
  await click("[data-mode=benchmark]");
  await themes("bench", "#kind");
  await click("#start");
  await frame.locator(".graph button").first().waitFor().catch(async error => {
    console.error(errors, await frame.locator("body").innerText(), await page.evaluate(() => window.last));
    throw error;
  });
  assert.deepEqual(await page.evaluate(() => last), { op: "test", kind: "cpu", benchmark: true, package: ".", filter: "" });
  await frame.locator("#labels").selectOption("operation=encode");
  await click(".graph button:nth-child(2)");
  assert.equal(await frame.locator("#reset").isEnabled(), true);
  await click("#reset");
  await click("[data-view=functions]");
  await themes("top", "th");
  await click(".jump");
  await frame.locator(".call-map path").first().waitFor();
  const funcs = frame.locator("select[aria-label='Focus function']");
  const names = await funcs.locator("option").allTextContents();
  const focus = names.find(name => name === "runtime.mallocgc") ?? names.find(name => name === "encoding/json.Marshal");
  if (focus) await funcs.selectOption({ label: focus });
  await themes("graph", ".selected-node");
  await click(".edges button");
  await click("[data-view=lines]");
  await frame.locator("#search").fill("workload_test.go");
  await frame.locator("td .link").first().waitFor();
  await themes("lines", "td .link");
  await frame.locator("#search").fill("");
  await click("[data-view=tree]");
  await click(".branch");
  assert.ok(await frame.locator("tbody tr").count() > 1);
  await themes("tree", ".branch");
  await click("#pin");
  await click("#open");
  await frame.locator("#comparison").filter({ hasText: "No matching" }).waitFor();
  await click("#clear");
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
  await frame.locator("#recent").selectOption("2");
  await frame.locator("#metric option").filter({ hasText: "alloc_space" }).waitFor({ state: "attached" });
  await page.evaluate(() => bad());
  await frame.locator("#status").filter({ hasText: "binary" }).waitFor();
  await click("#capture");
  await click("[data-mode=service]");
  await themes("service", "#port", "dark");
  await click("#start");
  await click("#permissions");
  await page.waitForFunction(() => window.last?.op === "permissions");
  await click("#dismiss");
  await click("[data-mode=analysis]");
  await click("#start");
  await frame.locator("#report td").filter({ hasText: "escapes to heap" }).waitFor();
  await themes("escape", "#report td", "dark");
  await frame.locator("#report-filter").selectOption("inline");
  await frame.locator("#report td").filter({ hasText: "can inline" }).waitFor();
  await click("#back");
  await frame.locator("#kind").selectOption("layout");
  await click("#start");
  await frame.locator("#report td").filter({ hasText: "Counter, Flag" }).waitFor();
  await themes("layout", "#report .decrease", "dark");
  await click("#back");
  await click("[data-mode=app]");
  await frame.locator("#package").fill("./cmd/sample");
  await frame.locator("#args").fill(`--name "foo bar" -n=1`);
  await click("#start");
  await frame.locator("#console").filter({ hasText: "Sample running" }).waitFor();
  assert.deepEqual(await page.evaluate(() => launch.args), ["--name", "foo bar", "-n=1"]);
  await click("#record");
  await frame.locator("#record.recording").waitFor();
  await themes("session", "#heap polyline", "dark");
  await click("#snapshot");
  await frame.locator("#results").waitFor();
  await frame.locator("#recent option").first().filter({ hasText: "heapgc" }).waitFor({ state: "attached" });
  await click("#monitor-toggle");
  await click("#record");
  await frame.locator("#recent option").first().filter({ hasText: "finish" }).waitFor({ state: "attached" });
  await page.evaluate(() => light());
  await page.setViewportSize({ width: 360, height: 580 });
  await fits();
  await preview("run-narrow");
  await click("#stop");
  await click("#close-session");
  await frame.locator("#results").waitFor();
  assert.deepEqual(errors, []);
  console.log("Passed: capture, filtering, zoom, five profile views, recent profiles, baseline, source, save, drop, errors, permissions, analysis, live session, narrow screens and themes.");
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
