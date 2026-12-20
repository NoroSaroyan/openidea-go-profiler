"use strict";
// Both inputs use leaf-first stacks. Counts describe a population, not the
// lifetime of an individual goroutine. Never join goroutine IDs across dumps.
globalThis.LeakDetective = (() => {
  const supports = metric => metric?.unit === "count" && ["goroutine", "goroutineleak"].includes(metric.name);
  const limit = () => { throw new Error("Too many stacks or frames. Use a smaller capture."); };
  const invalid = () => { throw new Error("Paste one complete goroutine dump (debug=1 or debug=2) or a Go test timeout."); };
  const maxBytes = 2 * 1024 ** 2;
  const tooLarge = text => text.length > maxBytes || new TextEncoder().encode(text).length > maxBytes;

  function capture(kind) {
    const groups = new Map();
    // A compact pprof can refer to the same long strings many times.
    let remaining = 8 * 1024 ** 2, frames = 100000;
    return { kind, groups, total:0, marked:0, incomplete:false, add(stack, count, wait, id, marked = kind.endsWith("goroutineleak"), minutes = 0) {
      if (!Number.isSafeInteger(count) || count < 0 || !Number.isSafeInteger(this.total + count)) limit();
      if (!count) return;
      if (!stack.length || stack.length > 1024 || (frames -= stack.length) < 0) limit();
      const key = JSON.stringify(stack.map(({ name, file, line, created }) => {
        remaining -= name.length + file.length + 16;
        if (remaining < 0) limit();
        return [name, file.replaceAll("\\", "/"), line, !!created];
      }));
      let group = groups.get(key);
      if (!group) {
        if (groups.size >= 10000) limit();
        group = { stack, count:0, waits:new Map(), ids:[], marked:0, longest:0 };
        groups.set(key, group);
      }
      this.total += count;
      group.count += count;
      if (marked) { group.marked += count; this.marked += count; }
      if (minutes) group.longest = Math.max(group.longest, minutes);
      if (stack.some(f => f.missing || f.name === "[unknown]")) this.incomplete = true;
      if (wait) group.waits.set(wait, (group.waits.get(wait) || 0) + count);
      if (id && group.ids.length < 5) group.ids.push(id);
      return group;
    } };
  }

  function profile(data, index, label = "") {
    const metric = data.metrics[index];
    if (!supports(metric)) throw new Error("Choose a goroutine count profile.");
    const result = capture(metric.name);
    result.time = data.capturedAt;
    for (const sample of data.samples) {
      if (!label || sample.labels.includes(label)) result.add([...sample.stack].reverse(), sample.values[index]);
    }
    result.missingLabel = !!label && !result.total;
    return result;
  }

  function linesOf(text) {
    const lines = text.split(/\r?\n/, 100001);
    if (lines.length > 100000 || lines.some(line => line.length > 16384)) limit();
    return lines;
  }

  // go test -json can interleave Output fragments from different packages.
  // Only a single package with a traceback can describe one capture.
  function testOutput(lines) {
    const packages = new Map();
    for (const line of lines) {
      if (!line.trim()) continue;
      let event;
      try { event = JSON.parse(line); } catch { invalid(); }
      if (typeof event?.Action !== "string") invalid();
      if (event.Action !== "output") continue;
      if (typeof event.Output !== "string" || typeof event.Package !== "string") invalid();
      if (!packages.has(event.Package)) packages.set(event.Package, []);
      packages.get(event.Package).push(event.Output);
    }
    const dumps = [...packages.values()].map(parts => parts.join("")).filter(s => /^[ \t]*goroutine \d/m.test(s));
    if (dumps.length !== 1) throw new Error("Paste Go test output with a timeout from one package.");
    return linesOf(dumps[0]);
  }

  function frame(name, file, line, created = false) {
    if (!name.includes(".") || name.length > 4096 || file.length > 4096 ||
        /[\u0000-\u001f]/.test(name + file) || +line > 0xffffffff) invalid();
    return { name, file, line:+line, created };
  }

  // debug=1 groups by program counter and labels. Keep stack counts; the
  // runtime omits waits and creator sites, so never compare with debug=2.
  function counts(lines, header) {
    const result = capture("text:" + header[1]);
    let stack, weight;
    for (const raw of lines) {
      const line = raw.trim();
      if (!line) continue;
      const start = line.match(/^([1-9]\d*) @(?: 0x[\da-f]+)+$/i);
      if (start) {
        if (stack) result.add(stack, weight);
        weight = +start[1];
        stack = [];
        continue;
      }
      if (!stack) invalid();
      if (!stack.length && line.startsWith("# labels: ")) continue;
      if (stack.length >= 1024) limit();
      if (/^#\s+0x[\da-f]+$/i.test(line)) {
        stack.push({ name:"[unknown]", file:"", line:0 });
        continue;
      }
      const match = line.match(/^#\s+0x[\da-f]+\s+(.+)\+0x[\da-f]+\s+(.+):(\d{1,10})$/i);
      if (!match) invalid();
      stack.push(frame(match[1], match[2], match[3]));
    }
    if (stack) result.add(stack, weight);
    if (result.total !== +header[2]) throw new Error("The profile total doesn’t match its stack counts. Copy the full profile.");
    return result;
  }

  function parse(text) {
    if (tooLarge(text)) throw new Error("Each dump can contain up to 2 MiB of UTF-8 text.");
    let lines = linesOf(text);
    const first = lines.findIndex(line => line.trim());
    if (first < 0) invalid();
    const start = lines[first].trim();
    if (start.startsWith("{")) lines = testOutput(lines);
    const header = start.match(/^(goroutine(?:leak)?) profile: total (\d+)$/);
    if (header) return counts(lines.slice(first + 1), header);
    if (lines.some(line => /^goroutine(?:leak)? profile:/.test(line.trimStart()))) invalid();
    const result = capture("dump"), ids = new Map();
    for (let i = 0; i < lines.length;) {
      const line = lines[i++].trim();
      if (!ids.size) {
        if (line === "fatal error: all goroutines are asleep - deadlock!") result.signal = "deadlock";
        if (/^panic: test timed out after [\d.hmsµun]+$/.test(line)) result.signal = "timeout";
      }
      if (!/^goroutine \d/.test(line)) continue; // panic preamble and test harness output
      // With tracebacklabels=1, Go 1.26 prints labels inside the brackets;
      // Go 1.27 prints them after the closing bracket. Discard both forms.
      const header = line.match(/^goroutine ([1-9]\d{0,19})(?: (?:gp|m|mp)=[\w-]+)* \[(.+?)\](?: \{.*\})?:$/);
      if (!header || ids.has(header[1])) invalid();
      const id = header[1], status = header[2].split(" labels:{", 1)[0];
      const reason = status.split(",", 1)[0].trim();
      const marked = reason === "leaked" || reason.includes(" (leaked)");
      const wait = reason.replace(/ \((?:leaked|scan)\)/g, "");
      const minutes = Number(status.match(/, (\d{1,9}) minutes?(?:,|$)/)?.[1] || 0);
      if (!wait || wait.length > 128 || /[\u0000-\u001f]/.test(wait)) invalid();
      if (ids.size >= 20000) limit();
      const stack = [];
      let parent;
      while (i < lines.length) {
        const call = lines[i].trim();
        if (!call || /^goroutine \d|^exit status \d|^FAIL\b|^\[originating from goroutine /.test(call)) break;
        if (stack.length >= 512) limit();
        i++;
        if (/^\.\.\.(?:\d+|additional) frames elided\.\.\.$/.test(call) ||
            call === "goroutine running on other thread; stack unavailable") {
          stack.push({ name:call, file:"", line:0, missing:true });
          continue;
        }
        const created = call.startsWith("created by ");
        if (created) parent = call.match(/ in goroutine ([1-9]\d{0,19})$/)?.[1];
        // Strip only the argument list, keeping receivers and generic types.
        const args = call.lastIndexOf("(");
        if (!created && (args <= 0 || !call.endsWith(")"))) invalid();
        const name = created ? call.slice(11).replace(/ in goroutine \d+$/, "") : call.slice(0, args);
        const at = lines[i++]?.trim().match(/^(.+):(\d{1,10})(?: \+0x[\da-f]+)?(?: (?:fp|sp|pc)=0x[\da-f]+)*$/i);
        if (!at) invalid();
        stack.push(frame(name, at[1], at[2], created));
      }
      if (!stack.length || stack[0].created) invalid();
      const group = result.add(stack, 1, wait, id, marked, minutes);
      ids.set(id, { group, wait, minutes, marked, parent });
      if (parent) {
        group.parents ||= new Set();
        if (group.parents.size < 5) group.parents.add(parent);
        else if (!group.parents.has(parent)) group.moreParents = true;
      }
    }
    if (!result.total) invalid();
    // A creator may appear later or be absent. Keep IDs local to this dump.
    result.ids = ids;
    return result;
  }

  function compare(after, before, during) {
    if ((during && !before) || [before, during].some(c => c && c.kind !== after.kind))
      throw new Error("Use the same format and profile type for all captures.");
    const keys = new Set(after.groups.keys());
    for (const c of [before, during]) if (c) for (const key of c.groups.keys()) keys.add(key);
    // One creation site can feed many wait sites. Count across them to
    // distinguish population growth from workers changing what they wait on.
    const creators = new Map();
    const rows = Array.from(keys, key => {
      const current = after.groups.get(key), previous = before?.groups.get(key), middle = during?.groups.get(key);
      const stack = (current || middle || previous).stack;
      const frame = stack.find(f => !f.created && !f.missing && !/^(?:runtime[./]|internal\/|sync\.|syscall\.|testing\.)/.test(f.name)) || stack[0];
      const growth = before ? (current?.count || 0) - (previous?.count || 0) : null;
      const created = stack.find(f => f.created);
      let creator;
      if (created) {
        const key = JSON.stringify([created.name, created.file.replaceAll("\\", "/"), created.line]);
        if (!creators.has(key)) creators.set(key, { frame:created, before:0, during:0, after:0, stacks:0 });
        creator = creators.get(key);
        creator.before += previous?.count || 0;
        creator.during += middle?.count || 0;
        creator.after += current?.count || 0;
        creator.stacks++;
      }
      return { after:current, before:previous, during:middle, frame, growth, creator };
    });
    rows.sort((a,b) => b.growth - a.growth || (b.after?.count || 0) - (a.after?.count || 0));
    const times = [before?.time, during?.time, after.time].filter(Boolean);
    const missingLabels = [];
    if (before?.missingLabel) missingLabels.push("before work");
    if (during?.missingLabel) missingLabels.push("during work");
    if (after.missingLabel) missingLabels.push(during ? "after drain" : "in the last capture");
    return { rows, before:before?.total, during:during?.total, after:after.total, missingLabels, signal:after.signal,
      ids:after.ids && { after:after.ids, during:during?.ids, before:before?.ids },
      outOfOrder:times.some((time, i) => i > 0 && time < times[i - 1]),
      incomplete:[after,before,during].some(c => c?.incomplete), marked:after.marked,
      text:after.kind === "dump" || after.kind.startsWith("text:"), waits:after.kind === "dump",
      leakOnly:after.kind.endsWith("goroutineleak") };
  }

  function advice(group, waits = [...group.waits.keys()].join(", ")) {
    if (waits.includes("(nil chan)"))
      return "A direct send or receive on a nil channel blocks forever. Check where the channel is initialized or reassigned.";
    if (waits.includes("select (no cases)"))
      return "An empty select {} blocks forever. If this goroutine needs to stop, give it a shutdown case.";
    if (waits.includes("chan receive") || group.stack.some(f => f.name === "runtime.chanrecv"))
      return "Check whether the producer closes the channel and whether cancellation releases the receiver.";
    if (waits.includes("chan send") || group.stack.some(f => f.name === "runtime.chansend"))
      return "Check whether the receiver can exit while a sender is still blocked.";
    if (waits.includes("select") || group.stack.some(f => f.name === "runtime.selectgo"))
      return "Check for a cancellation case and confirm the owner calls cancel.";
    if (waits.includes("IO wait")) return "Check connection deadlines and who closes the connection.";
    if (waits.includes("sync.Cond.Wait") || group.stack.some(f => f.name === "sync.(*Cond).Wait"))
      return "Check who changes the condition and calls Signal or Broadcast. Recheck the condition in a loop after Wait returns.";
    if (waits.includes("sync.WaitGroup.Wait") || group.stack.some(f => f.name.includes("WaitGroup") && f.name.endsWith(".Wait")))
      return "Check that every worker calls Done on all exit paths. WaitGroup.Go handles this when its function returns.";
    if (waits.includes("Mutex.") || group.stack.some(f => f.name.includes("Mutex")))
      return "Check unlock paths and whether the lock is held during I/O.";
    return "Check the expected worker count and what lets each goroutine exit.";
  }

  return { supports, profile, parse, compare, tooLarge, advice };
})();

globalThis.leakTools = function ({ source, element, request }) {
  const $ = id => document.getElementById(id);
  const dumps = [$("dump-before"), $("dump-after"), $("dump-drain")];
  const drain = $("include-drain");
  let capturedFrom, revision = 0;
  let project = "", modules = [], files = new Set();
  function setProject(root, names = [], paths = []) {
    project = root ? root.replaceAll("\\", "/").replace(/\/$/, "") + "/" : "";
    modules = names.map(name => name + "/");
    files = new Set(paths);
  }
  function local(frame) {
    const path = frame.file.replaceAll("\\", "/").replace(/^\.\//, "");
    return (project && path.startsWith(project)) || files.has(path) || modules.some(prefix => path.startsWith(prefix));
  }
  function location(frame) {
    const path = frame.file.replaceAll("\\", "/");
    const external = !local(frame) && (/^(?:\/|[a-z]:\/)/i.test(path) || (modules.length && path.includes("/") && !path.startsWith("./")));
    if (external || /(?:^|\/)\.\.(?:\/|$)|[\u0000-\u001f]/.test(path) || path.length > 2048) return where(frame);
    const link = element("button", "", "link");
    source(link, { ...frame, symbol:frame.name });
    return link.hidden ? where(frame) : link;
  }
  const signed = n => n > 0 ? "+" + n : String(n);
  const where = frame => frame.file ? `${frame.file.split(/[\\/]/).at(-1)}:${frame.line}` : "";
  const reasons = group => [...group.waits].map(([wait, n]) => n > 1 ? `${wait} ×${n}` : wait).join(", ");

  function show(target, result, state = {}) {
    const root = $("leak-result").content.firstElementChild.cloneNode(true);
    const find = selector => root.querySelector(selector);
    const { rows, before, during, after, text, marked, leakOnly } = result;
    const sampleOf = row => row.after || row.during || row.before;
    for (const row of rows) {
      const { stack } = sampleOf(row);
      row.frame = stack.find(f => !f.created && local(f)) || row.frame;
    }
    const paired = before != null, triple = during != null;
    const search = find(".leak-search"), mode = find(".leak-filter");
    const clearCreator = find(".clear-creator");
    let onlyCreator, queryId;
    const trail = [];
    if (result.ids) {
      search.placeholder = "Frame, file, state or #ID";
      search.title = "Use #42 to find goroutine 42 in the last dump";
      search.setAttribute("aria-label", "Find a frame, file, wait state or goroutine ID in the last dump");
    }
    clearCreator.onclick = () => { onlyCreator = null; filter(); search.focus(); };
    search.value = state.query || "";
    const list = find(".leak-list"), body = find("tbody"), detail = find(".leak-detail");
    const headers = find("thead tr");
    const filters = { all:["All stacks", () => true] };
    if (paired) {
      filters.growing = ["Growing", r => r.growth > 0];
      filters.new = ["New", r => !r.before && r.after];
      filters.present = ["Still present", r => r.before && r.after];
      filters.fewer = ["Decreased", r => r.growth < 0];
      filters.gone = ["Gone", r => !r.after];
      if (triple) {
        const grewDuring = r => (r.during?.count || 0) > (r.before?.count || 0);
        filters.sustained = ["Still above baseline", r => grewDuring(r) && r.growth > 0];
        filters.cleared = ["Back to baseline", r => grewDuring(r) && r.growth <= 0];
      }
    }
    if (rows.some(row => row.after?.longest)) filters.minutes = ["Wait ≥1 min", r => r.after?.longest];
    if (marked && !leakOnly) filters.marked = ["Marked by Go", r => r.after?.marked];
    for (const [key, [title]] of Object.entries(filters)) mode.add(new Option(title, key));
    mode.hidden = mode.options.length < 2;
    if (filters[state.mode]) mode.value = state.mode;
    find(".edit-dumps").hidden = !text;
    find(".edit-dumps").onclick = () => { edit(); dumps[drain.checked ? 2 : 1].focus(); };
    if (text && capturedFrom && !triple) {
      const next = find(".next-dump");
      next.hidden = false;
      next.textContent = paired ? "Capture after drain" : "Capture again";
      next.title = capturedFrom.port ? `Capture again on port ${capturedFrom.port}` : "Capture the same running application";
      next.onclick = () => request(capturedFrom);
    }
    const increased = rows.filter(r => r.growth > 0).length;
    const stacks = `${rows.length} stack${rows.length === 1 ? "" : "s"}`;
    const totals = [before, during, after].filter(n => n != null).join(" → ");
    const summary = paired ? `${totals} goroutines · ${increased} of ${stacks} grew`
      : `${after} goroutine${after === 1 ? "" : "s"} · ${stacks}`;
    const signal = result.signal === "deadlock" ? "Go reported a deadlock · " : result.signal === "timeout" ? "Go test timed out · " : "";
    find(".leak-summary").textContent = signal + summary + (marked || leakOnly ? ` · ${marked} marked by Go` : "");
    const guidance = result.outOfOrder ? "Capture times are out of order. Check the baseline and open the earliest profile first."
      : result.missingLabels.length ? `The selected label was absent ${result.missingLabels.join(" and ")}. Those counts are zero.`
      : result.pinned ? "During work is pinned. Open or capture another profile after work drains."
      : leakOnly ? "This profile includes only goroutines marked as leaked by the Go runtime."
      : triple ? "Growth compares the final count with the baseline. A stack can contain different goroutines over time."
      : paired ? "Growth alone doesn’t prove a leak. Capture again after work drains."
      : text ? "Add a second dump to measure growth." : "Pin a baseline and open another matching profile to measure growth.";
    find(".leak-note").textContent = guidance + (result.incomplete ? " Some frames are unavailable." : "")
      + (result.waits ? "" : " Wait states require a debug=2 dump.") + " Verify the source revision.";

    function reveal(row, previous) {
      onlyCreator = previous?.onlyCreator;
      search.value = previous?.query || "";
      mode.value = previous?.mode || "all";
      filter();
      focusRow(matches.indexOf(row));
    }

    function select(button, row) {
      const old = body.querySelector("[aria-current=true]");
      if (old === button) return;
      if (old) { old.removeAttribute("aria-current"); old.tabIndex = -1; }
      button.setAttribute("aria-current", "true");
      button.tabIndex = 0;
      const back = trail.at(-1)?.parent === row ? trail.at(-1) : null;
      const phase = back?.phase || (row.after ? "after" : row.during ? "during" : "before");
      const stage = !paired ? "" : phase === "after" ? triple ? "After drain: " : "After: " : phase === "during" ? "During work: " : "Before: ";
      const group = row[phase];
      const id = queryId || back?.id;
      const individual = id && result.ids[phase].get(id);
      const heading = element("div", "", "leak-focus");
      heading.append(element("strong", row.frame.name), location(row.frame));
      detail.replaceChildren(heading);
      if (back) {
        const link = element("button", "Back to child stack", "link");
        link.onclick = () => {
          trail.pop();
          reveal(back.child, back);
        };
        heading.append(link);
      }
      if (individual) {
        const { wait, minutes, marked } = individual;
        const description = [`${stage}#${id}`, wait, minutes && `≥${minutes} min`, marked && "marked by Go"].filter(Boolean);
        detail.append(element("strong", description.join(" · ")));
      }
      const evidence = (label, sample) => {
        const ids = sample?.ids.length ? " · IDs " + sample.ids.join(", ") + (sample.count > sample.ids.length ? "…" : "") : "";
        const waits = sample?.waits.size ? " · " + reasons(sample) : "";
        const oldest = sample?.longest ? ` · longest wait ≥${sample.longest} min` : "";
        const flagged = sample?.marked ? ` · ${sample.marked} marked by Go` : "";
        detail.append(element("div", `${label}: ${sample?.count || 0}${waits}${oldest}${flagged}${ids}`));
      };
      if (paired) evidence("Before", row.before);
      if (triple) evidence("During work", row.during);
      evidence(triple ? "After drain" : paired ? "After" : "Count", row.after);
      const site = row.creator;
      if (site) {
        const owner = element("div", "Created by ", "leak-owner");
        owner.append(element("code", site.frame.name), " ", location(site.frame));
        if (group.parents) {
          const parents = individual ? [individual.parent].filter(Boolean) : group.parents;
          for (const id of parents) {
            const sample = result.ids[phase].get(id)?.group;
            const parent = sample && rows.find(r => r[phase] === sample);
            if (!parent || parent === row) {
              const status = parent ? "has this same stack" : "is absent from this dump";
              owner.append(element("div", `${stage}Parent #${id} ${status}.`));
              continue;
            }
            const showParent = element("button", `Show parent #${id} · ${parent.frame.name}`, "link leak-parent");
            showParent.onclick = () => {
              if (trail.length >= 32) trail.shift();
              trail.push({ child:row, parent, id, phase, mode:mode.value, query:search.value, onlyCreator });
              reveal(parent);
            };
            const line = element("div", stage);
            line.append(showParent);
            owner.append(line);
          }
          if (group.moreParents && !individual) owner.append(element("div", "Showing the first five parent IDs."));
        }
        if (site.stacks > 1) {
          const totals = [paired ? site.before : null, triple ? site.during : null, site.after].filter(n => n != null);
          owner.append(element("div", `${totals.join(" → ")} across ${site.stacks} stacks from this line`));
          if (!onlyCreator) {
            const showSite = element("button", `Show all ${site.stacks} stacks`, "link creator-only");
            showSite.onclick = () => {
              onlyCreator = site;
              search.value = "";
              mode.value = "all";
              filter();
              focusRow(0);
            };
            owner.append(showSite);
          }
        }
        detail.append(owner);
      }
      const advice = LeakDetective.advice(group, individual?.wait);
      const hint = !row.after ? "This stack is absent from the last capture. The frames below come from an earlier capture."
        : phase !== "after" ? "The parent ID refers to an earlier dump. This stack also appears in the last dump."
        : site && row.growth > 0 && site.after <= site.before ? "Other stacks from the same creation site shrank. Check whether workers changed wait sites."
        : triple && filters.cleared[1](row) ? "This stack returned to its baseline count or lower after work drained."
        : triple && filters.sustained[1](row) ? `This stack grew during work and stayed above baseline after drain. ${advice}`
        : advice;
      detail.append(element("p", hint));
      const frames = element("ol", "");
      for (const frame of group.stack) {
        if (frame.created) continue;
        const item = element("li", "");
        item.append(element("code", frame.name));
        if (frame.file) {
          item.append(" ", frame === row.frame ? where(frame) : location(frame));
          item.title = `${frame.file}:${frame.line}`;
        }
        frames.append(item);
      }
      detail.append(frames);
      detail.scrollTop = 0;
    }

    const pageSize = 100, pages = find(".leak-pages"), [prev, next] = pages.querySelectorAll("button");
    let matches, start;
    function page(offset) {
      start = offset;
      body.replaceChildren();
      detail.replaceChildren();
      find(".leak-empty").hidden = !!matches.length;
      detail.hidden = !matches.length;
      if (!matches.length) {
        find(".leak-empty").textContent = !rows.length ? (leakOnly ? "Go marked no goroutines in this capture." : "No goroutines in this capture.")
          : queryId && !result.ids.after.has(queryId) ? `Goroutine #${queryId} is absent from the last dump.`
          : mode.value === "growing" && !increased ? "No stacks grew."
          : mode.value === "sustained" && !rows.some(filters.sustained[1]) ? "No stacks stayed above baseline after drain."
          : "No stacks match these filters.";
      }
      for (const row of matches.slice(start, start + pageSize)) {
        const tr = body.insertRow(), button = element("button", "", "stack-name");
        const group = sampleOf(row);
        const label = [row.after?.marked && "Marked by Go", reasons(group), where(row.frame)].filter(Boolean).join(" · ");
        button.append(element("span", row.frame.name, "clip"), element("small", label, "clip"));
        button.title = `${row.frame.name} · ${label}`;
        button.tabIndex = -1;
        tr.insertCell().append(button);
        if (paired) tr.insertCell().textContent = row.before?.count || 0;
        if (triple) tr.insertCell().textContent = row.during?.count || 0;
        tr.insertCell().textContent = row.after?.count || 0;
        if (paired) {
          const change = tr.insertCell();
          change.textContent = signed(row.growth);
          change.className = row.growth > 0 ? "increase" : row.growth < 0 ? "decrease" : "";
        }
        tr.onclick = () => { select(button, row); button.focus(); };
        button.onfocus = () => select(button, row);
        button.onkeydown = event => {
          if (event.key === "Enter") { event.preventDefault(); detail.focus(); return; }
          const index = start + tr.sectionRowIndex;
          const target = { ArrowUp:index - 1, ArrowDown:index + 1, Home:start,
            End:start + body.rows.length - 1, PageUp:index - pageSize, PageDown:index + pageSize }[event.key];
          if (typeof target === "number") { event.preventDefault(); focusRow(target); }
        };
        if (!tr.sectionRowIndex) select(button, row);
      }
      pages.hidden = matches.length <= pageSize;
      prev.disabled = start === 0;
      next.disabled = start + pageSize >= matches.length;
      pages.querySelector("span").textContent = `${start + 1}–${Math.min(start + pageSize, matches.length)} of ${matches.length}`;
      list.scrollTop = 0;
    }
    function focusRow(index) {
      if (!matches.length) return;
      index = Math.max(0, Math.min(matches.length - 1, index));
      const offset = Math.floor(index / pageSize) * pageSize;
      if (offset !== start) page(offset);
      const tr = body.rows[index - start];
      const button = tr.querySelector("button");
      // WebKit can move focus without firing onfocus in an inactive window.
      select(button, matches[index]);
      button.focus();
      tr.scrollIntoView({ block:"nearest" });
    }
    prev.onclick = () => focusRow(start - pageSize);
    next.onclick = () => focusRow(start + pageSize);
    detail.onkeydown = event => {
      if (event.key === "Escape") { event.preventDefault(); body.querySelector("[aria-current=true]")?.focus(); }
    };
    search.onkeydown = event => {
      if (event.key === "Enter" || event.key === "ArrowDown") { event.preventDefault(); focusRow(0); }
    };
    const columns = { stack:result.waits ? "Stack / wait state" : "Stack" };
    if (paired) columns.before = "Before";
    if (triple) columns.during = "During";
    columns.after = paired ? "After" : "Count";
    if (paired) columns.growth = "Growth";
    let order = columns[state.order] ? state.order : paired ? "growth" : "after";
    let descending = columns[state.order] ? state.descending : true;
    for (const [key, name] of Object.entries(columns)) {
      const cell = element("th", ""), button = element("button", name);
      cell.scope = "col";
      cell.dataset.key = key;
      button.onclick = () => {
        descending = order === key ? !descending : key !== "stack";
        order = key;
        filter();
      };
      cell.append(button);
      headers.append(cell);
    }
    function filter() {
      clearCreator.hidden = !onlyCreator;
      Object.assign(state, { mode:mode.value, query:search.value, order, descending });
      for (const cell of headers.cells) {
        if (cell.dataset.key === order) cell.setAttribute("aria-sort", descending ? "descending" : "ascending");
        else cell.removeAttribute("aria-sort");
      }
      const query = search.value.trim().toLowerCase();
      queryId = result.ids && query.match(/^(?:#|goroutine\s+)([1-9]\d{0,19})$/)?.[1];
      matches = rows.filter(row => {
        if ((onlyCreator && row.creator !== onlyCreator) || !filters[mode.value][1](row)) return false;
        if (queryId) return row.after && row.after === result.ids.after.get(queryId)?.group;
        return !query || sampleOf(row).stack.some(f => `${f.name} ${f.file}:${f.line}`.toLowerCase().includes(query)) ||
          [row.before, row.during, row.after].some(group => group && reasons(group).toLowerCase().includes(query));
      });
      const number = row => order === "growth" ? row.growth : row[order]?.count || 0;
      matches.sort((a,b) => (descending ? -1 : 1) * (order === "stack"
        ? a.frame.name.localeCompare(b.frame.name) : number(a) - number(b)));
      page(0);
    }
    mode.onchange = search.oninput = () => { trail.length = 0; filter(); };
    filter();
    target.replaceChildren(root);
  }

  function edit(error = "") {
    revision++;
    $("dump-results").replaceChildren();
    $("dump-results").hidden = true;
    $("dump-input").hidden = false;
    $("dump-error").hidden = !error;
    $("dump-error").textContent = error;
    dumps[2].parentElement.hidden = !drain.checked;
    $("second-label").textContent = drain.checked ? "During work" : "After";
    $("run-leaks").textContent = drain.checked || dumps[0].value.trim() && dumps[1].value.trim() ? "Compare dumps" : "Inspect dump";
    for (const input of dumps) input.removeAttribute("aria-invalid");
  }
  drain.onchange = () => { edit(); if (drain.checked) dumps[2].focus(); };
  for (const input of dumps) {
    input.oninput = () => { capturedFrom = null; edit(); };
    input.onpaste = event => {
      const pasted = event.clipboardData?.getData("text/plain") || "";
      if (LeakDetective.tooLarge(pasted) ||
          LeakDetective.tooLarge(input.value.slice(0, input.selectionStart) + pasted + input.value.slice(input.selectionEnd))) {
        event.preventDefault();
        edit("Paste blocked. Each dump can contain up to 2 MiB of UTF-8 text.");
      }
    };
    input.onkeydown = event => {
      if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
        event.preventDefault();
        $("run-leaks").click();
      }
    };
  }
  $("clear-dumps").onclick = () => {
    capturedFrom = null;
    for (const input of dumps) input.value = "";
    drain.checked = false;
    edit();
    dumps[0].focus();
  };
  $("run-leaks").onclick = () => {
    const items = [];
    for (const input of dumps.slice(0, drain.checked ? 3 : 2)) {
      if (!input.value.trim() && !drain.checked) continue;
      try { items.push(LeakDetective.parse(input.value)); }
      catch (error) {
        const labels = ["Before", drain.checked ? "During work" : "After", "After drain"];
        edit(`${labels[dumps.indexOf(input)]}: ${error.message}`);
        input.setAttribute("aria-invalid", "true");
        input.focus();
        return;
      }
    }
    if (!items.length) { edit("Paste at least one Go goroutine dump."); dumps[0].focus(); return; }
    try {
      show($("dump-results"), LeakDetective.compare(items.at(-1), items.length > 1 ? items[0] : null, items.length === 3 ? items[1] : null));
    } catch (error) { edit(error.message); return; }
    $("dump-input").hidden = true;
    $("dump-results").hidden = false;
    $("dump-results").querySelector(".leak-search").focus();
  };
  function prepareCapture(target) {
    if (dumps.some(input => input.value.trim()) && (dumps[2].value.trim() ||
        capturedFrom?.op !== target.op || capturedFrom.port !== target.port || capturedFrom.session !== target.session)) return;
    const started = revision;
    return dump => {
      // Clearing or editing a form while a capture runs invalidates its reply.
      if (started !== revision) throw new Error("The dumps changed during capture. The new dump was discarded.");
      LeakDetective.parse(dump);
      capturedFrom = target;
      dumps.find(input => !input.value.trim()).value = dump;
      drain.checked = !!dumps[2].value.trim();
      edit();
      $("run-leaks").click();
    };
  }
  // Recognize text only in the dedicated tool. Text never enters the binary
  // profile history or the bridge used to retain profiles across restarts.
  function openText(files) {
    const text = file => /\.(?:txt|log|jsonl?)$/i.test(file.name)
      || /^(?:goroutine(?:leak)?(?: \d| profile:)|panic:|\{.*"Action":)/m.test(new TextDecoder().decode(file.data.subarray(0, 1024)));
    if (!files.some(text)) return false;
    if (!files.every(text)) throw new Error("Open text dumps and binary profiles separately.");
    const start = files.length === 1 ? dumps.findIndex(input => !input.value.trim()) : 0;
    if (start < 0 || files.length > 3 || dumps.slice(start, start + files.length).some(input => input.value.trim()))
      throw new Error("Clear the current dumps before opening a new set of up to three.");
    if (files.some(file => file.data.length > 2 * 1024 ** 2)) throw new Error("Each dump can contain up to 2 MiB of UTF-8 text.");
    let values;
    try { values = files.map(file => new TextDecoder("utf-8", { fatal:true }).decode(file.data)); }
    catch { throw new Error("Open a UTF-8 text dump or a binary pprof profile."); }
    capturedFrom = null;
    values.forEach((value, i) => { dumps[start + i].value = value; });
    drain.checked = !!dumps[2].value.trim();
    edit();
    $("run-leaks").click();
    return true;
  }
  return { show, setProject, openText, prepareCapture };
};
