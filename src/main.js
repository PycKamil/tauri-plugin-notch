// Demo: call the notch plugin and display its action event.
(function () {
  var status = document.getElementById("status");
  var btn = document.getElementById("showBtn");

  function invoke(cmd, args) {
    var t = window.__TAURI_INTERNALS__ || (window.__TAURI__ && window.__TAURI__.core) || window.__TAURI__;
    return t.invoke(cmd, args || {});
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
  var t = window.__TAURI__;
  if (t && t.event && t.event.listen) {
    t.event.listen("notch-action", function (e) {
      say("notch-action received: " + JSON.stringify(e.payload));
    });
  }
  setTimeout(show, 900); // auto-show once so the demo is visible on launch
})();
