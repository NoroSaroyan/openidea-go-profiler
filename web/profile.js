// The IDE loads classic scripts in an opaque sandbox. This module also runs in Node tests.
globalThis.Pprof = (() => {
  "use strict";

  const MiB = 1024 * 1024;
  const invalid = () => { throw new Error("Open a binary Go pprof profile (.pprof, .prof or .out)."); };
  const limit = () => { throw new Error("This profile is too large or complex. Try a shorter capture."); };

  async function unpack(data) {
    if (!data.length) invalid();
    if (data.length > 16 * MiB) limit();
    if (data[0] !== 31 || data[1] !== 139) return data;
    const stream = new Blob([data]).stream().pipeThrough(new DecompressionStream("gzip"));
    const reader = stream.getReader();
    const chunks = [];
    let size = 0;
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      size += value.length;
      if (size > 48 * MiB) {
        await reader.cancel();
        limit();
      }
      chunks.push(value);
    }
    return new Uint8Array(await new Blob(chunks).arrayBuffer());
  }

  // Read only the fields used below from github.com/google/pprof/proto/profile.proto.
  // Unknown fields (mappings, etc.) do not need to fit a JS integer.
  function fields(bytes, visit, packed = false) {
    if (!(bytes instanceof Uint8Array)) invalid();
    let offset = 0;
    function number() {
      let n = 0;
      for (let shift = 0; shift <= 63; shift += 7) {
        const b = bytes[offset++];
        if (b === undefined || (shift === 63 && b > 1)) invalid();
        n += (b & 127) * 2 ** shift;
        if (b < 128) return n;
      }
      invalid();
    }
    while (offset < bytes.length) {
      const tag = packed ? 8 : number();
      if (tag < 8 || tag > 0xffffffff) invalid();
      switch (tag & 7) {
        case 0: visit(tag >>> 3, number()); break;
        case 1: offset += 8; break;
        case 2: {
          const length = number();
          if (length > bytes.length - offset) invalid();
          visit(tag >>> 3, bytes.subarray(offset, offset + length));
          offset += length;
          break;
        }
        case 5: offset += 4; break;
        default: invalid();
      }
      if (offset > bytes.length) invalid();
    }
  }

  function numbers(bytes) {
    const values = [];
    fields(bytes, (key, value) => {
      if (key <= 5 && typeof value === "number") values[key] = value;
    });
    return values;
  }

  function insert(map, id, value) {
    if (!Number.isSafeInteger(id) || id < 1 || map.has(id)) invalid();
    if (map.size >= 150000) limit();
    map.set(id, value);
  }

  async function decode(data) {
    const strings = [], types = [], samples = [];
    const functions = new Map(), locations = new Map();
    const utf8 = new TextDecoder("utf-8", { fatal: true });
    let preferred = 0, duration = 0, capturedAt, budget = 3000000;
    fields(await unpack(data), (key, value) => {
      switch (key) {
        case 1: // ValueType
          if (types.length >= 32) limit();
          types.push(numbers(value));
          break;
        case 2: { // Sample: both packed and unpacked int64 fields are legal.
          if (samples.length >= 120000) limit();
          const ids = [], values = [], labels = [];
          fields(value, (k, v) => {
            if (k === 3) {
              if (labels.length >= 64 || --budget < 0) limit();
              const label = numbers(v);
              if (label[2]) labels.push(label);
            }
            if (k !== 1 && k !== 2) return;
            const target = k === 1 ? ids : values;
            const add = (_, n) => {
              if (--budget < 0 || target.length >= (k === 1 ? 1024 : 32)) limit();
              if (!Number.isSafeInteger(n)) {
                throw new Error("Signed differences or very large samples are unsupported. Compare two original profiles instead.");
              }
              target.push(n);
            };
            if (typeof v === "number") add(k, v);
            else fields(v, add, true);
          });
          samples.push({ ids, values, labels });
          break;
        }
        case 4: { // Location; the first line is the innermost inlined function.
          let id;
          const lines = [];
          fields(value, (k, v) => {
            if (k === 1) id = v;
            if (k === 4) {
              if (lines.length >= 256 || --budget < 0) limit();
              lines.push(numbers(v));
            }
          });
          insert(locations, id, lines);
          break;
        }
        case 5: {
          const fn = numbers(value);
          insert(functions, fn[1], fn);
          break;
        }
        case 6:
          if (!(value instanceof Uint8Array)) invalid();
          if (strings.length >= 300000 || value.length > 65536) limit();
          strings.push(utf8.decode(value));
          break;
        case 9:
          // time_nanos is only an ordering hint; keep millisecond precision.
          if (typeof value === "number" && value > 0 && value < 2 ** 63) capturedAt = Math.floor(value / 1e6);
          break;
        case 10: duration = value; break;
        case 14: preferred = value; break;
      }
    });
    if (!types.length || strings[0] !== "" || typeof duration !== "number") invalid();
    function string(i = 0) {
      if (!Number.isSafeInteger(i) || i >= strings.length) invalid();
      return strings[i];
    }
    const metrics = types.map(type => {
      const name = string(type[1]), unit = string(type[2]);
      if (!name || name.length > 128 || unit.length > 128) invalid();
      return { name, unit };
    });
    const preferredIndex = metrics.findIndex(m => m.name === string(preferred));
    const unknown = { name: "[unknown]", file: "", line: 0 };
    for (const [id, lines] of locations) {
      const frames = lines.map(line => {
        if (!line[1]) return unknown;
        const fn = functions.get(line[1]);
        if (!fn) invalid();
        const name = string(fn[2] || fn[3]) || unknown.name;
        const file = string(fn[4]);
        if (name.length > 4096 || file.length > 4096) limit();
        return { name, file, line: line[2] || fn[5] || 0 };
      });
      locations.set(id, frames.length ? frames : [unknown]);
    }
    let framesLeft = 2000000;
    const labels = new Set();
    for (const sample of samples) {
      if (sample.values.length !== metrics.length) invalid();
      const stack = [];
      for (const id of sample.ids) {
        const frames = locations.get(id);
        if (!frames) invalid();
        framesLeft -= frames.length;
        if (framesLeft < 0 || stack.length + frames.length > 1024) limit();
        stack.push(...frames);
      }
      if (!stack.length) stack.push(unknown);
      sample.stack = stack.reverse();
      delete sample.ids;
      sample.labels = sample.labels.map(label => {
        const key = string(label[1]), value = string(label[2]);
        if (key.length + value.length > 1024 || labels.size > 20000) limit();
        const text = `${key}=${value}`;
        labels.add(text);
        return text;
      });
    }
    return { metrics, samples, labels: [...labels].sort(), duration, capturedAt,
      selected: preferredIndex < 0 ? metrics.length - 1 : preferredIndex };
  }

  function aggregate(profile, index, label = "") {
    const functions = new Map();
    const root = { total: 0, children: new Map(), name: "All samples" };
    let nodes = 0;
    for (const sample of profile.samples) {
      const weight = sample.values[index];
      if (!weight || (label && !sample.labels.includes(label))) continue;
      root.total += weight;
      const seen = new Set();
      let parent = root, row;
      for (const frame of sample.stack) {
        const { name } = frame;
        let node = parent.children.get(name);
        if (!node) {
          if (++nodes > 200000) limit();
          node = { name, frame, parent, total: 0, self: 0, children: new Map() };
          parent.children.set(name, node);
        }
        node.total += weight;
        parent = node;
        row = functions.get(name);
        if (!row) {
          row = { name, frame, self: 0, total: 0, peak: 0 };
          functions.set(name, row);
        }
        // Recursive calls appear at each depth but contribute once to a function's total.
        if (!seen.has(row)) row.total += weight;
        seen.add(row);
      }
      parent.self += weight;
      row.self += weight;
      if (weight > row.peak) {
        row.peak = weight;
        row.frame = sample.stack.at(-1);
      }
    }
    return { root, functions };
  }

  const percent = (n, total) => total ? 100 * n / total : 0;

  function lines(profile, index, label) {
    const files = new Map(), rows = [];
    for (const sample of profile.samples) {
      const weight = sample.values[index];
      if (!weight || (label && !sample.labels.includes(label))) continue;
      const seen = new Set();
      for (let i = 0; i < sample.stack.length; i++) {
        const frame = sample.stack[i];
        if (!frame.file || !frame.line) continue;
        if (!files.has(frame.file)) files.set(frame.file, new Map());
        const file = files.get(frame.file);
        if (!file.has(frame.line)) {
          const row = { name: frame.name, frame, self: 0, total: 0 };
          file.set(frame.line, row);
          rows.push(row);
        }
        const row = file.get(frame.line);
        if (!seen.has(row)) row.total += weight;
        seen.add(row);
        if (i === sample.stack.length - 1) row.self += weight;
      }
    }
    return rows;
  }

  function neighbors(profile, index, label, name) {
    const callers = new Map(), callees = new Map();
    for (const sample of profile.samples) {
      const weight = sample.values[index];
      if (!weight || (label && !sample.labels.includes(label))) continue;
      const seen = new Set();
      function add(map, frame) {
        if (!frame) return;
        if (!map.has(frame.name)) map.set(frame.name, { name: frame.name, total: 0 });
        const edge = map.get(frame.name);
        if (!seen.has(edge)) edge.total += weight;
        seen.add(edge);
      }
      for (let i = 0; i < sample.stack.length; i++) {
        if (sample.stack[i].name !== name) continue;
        add(callers, sample.stack[i - 1]);
        add(callees, sample.stack[i + 1]);
      }
    }
    const sorted = map => [...map.values()].sort((a, b) => b.total - a.total);
    return [sorted(callers), sorted(callees)];
  }

  function compare(current, baseline) {
    const names = new Set([...current.functions.keys(), ...baseline.functions.keys()]);
    return Array.from(names, name => {
      const now = current.functions.get(name), before = baseline.functions.get(name);
      const self = now?.self ?? 0, was = before?.self ?? 0;
      return { name, frame: now?.frame || before.frame, self, total: now?.total ?? 0, was,
        delta: self - was, change: percent(self, current.root.total) - percent(was, baseline.root.total) };
    });
  }

  function format(n, unit) {
    const units = unit === "nanoseconds" ? [[1e9,"s"], [1e6,"ms"], [1e3,"µs"], [1,"ns"]]
      : unit === "bytes" ? [[1024 ** 3,"GiB"], [MiB,"MiB"], [1024,"KiB"], [1,"B"]]
      : [[1, unit === "count" ? "" : unit]];
    const [scale, suffix] = units.find(([scale]) => Math.abs(n) >= scale) || units.at(-1);
    return `${+(n / scale).toFixed(2)} ${suffix}`.trim();
  }

  return { decode, aggregate, compare, percent, format, lines, neighbors };
})();
