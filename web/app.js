(() => {
  "use strict";
  const { decode, aggregate, compare, percent, format } = Pprof;
  const $ = id => document.getElementById(id);
  const ide = window.openidea;
  const send = request => {
    if (request.op === "poll" || request.op === "snapshot") request.known = session.known();
    if (request.op === "poll" && pending?.op === "snapshot") request.capture = pending.token;
    ide.postMessage(JSON.stringify(request));
  };
  const content = $("content");
  let current, baseline, during, summary, before, metric, focus, pending, graphName;
  let active = "setup", working = false;
  const recent = [], reports = [], imports = new Map();
  // Two views of one project can open in the same millisecond.
  const [hi, lo] = crypto.getRandomValues(new Uint32Array(2));
  let retaining = false, token = (hi & 0xfffff) * 2 ** 32 + lo, reconnect = true;
  const stored = new Map();
  let activeReport;
  let view = "flame", sort = "self", descending = true, rowLimit = 300;
  const expanded = new Set();
  let inverted = false, flat = false, scale = 1, matchIndex = -1;
  function pathOf(node) {
    const path = [];
    while (node?.parent) { path.push(node.name); node = node.parent; }
    return path.reverse();
  }
  function follow(path) {
    let node = summary.root;
    for (const name of path) {
      node = node.children.get(name);
      if (!node) break;
    }
    return node;
  }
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
  const session = liveSession({ send, screen, request, notice, busy, openTab, label: target => launcher.label(target) });
  const launcher = profilerLauncher({ send, request, notice, profiles: session.options, running: session.running });
  const leaks = leakTools({ source, element, request });
  function showLeaks() {
    screen("setup");
    $("mode").querySelector('[data-tool="leaks"]').click();
    ($("dump-results").querySelector(".leak-search") || $("dump-before")).focus();
  }
  function screen(next) {
    if (["analysis","results"].includes(active) && active !== next) send({ op: "clear" });
    active = next;
    $("settings").hidden = next !== "setup";
    $("session").hidden = next !== "live";
    $("analysis").hidden = next !== "analysis";
    $("results").hidden = $("toolbar").hidden = next !== "results";
    $("tooltip").hidden = true;
    const tab = next === "live" ? $("live-tab") : next === "results" ? current.file.tab.firstElementChild
      : next === "analysis" ? activeReport.tab.firstElementChild : $("tools-tab");
    for (const button of $("tabs").querySelectorAll("[role=tab]")) {
      button.setAttribute("aria-selected", String(tab === button));
      button.tabIndex = tab === button ? 0 : -1;
    }
    if (tab === $("tools-tab")) $("documents").scrollLeft = 0;
    else tab.parentElement.scrollIntoView({ block: "nearest", inline: "nearest" });
  }
  $("tools-tab").onclick = $("back").onclick = () => screen("setup");
  $("tabs").onkeydown = event => {
    if (!event.target.matches("[role=tab]") || working) return;
    const tabs = [...$("tabs").querySelectorAll("[role=tab]")].filter(t => !t.closest("[hidden]"));
    const i = tabs.indexOf(event.target);
    if (event.key === "Delete") {
      const close = event.target.nextElementSibling;
      if (close?.matches("button:not([hidden])")) close.click();
      return;
    }
    const next = { ArrowRight: (i + 1) % tabs.length, ArrowLeft: (i + tabs.length - 1) % tabs.length, Home: 0, End: tabs.length - 1 }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    tabs[next].focus();
    tabs[next].click();
  };

  function busy(value) {
    working = value;
    session.controls(value);
    launcher.controls(value);
    for (const id of ["open", "import", "import-goroutines", "run-leaks", "pin", "during", "clear"]) $(id).disabled = value;
    for (const button of document.querySelectorAll("#mode button, #recent button, #tabs .close, .next-dump")) button.disabled = value;
    if (!value) {
      clearTimeout(pending?.timer);
      pending = null;
    }
  }
  function request(data, status, categories) {
    if (pending) return;
    const acceptDump = data.kind === "goroutinedump" && leaks.prepareCapture(data);
    if (data.kind === "goroutinedump" && !acceptDump) {
      showLeaks();
      notice("These dumps are full or from another source. Choose Edit dumps → Clear dumps to start again.", true);
      return;
    }
    busy(true);
    notice(status);
    pending = { ...data, data, categories, acceptDump, token:++token, parts: [], timer: setTimeout(() => {
      busy(false);
      notice("No response from the plugin. Check permissions and the OpenIDEA log.", true, true);
    }, ["analyze", "test"].includes(data.op) ? 195000 : 50000) };
    send({ ...data, token:pending.token });
    return true;
  }
  ide.onMessage(async text => {
    let message;
    try { message = JSON.parse(text); } catch { return; }
    if (message.imported || message.background === "import") {
      const file = imports.get(message.token);
      if (!file) return;
      imports.delete(message.token);
      if (message.error) return notice(message.error, true, message.denied);
      file.entry = message.imported;
      stored.set(file.entry.id, file);
      send(file.hidden ? { op: "hide", id: file.entry.id } : { op: "history" });
      return;
    }
    if (message.token != null && message.token !== pending?.token) {
      if (message.live) send({ op:"poll" });
      return;
    }
    if (message.configurations || message.discovery) {
      leaks.setProject(message.root, message.modules, message.files);
      launcher.populate(message);
      if (message.configurations) {
        send({ op: "poll", restore: reconnect });
        reconnect = false;
        send({ op: "history" });
      }
      return;
    }
    if (message.refreshRuns) return send({ op: "poll" });
    if (message.historyWarning) {
      if (pending) pending.historyWarning = message.historyWarning;
      return notice("Could not save this profile. " + message.historyWarning, true);
    }
    if (message.history) {
      retaining = message.retaining;
      $("retention").textContent = retaining ? "Saved in this project" : "New profiles stay in this window";
      $("purge").hidden = !message.history.length;
      const ids = new Set(message.history.map(e => e.id));
      for (const [id, file] of stored) {
        if (ids.has(id)) continue;
        stored.delete(id);
        if (!file.data && recent.includes(file)) recent.splice(recent.indexOf(file), 1);
        file.entry = null;
      }
      for (const entry of [...message.history].reverse()) {
        if (entry.hidden) {
          const hidden = stored.get(entry.id);
          if (hidden && recent.includes(hidden)) recent.splice(recent.indexOf(hidden), 1);
          continue;
        }
        if (stored.has(entry.id)) continue;
        const file = { entry, name: entry.name, time: stamp(entry.time) };
        stored.set(entry.id, file);
        recent.unshift(file);
        if (entry.session) session.add(file, entry.session);
      }
      renderRecent();
      return;
    }
    if (message.ended) {
      session.end("Stopped", message.session);
      if (pending?.op === "snapshot" && (!message.session || message.session === pending.session)) {
        busy(false);
        notice("The application stopped before the capture finished.", true);
      }
      launcher.controls(working);
      return;
    }
    if (message.live) {
      session.update(message.live, pending?.op === "launch" ? pending.data : null);
      launcher.controls(working);
      if (pending?.kind === "record" && (!message.live.id || pending.session === message.live.id)
          && !message.live.waiting && message.live.stats?.recording) {
        busy(false);
        notice();
      } else if (working) session.controls(true);
      return;
    }
    if (message.annotated !== undefined) {
      if (active === "analysis" && activeReport?.analysis === "escape") {
        $("report-note").textContent = message.skipped
          ? "Some editor hints were skipped. Save changed files and rerun escape analysis."
          : message.functions ? "Hover over a function name in the editor to see its filtered compiler decisions."
          : "Select a decision to open the source and inspect its compiler flow.";
      } else if (active === "results") {
        $("marks-count").textContent = message.annotated + " lines · verify source revision";
      }
      return;
    }
    if (message.inspection) {
      busy(false);
      launcher.inspection(message.inspection);
      notice();
      return;
    }
    if (message.applied !== undefined) {
      const doc = reports.findLast(item => item.analysis === "layout" && item.report === pending?.report);
      const requested = pending?.rows?.length;
      busy(false);
      notice(message.error, !!message.error);
      if (doc && message.applied) {
        doc.expired = true;
        doc.applied = message.applied;
        doc.requested = requested;
        if (activeReport === doc) showReport(doc, source, request, annotations);
      }
      return;
    }
    if (message.analysis) {
      if (pending?.op !== "analyze") return;
      const layout = message.analysis === "layout";
      if (layout) for (const previous of reports) if (previous.analysis === "layout") previous.expired = true;
      const target = !layout && message.target === "." ? message.result.match(/^# (.+)$/m)?.[1] || "Root package" : message.target;
      const time = new Date().toLocaleTimeString([], { hour12: false });
      const name = (layout ? "Struct optimization" : "Escape analysis") + " · " + target + " · " + time;
      const doc = { ...message, name, request: pending.data, categories: pending.categories, time };
      busy(false);
      notice();
      reports.push(doc);
      addTab(doc);
      if (reports.length > 6) reports.shift().tab.remove();
      openTab(doc);
      return;
    }
    if (message.tool === "leaks" && !working) {
      return showLeaks();
    }
    if (typeof message.consoleConfig === "string" && !working) {
      launcher.selectPackage("", null, {mode:"console", id:message.consoleConfig});
      screen("setup");
      return;
    }
    if (typeof message?.package === "string" && !working) {
      launcher.selectPackage(message.package, message.file, message);
      screen("setup");
      return;
    }
    if (message.error) {
      if (message.background || (message.session && pending && message.session !== pending.session)) {
        return notice(message.error, true, message.denied);
      }
      if (pending?.op === "inspect") launcher.inspection();
      busy(false);
      notice(message.error, true, message.denied);
      return;
    }
    if (typeof message.dump === "string") {
      if (pending?.kind !== "goroutinedump" || message.token !== pending.token ||
          (message.session ?? null) !== (pending.session ?? null)) return;
      const { acceptDump } = pending;
      busy(false);
      showLeaks();
      try { acceptDump(message.dump); notice(); }
      catch (error) { fail(error); }
      return;
    }
    if (typeof message.data !== "string") return;
    if (!pending || pending.kind === "goroutinedump" || message.token !== pending.token ||
        !["test","service","snapshot","reopen"].includes(pending.op)) return;
    if ((message.session ?? null) !== (pending.session ?? null)) return;
    try {
      const { name, index, count, data } = message;
      if (index !== pending.parts.length || count < 1 || count > 16 || index >= count) {
        throw new Error("Profile transfer was interrupted. Capture it again.");
      }
      pending.parts.push(Uint8Array.from(atob(data), c => c.charCodeAt(0)));
      if (index + 1 < count) return;
      const bytes = new Uint8Array(pending.parts.reduce((n,part) => n + part.length,0));
      let offset = 0;
      for (const part of pending.parts) { bytes.set(part,offset); offset += part.length; }
      pending.parts = [];
      const fresh = name.startsWith("app-") && pending.op !== "reopen";
      const file = stored.get(message.entry?.id) || { name: fresh ? session.profileName(name, message.session) : name };
      file.data = bytes;
      if (message.entry) {
        file.entry = message.entry;
        stored.set(message.entry.id, file);
      }
      const warning = pending.historyWarning;
      if (message.workload) {
        const run = message.workload;
        const captures = pending.captures ||= [];
        if (run.index !== captures.length || run.count < 1 || run.count > 4) throw new Error("Incomplete workload capture.");
        file.workload = captures[0]?.workload || run;
        captures.push(file);
        if (captures.length < run.count) return;
        for (const other of captures.slice(1)) await decode(other.data);
        remember(captures);
        await load([captures[0]]);
      } else await load([file]);
      if (fresh && file.tab) session.add(file, message.session);
      if (warning) notice("Opened without saving a copy. " + warning, true);
      if (message.entry) send({ op: "history" });
    } catch (error) {
      busy(false);
      fail(error);
    }
  });

  function openTab(file) {
    if (working) return;
    if (!file.analysis && !file.data && file.entry) return request({ op: "reopen", id: file.entry.id }, "Opening saved profile…");
    if (file.analysis) {
      activeReport = file;
      screen("analysis");
      showReport(file, source, request, annotations);
      launcher.controls(working);
    } else if (current?.file === file) { screen("results"); markProfile(); }
    else load([file]);
  }
  function saveView() {
    if (current) current.file.state = { index: $("metric").selectedIndex, label: $("labels").value, view, search: $("search").value,
      sort, descending, rowLimit, focus:pathOf(focus), expanded:[...expanded].slice(0,1000).map(pathOf), graphName, inverted, flat, scale,
      network:$("network-mode").value, scroll:[content.scrollLeft, content.scrollTop] };
  }
  function addTab(file) {
    const tab = $("profile-tab").content.firstElementChild.cloneNode(true);
    file.tab = tab;
    tab.querySelector("span").textContent = file.name;
    tab.firstElementChild.title = `${file.name} · ${file.time}`;
    if (file.analysis) {
      tab.firstElementChild.setAttribute("aria-controls", "analysis");
      tab.querySelector("use").setAttribute("href", file.analysis === "layout" ? "#i-tree" : "#i-escape");
    }
    tab.firstElementChild.onclick = () => openTab(file);
    const close = tab.lastElementChild;
    close.ariaLabel = `Close ${file.name}`;
    close.title = file.analysis ? "Close report" : "Close profile";
    close.onclick = () => {
      const selected = file.analysis ? activeReport === file && active === "analysis" : current?.file === file && active === "results";
      if (file.analysis) {
        reports.splice(reports.indexOf(file), 1);
        if (activeReport === file) {
          activeReport = null;
          $("report").replaceChildren();
          $("detail").replaceChildren();
        }
      }
      const neighbor = tab.nextElementSibling || tab.previousElementSibling;
      tab.remove();
      file.tab = null;
      if (current?.file === file) {
        saveView();
        current = summary = before = focus = metric = null;
        expanded.clear();
        content.replaceChildren();
      }
      if (selected) {
        screen("setup");
        const next = neighbor && !neighbor.hidden ? neighbor.firstElementChild : $("tools-tab");
        next.focus();
        next.click();
      }
    };
    $("documents").append(tab);
  }

  function stamp(ms) {
    return new Date(ms).toLocaleString(undefined, { dateStyle: "short", timeStyle: "short" });
  }
  let refreshSettings = false;
  $("profile-settings").onclick = () => { refreshSettings = true; send({ op: "settings" }); };
  window.addEventListener("focus", () => {
    if (refreshSettings) { refreshSettings = false; send({ op: "history" }); }
  });
  $("purge").onclick = () => {
    if ($("purge").dataset.confirm) {
      imports.clear();
      send({ op: "purge" });
      resetPurge();
    } else {
      $("purge").dataset.confirm = "yes";
      $("purge").textContent = "Confirm removal";
      setTimeout(resetPurge, 5000);
    }
  };
  function resetPurge() {
    delete $("purge").dataset.confirm;
    $("purge").textContent = "Clear saved copies";
  }
  function remember(files) {
    for (const file of files) {
      if (!recent.includes(file) && !file.hidden) {
        file.time ||= stamp(Date.now());
        recent.unshift(file);
      }
      if (!file.tab) addTab(file);
    }
    renderRecent();
  }
  function renderRecent() {
    // Recents and tabs have independent lifetimes. Dropping a history row never closes a tab.
    while (recent.length > 20 || recent.reduce((n, file) => n + (file.data?.length || 0), 0) > 32 * 1024 ** 2) recent.pop();
    $("empty-history").hidden = !!recent.length;
    $("recent").replaceChildren(...recent.map(file => {
      const row = element("div", ""), open = element("button", ""), hide = element("button", "×");
      open.title = file.name;
      open.append(element("span", file.name, "clip"), element("time", file.time));
      open.onclick = () => openTab(file);
      hide.title = hide.ariaLabel = "Hide from recent profiles";
      hide.onclick = () => {
        file.hidden = true;
        recent.splice(recent.indexOf(file), 1);
        if (file.entry) send({ op: "hide", id: file.entry.id });
        renderRecent();
      };
      row.append(open, hide);
      return row;
    }));
  }
  function archive(file) {
    const size = 256 * 1024, count = Math.ceil(file.data.length / size);
    if (count > 64) return notice("Opened in memory. Saved copies are limited to 16 MiB.", true);
    const transfer = ++token;
    imports.set(transfer, file);
    setTimeout(() => {
      if (imports.delete(transfer)) notice("Couldn’t confirm the saved copy. Use Save as… to keep this profile.", true);
    }, 50000);
    for (let index = 0; index < count; index++) {
      const bytes = file.data.subarray(index * size, (index + 1) * size);
      let text = "";
      for (let i = 0; i < bytes.length; i += 8192) text += String.fromCharCode(...bytes.subarray(i, i + 8192));
      send({ op: "import", token: transfer, name: file.name, index, count, data: btoa(text) });
    }
  }
  async function load(files, importing = false) {
    if (!files.length) return;
    if (files.length > 3) return notice("Drop one or two profiles, or three matching goroutine profiles.", true);
    busy(true);
    if (!pending) notice("Reading profile…");
    try {
      const parsed = [];
      for (const file of files) {
        parsed.push({ file, name: file.name, data: file.data, ...await decode(file.data) });
      }
      const next = parsed.at(-1);
      const base = parsed.length >= 2 ? parsed[0] : baseline;
      const state = next.file.state;
      const previous = base && base.file !== next.file ? next.metrics.findIndex(m => m.name === metric?.name && m.unit === metric?.unit) : -1;
      const index = state?.index ?? (previous >= 0 ? previous : next.selected);
      const series = parsed.length === 3;
      if (series && (!LeakDetective.supports(next.metrics[index]) ||
          parsed.some(p => !p.metrics.some(m => LeakDetective.supports(m) && m.name === next.metrics[index].name))))
        throw new Error("Drop three matching goroutine profiles, or two profiles for a regular comparison.");
      const nextSummary = aggregate(next, index, state?.label);
      saveView();
      baseline = base;
      if (parsed.length >= 2) during = series ? parsed[1] : null;
      current = next;
      remember(files);
      $("results").setAttribute("aria-label", current.name);
      $("search").value = state?.search || "";
      $("metric").replaceChildren(...current.metrics.map((m, i) => new Option(m.name, i)));
      $("metric").selectedIndex = index;
      const investigate = LeakDetective.supports(next.metrics[index]) &&
        (series || next.metrics[index].name === "goroutineleak" || view === "leaks" || (active === "setup" && !$("leaks-setup").hidden));
      view = state?.view || (investigate ? "leaks" : base ? "functions" : view);
      screen("results");
      notice();
      refresh(nextSummary, state, state?.label || "");
      if (importing && retaining) files.forEach(archive);
    } catch (error) {
      fail(error);
    } finally {
      busy(false);
    }
  }
  function openCaptures(files) {
    try {
      if (active === "setup" && !$("leaks-setup").hidden && leaks.openText(files)) { notice(); return; }
      return load(files, true);
    } catch (error) { fail(error); }
  }
  $("open").onclick = $("import").onclick = $("import-goroutines").onclick = async () => {
    try {
      const file = await ide.openFile();
      if (file) await openCaptures([file]);
    } catch (error) { fail(error); }
  };
  ide.onFileDrop(files => { if (!$("open").disabled) openCaptures(files); });
  ide.onFileDragState(event => {
    $("drop").textContent = active === "setup" && !$("leaks-setup").hidden
      ? "Drop up to three dumps or goroutine profiles, earliest first" : "Drop a profile or two to compare";
    $("drop").hidden = !event.active;
  });
  $("save").onclick = async () => {
    try { await ide.saveFile({ name: current.name, data: current.data }); }
    catch (error) { fail(error); }
  };
  $("permissions").onclick = () => send({ op: "permissions" });
  $("dismiss").onclick = () => notice();

  const metricIndex = profile => profile.metrics.findIndex(m => m.name === metric.name && m.unit === metric.unit);
  function refresh(initial, state, selectedLabel = $("labels").value) {
    const run = current.file.workload;
    $("test-log").hidden = !run;
    $("test-log").open = false;
    $("test-log").querySelector("pre").textContent = run?.output || "";
    if (run) $("test-log").querySelector("summary").textContent = "Test output · " + run.package + " · " + (run.filter || "all") +
      " · Memory " + run.rates.Memory + " B · Block " + run.rates.Block + " ns · Mutex 1/" + run.rates.Mutex;
    const index = $("metric").selectedIndex;
    metric = current.metrics[index];
    // A worker label may disappear entirely after shutdown. Keep it selectable
    // while comparing goroutine populations so its final count can be zero.
    const goroutines = LeakDetective.supports(metric);
    const labels = new Set(current.labels);
    if (goroutines && baseline && metricIndex(baseline) !== -1) {
      for (const p of [baseline, during]) if (p && metricIndex(p) !== -1)
        for (const label of p.labels) labels.add(label);
    }
    const label = labels.has(selectedLabel) ? selectedLabel : "";
    $("labels").replaceChildren(new Option("All labels", ""), ...[...labels].sort().map(l => new Option(l, l)));
    $("labels").value = label;
    $("labels").hidden = !labels.size;
    summary = initial && label === selectedLabel ? initial : aggregate(current, index, label);
    focus = summary.root;
    expanded.clear();
    before = null;
    graphName = null;
    $("pin").querySelector("span").textContent = baseline ? "Replace baseline" : "Pin baseline";
    $("pin").title = $("pin").ariaLabel = baseline ? "Replace baseline" : "Pin baseline";
    $("baseline").hidden = !baseline;
    $("changed-only").checked = false;
    if (baseline) {
      const i = metricIndex(baseline);
      const kind = name => name.match(/(?:^|[-_.])(block|mutex)(?:$|[-_.])/i)?.[1]?.toLowerCase();
      const differentDelay = metric.name === "delay" && kind(baseline.name) && kind(current.name) && kind(baseline.name) !== kind(current.name);
      const missingLabel = !goroutines && label && !baseline.labels.includes(label);
      if (!differentDelay && i !== -1 && !missingLabel && baseline.file !== current.file) before = aggregate(baseline, i, label);
      const text = baseline.file === current.file ? "Open or capture another profile to compare."
        : differentDelay ? "Block and mutex delays measure different events."
        : missingLabel ? "This label is missing from the baseline."
        : !before ? `No matching ${metric.name} metric.`
        : `${amount(before.root.total)} → ${amount(summary.root.total)}`;
      $("comparison").dataset.baseline = `Baseline: ${baseline.name} · ${text}`;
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
    if (state) {
      focus = follow(state.focus) || summary.root;
      for (const path of state.expanded) { const item = follow(path); if (item) expanded.add(item); }
      ({ sort, descending, rowLimit, graphName, inverted, flat, scale } = state);
      $("network-mode").value = state.network;
    }
    markProfile();
    $("count").textContent = `${summary.functions.size} functions`;
    $("total").title = `Total ${metric.name}: ${summary.root.total} ${metric.unit}` +
      (current.duration ? ` · Duration: ${format(current.duration, "nanoseconds")}` : "");
    render(!!state);
    if (state) content.scrollTo(...state.scroll);
  }
  $("pin").onclick = () => { baseline = current; during = null; refresh(); };
  $("during").onclick = () => { during = during ? null : current; refresh(); };
  $("clear").onclick = () => { baseline = during = null; refresh(); };
  $("metric").onchange = $("labels").onchange = () => {
    try { refresh(); } catch (error) { fail(error); }
  };
  for (const button of $("views").children) {
    button.onclick = () => { view = button.dataset.view; render(); };
  }
  $("up").onclick = () => { focus = focus.parent || focus; render(); };
  $("reset").onclick = () => { focus = summary.root; render(); };
  $("search").oninput = () => { matchIndex = -1; render(); };
  $("orient").onclick = () => { inverted = !inverted; render(); if (inverted) content.scrollTop = content.scrollHeight; };
  $("colors").onclick = () => { flat = !flat; render(true); };
  $("copy-png").hidden = !navigator.clipboard?.write || !globalThis.ClipboardItem;
  for (const id of ["png", "copy-png"]) $(id).onclick = async () => {
    try { await exportFlame(content.querySelector(".graph"), ide, current.name, id === "copy-png"); }
    catch (error) { fail(error); }
  };
  function nextMatch(step) {
    const items = [...content.querySelectorAll(".graph button:not(.dim):not(.root)")];
    if (!items.length) return;
    content.querySelector(".found")?.classList.remove("found");
    matchIndex = (matchIndex < 0 && step < 0 ? items.length - 1 : (matchIndex + step + items.length) % items.length);
    items[matchIndex].classList.add("found");
    items[matchIndex].focus();
    items[matchIndex].scrollIntoView({block:"nearest"});
  }
  $("prev-match").onclick = () => nextMatch(-1);
  $("next-match").onclick = () => nextMatch(1);
  $("search").onkeydown = event => {
    if (view === "flame" && event.key === "Enter") nextMatch(event.shiftKey ? -1 : 1);
  };
  for (const id of ["network-mode","nodes","node-min","edge-min"]) $(id).onchange = () => render();
  $("larger").onclick = () => { scale = Math.min(3,scale+.2); render(true); };
  $("smaller").onclick = () => { scale = Math.max(.4,scale-.2); render(true); };
  $("changed-only").onchange = () => render();
  document.onkeydown = event => {
    const leakSearch = (active === "results" ? content : $("dump-results")).querySelector(".leak-search");
    if (leakSearch && !leakSearch.closest("[hidden]") && !event.target.matches("input,select,textarea") &&
        (event.key === "/" || (event.key === "f" && (event.metaKey || event.ctrlKey)))) {
      event.preventDefault();
      leakSearch.focus();
      return;
    }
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
      if (frame.symbol && (!button.isConnected || button.closest("[hidden]"))) return;
      if (!pending) send({ op: "source", path: frame.file, line: frame.line, column: frame.column, hint: frame.hint, revision: frame.revision, symbol: frame.symbol });
    };
  }
  function annotations(items) {
    // Limit both the number of decorations and the serialized message size.
    let budget = 310000;
    const encoder = new TextEncoder(), out = [];
    for (const item of items) {
      if (out.length === 1000) break;
      item.detail = item.detail.slice(0, 2000);
      if ((budget -= encoder.encode(JSON.stringify(item)).length + 1) < 0) break;
      out.push(item);
    }
    send({ op: "annotate", items: out });
  }
  function markProfile() {
    $("marks-count").textContent = "";
    if (!$("mark-lines").checked || !current) return;
    const lines = Pprof.lines(current, $("metric").selectedIndex, $("labels").value);
    const rows = lines.filter(r => r.frame.file.endsWith(".go") && r.frame.line > 0).sort((a,b) => b.self-a.self || b.total-a.total);
    annotations(rows.slice(0, 1000).map(({frame,self,total}, i) => ({
      path: frame.file, line: frame.line,
      label: (i < 5 && self ? "● " : "") + amount(self) + " self · " + amount(total) + " total",
      detail: current.name + " · " + metric.name + "\n" + frame.name + "\n" + share(self, summary.root.total) + " self · " + share(total, summary.root.total) + " cumulative\nCheck the source revision before relying on line numbers.",
    })));
  }
  $("mark-lines").onchange = () => {
    if (!$("mark-lines").checked) send({ op: "clear" });
    markProfile();
  };
  function describe(node) {
    return `${node.name} · ${amount(node.total)} (${share(node.total, summary.root.total)}) · self ${amount(node.self)}`;
  }
  function flame() {
    $("reset").disabled = $("up").disabled = !focus.parent;
    const caption = focus.parent ? describe(focus) : "Select a frame to zoom in. Esc moves up one level.";
    $("frame").title = $("frame").textContent = caption;
    source($("source"), focus.frame);
    if (!focus.total) return;
    $("orient").setAttribute("aria-pressed", String(inverted));
    $("colors").setAttribute("aria-pressed", String(flat));
    $("prev-match").hidden = $("next-match").hidden = !$("search").value.trim();
    const graph = element("div", "", flat ? "graph flat" : "graph");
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
      button.style[inverted ? "bottom" : "top"] = `${level * 1.94}rem`;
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
      button.onclick = event => {
        if (node.frame && ($("click-source").checked !== event.shiftKey)) {
          const link = element("button","");
          source(link,node.frame);
          if (!link.hidden) { link.click(); return; }
        }
        focus = node;
        graphName = node.frame?.name;
        render();
        content.querySelector("button")?.focus();
      };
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
    $("network-mode").value = "focus";
    view = "graph";
    $("search").value = "";
    render();
  }
  function callGraph() {
    const mode = $("network-mode").value;
    for (const child of $("network-options").children) if (child.id !== "network-mode") child.hidden = mode === "focus";
    if (mode !== "focus") {
      const bound = (id, max, min = 0) => Math.min(max, Math.max(min, +$(id).value || 0));
      const graph = profileGraph(current,summary,$("metric").selectedIndex,$("labels").value,{
        paths:mode === "paths", limit: Math.floor(bound("nodes",200,1)), nodePercent:bound("node-min",100), edgePercent:bound("edge-min",100),
      });
      $("network-note").textContent = graph.nodes.length + " nodes · " + graph.edges.length + (graph.truncated ? "+ edges" : " edges") + " · Drag to pan · Shift-click for source";
      return drawProfileGraph({content,graph,describe,amount,matches,selectNode,source,scale});
    }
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
    columns.push(["cumulative", "Total %"]);
    if (tree) columns.push(["parent", "Parent %"]);
    if (view === "functions") columns.push(["sum", "Sum %"]);
    columns.push(["source", "Source"]);
    const grid = document.createElement("table");
    const header = grid.createTHead().insertRow();
    for (const [key, title] of columns) {
      const cell = element("th", "");
      header.append(cell);
      if (tree || ["source","share","cumulative","sum"].includes(key)) {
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
    let sum = 0;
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
      tr.insertCell().textContent = share(row.total, summary.root.total);
      if (tree) tr.insertCell().textContent = share(row.total, row.parent.total);
      if (view === "functions") tr.insertCell().textContent = share(sum += row.self, summary.root.total);
      const button = element("button", "", "link");
      source(button, row.frame);
      tr.ondblclick = e => { if (!e.target.closest("button") && !button.hidden) button.click(); };
      tr.onkeydown = e => {
        if (["ArrowUp", "ArrowDown"].includes(e.key)) {
          e.preventDefault();
          (e.key === "ArrowUp" ? tr.previousElementSibling : tr.nextElementSibling)?.querySelector("button:not([hidden])")?.focus();
        }
        const branch = tr.querySelector(".branch");
        if (branch && ((e.key === "ArrowRight" && !expanded.has(row)) || (e.key === "ArrowLeft" && expanded.has(row)))) branch.click();
      };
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
    const supported = LeakDetective.supports(metric);
    $("views").querySelector("[data-view=leaks]").hidden = !supported;
    if (view === "leaks" && !supported) view = before ? "functions" : "flame";
    $("find").hidden = view === "leaks";
    $("search").placeholder = view === "lines" ? "Find function or file" : "Find function";
    if (!keepScroll) {
      rowLimit = 300;
      content.scrollTop = 0;
    }
    for (const button of $("views").children) button.setAttribute("aria-pressed", String(button.dataset.view === view));
    $("details").hidden = view !== "flame";
    $("network-options").hidden = view !== "graph";
    $("changed").hidden = !before || view !== "functions";
    $("during").hidden = !before || view !== "leaks";
    $("during").textContent = during ? "Unpin during work" : "Pin during work";
    const middle = !$("during").hidden && during && metricIndex(during) !== -1 ? during : null;
    if (baseline) {
      const comparison = $("comparison");
      comparison.textContent = comparison.title = comparison.dataset.baseline + (middle ? ` · During work: ${middle.name}` : "");
    }
    content.replaceChildren();
    if (view === "leaks") {
      try {
        const label = $("labels").value;
        const after = LeakDetective.profile(current, $("metric").selectedIndex, label);
        const base = before && LeakDetective.profile(baseline, metricIndex(baseline), label);
        const pinned = middle?.file === current.file;
        const work = middle && !pinned && LeakDetective.profile(middle, metricIndex(middle), label);
        const result = LeakDetective.compare(after, base, work || null);
        result.pinned = pinned;
        leaks.show(content, result, current.file.stackView ||= {});
      } catch (error) {
        content.append(element("p", error.message));
      }
    } else if (!summary.root.total && !(view === "functions" && before?.root.total)) {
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
  launcher.discover();
})();
