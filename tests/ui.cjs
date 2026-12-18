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
      }
    });
  }, { cpu, heap });
  const click = selector => frame.locator(selector).first().click();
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
  await click("[data-view=tree]");
  await click(".branch");
  assert.ok(await frame.locator("tbody tr").count() > 1);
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
  await frame.locator(".graph button").first().waitFor();
  if (process.env.PREVIEW) await page.screenshot({ path: process.env.PREVIEW + "-flame.png" });
  await page.evaluate(() => drop());
  await frame.locator("th").filter({ hasText: "Δ self" }).waitFor();
  assert.match(await frame.locator("tbody tr:first-child td").nth(5).textContent(), /^0 /);
  if (process.env.PREVIEW) await page.screenshot({ path: process.env.PREVIEW + "-diff.png" });
  await page.evaluate(() => bad());
  await frame.locator("#status").filter({ hasText: "binary" }).waitFor();
  await click("#capture");
  await frame.locator("#mode").selectOption("service");
  await click("#start");
  await click("#permissions");
  await page.waitForFunction(() => window.last?.op === "permissions");
  assert.deepEqual(errors, []);
  console.log("Passed: capture, label filter, zoom, call tree, baseline, source, save, drop, errors, permissions.");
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
