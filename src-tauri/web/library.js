// JS functions the browser module (src/web.rs) imports, linked with
// --js-library (.cargo/config.toml).

addToLibrary({
  // One ingest event, while sps_invoke("parse_logs") runs. The worker sets
  // Module.onEvent and posts each event to the page as it arrives.
  sps_emit__deps: ["$UTF8ToString"],
  sps_emit: (name, payload) => {
    const onEvent = Module["onEvent"];
    if (onEvent) onEvent(UTF8ToString(name), JSON.parse(UTF8ToString(payload)));
  },
});
