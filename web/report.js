"use strict";
globalThis.showReport = function ({ analysis, result, target }, source) {
  const $ = id => document.getElementById(id);
  const layout = analysis === "layout";
  const filter = $("report-filter"), search = $("report-search");
  search.value = "";
  const options = layout ? { all: "All structs", smaller: "Can shrink" }
    : { heap: "Heap escapes", inline: "Inlining", all: "All decisions" };
  filter.replaceChildren(...Object.entries(options).map(([id, name]) => new Option(name, id)));
  $("report-title").textContent = layout ? `Struct layout · ${target} · ${result.arch}` : `Escape analysis · ${target}`;
  $("report-note").textContent = layout
    ? "Preview only. Reordering can change serialization, positional literals, alignment and unsafe code."
    : "Compiler decisions for the saved package. An escape may depend on inlining and the calling context.";
  const rows = [];
  if (layout) {
    for (const r of result.rows) {
      rows.push({ name: r.Name, file: r.File, line: r.Line, saving: r.Size - r.Proposed,
        values: [r.Name, `${r.Size} B`, `${r.Padding} B`, `${r.Proposed} B`, `${r.Size - r.Proposed} B`,
          (r.Fields || []).join(", "), r.Order?.join(", ") || "—"] });
    }
    rows.sort((a, b) => b.saving - a.saving);
  } else {
    for (const line of result.split("\n")) {
      const m = /^(.*\.go):(\d+):\d+: (.*)$/.exec(line);
      if (!m) continue;
      const file = m[1].replace(/^\.[\\/]/, ""), text = m[3];
      const type = /escapes to heap|moved to heap|leaking param/.test(text) ? "heap"
        : /inlin/.test(text) ? "inline" : "other";
      rows.push({ file, line: Number(m[2]), type, values: [text] });
    }
  }
  function draw(limit = 300) {
    const table = document.createElement("table");
    const head = table.createTHead().insertRow();
    const columns = layout ? ["Struct", "Size", "Padding", "Preview", "Saved", "Fields", "Suggested order"] : ["Compiler message"];
    for (const name of [...columns, "Source"]) {
      const th = document.createElement("th");
      th.textContent = name;
      head.append(th);
    }
    const body = table.createTBody(), query = search.value.toLowerCase();
    const matches = rows.filter(r => (filter.value === "all" || (layout ? r.saving > 0 : r.type === filter.value))
      && `${r.file} ${r.values.join(" ")}`.toLowerCase().includes(query));
    $("report-count").textContent = `${matches.length} of ${rows.length}`;
    for (const r of matches.slice(0, limit)) {
      const row = body.insertRow();
      for (const value of r.values) {
        const cell = row.insertCell();
        cell.textContent = cell.title = value;
      }
      if (r.saving > 0) row.cells[4].className = "decrease";
      const button = document.createElement("button");
      button.className = "link";
      source(button, r);
      row.insertCell().append(button);
    }
    $("report").replaceChildren(table);
    if (matches.length > limit) {
      const more = document.createElement("button");
      more.textContent = "Show more";
      more.onclick = () => draw(limit + 300);
      $("report").append(more);
    }
    if (!matches.length) {
      const hint = document.createElement("p");
      hint.textContent = !rows.length && layout ? "No package-level, non-generic structs found."
        : "No matching findings. Try another filter.";
      $("report").append(hint);
    }
  }
  filter.onchange = search.oninput = () => draw();
  draw();
};
