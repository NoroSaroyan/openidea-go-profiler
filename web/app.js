(() => {
  "use strict";
  const { decode, aggregate, compare, percent, format } = Pprof;
  const $ = id => document.getElementById(id);
  const ide = window.openidea;
  const send = request => ide.postMessage(JSON.stringify(request));
  const content = $("content");
  let current, baseline, summary, before, metric, focus, pending, graphName, reportRequest;
  let mode = "app", active = "setup", working = false;
  const recent = [];
  let view = "flame", sort = "self", descending = true, rowLimit = 300;
  const expanded = new Set();
  const amount = n => format(n, metric.unit);
  const share = (n, total) => `${percent(n, total).toFixed(2)}%`;
  const sign = n => n > 0 ? "+" : "";
  const matches = name => name.toLowerCase().includes($("search").value.trim().toLowerCase());
  const children = node => [...node.children.values()].sort((a, b) => b.total - a.total);
  const element = (tag, text, className = "") => {
    const el = document.createElement(tag);
    el.textContent = text;
    el.className = className;
    return el;
  };

  function notice(text, error = false, denied = false) {
    $("notice").hidden = !text;
    $("notice").classList.toggle("error", error);
    $("permissions").hidden = !denied;
    $("dismiss").hidden = !error;
    $("status").textContent = text || "";
  }
  function fail(error) {
    notice(error.message || String(error), true);
  }
  const showProfile = () => screen(current ? "results" : session.running() ? "live" : "setup");
  const session = liveSession({ send, screen, request, notice, busy, showProfile });
  function screen(next) {
    active = next;
    $("settings").hidden = next !== "setup";
    $("monitor").hidden = next !== "live";
    $("analysis").hidden = next !== "analysis";
    $("results").hidden = next !== "results";
    $("toolbar").hidden = !current;
    $("resume").hidden = next === "results";
    $("pin").hidden = $("save").hidden = next !== "results";
    $("capture").setAttribute("aria-expanded", String(next === "setup"));
    $("monitor-toggle").setAttribute("aria-expanded", String(next === "live"));
    $("monitor-toggle").disabled = next === "live" && !current;
    $("tooltip").hidden = true;
  }
  function configure(next = mode) {
    mode = next;
    for (const button of $("mode").children) button.setAttribute("aria-pressed", String(button.dataset.mode === mode));
    const service = mode === "service", bench = mode === "benchmark", app = mode === "app", analysis = mode === "analysis";
    const options = analysis ? { escape: "Escape analysis", layout: "Struct layout" }
      : service ? { cpu: "CPU", ...session.options } : { cpu: "CPU", heap: "Memory", block: "Block", mutex: "Mutex" };
    const kind = $("kind").value;
    $("kind").replaceChildren(...Object.entries(options).map(([id, name]) => new Option(name, id)));
    $("kind").value = Object.hasOwn(options, kind) ? kind : Object.keys(options)[0];
    $("kind-title").textContent = analysis ? "Analysis" : "Profile";
    for (const [id, hidden] of Object.entries({
      package: service, args: !app, kind: app, filter: service || app || analysis, port: !service,
      seconds: !service || $("kind").value !== "cpu",
    })) {
      $(id).disabled = $(id).parentElement.hidden = hidden;
    }
    $("filter").placeholder = bench ? "All benchmarks" : "All tests";
    $("start").querySelector("span").textContent = app ? "Run with profiler" : analysis ? "Analyze package" : "Start profiling";
    $("hint").textContent = app ? "Run a trusted main package such as ./cmd/server. Watch live metrics and take snapshots without editing your code."
      : service ? "Connect to /debug/pprof/ on the project machine. Keep this endpoint private."
      : analysis ? "Inspect a saved Go package. Analysis uses the local Go toolchain and leaves the source unchanged."
      : `Run ${bench ? "benchmarks" : "tests"} in a trusted package. Use . for the project root and a Go regular expression to filter by name.`;
  }

  function busy(value) {
    working = value;
    session.controls(value);
    for (const id of ["open", "import", "pin", "clear", "again", "recent"]) $(id).disabled = value;
    for (const button of $("mode").children) button.disabled = value;
    if (!value) {
      clearTimeout(pending?.timer);
      pending = null;
    }
  }
  function request(data, status) {
    if (pending) return;
    busy(true);
    notice(status);
    pending = { ...data, parts: [], timer: setTimeout(() => {
      busy(false);
      notice("No response from the plugin. Check permissions and the OpenIDEA log.", true, true);
    }, ["analyze", "test"].includes(data.op) ? 195000 : 50000) };
    send(data);
  }
  // Sandboxed web views cannot submit forms, even to a local submit handler.
  $("settings").onkeydown = event => {
    if (event.key === "Enter" && event.target.tagName === "INPUT" && !event.isComposing) {
      event.preventDefault();
      $("start").click();
    }
  };
  $("start").onclick = () => {
    if (working || !$("setup").reportValidity()) return;
    const kind = $("kind").value, target = $("package").value.trim();
    if (mode === "app") {
      const args = $("args").value.match(/(?:[^\s"']+|"[^"]*"|'[^']*')+|["']/g) || [];
      if (args.some(arg => arg === "'" || arg === '"')) return notice("Close the quote in the program arguments.", true);
      request({ op: "launch", package: target, args: args.map(arg => arg.replace(/"([^"]*)"|'([^']*)'/g, "$1$2")) }, "Starting Go application…");
      return;
    }
    if (mode === "analysis") {
      reportRequest = { op: "analyze", package: target, kind };
      request(reportRequest, "Analyzing package…");
      return;
    }
    const data = mode === "service"
      ? { op: "service", kind, port: +$("port").value, seconds: kind === "cpu" ? +$("seconds").value : 10 }
      : { op: "test", kind, package: target, filter: $("filter").value, benchmark: mode === "benchmark" };
    request(data, "Capturing profile… Cancel from the OpenIDEA task in the status bar.");
  };
  $("again").onclick = () => request(reportRequest, "Analyzing package…");
  $("back").onclick = () => screen("setup");
  $("resume").onclick = showProfile;
  ide.onMessage(async text => {
    let message;
    try { message = JSON.parse(text); } catch { return; }
    if (message.ended) return session.end("Stopped");
    if (message.live) {
      session.update(message.live);
      if (pending?.kind === "record" && !message.live.waiting) {
        busy(false);
        notice();
      } else if (working) session.controls(true);
      return;
    }
    if (message.analysis) {
      busy(false);
      notice();
      showReport(message, source);
      screen("analysis");
      return;
    }
    if (typeof message?.package === "string" && !working && !session.running()) {
      $("package").value = message.package;
      configure(mode === "service" ? "app" : mode);
      screen("setup");
      return;
    }
    if (message.error) {
      busy(false);
      notice(message.error, true, message.denied);
      return;
    }
    if (typeof message.data !== "string") return;
    if (!pending && session.running()) pending = { parts: [] };
    if (!pending) return;
    try {
      const { name, index, count, data } = message;
      if (index !== pending.parts.length || count < 1 || count > 16 || index >= count) {
        throw new Error("Profile transfer was interrupted. Capture it again.");
      }
      pending.parts.push(Uint8Array.from(atob(data), c => c.charCodeAt(0)));
      if (index + 1 < count) return;
      const bytes = new Uint8Array(await new Blob(pending.parts).arrayBuffer());
      await load([{ name, data: bytes }]);
    } catch (error) {
      busy(false);
      fail(error);
    }
  });

  async function load(files) {
    if (!files.length) return;
    if (files.length > 2) return notice("Drop one profile, or two to compare.", true);
    busy(true);
    notice("Reading profile…");
    try {
      const parsed = [];
      for (const file of files) {
        parsed.push({ ...file, ...await decode(file.data) });
      }
      const next = parsed.at(-1);
      const base = parsed.length === 2 ? parsed[0] : baseline;
      const previous = next.metrics.findIndex(m => m.name === metric?.name && m.unit === metric?.unit);
      const index = previous >= 0 ? previous : next.selected;
      const nextSummary = aggregate(next, index);
      baseline = base;
      current = next;
      for (const file of files) {
        if (recent.includes(file)) recent.splice(recent.indexOf(file), 1);
        file.time ??= new Date().toLocaleTimeString();
        recent.unshift(file);
      }
      while (recent.length > 8 || recent.reduce((n, file) => n + file.data.length, 0) > 32 * 1024 ** 2) recent.pop();
      $("recent").replaceChildren(...recent.map((file, i) => new Option(`${file.name} · ${file.time}`, i)));
      $("recent").title = `${next.name} · Recent profiles (${recent.length})`;
      $("search").value = "";
      $("metric").replaceChildren(...current.metrics.map((m, i) => new Option(m.name, i)));
      $("metric").selectedIndex = index;
      $("labels").replaceChildren(new Option("All labels", ""), ...current.labels.map(l => new Option(l, l)));
      $("labels").hidden = !current.labels.length;
      if (base) view = "functions";
      screen("results");
      notice();
      refresh(nextSummary);
    } catch (error) {
      fail(error);
    } finally {
      busy(false);
    }
  }
  $("recent").onchange = () => load([recent[$("recent").selectedIndex]]);
  $("open").onclick = $("import").onclick = async () => {
    try {
      const file = await ide.openFile();
      if (file) await load([file]);
    } catch (error) { fail(error); }
  };
  ide.onFileDrop(files => { if (!$("open").disabled) load(files); });
  ide.onFileDragState(({ active }) => { $("drop").hidden = !active; });
  $("save").onclick = async () => {
    try { await ide.saveFile({ name: current.name, data: current.data }); }
    catch (error) { fail(error); }
  };
  $("capture").onclick = () => {
    if (active === "setup" && mode !== "analysis") return showProfile();
    if (mode === "analysis") configure("app");
    screen("setup");
  };
  $("optimize").onclick = () => { configure("analysis"); screen("setup"); };
  $("kind").onchange = () => configure();
  for (const button of $("mode").children) button.onclick = () => configure(button.dataset.mode);
  $("permissions").onclick = () => send({ op: "permissions" });
  $("dismiss").onclick = () => notice();

  function refresh(initial) {
    const index = $("metric").selectedIndex, label = $("labels").value;
    metric = current.metrics[index];
    summary = initial || aggregate(current, index, label);
    focus = summary.root;
    expanded.clear();
    before = null;
    graphName = null;
    $("pin").querySelector("span").textContent = baseline ? "Replace baseline" : "Pin baseline";
    $("pin").title = $("pin").ariaLabel = baseline ? "Replace baseline" : "Pin baseline";
    $("baseline").hidden = !baseline;
    $("changed-only").checked = false;
    if (baseline) {
      const i = baseline.metrics.findIndex(m => m.name === metric.name && m.unit === metric.unit);
      const missingLabel = label && !baseline.labels.includes(label);
      if (i !== -1 && !missingLabel && baseline !== current) before = aggregate(baseline, i, label);
      const text = baseline === current ? "Open or capture another profile to compare."
        : missingLabel ? "This label is missing from the baseline."
        : !before ? `No matching ${metric.name} metric.`
        : `${amount(before.root.total)} → ${amount(summary.root.total)}`;
      $("comparison").textContent = $("comparison").title = `Baseline: ${baseline.name} · ${text}`;
      $("delta").hidden = !before;
      if (before) {
        const n = summary.root.total - before.root.total;
        $("delta").className = n > 0 ? "increase" : n < 0 ? "decrease" : "";
        $("delta").textContent = sign(n) + amount(n) + (before.root.total ? ` (${sign(n)}${share(n, before.root.total)})` : "");
      }
    }
    sort = before ? "delta" : "self";
    descending = true;
    $("total").textContent = amount(summary.root.total);
    $("count").textContent = `${summary.functions.size} functions`;
    $("total").title = `Total ${metric.name}: ${summary.root.total} ${metric.unit}` +
      (current.duration ? ` · Duration: ${format(current.duration, "nanoseconds")}` : "");
    render();
  }
  $("pin").onclick = () => { baseline = current; refresh(); };
  $("clear").onclick = () => { baseline = null; refresh(); };
  $("metric").onchange = $("labels").onchange = () => {
    try { refresh(); } catch (error) { fail(error); }
  };
  for (const button of $("views").children) {
    button.onclick = () => { view = button.dataset.view; render(); };
  }
  $("up").onclick = () => { focus = focus.parent || focus; render(); };
  $("reset").onclick = () => { focus = summary.root; render(); };
  $("search").oninput = () => render();
  $("changed-only").onchange = () => render();
  document.onkeydown = event => {
    if (active !== "results" || event.target.matches("input,select")) return;
    if (event.key === "Escape" && view === "flame" && focus.parent) $("up").click();
    if ((event.key === "f" && (event.metaKey || event.ctrlKey)) || event.key === "/") {
      event.preventDefault();
      $("search").focus();
    }
  };

  function source(button, frame) {
    button.hidden = !frame?.file.endsWith(".go") || !frame.line || frame.line > 0xffffffff;
    if (button.hidden) return;
    button.textContent = `${frame.file.split(/[\\/]/).at(-1)}:${frame.line}`;
    button.title = `Open ${frame.file}:${frame.line}`;
    button.onclick = () => {
      if (!pending) send({ op: "source", path: frame.file, line: frame.line });
    };
  }
  function describe(node) {
    return `${node.name} · ${amount(node.total)} (${share(node.total, summary.root.total)}) · self ${amount(node.self)}`;
  }
  function flame() {
    $("reset").disabled = $("up").disabled = !focus.parent;
    const caption = focus.parent ? describe(focus) : "Select a frame to zoom in. Esc moves up one level.";
    $("frame").title = $("frame").textContent = caption;
    source($("source"), focus.frame);
    if (!focus.total) return;
    const graph = element("div", "", "graph");
    content.append(graph);
    const width = graph.clientWidth;
    let depth = 1, count = 0;
    const queue = [{ node: focus, left: 0, level: 0 }];
    while (queue.length) {
      const { node, left, level } = queue.pop();
      const size = node.total / focus.total;
      if (size * width < 2) continue;
      if (++count > 6000) break;
      depth = Math.max(depth, level + 1);
      const label = node.name.split("/").at(-1);
      const button = element("button", size * width > 28 ? label : "", matches(node.name) ? "" : "dim");
      const description = node.frame ? describe(node) : `All samples · ${amount(node.total)}`;
      button.setAttribute("aria-label", description);
      button.style.top = `${level * 1.94}rem`;
      button.style.left = `${100 * left}%`;
      button.style.width = `calc(${100 * size}% - 1px)`;
      const hash = [...label.slice(0, 40)].reduce((h, c) => (h * 31 + c.charCodeAt(0)) % 38, 0);
      if (node.frame) {
        button.style.setProperty("--hue", 7 + hash);
        button.style.setProperty("--intensity", `${12 * node.self / node.total}%`);
      } else button.classList.add("root");
      button.onfocus = () => { $("frame").textContent = description; };
      button.onmousemove = event => {
        const tip = $("tooltip");
        $("symbol").textContent = node.name;
        $("cost").textContent = `${amount(node.total)} · ${share(node.total, summary.root.total)} of total` +
          (node.frame ? ` · ${amount(node.self)} self` : "");
        $("location").textContent = node.frame?.file ? `${node.frame.file}:${node.frame.line}` : "";
        tip.hidden = false;
        tip.style.left = `${Math.max(4, Math.min(event.clientX + 12, innerWidth - tip.offsetWidth - 8))}px`;
        tip.style.top = `${event.clientY + 18 + tip.offsetHeight > innerHeight
          ? Math.max(4, event.clientY - tip.offsetHeight - 10) : event.clientY + 18}px`;
      };
      button.onmouseleave = button.onblur = () => { $("tooltip").hidden = true; $("frame").textContent = caption; };
      button.onclick = () => { focus = node; render(); content.querySelector("button")?.focus(); };
      graph.append(button);
      let x = left;
      for (const child of children(node)) {
        queue.push({ node: child, left: x, level: level + 1 });
        x += child.total / focus.total;
      }
    }
    graph.style.height = `${depth * 1.94}rem`;
    if (count > 6000) content.append(element("p", "Showing 6,000 frames. Zoom in for more detail."));
  }

  function selectNode(name) {
    graphName = name;
    view = "graph";
    $("search").value = "";
    render();
  }
  function callGraph() {
    const list = [...summary.functions.values()].filter(r => matches(r.name)).sort((a, b) => b.self - a.self || b.total - a.total);
    if (!list.length) return content.append(element("p", "No functions match this search."));
    const row = list.find(r => r.name === graphName) || list[0];
    const select = element("select", "");
    select.setAttribute("aria-label", "Focus function");
    const first = list.slice(0, 500);
    if (!first.includes(row)) first.unshift(row);
    for (const r of first) select.add(new Option(r.name, r.name, false, r === row));
    select.onchange = () => selectNode(select.value);
    const bar = element("div", "", "bar");
    const src = element("button", "", "link");
    source(src, row.frame);
    bar.append(select, src, element("span", list.length > 500 ? "Search to narrow the top 500." : "Select a neighbor to follow the call."));
    const map = element("div", "", "call-map");
    content.append(bar, map);
    const sides = Pprof.neighbors(current, $("metric").selectedIndex, $("labels").value, row.name);
    const center = element("div", "", "selected-node");
    center.style.marginTop = `${Math.min(5, Math.max(...sides.map(e => e.length))) * 1.15}rem`;
    center.append(element("strong", row.name), element("span", `${amount(row.total)} total · ${amount(row.self)} self`));
    for (const [i, edges] of sides.entries()) {
      const col = element("div", "", "edges");
      const title = i ? "Callees" : "Callers";
      col.append(element("strong", `${title} · ${edges.length}`));
      if (!edges.length) col.append(element("span", i ? "Leaf" : "Root"));
      for (const edge of edges.slice(0, rowLimit)) {
        const button = element("button", "");
        button.title = edge.name;
        button.append(element("span", edge.name, "clip"), element("strong", amount(edge.total)));
        button.style.setProperty("--share", share(edge.total, row.total));
        button.onclick = () => selectNode(edge.name);
        col.append(button);
      }
      if (edges.length > rowLimit) {
        const more = element("button", "Show more");
        more.onclick = () => { rowLimit += 300; render(true); };
        col.append(more);
      }
      map.append(col);
      if (!i) map.append(center);
    }
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("aria-hidden", "true");
    map.prepend(svg);
    for (const [i, group] of map.querySelectorAll(".edges").entries()) {
      for (const [j, button] of group.querySelectorAll("button").entries()) {
        const edge = sides[i][j];
        if (!edge) continue;
        const path = document.createElementNS(ns, "path");
        const x1 = center.offsetLeft + (i ? center.offsetWidth : 0), y1 = center.offsetTop + center.offsetHeight / 2;
        const x2 = button.offsetLeft + (i ? 0 : button.offsetWidth), y2 = button.offsetTop + button.offsetHeight / 2;
        const mid = (x1 + x2) / 2;
        path.setAttribute("d", `M${x1} ${y1} C${mid} ${y1}, ${mid} ${y2}, ${x2} ${y2}`);
        path.setAttribute("stroke-width", 1 + 4 * edge.total / row.total);
        svg.append(path);
      }
    }
  }

  function treeRows() {
    const rows = [], search = $("search").value.trim();
    const stack = children(summary.root).reverse().map(node => [node, 0]);
    while (stack.length && rows.length <= rowLimit) {
      const [node, depth] = stack.pop();
      if (!search || matches(node.name)) rows.push({ node, depth });
      if (search || expanded.has(node)) {
        for (const child of children(node).reverse()) stack.push([child, depth + 1]);
      }
    }
    return rows;
  }

  function table() {
    const tree = view === "tree", lines = view === "lines", diff = before && view === "functions";
    if (!diff && !["name", "self", "total"].includes(sort)) sort = "self";
    const columns = [["name", "Function"], ["self", "Self"], ["total", "Total"], ["share", "Self %"]];
    if (diff) columns.push(["was", "Baseline self"], ["delta", "Δ self"], ["change", "Δ share"]);
    columns.push(["source", "Source"]);
    const grid = document.createElement("table");
    const header = grid.createTHead().insertRow();
    for (const [key, title] of columns) {
      const cell = element("th", "");
      header.append(cell);
      if (tree || key === "source" || key === "share") {
        cell.textContent = title;
      } else {
        const button = element("button", title + (sort === key ? descending ? " ↓" : " ↑" : ""));
        if (sort === key) cell.setAttribute("aria-sort", descending ? "descending" : "ascending");
        button.onclick = () => { descending = sort === key ? !descending : key !== "name"; sort = key; render(); };
        cell.append(button);
      }
    }
    let rows;
    if (tree) rows = treeRows();
    else {
      rows = diff ? compare(summary, before) : lines ? Pprof.lines(current, $("metric").selectedIndex, $("labels").value)
        : [...summary.functions.values()];
      rows = rows.filter(r => (matches(r.name) || (lines && matches(`${r.frame.file}:${r.frame.line}`)))
        && (!diff || !$("changed-only").checked || r.delta || r.change));
      rows.sort((a, b) => (descending ? -1 : 1) * (sort === "name" ? a.name.localeCompare(b.name) : a[sort] - b[sort])
        || b.total - a.total);
    }
    const body = grid.createTBody();
    for (const entry of rows.slice(0, rowLimit)) {
      const row = tree ? entry.node : entry;
      const tr = body.insertRow(), name = tr.insertCell();
      name.title = row.name;
      if (tree) {
        const indent = element("span", "", "indent");
        indent.style.width = `${Math.min(entry.depth, 16) * 13}px`;
        name.append(indent);
        if (row.children.size && !$("search").value.trim()) {
          const open = expanded.has(row);
          const button = element("button", open ? "▾" : "▸", "branch");
          button.setAttribute("aria-expanded", String(open));
          button.setAttribute("aria-label", `${open ? "Collapse" : "Expand"} ${row.name}`);
          button.onclick = () => {
            if (open) expanded.delete(row); else expanded.add(row);
            const y = content.scrollTop;
            render(true);
            content.scrollTop = y;
            content.querySelector("tbody").rows[tr.sectionRowIndex]?.querySelector("button")?.focus({ preventScroll: true });
          };
          name.append(button);
        } else indent.style.marginRight = "24px";
      }
      if (!tree && !lines && summary.functions.has(row.name)) {
        const jump = element("button", row.name, "jump clip");
        jump.title = `Show ${row.name} in call graph`;
        jump.onclick = () => selectNode(row.name);
        name.append(jump);
      } else name.append(row.name);
      tr.insertCell().textContent = amount(row.self);
      tr.insertCell().textContent = amount(row.total);
      const fraction = tr.insertCell();
      fraction.className = "share";
      fraction.textContent = share(row.self, summary.root.total);
      fraction.style.setProperty("--share", fraction.textContent);
      if (diff) {
        tr.insertCell().textContent = amount(row.was);
        for (const [value, text] of [[row.delta, amount(row.delta)], [row.change, `${row.change.toFixed(2)} pp`]]) {
          const cell = tr.insertCell();
          cell.textContent = sign(value) + text;
          cell.className = value > 0 ? "increase" : value < 0 ? "decrease" : "";
        }
      }
      const button = element("button", "", "link");
      source(button, row.frame);
      tr.insertCell().append(button);
    }
    content.append(grid);
    if (!rows.length) content.append(element("p", diff && $("changed-only").checked ? "No matching changes."
      : lines ? "No matching source lines." : "No functions match this search."));
    if (rows.length > rowLimit) {
      const more = element("button", "Show more");
      more.onclick = () => { rowLimit += 300; render(true); };
      content.append(more);
    }
  }

  function render(keepScroll = false) {
    $("tooltip").hidden = true;
    $("search").placeholder = view === "lines" ? "Find function or file" : "Find function";
    if (!keepScroll) {
      rowLimit = 300;
      content.scrollTop = 0;
    }
    for (const button of $("views").children) button.setAttribute("aria-pressed", String(button.dataset.view === view));
    $("details").hidden = view !== "flame";
    $("changed").hidden = !before || view !== "functions";
    content.replaceChildren();
    if (!summary.root.total && !(view === "functions" && before?.root.total)) {
      content.append(element("p", "No samples for this metric or label. Try another metric or a longer workload."));
    } else if (view === "flame") flame();
    else if (view === "graph") callGraph();
    else table();
  }
  let width = 0;
  new ResizeObserver(() => {
    if (active === "results" && ["flame", "graph"].includes(view) && current && width !== content.clientWidth) {
      width = content.clientWidth;
      render();
    }
  }).observe(content);
  configure();
  send({ op: "poll" });
})();
