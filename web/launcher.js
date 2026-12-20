"use strict";
globalThis.profilerLauncher = function ({ send, request, notice, profiles, running }) {
  const $ = id => document.getElementById(id);
  const picker = $("configuration");
  const sources = { app: "Enter a main package…", benchmark: "Benchmarks", test: "Tests", service: "Running service" };
  const configurations = new Map();
  let tool = "pprof", entry, selected, selectedFile, discoveryTimer, blocked = false;
  const analysis = analysisTools({ request, notice, choice: () => configurations.get(picker.value) });
  const mode = () => configurations.get(picker.value)?.test ? "test" : configurations.has(picker.value) ? "app" : picker.value;

  function controls(disabled) {
    blocked = disabled;
    const choice = configurations.get(picker.value);
    const duplicate = mode() === "app" && !choice?.parallel && running(choice?.config || choice?.package || $("package").value.trim());
    $("start").disabled = disabled || (tool === "pprof" && (picker.disabled || duplicate));
    $("start").title = duplicate ? "This configuration is already running" : "";
    analysis.controls(disabled);
  }
  function configure() {
    const source = mode(), choice = configurations.get(picker.value);
    const app = source === "app", service = source === "service";
    for (const button of $("mode").children) button.setAttribute("aria-pressed", String(button.dataset.tool === tool));
    $("launch-pane").hidden = $("history").hidden = tool !== "pprof";
    $("leaks-setup").hidden = tool !== "leaks";
    $("escape-setup").hidden = tool !== "escape";
    $("layout-setup").hidden = tool !== "layout";
    analysis.update();
    $("options").hidden = !app;
    $("test-options").open = false;
    $("setup").querySelector(".fields").hidden = app && !!choice;
    picker.title = choice ? `${choice.label} · ${choice.package}` : sources[source] || "";
    $("chooser").querySelector("span").textContent = picker.selectedOptions[0].textContent;
    $("program-args").querySelector("span").textContent = choice?.config ? "Additional program arguments" : "Program arguments";
    $("environment").textContent = choice?.config
      ? `${choice.package} · ${choice.files} environment file${choice.files === 1 ? "" : "s"} · ${choice.variables} variable${choice.variables === 1 ? "" : "s"} from the saved configuration.`
      : "The profiler checks the module folder first, then the project root.";
    const options = service ? { cpu: "CPU", ...profiles } : { cpu: "CPU", heap: "Memory", block: "Block", mutex: "Mutex" };
    const kind = $("kind").value;
    $("kind").replaceChildren(...Object.entries(options).map(([id, name]) => new Option(name, id)));
    $("kind").value = Object.hasOwn(options, kind) ? kind : "cpu";
    for (const [id, hidden] of Object.entries({
      package: service || (app && !!choice), args: !app, kind: app, filter: service || app,
      port: !service, seconds: !service || $("kind").value !== "cpu",
    })) {
      $(id).disabled = $(id).parentElement.hidden = hidden;
    }
    $("test-options").hidden = app || service;
    for (const box of $("test-options").querySelectorAll("input")) box.disabled = box.value === $("kind").value;
    $("package").readOnly = $("filter").readOnly = !!choice?.test;
    if (choice?.test) {
      $("package").value = choice.package;
      $("filter").value = choice.filter || "";
    }
    $("filter").placeholder = source === "benchmark" ? "All benchmarks" : "All tests";
    $("start").querySelector("span").textContent = app ? "Run with Profiler" : "Start profiling";
    $("hint").textContent = app ? configurations.size ? "" : "No main package found. Enter a package or refresh configurations in Settings."
      : service && $("kind").value === "goroutinedump" ? "Capturing all stacks pauses the service and can include arguments. Dumps stay out of profile history."
      : service && $("kind").value === "goroutineleak" ? "Requires Go 1.27+ or the Go 1.26 leak experiment. This runs garbage collection and can affect latency."
      : service ? "Connect to /debug/pprof/ on the project machine. Keep this endpoint private."
      : "Use . for the project root and a Go regular expression to filter by name.";
    $("hint").hidden = !$("hint").textContent;
    controls(blocked);
  }

  function discover() {
    picker.disabled = $("refresh").disabled = true;
    controls(blocked);
    discoveryTimer = setTimeout(() => populate({ error: "Couldn’t find packages. Check project permissions and refresh in Settings." }), 10000);
    send({ op: "discover" });
  }
  function populate(message) {
    const { configurations: choices = [], selected: context, error, denied, warning } = message;
    clearTimeout(discoveryTimer);
    const previous = !configurations.size && picker.value === "app" ? "" : picker.value;
    configurations.clear();
    picker.replaceChildren();
    const group = label => {
      const el = document.createElement("optgroup");
      el.label = label;
      picker.append(el);
      return el;
    };
    for (const saved of [true, false]) {
      const list = choices.filter(c => !!c.config === saved);
      if (!list.length) continue;
      const section = group(saved ? "Saved configurations" : "Main packages");
      for (const choice of list) {
        const key = choice.config || choice.package;
        configurations.set(key, choice);
        section.append(new Option(choice.label || choice.package, key));
      }
    }
    if (message.tests?.length) {
      const tests = group("Saved Go tests");
      for (const choice of message.tests) {
        configurations.set(choice.config, { ...choice, test:true });
        tests.append(new Option(choice.label,choice.config));
      }
    }
    const other = group("Other targets");
    for (const [id, name] of Object.entries(sources)) other.append(new Option(name, id));
    const consoleRun = entry?.mode === "console";
    const saved = consoleRun && entry.id ? [...choices, ...(message.tests || [])].filter(c => c.config && c.runId === entry.id) : [];
    const exactRun = saved.length === 1 ? saved[0] : null;
    const target = consoleRun ? exactRun?.package : selected || context;
    if (target) $("package").value = target;
    const match = choices.find(c => c.package === target);
    if (consoleRun) {
      // The Run console supplies an ID. Neither the active editor nor a
      // second configuration for the same package identifies that run.
      picker.value = exactRun?.config || "app";
      $("args").value = "";
      $("package").value = exactRun?.package || "";
    } else if (entry?.mode === "test" || entry?.mode === "benchmark") {
      picker.value = entry.mode;
      $("filter").value = entry.filter;
    } else if (selected && match) {
      const exact = choices.find(c => c.package === target && c.config === previous);
      const plain = choices.find(c => c.package === target && !c.config);
      picker.value = exact?.config || (entry ? plain?.package || "app" : match.config || match.package);
    } else if (selected) picker.value = "app";
    else if (configurations.has(previous) || Object.hasOwn(sources, previous)) picker.value = previous;
    else if (match) picker.value = match.config || match.package;
    analysis.populate({ ...message, selected: target, file: selectedFile || message.file });
    entry = selected = selectedFile = null;
    picker.disabled = $("refresh").disabled = false;
    configure();
    if (error || warning) notice(error || warning, true, denied);
    else if (consoleRun && !exactRun) notice("No unique saved Go configuration matches this console. Choose a package or configuration.", true);
    else if (consoleRun) notice();
  }
  function selectPackage(packageName, file, action) {
    entry = action?.mode ? action : null;
    if (entry) tool = "pprof";
    selectedFile = file;
    selected = packageName;
    if (!picker.disabled) discover();
  }

  // Sandboxed web views cannot submit forms, even to a local submit handler.
  $("settings").onkeydown = event => {
    if (tool === "leaks") return;
    if (event.key === "Enter" && event.target.tagName === "INPUT" && !event.isComposing) {
      event.preventDefault();
      if (event.target.id === "threshold") $("save-inspection").click();
      else $(tool === "pprof" ? "start" : "run-" + tool).click();
    }
  };
  $("start").onclick = () => {
    if (blocked || !$("setup").reportValidity()) return;
    const source = mode(), kind = $("kind").value, target = $("package").value.trim();
    if (source === "app") {
      const choice = configurations.get(picker.value);
      const args = $("args").value.match(/(?:[^\s"']+|"[^"]*"|'[^']*')+|["']/g) || [];
      if (args.some(arg => arg === "'" || arg === '"')) return notice("Close the quote in the program arguments.", true);
      request({ op: "launch", package: choice?.package || target, config: choice?.config, skipDotenv: !$("dotenv").checked,
        args: args.map(arg => arg.replace(/"([^"]*)"|'([^']*)'/g, "$1$2")) });
    } else {
      const data = source === "service"
        ? { op: "service", kind, port: +$("port").value, seconds: kind === "cpu" ? +$("seconds").value : 10 }
        : { op: "test", kind, package: target, filter: $("filter").value, benchmark: source === "benchmark" };
      if (source !== "service") {
        const also = [...$("test-options").querySelectorAll("input:checked:not(:disabled)")].map(box => box.value);
        if (also.length) data.also = also;
        const choice = configurations.get(picker.value);
        if (choice?.test) data.config = choice.config;
      }
      request(data);
    }
  };
  $("refresh").onclick = () => { notice(); discover(); };
  $("package").oninput = () => controls(blocked);
  picker.onchange = $("kind").onchange = configure;
  for (const button of $("mode").children) button.onclick = () => { tool = button.dataset.tool; configure(); };
  return { discover, populate, selectPackage, controls, inspection: analysis.inspection, label: target => {
    const choice = configurations.get(picker.value);
    return choice?.package === target ? choice.label : `go build ${target}`;
  } };
};
