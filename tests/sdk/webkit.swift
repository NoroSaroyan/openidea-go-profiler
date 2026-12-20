// Standalone macOS smoke check. Load a freshly unpacked plugin with the upstream
// bridge and simulated host messages. The Rust host tests verify the real badge values.
import AppKit
import WebKit

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

let args = CommandLine.arguments
guard args.count == 4 else { fail("usage: swift webkit.swift SDK UNPACKED_PLUGIN OUTPUT_DIR") }
let sdk = URL(fileURLWithPath: args[1])
let plugin = URL(fileURLWithPath: args[2])
let output = URL(fileURLWithPath: args[3])
func read(_ base: URL, _ file: String) throws -> String {
    try String(contentsOf: base.appendingPathComponent(file), encoding: .utf8)
}

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let config = WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
let bridge = try read(sdk, "src/features/plugins/views/frame-bridge.js")
    .trimmingCharacters(in: CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: ";")))
let script = """
(\(bridge))(null);
window.received = [];
window.addEventListener("message", e => {
  if (!e.data?.text) return;
  const req = JSON.parse(e.data.text);
  if (!req.op) return;
  received.push(req.op);
  const reply = v => postMessage({ tag:"openidea-view", text:JSON.stringify(v) }, "*");
  if (req.op === "discover") reply({configurations:[{package:".",label:"Sample"}]});
  if (req.op === "launch") reply({token:req.token,live:{
    id:"sample",target:".",output:"Sample running",exit:null,stats:{
      pid:1234,cpu:1,heap:512,goroutines:3,recording:false,time:Date.now()
    }
  }});
  if (req.op === "snapshot" && req.kind === "record") reply({token:req.token,live:{
    id:"sample",target:".",waiting:false,exit:null,stats:{
      pid:1234,cpu:5,heap:512,goroutines:3,recording:true,time:Date.now()
    }
  }});
  if (req.op === "stop") reply({ended:true,session:"sample"});
});
"""
config.userContentController.addUserScript(WKUserScript(source: script, injectionTime: .atDocumentStart, forMainFrameOnly: true))
let view = WKWebView(frame: NSRect(x:0,y:0,width:900,height:410), configuration: config)
let window = NSWindow(contentRect: view.frame, styleMask: [.borderless], backing: .buffered, defer: false)
window.contentView = view

let tokens = try read(sdk, "src/styles/tokens.css")
let stripe = try read(sdk, "src/workbench/toolwindows/ToolWindows.module.css")
let patched = stripe.contains(".runningDot {")
let kind = patched ? "dock-patched" : "toolbar"
let icon = try read(plugin, patched ? "profiler.svg" : "profiler-running.svg")
let marker = patched ? #"<span class="runningDot"></span>"# : ""
let badgePage = """
<!doctype html><meta charset="utf-8"><style>\(tokens)\n\(stripe)
*{box-sizing:border-box;transition:none!important} body{margin:0;display:grid;place-items:center;height:100vh;background:var(--bg-frame)}
</style><body><div class="stripeButton stripeActive"><span class="stripeIcon">\(icon)\(marker)</span></div></body>
"""

@MainActor
func checkDot(_ theme: String) {
    view.evaluateJavaScript("document.documentElement.dataset.theme = '\(theme)'") { _, error in
        if let error { fail(error.localizedDescription) }
        let options = WKSnapshotConfiguration()
        options.snapshotWidth = 144
        view.takeSnapshot(with: options) { image, error in
            guard let data = image?.tiffRepresentation, let rep = NSBitmapImageRep(data: data),
                  let png = rep.representation(using: .png, properties: [:]) else {
                fail("No snapshot: \(String(describing: error))")
            }
            do { try png.write(to: output.appendingPathComponent("\(kind)-\(theme).png")) }
            catch { fail(error.localizedDescription) }
            var green = 0
            for y in 0..<(rep.pixelsHigh/2) {
                for x in (rep.pixelsWide/2)..<rep.pixelsWide {
                    guard let c = rep.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
                    if c.greenComponent > c.redComponent + 0.1 && c.greenComponent > c.blueComponent + 0.1 {
                        green += 1
                    }
                }
            }
            guard green > 10 else { fail("Missing green dot on \(theme)") }
            print("Passed \(theme) \(kind) with \(green) green pixels in the upper-right quadrant.")
            if theme == "dark" { checkDot("light") } else { exit(0) }
        }
    }
}

final class Check: NSObject, WKNavigationDelegate {
    var badge = false
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        if badge { checkDot("dark"); return }
        let test = """
        const el = id => document.getElementById(id);
        const until = async predicate => {
          for (let i=0;i<100;i++) {
            if (predicate()) return;
            await new Promise(resolve=>setTimeout(resolve,25));
          }
          throw Error("WebKit request timeout " + received.join(","));
        };
        // A non-key WKWebView can update activeElement without dispatching
        // focus. Start with the worker first so the parent is another row.
        document.querySelector("[data-tool=leaks]").click();
        const root = "goroutine 1 [running]:\\nmain.main()\\n\\tmain.go:7\\n";
        const worker = "goroutine 2 [chan receive]:\\nmain.worker()\\n\\tmain.go:4\\ncreated by main.main in goroutine 1\\n\\tmain.go:6\\n";
        el("dump-before").value = root;
        el("dump-after").value = root + "\\n" + worker;
        el("run-leaks").click();
        const selected = () => document.querySelector(".leak-focus strong")?.textContent;
        if (selected() !== "main.worker") throw Error("Missing worker");
        document.querySelector(".leak-parent").click();
        if (selected() !== "main.main") throw Error("Parent stack failed to open");
        document.querySelector(".leak-focus button:last-child").click();
        if (selected() !== "main.worker") throw Error("Child stack failed to reopen");
        received.push("Leak Detective parent and child");
        document.querySelector("[data-tool=pprof]").click();
        await until(()=>!el("configuration").disabled && received.includes("poll"));
        el("start").click();
        await until(()=>el("console").textContent.includes("Sample running"));
        if (el("charts").childElementCount !== 2 || el("heap").offsetTop <= el("cpu").offsetTop ||
            el("live-tab").querySelector("use").getAttribute("href") !== "#i-live") throw Error("Unexpected live layout");
        const top = el("charts").getBoundingClientRect().top;
        el("record").click();
        if (!el("notice").hidden) throw Error("Unexpected recording banner");
        await until(()=>el("record").classList.contains("recording"));
        if (el("charts").getBoundingClientRect().top !== top) throw Error("Recording shifted charts");
        el("snapshot").click();
        if (el("snapshot-type").hidden) throw Error("Snapshot list failed to open");
        el("stop").click();
        await until(()=>el("stop").hidden && !el("rerun-app").hidden);
        return received.join(", ");
        """
        webView.callAsyncJavaScript(test, arguments: [:], in: nil, in: .page) { result in
            switch result {
            case .success(let steps): print("Passed WKWebView bridge: \(steps)")
            case .failure(let error): fail("WebKit flow failed: \(error as NSError)")
            }
            self.badge = true
            webView.frame = NSRect(x:0,y:0,width:48,height:48)
            webView.loadHTMLString(badgePage, baseURL:nil)
        }
    }
}
let check = Check()
view.navigationDelegate = check
view.loadFileURL(plugin.appendingPathComponent("web/index.html"), allowingReadAccessTo:plugin)
DispatchQueue.main.asyncAfter(deadline:.now()+20) { fail("Timed out waiting for WebKit") }
app.run()
