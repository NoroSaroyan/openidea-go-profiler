// Compile the exact overlay, including OS-specific CPU accounting, without
// pretending a cross-build is a native execution test.
const { mkdtempSync, rmSync, writeFileSync } = require("node:fs");
const { execFileSync } = require("node:child_process");
const { tmpdir } = require("node:os");
const { join } = require("node:path");
const dir = mkdtempSync(join(tmpdir(),"go-profiler-cross-"));
try {
  const Replace = {};
  for (const file of ["live.go","cpu_unix.go","cpu_windows.go"]) {
    Replace["./cmd/sample/zz_openidea_profiler_" + file] = join(__dirname, "../tools", file);
  }
  const overlay = join(dir,"overlay.json");
  writeFileSync(overlay,JSON.stringify({ Replace }));
  for (const [GOOS,GOARCH] of [["darwin","arm64"],["linux","amd64"],["linux","386"],["windows","amd64"]]) {
    const env = { ...process.env, GOOS, GOARCH, CGO_ENABLED:"0" };
    execFileSync("go",["build","-overlay="+overlay,"-o",join(dir,"sample.exe"),"./cmd/sample"],
      { cwd:join(__dirname,"workload"), env, stdio:"inherit" });
    console.log("Built live helper and sample for " + GOOS + "/" + GOARCH);
  }
} finally {
  rmSync(dir,{recursive:true,force:true});
}
