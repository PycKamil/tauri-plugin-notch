// Demo: call the notch plugin and display its action event.
// Works with `withGlobalTauri` on or off (this example ships with it off);
// apps using a bundler would import `invoke`/`listen` from `@tauri-apps/api`.
(function () {
  var status = document.getElementById("status");
  var btn = document.getElementById("showBtn");

  function invoke(cmd, args) {
    var t = window.__TAURI_INTERNALS__ || (window.__TAURI__ && window.__TAURI__.core);
    return t.invoke(cmd, args || {});
  }
  function listen(event, handler) {
    var t = window.__TAURI__;
    if (t && t.event && t.event.listen) return t.event.listen(event, handler);
    var i = window.__TAURI_INTERNALS__;
    return i.invoke("plugin:event|listen", {
      event: event,
      target: { kind: "Any" },
      handler: i.transformCallback(handler),
    });
  }
  function say(txt, err) {
    status.textContent = txt;
    status.className = err ? "err" : "";
  }
  function show() {
    invoke("plugin:notch|show_notch_notification", {
      title: "Deploy finished",
      message: "Build 482 passed all checks — ready to ship.",
      level: "success",
      actionLabel: "Open demo",
      action: { id: "demo-1", source: "notch-example" },
    }).catch(function (e) {
      say("Notch notification failed: " + (e && e.message ? e.message : e) + " (expected off macOS — use your app's fallback)", true);
    });
  }

  btn.addEventListener("click", show);
  listen("notch-action", function (e) {
    say("notch-action received: " + JSON.stringify(e.payload));
  }).catch(function (e) {
    say("Could not listen for notch-action: " + e, true);
  });
  setTimeout(show, 900); // auto-show once so the demo is visible on launch
})();
