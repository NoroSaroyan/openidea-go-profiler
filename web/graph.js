"use strict";
// Keep aggregation independent of layout. A recursive edge counts once per
// sample in the merged view and once at each depth in the call tree.
globalThis.profileGraph = function (profile, summary, index, label, options) {
  const { paths, limit, nodePercent, edgePercent } = options;
  const minNode = summary.root.total * nodePercent / 100;
  const minEdge = summary.root.total * edgePercent / 100;
  const nodes = [], edges = [];
  if (paths) {
    const queue = [{ item: summary.root, depth: -1 }];
    for (let i = 0; i < queue.length && nodes.length < limit; i++) {
      const parent = queue[i];
      for (const item of [...parent.item.children.values()].sort((a,b) => b.total-a.total)) {
        if (item.total < minNode || nodes.length === limit) break;
        const node = { item, depth: parent.depth + 1 };
        queue.push(node);
        nodes.push(node);
        if (parent.depth >= 0 && item.total >= minEdge) edges.push({ from:parent, to:node, total:item.total });
      }
    }
  } else {
    const kept = new Map(), links = new Map();
    const ranked = [...summary.functions.values()].filter(item => item.total >= minNode)
      .sort((a,b) => b.total-a.total || b.self-a.self).slice(0, limit);
    for (const item of ranked) {
      const node = { item, depth: Infinity, index: nodes.length };
      nodes.push(node);
      kept.set(item.name, node);
    }
    for (const sample of profile.samples) {
      const weight = sample.values[index];
      if (!weight || (label && !sample.labels.includes(label))) continue;
      const seen = new Set();
      let from;
      for (let i = 0; i < sample.stack.length; i++) {
        const to = kept.get(sample.stack[i].name);
        if (to) {
          to.depth = Math.min(to.depth, i);
          if (from) {
            const key = from.index * limit + to.index;
            if (!links.has(key)) links.set(key, { from, to, total:0 });
            if (!seen.has(key)) links.get(key).total += weight;
            seen.add(key);
          }
        }
        from = to;
      }
    }
    for (const edge of links.values()) if (edge.total >= minEdge) edges.push(edge);
  }
  const levels = [...new Set(nodes.map(n => n.depth))].sort((a,b) => a-b);
  const rows = new Map();
  for (const node of nodes) {
    node.col = levels.indexOf(node.depth);
    node.row = rows.get(node.col) || 0;
    rows.set(node.col, node.row + 1);
  }
  edges.sort((a,b) => b.total-a.total);
  return { nodes, edges: edges.slice(0, 800), truncated: edges.length > 800 };
};

globalThis.drawProfileGraph = function ({ content, graph, describe, amount, matches, selectNode, source, scale }) {
  const ns = "http://www.w3.org/2000/svg";
  const make = (name, attrs = {}) => {
    const el = document.createElementNS(ns, name);
    for (const [k,v] of Object.entries(attrs)) el.setAttribute(k, v);
    return el;
  };
  if (!graph.nodes.length) {
    const p = document.createElement("p");
    p.textContent = "No nodes meet these thresholds.";
    content.append(p);
    return;
  }
  const width = 300 * (1 + Math.max(...graph.nodes.map(n => n.col)));
  const height = 100 * (1 + Math.max(...graph.nodes.map(n => n.row))) + 20;
  const svg = make("svg", { class:"network", viewBox:"0 0 " + width + " " + height, width:width * scale, height:height * scale });
  const marker = make("marker", { id:"call-arrow", markerWidth:6, markerHeight:6, refX:5, refY:3, orient:"auto" });
  marker.append(make("path", { d:"M0 0 L6 3 L0 6 Z", fill:"currentColor" }));
  svg.append(marker);
  for (const { from, to, total } of graph.edges) {
    const x = from.col*300+234, y = from.row*100+57, tx = to.col*300+14, ty = to.row*100+57;
    const d = tx > x ? "M"+x+" "+y+" C"+(x+48)+" "+y+" "+(tx-48)+" "+ty+" "+tx+" "+ty
      : "M"+x+" "+y+" C"+(x+69)+" "+(y-72)+" "+(tx-35)+" "+(ty-72)+" "+tx+" "+ty;
    const path = make("path", { d, class:"arc", "marker-end":"url(#call-arrow)", "stroke-width":1+3*total/from.item.total });
    const title = make("title");
    title.textContent = from.item.name + " → " + to.item.name + " · " + amount(total);
    path.append(title);
    svg.append(path);
  }
  for (const { item, col, row } of graph.nodes) {
    const group = make("g", { transform:"translate("+(col*300+14)+" "+(row*100+24)+")", tabindex:0, role:"button",
      "aria-label":describe(item), class:matches(item.name) ? "node" : "node dim" });
    const title = make("title"), name = make("text", { x:10, y:24 }), cost = make("text", { x:10, y:47 });
    title.textContent = describe(item) + " · Enter to focus, Shift+Enter for source";
    name.textContent = item.name.length > 26 ? "…" + item.name.slice(-25) : item.name;
    cost.textContent = amount(item.total) + " total · " + amount(item.self) + " self";
    group.append(title, make("rect",{ width:220, height:64, rx:6 }), name, cost);
    const activate = e => {
      if (e.shiftKey) {
        const button = document.createElement("button");
        source(button, item.frame);
        if (!button.hidden) button.click();
      } else selectNode(item.name);
    };
    group.onclick = activate;
    group.onkeydown = e => { if (e.key === "Enter") activate(e); };
    svg.append(group);
  }
  let drag;
  svg.onpointerdown = e => {
    if (e.target.closest(".node") || e.button !== 0) return;
    drag = [e.clientX+content.scrollLeft, e.clientY+content.scrollTop];
    svg.setPointerCapture(e.pointerId);
  };
  svg.onpointermove = e => { if (drag) content.scrollTo(drag[0]-e.clientX, drag[1]-e.clientY); };
  svg.onlostpointercapture = () => { drag = null; };
  content.append(svg);
};

globalThis.exportFlame = async function (graph, ide, name, copy) {
  const canvas = document.createElement("canvas");
  const bounds = graph.getBoundingClientRect();
  if (!bounds.width || !bounds.height || bounds.width * bounds.height > 16e6 || bounds.height > 16000) throw new Error("Zoom in before exporting this graph.");
  canvas.width = Math.ceil(bounds.width);
  canvas.height = Math.ceil(bounds.height);
  const ctx = canvas.getContext("2d");
  ctx.fillStyle = getComputedStyle(graph.parentElement).backgroundColor;
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  for (const el of graph.children) {
    const rect = el.getBoundingClientRect(), style = getComputedStyle(el);
    const x = rect.x-bounds.x, y = rect.y-bounds.y;
    ctx.save();
    ctx.beginPath();
    ctx.rect(x,y,rect.width,rect.height);
    ctx.clip();
    ctx.globalAlpha = +style.opacity;
    ctx.fillStyle = style.backgroundColor;
    ctx.fill();
    ctx.fillStyle = style.color;
    ctx.font = style.fontSize + " " + style.fontFamily;
    ctx.fillText(el.textContent, x+5, y+rect.height*.68);
    ctx.restore();
  }
  const blob = await new Promise(resolve => canvas.toBlob(resolve));
  if (!blob) throw new Error("Couldn’t render the flame graph.");
  if (copy) {
    if (!navigator.clipboard?.write || !globalThis.ClipboardItem) throw new Error("Clipboard access is unavailable in this view. Use Save PNG.");
    await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
  } else {
    await ide.saveFile({ name: name.replace(/\.pprof$/, "") + ".png", data:new Uint8Array(await blob.arrayBuffer()) });
  }
};
