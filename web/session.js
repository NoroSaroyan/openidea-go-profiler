"use strict";
// The IDE owns the child. Keep polling while it runs, even when inspecting a
// snapshot, so output and the recent charts are current when the user returns.
globalThis.liveSession = function ({ send, screen, request, notice, busy, showProfile }) {
  const $ = id => document.getElementById(id);
  const log = $("console");
  const charts = ["cpu", "heap", "goroutines"];
  const history = [];
  let running = false, recording = false, timer, started, ready = false;
  const options = {
    heapgc: "Heap after GC", heap: "Heap without GC", allocs: "Allocations", goroutine: "Goroutines",
    block: "Block", mutex: "Mutex", threadcreate: "Thread creation", goroutineleak: "Goroutine leaks (experimental)",
  };
  for (const [kind, label] of Object.entries(options)) $("snapshot-type").add(new Option(label, kind));

  function draw(stats) {
    history.push(stats);
    if (history.length > 60) history.shift();
    for (const id of charts) {
      const points = history.map(s => s[id]);
      const peak = Math.max(id === "cpu" ? 100 : 1, ...points);
      const line = points.map((n, i) => `${300 - 5 * (points.length - i - 1)},${56 - 52 * n / peak}`).join(" ");
      $(id).querySelector("polyline").setAttribute("points", line);
      $(id).querySelector("path").setAttribute("d", `M${300 - 5 * (points.length - 1)},58 L${line} L300,58 Z`);
      $(id).querySelector("strong").textContent = id === "cpu" ? `${stats.cpu.toFixed(1)}%`
        : id === "heap" ? Pprof.format(stats.heap, "bytes") : stats.goroutines;
    }
  }
  function update({ target, output, exit, waiting, stats }) {
    clearTimeout(timer);
    if (!running) {
      running = true;
      history.length = 0;
      log.textContent = "";
      for (const id of charts) {
        $(id).querySelector("strong").textContent = "—";
        $(id).querySelector("polyline").removeAttribute("points");
        $(id).querySelector("path").removeAttribute("d");
      }
      $("session").hidden = false;
      $("close-session").hidden = true;
      $("stop").hidden = false;
      $("stop").disabled = false;
      $("dot").classList.remove("off");
      busy(false);
      notice();
      screen("live");
    }
    if (output) {
      const atEnd = log.scrollTop + log.clientHeight >= log.scrollHeight - 8;
      log.textContent = (log.textContent + output).slice(-65536);
      if (atEnd || $("monitor").hidden) log.scrollTop = log.scrollHeight;
    }
    $("process").textContent = stats ? `${target} · PID ${stats.pid}` : target;
    if (exit !== null) {
      end(`Exited with code ${exit}`);
      return;
    }
    ready = !!stats && !waiting;
    if (stats) {
      if (stats.recording && !recording) started = Date.now();
      recording = stats.recording;
      draw(stats);
    }
    $("record").querySelector("span").textContent = recording
      ? `Finish CPU · ${Math.floor((Date.now() - started) / 1000)}s` : "Record CPU";
    $("record").classList.toggle("recording", recording);
    $("stop").querySelector("span").textContent = recording ? "Discard CPU & stop" : "Stop";
    $("live-status").textContent = waiting ? "Capturing…" : stats ? "Running" : "Building and starting…";
    controls(false);
    timer = setTimeout(() => send({ op: "poll" }), 500);
  }
  function controls(disabled) {
    $("record").disabled = $("snapshot").disabled = disabled || !ready;
    $("start").disabled = $("capture").disabled = $("optimize").disabled = disabled || running;
  }
  function end(status) {
    if (!running) return;
    running = ready = recording = false;
    clearTimeout(timer);
    busy(false);
    $("dot").classList.add("off");
    $("live-status").textContent = status;
    $("stop").hidden = true;
    $("close-session").hidden = false;
    $("record").querySelector("span").textContent = "Record CPU";
    $("record").classList.remove("recording");
    if (!$("monitor").hidden) notice();
  }
  function capture(kind) {
    if (!ready) return;
    clearTimeout(timer);
    ready = false;
    request({ op: "snapshot", kind }, kind === "record" ? "Starting CPU recording…" : "Capturing profile…");
  }
  $("record").onclick = () => capture(recording ? "finish" : "record");
  $("snapshot").onclick = () => capture($("snapshot-type").value);
  $("clear-log").onclick = () => { log.textContent = ""; };
  $("stop").onclick = () => {
    clearTimeout(timer);
    $("stop").disabled = true;
    send({ op: "stop" });
  };
  $("monitor-toggle").onclick = () => {
    if ($("monitor").hidden) {
      screen("live");
      log.scrollTop = log.scrollHeight;
    } else showProfile();
  };
  $("close-session").onclick = () => {
    $("session").hidden = true;
    log.textContent = "";
    if (!$("monitor").hidden) showProfile();
  };
  return { update, end, controls, options, running: () => running };
};
