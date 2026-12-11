// Safe, declarative activity renderer. User content is JSON blocks rendered
// with textContent, never parsed as HTML.
(function () {
  var card = document.getElementById("card");
  var compact = document.getElementById("compact");
  var bodyBox = document.getElementById("bodyBox");
  var dot = document.getElementById("dot");
  var compactDot = document.getElementById("compactDot");
  var compactTitle = document.getElementById("compactTitle");
  var title = document.getElementById("title");
  var message = document.getElementById("message");
  var content = document.getElementById("content");
  var viewBtn = document.getElementById("viewBtn");
  var dismissBtn = document.getElementById("dismissBtn");
  var actions = document.getElementById("actions");
  var shownGen = 0;
  var activeId = null;
  var hasAction = false;
  var countdownTimer = null;

  function invoke(cmd, args) {
    var t = window.__TAURI_INTERNALS__ || (window.__TAURI__ && window.__TAURI__.core) || window.__TAURI__;
    if (t && t.invoke) return t.invoke("plugin:notch|" + cmd, args || {});
    return Promise.reject(new Error("Tauri unavailable"));
  }
  // Prefer the public global API when the host enables `withGlobalTauri`;
  // otherwise use the same internal call `@tauri-apps/api/event` makes
  // (`plugin:event|listen`, target `{kind: "Any"}`), which is always
  // injected. Needs `core:event:allow-listen` (part of `core:default`).
  function listen(event, handler) {
    var t = window.__TAURI__;
    if (t && t.event && t.event.listen) return t.event.listen(event, handler);
    var i = window.__TAURI_INTERNALS__;
    if (i && i.invoke && i.transformCallback) {
      return i.invoke("plugin:event|listen", {
        event: event,
        target: { kind: "Any" },
        handler: i.transformCallback(handler),
      });
    }
    return Promise.reject(new Error("Tauri unavailable"));
  }
  function action(actionId, shouldDismiss) {
    var dismiss = shouldDismiss !== false;
    if (dismiss) card.classList.add("leaving");
    var args = {};
    if (actionId != null) args.actionId = actionId;
    if (!dismiss) args.dismiss = false;
    if (actionId != null || !dismiss) invoke("notch_action", args).catch(function () {});
    else if (hasAction) invoke("notch_action").catch(function () {});
    else invoke("notch_hide").catch(function () {});
  }
  function setLevel(node, level) {
    node.className = "dot lvl-" + (["success", "warning", "error"].indexOf(level) >= 0 ? level : "info");
  }
  function refreshCountdown(el) {
    var ms = Math.max(0, Number(el.dataset.targetMs) - Date.now());
    var seconds = Math.ceil(ms / 1000);
    var value = Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
    el.textContent = (el.dataset.label ? el.dataset.label + " · " : "") + value;
  }
  function blockElement(block) {
    if (!block || typeof block !== "object") return null;
    var el;
    if (block.type === "text") {
      el = document.createElement("div");
      el.className = "custom-text";
      el.textContent = String(block.text || "");
    } else if (block.type === "badge") {
      el = document.createElement("span");
      el.className = "custom-badge";
      el.textContent = String(block.text || "");
    } else if (block.type === "icon") {
      el = document.createElement("span");
      el.className = "custom-icon";
      el.textContent = String(block.value || "");
    } else if (block.type === "progress") {
      el = document.createElement("div");
      el.className = "custom-progress";
      var label = document.createElement("div");
      label.className = "progress-label";
      label.textContent = String(block.label || "");
      var track = document.createElement("div");
      track.className = "progress-track";
      track.setAttribute("role", "progressbar");
      track.setAttribute("aria-valuemin", "0");
      track.setAttribute("aria-valuemax", "100");
      var fill = document.createElement("div");
      fill.className = "progress-fill";
      var value = Math.max(0, Math.min(1, Number(block.value) || 0));
      fill.style.width = (value * 100) + "%";
      track.setAttribute("aria-valuenow", String(Math.round(value * 100)));
      track.appendChild(fill);
      el.appendChild(label);
      el.appendChild(track);
    } else if (block.type === "countdown") {
      el = document.createElement("div");
      el.className = "custom-countdown";
      el.dataset.targetMs = String(Math.max(0, Number(block.targetMs) || 0));
      el.dataset.label = String(block.label || "");
      refreshCountdown(el);
    } else if (block.type === "toggle") {
      el = document.createElement("label");
      el.className = "custom-toggle";
      var toggleLabel = document.createElement("span");
      toggleLabel.textContent = String(block.label || "Toggle");
      var input = document.createElement("input");
      input.type = "checkbox";
      input.checked = !!block.checked;
      el.appendChild(toggleLabel);
      el.appendChild(input);
      el.addEventListener("click", function (e) { e.stopPropagation(); });
      input.addEventListener("change", function () {
        action({ kind: "toggle", action: block.action, checked: input.checked }, false);
      });
    } else if (block.type === "button") {
      el = document.createElement("button");
      el.type = "button";
      el.className = "btn custom-button";
      el.textContent = String(block.label || "Open");
      el.addEventListener("click", function (e) {
        e.stopPropagation();
        action(block.action);
      });
    }
    return el;
  }
  function renderContent(blocks) {
    while (content.firstChild) content.removeChild(content.firstChild);
    if (Array.isArray(blocks)) {
      blocks.slice(0, 12).forEach(function (block) {
        var el = blockElement(block);
        if (el) content.appendChild(el);
      });
    }
    if (!countdownTimer) countdownTimer = setInterval(function () {
      content.querySelectorAll(".custom-countdown").forEach(refreshCountdown);
    }, 1000);
  }
  function render(p, update) {
    if (!p || typeof p.gen !== "number") return;
    if (!update && p.gen < shownGen) return;
    shownGen = Math.max(shownGen, p.gen);
    activeId = p.id;
    if (!document.body.dataset.state) document.body.dataset.state = "expanded";
    hasAction = p.action != null;
    card.classList.remove("leaving");
    var animation = p.animation || {};
    var enterMs = Math.max(0, Math.min(2000, Number(animation.enterMs) || 0));
    var exitMs = Math.max(0, Math.min(2000, Number(animation.exitMs) || 0));
    card.style.setProperty("--content-duration", enterMs + "ms");
    card.style.setProperty("--dot-duration", Math.min(450, enterMs * 1.5) + "ms");
    card.style.setProperty("--message-delay", Math.min(50, enterMs / 5) + "ms");
    card.style.setProperty("--actions-delay", Math.min(100, enterMs / 3) + "ms");
    card.style.setProperty("--enter-duration", enterMs + "ms");
    card.style.setProperty("--exit-duration", exitMs + "ms");
    card.classList.toggle("no-motion", !!p.noMotion || animation.mode === "instant");
    var notchH = Math.max(0, Number(p.notchHeight) || 0);
    if (p.floating) {
      card.classList.add("floating");
      compact.classList.add("floating");
      card.style.paddingTop = (notchH + 8) + "px";
      card.style.setProperty("--top-inset", (notchH + 8) + "px");
      bodyBox.style.paddingTop = "";
    } else {
      card.classList.remove("floating");
      compact.classList.remove("floating");
      card.style.paddingTop = "";
      bodyBox.style.paddingTop = (notchH + 8) + "px";
    }
    setLevel(dot, p.level);
    setLevel(compactDot, p.level);
    title.textContent = String(p.title || "Notch");
    compactTitle.textContent = String(p.title || "Notch");
    message.textContent = String(p.message || "");
    viewBtn.textContent = String(p.actionLabel || "Open");
    viewBtn.hidden = !hasAction;
    // Auto (null): only persistent items get a Dismiss button; timed ones go
    // away on their own and a click on the card still dismisses them.
    var showDismiss = p.dismissible === true ||
      (p.dismissible !== false && Number(p.timeoutMs) === 0);
    dismissBtn.hidden = !showDismiss;
    actions.hidden = !hasAction && !showDismiss;
    renderContent(p.content);
    card.hidden = false;
    compact.hidden = false;
    if (!update) {
      card.classList.remove("play");
      void card.offsetWidth;
      card.classList.add("play");
    }
  }
  function expand() { invoke("expand_notch").catch(function () {}); }
  card.addEventListener("click", function () { action(null); });
  compact.addEventListener("click", expand);
  viewBtn.addEventListener("click", function (e) { e.stopPropagation(); action(null); });
  dismissBtn.addEventListener("click", function (e) {
    e.stopPropagation();
    card.classList.add("leaving");
    invoke("notch_hide").catch(function () {});
  });

  function ignore() {}
  listen("notch-show", function (e) { render(e.payload, false); }).catch(ignore);
  listen("notch-update", function (e) {
    if (e.payload && e.payload.id === activeId) render(e.payload, true);
  }).catch(ignore);
  listen("notch-state", function (e) { document.body.dataset.state = e.payload.state; }).catch(ignore);
  listen("notch-expiring", function () { card.classList.add("leaving"); }).catch(ignore);
  invoke("notch_latest").then(function (p) { if (p) render(p, false); }).catch(function () {});
})();
