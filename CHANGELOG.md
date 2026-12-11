# Changelog

All notable changes to `tauri-plugin-notch` are documented here. The format
follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
project uses [Semantic Versioning](https://semver.org/).

## [0.2.0] - 2026-12-11

### Added

- `dismissible` option on `show_notch_notification` and
  `update_notch_activity` to force the Dismiss button on or off.

### Changed

- Button layout: actions start on the left (primary first) and Dismiss sits
  alone on the right.
- Dismiss is now shown by default only on persistent items (`timeoutMs: 0`);
  timed items leave on their own and can still be dismissed by clicking the
  card.

## [0.1.0] - 2026-12-11

First public release.

### Added

- Dynamic-Island-style notification window for Tauri 2 on macOS: an island
  that morphs out of the notch, or a floating card below the menu bar on
  notchless displays.
- Activity queue with IDs and priorities (higher first, FIFO for ties, up to
  64 pending items).
- Commands: `show_notch_notification`, `update_notch_activity`,
  `expand_notch`, `collapse_notch`, `notch_hide`.
- Content blocks: text, badge, icon, progress, countdown, button and toggle,
  all rendered as text (never HTML).
- `notch-action` event for action buttons, custom buttons and toggles.
- Configurable timeouts and entrance/exit animations, with an `instant` mode;
  macOS Reduce Motion is honored.
- Embedded notification window assets; works with or without
  `withGlobalTauri`.
- `notch:default` permission set.

[0.2.0]: https://github.com/PycKamil/tauri-plugin-notch/releases/tag/v0.2.0
[0.1.0]: https://github.com/PycKamil/tauri-plugin-notch/releases/tag/v0.1.0
