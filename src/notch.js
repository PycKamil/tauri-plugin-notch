// Notch island webview: renders the payload Rust pushes (or pulls on load),
// and routes clicks back through notch_* commands. Text goes through
// textContent only — titles/messages are workflow data, never HTML.
(function () {
  var card = document.getElementById("card");
  var bodyBox = document.getElementById("bodyBox");
  var dot = document.getElementById("dot");
  var title = document.getElementById("title");
  var message = document.getElementById("message");
  var viewBtn = document.getElementById("viewBtn");
  var dismissBtn = document.getElementById("dismissBtn");
  var shownGen = 0;
  var hasAction = false;
  var exitTimer = null;

  function invoke(cmd, args) {
    var t = window.__TAURI_INTERNALS__ || (window.__TAURI__ && window.__TAURI__.core) || window.__TAURI__;
    if (t && t.invoke) return t.invoke(cmd, args || {});
    return Promise.reject(new Error("Tauri unavailable"));
  }
  // Floating exit starts here; Rust waits FLY_OUT_MS before hiding.
  function leave() { card.classList.add("leaving"); }
  function hide() { leave(); invoke("notch_hide").catch(function () {}); }
  function doAction() {
    leave();
    if (hasAction) invoke("notch_action").catch(function () {});
    else invoke("notch_hide").catch(function () {});
  }

  function render(p) {
    if (!p || typeof p.gen !== "number" || p.gen <= shownGen) return;
    shownGen = p.gen;
    clearTimeout(exitTimer);
    card.classList.remove("leaving");
    hasAction = p.action != null;
    // Island: content starts below the physical notch. Floating: the
    // transparent card top sits below the menu bar, surface is .body.
    var notchH = Math.max(0, Number(p.notchHeight) || 0);
    if (p.floating) {
      card.classList.add("floating");
      card.style.paddingTop = (notchH + 8) + "px";
      card.style.setProperty("--top-inset", (notchH + 8) + "px");
      bodyBox.style.paddingTop = "";
    } else {
      card.classList.remove("floating");
      card.style.paddingTop = "";
      bodyBox.style.paddingTop = (notchH + 8) + "px";
    }
    dot.className = "dot lvl-" + (["success", "warning", "error"].indexOf(p.level) >= 0 ? p.level : "info");
    title.textContent = String(p.title || "Notch");
    message.textContent = String(p.message || "");
    viewBtn.textContent = String(p.actionLabel || "Open");
    viewBtn.hidden = !hasAction;
    card.hidden = false;
    card.classList.remove("play");
    void card.offsetWidth; // restart the content stagger
    card.classList.add("play");
    // Fly out just before Rust's show timer ends (floating only; the
    // island exit is the Rust window morph).
    var showMs = Math.max(0, Number(p.showMs) || 6000);
    exitTimer = setTimeout(leave, Math.max(0, showMs - 420));
  }

  card.addEventListener("click", function () { doAction(); });
  viewBtn.addEventListener("click", function (e) { e.stopPropagation(); doAction(); });
  dismissBtn.addEventListener("click", function (e) { e.stopPropagation(); hide(); });

  var t = window.__TAURI__;
  if (t && t.event && t.event.listen) {
    t.event.listen("notch-show", function (e) { render(e.payload); });
  }
  invoke("notch_latest").then(render).catch(function () {});
})();
