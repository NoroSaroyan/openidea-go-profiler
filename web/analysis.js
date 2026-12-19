"use strict";
globalThis.analysisTools = function ({ request, notice, choice }) {
  const $ = id => document.getElementById(id);
  const scope = tool => $(tool + "-scope").querySelector("input[type=radio]:checked").value;
  let saved = { enabled: false, threshold: 0 };
  function inspection(value = saved) {
    saved = value;
    $("inspection").checked = value.enabled;
    $("threshold").value = value.threshold;
  }
  function controls(disabled) {
    for (const id of ["run-escape", "run-layout", "inspection", "save-inspection", "again"]) $(id).disabled = disabled;
    $("apply").disabled = disabled || !$("apply").dataset.count;
  }
  function selectFile(file, target) {
    if (file && !file.endsWith("_test.go")) $("escape-file").value = $("layout-file").value = file;
    if (target) $("escape-package").value = $("layout-package").value = target;
    update();
  }
  function populate({ files = [], file, selected, configurations = [], inspection: settings }) {
    const packages = new Set([".", ...configurations.map(c => c.package)]);
    for (const name of files) if (name.includes("/")) packages.add("./" + name.slice(0, name.lastIndexOf("/")));
    $("go-files").replaceChildren(...files.sort().map(f => new Option(f, f)));
    $("go-packages").replaceChildren(...[...packages].sort().map(p => new Option(p, p)));
    selectFile(file, selected);
    if (settings) inspection(settings);
  }
  function update() {
    $("layout-package").hidden = scope("layout") !== "custom";
    const config = choice();
    const file = $("escape-file").value.trim().replace(/^\.\//, "");
    const target = scope("escape") === "file" ? (file.includes("/") ? "./" + file.slice(0, file.lastIndexOf("/")) : ".")
      : $("escape-package").value.trim();
    $("config-vars").hidden = !config?.config || target !== config.package;
    $("config-vars").title = config?.label || "";
  }
  for (const tool of ["escape", "layout"]) {
    $(tool + "-scope").onchange = update;
    for (const field of $(tool + "-scope").querySelectorAll(".scope-row > input, .scope-row > select")) {
      field.onfocus = field.oninput = () => {
        field.parentElement.querySelector("input[type=radio]").checked = true;
        update();
      };
    }
  }
  function configure() {
    if (!$("threshold").reportValidity()) return inspection();
    request({ op: "inspect", enabled: $("inspection").checked, threshold: +$("threshold").value }, "Saving inspection settings…");
  }
  $("inspection").onchange = $("save-inspection").onclick = configure;
  $("run-escape").onclick = () => {
    const categories = [...$("categories").querySelectorAll(":checked")].map(el => el.value);
    if (!categories.length) return notice("Choose at least one compiler message type.", true);
    const target = scope("escape") === "file" ? { file: $("escape-file").value.trim() } : { package: $("escape-package").value.trim() };
    update();
    const config = !$("config-vars").hidden && $("config-vars").querySelector("input").checked ? choice().config : undefined;
    request({ op: "analyze", kind: "escape", scope: scope("escape"), ...target, config,
      env: $("escape-env").value, dotenv: $("escape-dotenv").checked }, "Running escape analysis…", categories);
  };
  $("run-layout").onclick = () => {
    const target = scope("layout");
    const options = target === "custom" ? { scope: $("custom-scope").value, package: $("layout-package").value.trim() }
      : target === "file" ? { scope: target, file: $("layout-file").value.trim() } : { scope: target };
    if ($("layout-arch").value) options.arch = $("layout-arch").value;
    if ($("layout-exclude").value.trim()) options.exclude = $("layout-exclude").value.trim();
    request({ op: "analyze", kind: "layout", ...options, injected: $("injected").checked }, "Inspecting Go struct layouts…");
  };
  return { controls, populate, inspection, selectFile, update };
};
