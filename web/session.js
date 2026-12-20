"use strict";
// One poll per project. A background sample must never steal the selected tab.
globalThis.liveSession = function ({ send, screen, request, notice, busy, label, openTab }) {
  const $ = id => document.getElementById(id);
  const runs = new Map(), log = $("console");
  let selected, timer, blocked = false;
  const options = {
    heapgc: "Heap after GC", heap: "Heap without GC", allocs: "Allocations", goroutine: "Goroutines",
    goroutinedump: "Goroutine dump (wait states)",
    block: "Block", mutex: "Mutex", threadcreate: "Thread creation", goroutineleak: "Goroutine leaks (runs GC)",
  };
  const more = $("snapshot"), menu = $("snapshot-type");
  function closeMenu() {
    menu.hidden = true;
    more.setAttribute("aria-expanded", "false");
  }
  for (const [kind, name] of Object.entries(options)) {
    const item = document.createElement("button");
    item.dataset.capture = kind;
    item.textContent = name;
    if (kind === "goroutinedump") item.title = "Capturing all stacks pauses the app and can include arguments. Dumps stay out of profile history.";
    menu.append(item);
  }
  more.onclick = () => {
    if (!menu.hidden) return closeMenu();
    menu.hidden = false;
    more.setAttribute("aria-expanded", "true");
    menu.querySelector("button:enabled").focus();
  };
  function dismissOutside(e) {
    if (!menu.hidden && !$("snapshot-picker").contains(e.target)) closeMenu();
  }
  document.addEventListener("pointerdown", dismissOutside);
  document.addEventListener("focusin", dismissOutside);
  $("snapshot-picker").onkeydown = e => {
    if (menu.hidden) return;
    if (e.key === "Escape") { closeMenu(); more.focus(); }
    if (["ArrowDown", "ArrowUp"].includes(e.key)) {
      e.preventDefault();
      const items = [...menu.querySelectorAll("button:enabled")];
      items[(items.indexOf(e.target) + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length].focus();
    }
  };
  const live = () => [...runs.values()].filter(r => !r.ended);
  const known = () => Object.fromEntries(live().map(run => [run.id, run.position || 0]));
  function schedule() {
    clearTimeout(timer);
    if (live().length) timer = setTimeout(() => send({ op: "poll" }), 500);
  }
  const charts = $("charts"), span = 300000;
  const clock = new Intl.DateTimeFormat([], {hourCycle:"h23", hour:"2-digit", minute:"2-digit", second:"2-digit"});
  const percent = n => Number(n.toFixed(1)) + "%";
  const memory = n => Number((n / 1e6).toFixed(1));
  const plots = ["cpu", "heap"].map(id => {
    const root = $(id);
    return { id, label:root.querySelector("strong"), area:root.querySelector("path"), line:root.querySelector("polyline"),
      plot:root.querySelector(".plot"), dot:root.querySelector(".probe"), value:root.querySelector(".reading"), time:root.querySelector("time") };
  });
  const x = (sample, last) => 100 - 100 * (last.time - sample.time) / span;
  const y = (sample, plot) => 100 - 100 * sample[plot.id] / plot.peak;
  let hover, keyboardTime;
  function inspect(history) {
    const last = history.at(-1);
    const target = keyboardTime ?? (last && hover != null ? last.time - (1 - hover) * span : null);
    let sample;
    if (target != null && last && target >= history[0].time - 250) {
      sample = history.reduce((a, b) => Math.abs(b.time - target) < Math.abs(a.time - target) ? b : a);
    }
    for (const plot of plots) {
      plot.dot.hidden = plot.value.hidden = plot.time.hidden = !sample;
      if (!sample) continue;
      const left = x(sample, last), top = y(sample, plot);
      plot.plot.style.setProperty("--x", left + "%");
      plot.plot.style.setProperty("--y", top + "%");
      plot.value.classList.toggle("below", top < 45);
      plot.value.textContent = plot.id === "cpu" ? percent(sample.cpu) : memory(sample.heap) + " MB";
      plot.time.textContent = clock.format(sample.time);
    }
  }
  function draw({history}) {
    const last = history.at(-1);
    for (const plot of plots) {
      const cpu = plot.id === "cpu";
      plot.peak = Math.max(cpu ? 100 : 1, ...history.map(s => s[plot.id]));
      plot.label.textContent = !last ? "—" : cpu ? percent(last.cpu) : memory(last.heap) + " / " + memory(plot.peak) + " MB";
      const points = history.map(s => [x(s, last) * 3, y(s, plot)]);
      plot.line.setAttribute("points", points.join(" "));
      plot.area.setAttribute("d", points.length ? "M" + points[0][0] + ",100 L" + points.join(" ") + " L300,100 Z" : "");
    }
    inspect(history);
  }
  charts.onpointermove = event => {
    const run = runs.get(selected);
    if (!run) return;
    const rect = plots[0].plot.getBoundingClientRect();
    const ratio = (event.clientX - rect.left) / rect.width;
    keyboardTime = null;
    hover = ratio >= 0 && ratio <= 1 ? ratio : null;
    inspect(run.history);
  };
  function resetProbe() { hover = keyboardTime = null; inspect([]); }
  charts.onpointerleave = charts.onblur = resetProbe;
  charts.onkeydown = event => {
    if (event.key === "Escape") return resetProbe();
    const history = runs.get(selected)?.history;
    if (!history?.length || !["ArrowLeft","ArrowRight","Home","End"].includes(event.key)) return;
    event.preventDefault();
    let i = history.findIndex(s => s.time === keyboardTime);
    if (i < 0) i = history.length - 1;
    const next = {Home:0, End:history.length - 1, ArrowLeft:i - 1, ArrowRight:i + 1}[event.key];
    keyboardTime = history[Math.max(0, Math.min(next, history.length - 1))].time;
    inspect(history);
  };
  function controls(disabled) {
    blocked = disabled;
    const run = runs.get(selected);
    const ready = !!run?.stats && !run.ended && !run.waiting && !run.stalled && !blocked;
    for (const button of document.querySelectorAll("#snapshot, #record, [data-capture]")) button.disabled = !ready;
    const leaks = menu.querySelector('[data-capture="goroutineleak"]');
    leaks.disabled = !ready || run?.stats?.leaks === false;
    leaks.title = run?.stats?.leaks === false ? "Requires Go 1.27+ or Go 1.26 with GOEXPERIMENT=goroutineleakprofile."
      : "Ask Go to detect leaks. This runs garbage collection and can affect latency.";
    if (!ready) closeMenu();
  }
  function list() {
    const running = live();
    $("running").hidden = !running.length;
    $("no-process").hidden = !!running.length;
    $("other-runs").replaceChildren();
    $("run-picker").hidden = runs.size < 2;
    $("run-picker").replaceChildren(...[...runs.values()].map(r => new Option(r.title + (r.ended ? " · Ended" : r.stats ? " · " + r.stats.pid : ""), r.id)));
    $("run-picker").value = selected;
    running.forEach((run, i) => {
      const button = i ? document.createElement("button") : $("running");
      if (i) $("other-runs").append(button);
      (i ? button : button.querySelector(".clip")).textContent = run.title + (run.stats ? " · PID " + run.stats.pid : " · Starting…") + (run.stalled ? " · No runtime updates" : run.stats?.recording ? " · REC" : "");
      button.onclick = () => show(run.id);
    });
  }
  function profiles(run) {
    $("session-files").replaceChildren(...run.files.map(file => {
      const row = document.createElement("div"), open = document.createElement("button"), hide = document.createElement("button");
      open.title = open.textContent = file.name;
      open.className = "clip";
      open.onclick = () => openTab(file);
      hide.textContent = "×";
      hide.title = hide.ariaLabel = "Hide from this session";
      hide.onclick = () => { run.files.splice(run.files.indexOf(file), 1); profiles(run); };
      row.append(open, hide);
      return row;
    }));
  }
  function render(run, switching = false) {
    const { stats, target, variables, ended } = run;
    const recording = !ended && !run.stalled && stats?.recording;
    $("live-tab").querySelector("span").textContent = $("live-tab").title = run.title;
    $("process").textContent = ended || (run.stalled ? "No runtime updates" : stats ? target + " · PID " + stats.pid : target);
    $("process").title = $("process").textContent;
    $("live-tab").ariaLabel = run.title + (ended ? " · " + ended : run.stalled ? " · No runtime updates" : recording ? " · Recording CPU" : " · Running");
    $("live-tab").querySelector("use").setAttribute("href", ended ? "#i-profile" : "#i-live");
    $("stop").hidden = !!ended;
    $("rerun-app").hidden = !ended || !run.launch;
    $("stop").disabled = !!run.stopping;
    $("close-session").title = ended ? "Close session tab" : "Close tab and keep the application running";
    const elapsed = recording ? Math.max(0, Math.floor((Date.now() - run.started) / 1000)) : 0;
    const time = Math.floor(elapsed / 60) + ":" + String(elapsed % 60).padStart(2, "0");
    $("record").querySelector("span").textContent = recording ? "Stop CPU · " + time : "Start CPU Recording";
    $("record").querySelector("use").setAttribute("href", recording ? "#i-stop" : "#i-record");
    $("record").ariaLabel = recording ? "Stop CPU Recording" : "Start CPU Recording";
    $("record").classList.toggle("recording", !!recording);
    $("stop").title = $("stop").ariaLabel = recording ? "Stop application and discard unfinished CPU recording" : "Stop application";
    const env = variables ? " · " + variables + " environment variable" + (variables === 1 ? "" : "s") + " added" : "";
    $("live-status").textContent = ended || (run.stalled ? "No runtime updates. Check output or restart." : stats ? "Running" + env : "Building and starting…");
    const rates = stats?.rates;
    $("rates").textContent = rates ? stats.version + " · Memory " + rates.Memory + " B · Block " + rates.Block + " ns · Mutex 1/" + rates.Mutex : "";
    const atEnd = switching || log.scrollTop + log.clientHeight >= log.scrollHeight - 8;
    if (log.textContent !== run.output) log.textContent = run.output;
    if (atEnd) log.scrollTop = log.scrollHeight;
    if (switching) profiles(run);
    draw(run);
    controls(blocked);
  }
  function show(id) {
    resetProbe();
    closeMenu();
    selected = id;
    $("live-item").hidden = false;
    list();
    screen("live");
    render(runs.get(id), true);
  }
  function update(data, launching) {
    const id = data.id || "local";
    const fresh = !runs.has(id);
    if (fresh) {
      const title = data.label || label(data.target);
      const finished = [...runs.values()].filter(r => r.ended && r.id !== selected);
      while (finished.length >= 8) runs.delete(finished.shift().id);
      runs.set(id, { id, title, launch:launching, key: data.key || $("configuration").value, output: "", history: [], files: [] });
    }
    const run = runs.get(id);
    const { stats, output, ...fields } = data;
    if (stats?.recording && (!run.stats?.recording || stats.recordingMs != null)) {
      run.started = Date.now() - (stats.recordingMs || 0);
    }
    const text = (data.restored ? "" : run.output) + (output || "");
    // A replay after a missed poll must respect Clear Output in this view.
    const length = run.clearedAt == null ? 65536 : Math.min(65536, data.position - run.clearedAt);
    Object.assign(run, fields, { stats, output: length > 0 ? text.slice(-length) : "" });
    if (stats) {
      stats.time ||= Date.now();
      if (run.history.at(-1)?.time !== stats.time) run.history.push(stats);
      while (run.history.length > 605 || run.history[0].time < stats.time - span) run.history.shift();
    }
    const listed = `${stats?.pid}/${stats?.recording}/${run.stalled}`;
    if (fresh && (launching || !selected)) {
      if (launching) { busy(false); notice(); }
      show(id);
    } else {
      if (run.listed !== listed) list();
      if (selected === id) render(run);
    }
    run.listed = listed;
    if (data.exit != null) {
      end("Exited with code " + data.exit, id);
      if (selected === id && (!stats || data.exit)) $("output-pane").open = true;
      if (!stats) notice(data.exit ? "The application didn’t start profiling. Check the console for errors."
        : "The application exited before the first sample. Try a longer workload.", true);
    }
    schedule();
  }
  function end(status, id) {
    if (id == null) {
      // An empty project poll invalidates all live entries, including background runs.
      for (const run of live()) end(status, run.id);
      return;
    }
    const run = runs.get(id);
    if (!run) return;
    run.ended = status;
    // The last poll can include both an exit and a completed snapshot.
    if (selected === id) { render(run); if (!blocked && !$("session").hidden) notice(); }
    list();
    schedule();
  }
  function capture(kind) {
    const run = runs.get(selected);
    if (!run || run.waiting || run.ended || blocked) return;
    if (request({ op: "snapshot", kind, session: selected })) run.waiting = true;
  }
  $("rerun-app").onclick = () => {
    const run = runs.get(selected);
    if (run?.ended && run.launch) request(run.launch);
  };
  $("run-picker").onchange = e => show(e.target.value);
  $("record").onclick = () => capture(runs.get(selected)?.stats?.recording ? "finish" : "record");
  for (const button of document.querySelectorAll("[data-capture]")) button.onclick = () => capture(button.dataset.capture);
  $("output-pane").ontoggle = () => { if ($("output-pane").open) log.scrollTop = log.scrollHeight; };
  $("clear-log").onclick = () => {
    const run = runs.get(selected);
    run.clearedAt = run.position;
    run.output = log.textContent = "";
  };
  $("stop").onclick = () => {
    runs.get(selected).stopping = $("stop").disabled = true;
    send({ op: "stop", session: selected });
  };
  $("live-tab").onclick = () => show(selected);
  $("close-session").onclick = () => {
    $("live-item").hidden = true;
    if (runs.get(selected)?.ended) { runs.delete(selected); selected = null; list(); }
    if (!$("session").hidden) { screen("setup"); $("tools-tab").focus(); }
  };
  function profileName(name, id = selected) {
    const app = (runs.get(id)?.title || "app").split("/").at(-1).replace(/^go build /, "").replace(/[^\p{L}\p{N}_.-]+/gu, "_").slice(-64);
    return (app && app !== "." ? app : "app") + "-" + name.split("-")[1] + "-" + new Date().toISOString().replace(/[:.]/g, "-") + ".pprof";
  }
  function add(file, id = selected) {
    const run = runs.get(id);
    if (!run) return;
    if (run.files.includes(file)) return;
    run.files.unshift(file);
    while (run.files.length > 20 || run.files.reduce((n,f) => n + (f.data?.length || 0),0) > 32*1024**2) run.files.pop();
    if (id === selected) profiles(run);
  }
  return { update, end, controls, options, profileName, add, known, running: key => live().some(run => !key || run.key === key) };
};
