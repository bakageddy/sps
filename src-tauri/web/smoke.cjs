// Drives the browser module's exports from Node the way the worker will.
// Needs a build that can see the host's files (NODERAWFS), from src-tauri:
//   cargo rustc --profile web --target wasm32-unknown-emscripten --bin sps -- \
//     -C link-arg=-sNODERAWFS=1 \
//     -C link-arg=-sEXPORTED_FUNCTIONS=_main,_sps_invoke,_sps_free \
//     -C link-arg=-sEXPORTED_RUNTIME_METHODS=ccall,UTF8ToString,FS
//   node web/smoke.cjs <bundle folder>...

const fs = require("node:fs");
const path = require("node:path");

const dir = path.join(__dirname, "../target/wasm32-unknown-emscripten/web");
// the repo's package.json says "type": "module"; the loader is CommonJS
fs.copyFileSync(path.join(dir, "sps.js"), path.join(dir, "sps.cjs"));

const events = {};
// The loader's own `var Module` shadows any global one, so hook the object it
// exports; wasm instantiation is async, so this lands before it finishes.
const Module = require(path.join(dir, "sps.cjs"));
Module.onEvent = (name) => {
  events[name] = (events[name] ?? 0) + 1;
};
Module.onRuntimeInitialized = () => run();

function invoke(cmd, args) {
  const json = args === undefined ? "" : JSON.stringify(args);
  const ptr = Module.ccall("sps_invoke", "number", ["string", "string"], [cmd, json]);
  try {
    return JSON.parse(Module.UTF8ToString(ptr));
  } finally {
    Module.ccall("sps_free", null, ["number"], [ptr]);
  }
}

/** What came back, in one line: ok + array length or a short value. */
function show(cmd, args) {
  const started = performance.now();
  const reply = invoke(cmd, args);
  const ms = (performance.now() - started).toFixed(0);
  const what = !reply.ok
    ? `ERROR ${reply.error}`
    : Array.isArray(reply.data)
      ? `${reply.data.length} rows`
      : JSON.stringify(reply.data)?.slice(0, 80);
  console.log(`${cmd.padEnd(32)} ${String(ms).padStart(5)} ms  ${what}`);
  return reply;
}

function run() {
  const folders = process.argv.slice(2);
  for (const folder of folders) {
    for (const key of Object.keys(events)) delete events[key];
    const reply = show("parse_logs", { path: folder });
    console.log(`  events: ${JSON.stringify(events)}`);
    if (!reply.ok) process.exitCode = 1;
  }

  show("database_info");
  show("sql_schema");
  show("healthmeter_info");
  show("cpu_dumps");
  show("cpumem_dumps");
  show("stuckthread_listview", {});
  show("stuckquery_mssql_snapshots");
  show("connectiondump_snapshots");
  show("connectiondump_signals", { includeSuppressed: false });
  show("runningquery_pgsql_snapshots");
  show("runningquery_spwho2_snapshots");
  show("fragmentation_snapshots");
  show("fragmentation_flagged", { minPages: 1000, minRatio: 30 });
  const dumps = show("threaddump_dumps");
  if (dumps.ok && dumps.data.length > 0) {
    show("threaddump_threads", { timestamp: dumps.data[0].timestamp });
  }
  show("sql_query", { sql: "SELECT count(*) AS n FROM threaddump_traces", limit: 10, offset: 0 });
  show("sql_export_csv_text", { sql: "SELECT 1 AS x, 'a' AS y" });
  show("notes_upsert", { note: { createdAt: 1, updatedAt: 1, text: "smoke", route: "/" } });
  show("notes_list");

  // must fail cleanly
  show("open_database", { path: "/tmp/x.duckdb" });
  show("glowroot_agents");
  show("threaddump_threads", {});
  show("sql_query", { sql: "SELECT * FROM nope", limit: 1, offset: 0 });
}
