# tauri-plugin-notch

Dynamic-Island-style notifications for Tauri 2 apps on macOS: a borderless,
transparent, always-on-top window that morphs out of the MacBook notch or
floats below the menu bar on notchless displays.

![Top: island morphing out of the MacBook notch. Bottom: card floating below the menu bar on a notchless display. Each shows a timed notification, then a queued persistent one with a Dismiss button.](https://raw.githubusercontent.com/PycKamil/tauri-plugin-notch/main/docs/demo.gif)

This repository contains the `tauri-plugin-notch` Tauri 2 plugin crate and a
small example app. The plugin embeds its notification window, so applications
do not need to copy its Rust or frontend files.

## Behavior

- **Target screen:** the main screen (`NSScreen.screens[0]`), re-evaluated on
  every notification — display changes need no handling code.
- **Style (auto):** island over the camera housing when the main screen has
  a notch (detected via `auxiliaryTopLeft/RightArea`);
  floating detached card below the menu bar otherwise (300pt × menu-bar
  backup geometry). Morph entrance on the island; fly-in/fly-out for the
  floating card; content staggers in behind the container.
- **Activities:** each activity has an ID and priority. The current item stays
  visible; pending items are shown by descending priority, FIFO for ties.
  Dismissing or timing out an item promotes the next one. At most 64 items
  can wait in the queue; additional requests return an error. Showing an ID
  that is already active or queued returns an error — use
  `update_notch_activity` to change it instead.
- **Lifetime:** defaults to 6s before dismissal begins; set `timeoutMs: 0` for
  an item that stays up until dismissed. Compacting or expanding restarts the
  active item's timer.
- **Buttons:** actions sit on the left, primary first; Dismiss sits alone on
  the right. By default Dismiss is shown only on persistent items
  (`timeoutMs: 0`) — timed items leave on their own, and clicking the card
  still dismisses them. Set `dismissible: true` or `false` to override.
- **Motion:** per-item entrance and exit durations are configurable, with an
  `instant` mode. Both this setting and macOS Reduce Motion disable motion.
- **Content:** optional safe blocks include text, badge, icon, progress,
  countdown, button, and toggle. Text is rendered as text, never as HTML.
- **States:** `expand_notch` and `collapse_notch` switch the active activity
  between its full card and compact pill without dismissing it.
- **Reduced motion** (system setting) is honored in both Rust (instant
  place/hide) and CSS (no flight/stagger animations).
- **Non-macOS / no screen:** `show_notch_notification` returns an error —
  fall back to your own toast/notification path.

## Integration

Add the plugin crate to your Tauri app's `src-tauri/Cargo.toml`:

```toml
[dependencies]
tauri-plugin-notch = "0.2"
```

Or track the latest unreleased code from Git:

```toml
tauri-plugin-notch = { git = "https://github.com/PycKamil/tauri-plugin-notch" }
```

Register it in the Tauri builder:

```rust
tauri::Builder::default()
    .plugin(tauri_plugin_notch::init())
    // register your other plugins and app handlers
```

Add `"notch:default"` to the capabilities for every window that calls the
plugin. The plugin creates a window labeled `notch`; grant the same permission
to that window too. See `src-tauri/capabilities/` in the example app. The
notch window needs `core:event:allow-listen`, which `core:default` already
includes.

`withGlobalTauri` is not required; the example app runs with it off. The
snippets below use `window.__TAURI__` for brevity — with a bundler, import
`invoke` from `@tauri-apps/api/core` and `listen` from `@tauri-apps/api/event`
and call the same command and event names.

## API

From JavaScript:

```js
await window.__TAURI__.core.invoke("plugin:notch|show_notch_notification", {
  title: "Deploy finished",        // required
  message: "Build 482 passed.",    // required (may be "")
  id: "deploy-482",                // optional; must not already be active/queued
  priority: 10,                     // optional; higher pending items go first
  timeoutMs: 15000,                 // optional; 0 means persistent
  animation: { mode: "auto", enterMs: 280, exitMs: 180 },
  dismissible: true,                // optional; default: only when timeoutMs is 0
  level: "success",                // info | success | warning | error
  actionLabel: "Open demo",        // optional; button hidden without action
  action: { id: "demo-1" },        // optional opaque JSON, echoed back
  content: [                        // optional, max 12 blocks
    { type: "icon", value: "✓" },
    { type: "text", text: "All checks passed" },
    { type: "progress", label: "Deployment", value: 1 }, // 0..1
    { type: "badge", text: "Production" },
    { type: "countdown", label: "Lease ends", targetMs: Date.now() + 60000 },
    { type: "toggle", label: "Keep logs", checked: true, action: { setting: "logs" } },
    { type: "button", label: "View logs", action: { runId: 482 } },
  ],
});

await window.__TAURI__.core.invoke("plugin:notch|update_notch_activity", {
  activityId: "deploy-482",
  message: "Uploading artifacts…",
  content: [{ type: "progress", label: "Upload", value: 0.6 }],
  timeoutMs: 0, // keep the updated activity open until dismissed
});

await window.__TAURI__.core.invoke("plugin:notch|collapse_notch");
await window.__TAURI__.core.invoke("plugin:notch|expand_notch");
```

Events:

- `notch-action` — emitted (to all windows) when the action button or a
  custom content button is clicked; payload `{ action, activityId }` carries
  your opaque value and activity ID back.
- Toggle changes emit the same event with `action` shaped as
  `{ kind: "toggle", action: <your value>, checked: boolean }`; the activity
  stays open so the host can apply the change and update it in place.
- `update_notch_activity` changes an active or queued item in place. It
  returns `false` when the ID is unknown.
- The Dismiss button, a click on the card, and the timeout remove the active
  item and promote the next queued item. `notch_hide` does the same.

Example wiring (show window + deep link on action):

```js
window.__TAURI__.event.listen("notch-action", (e) => {
  const a = e.payload.action;
  if (a?.runId) { showMyWindow(); openRun(a.runId); }
});
```

The plugin emits `notch-action` with the opaque `action` value and activity ID
after an action button is clicked. The bundled window calls the plugin's
internal commands itself.

## Example app

The repo root includes a minimal Tauri app using the plugin:

```sh
cargo run -p notch-example
```

It auto-shows one notification on launch; the button re-triggers it, and a
`notch-action` round-trip prints into the page.

## Notes / limits

- macOS only; other platforms get an error from the command (by design).
- Animation durations are clamped to 2s; activity timeouts are clamped to 24h.
- `animation.mode` accepts `auto` or `instant`; the system Reduce Motion
  preference always wins. `enterMs` and `exitMs` default to 300ms and 210ms.
- The card is 400pt wide; title and message truncate, and custom content is
  limited to 12 blocks to fit the built-in layout.
- Screen recordings may drop intermediate morph frames;
  the motion itself is a manual 16ms-step frame interpolation in Rust
  (AppKit's `setFrame:animate:` proved unreliable for borderless windows).

## License

MIT
