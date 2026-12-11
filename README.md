# tauri-plugin-notch

Dynamic-Island-style notifications for Tauri 2 apps on macOS: a borderless,
transparent, always-on-top window that morphs out of the MacBook notch or
floats below the menu bar on notchless displays.

This is a **drop-in module** (one Rust file + three frontend files), not yet
a published package.

## Behavior

- **Target screen:** the main screen (`NSScreen.screens[0]`), re-evaluated on
  every notification — display changes need no handling code.
- **Style (auto):** island over the camera housing when the main screen has
  a notch (detected via `auxiliaryTopLeft/RightArea`);
  floating detached card below the menu bar otherwise (300pt × menu-bar
  backup geometry). Morph entrance on the island; fly-in/fly-out for the
  floating card; content staggers in behind the container.
- **Lifetime:** auto-dismisses after 6s; new notifications replace the
  current one (generation-guarded). Hovering does not extend it.
- **Reduced motion** (system setting) is honored in both Rust (instant
  place/hide) and CSS (no flight/stagger animations).
- **Non-macOS / no screen:** `show_notch_notification` returns an error —
  fall back to your own toast/notification path.

## Integration

1. Copy `src-tauri/src/notch.rs` into your app (`mod notch;`) and
   `src/notch.html`, `src/notch.js`, `src/notch.css` into your frontend root.
   For npm/vite frontends, copy them into `public/` or adapt the window URL.
2. In setup: `app.manage(notch::NotchState::default());`
3. Register commands in the invoke handler:
   `notch::show_notch_notification`, `notch::notch_latest`,
   `notch::notch_hide`, `notch::notch_action`.
4. Add a capability for the runtime-created `notch` window — see
   `src-tauri/capabilities/notch.json` in this repo.
5. Add the macOS Objective-C bindings required by the native implementation
   under `cfg(target_os = "macos")`.

## API

From JavaScript:

```js
await invoke("show_notch_notification", {
  title: "Deploy finished",        // required
  message: "Build 482 passed.",    // required (may be "")
  level: "success",                // info | success | warning | error
  actionLabel: "Open demo",        // optional; button hidden without action
  action: { id: "demo-1" },        // optional opaque JSON, echoed back
});
```

Events:

- `notch-action` — emitted (to all windows) when the card's action button
  or the card itself is clicked; payload `{ action }` carries your opaque
  value back. Bring your window forward / deep-link in your listener.
- Dismiss button and the 6s timer just hide; no event.

Example wiring (show window + deep link on action):

```js
window.__TAURI__.event.listen("notch-action", (e) => {
  const a = e.payload.action;
  if (a?.runId) { showMyWindow(); openRun(a.runId); }
});
```

## Example app

The repo root is a minimal Tauri app using the module:

```sh
cd src-tauri && cargo run        # or: npx tauri dev from the repo root
```

It auto-shows one notification on launch; the button re-triggers it, and a
`notch-action` round-trip prints into the page.

## Notes / limits

- macOS only; other platforms get an error from the command (by design).
- The card is 400pt wide; text truncates (title 1 line, message 2 lines).
- Screen recordings may drop intermediate morph frames;
  the motion itself is a manual 16ms-step frame interpolation in Rust
  (AppKit's `setFrame:animate:` proved unreliable for borderless windows).

## License

MIT
