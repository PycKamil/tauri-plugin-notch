//! Notch banner: a borderless transparent window at the top-center of the
//! main screen, showing a workflow notification as an expanded island.
//! Style is automatic: island over the camera housing on a notched screen,
//! floating card below the menu bar otherwise. Rust
//! picks the screen/style and places the window; the `notch` webview draws
//! the card. Created lazily on first use and kept alive (hidden) afterwards.
//! Only when there is no screen at all do callers fall back to the toast.
//!
//! Register [`init`] on the Tauri builder and grant `notch:default` to the
//! capabilities for windows that use the plugin. The plugin serves its own
//! hidden-window assets, so consumers do not need to copy frontend files.

// Geometry and window helpers are only read by the AppKit code path.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{
    plugin::{Builder, TauriPlugin},
    AppHandle, Emitter, Manager, Runtime,
};

pub(crate) const LABEL: &str = "notch";

/// Card width in points (never narrower than the notch itself).
const CARD_W: f64 = 400.0;
/// Window height below the notch area (title + message + buttons).
const CARD_EXTRA_H: f64 = 170.0;
/// How long the island stays up before the Rust timer hides it.
const SHOW_MS: u64 = 6000;
const MAX_QUEUED_ACTIVITIES: usize = 64;
/// Entrance morph duration (card enter, Corporate 200-350ms).
const ENTER_MS: u64 = 300;
/// Exit morph duration (~70% of entrance, ease-in).
const EXIT_MS: u64 = 210;
const MAX_TIMEOUT_MS: u64 = 86_400_000;

/// An AppKit window rect (points, global screen coordinates).
#[derive(Clone, Copy)]
pub(crate) struct FrameRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Where the island was placed, so dismissal can shrink back into it.
#[derive(Clone, Copy)]
struct Placed {
    collapsed: FrameRect,
    full: FrameRect,
    reduce_motion: bool,
    system_reduce_motion: bool,
    floating: bool,
    enter_ms: u64,
    exit_ms: u64,
}

#[derive(Default)]
pub(crate) struct NotchState {
    gen: AtomicU64,
    sequence: AtomicU64,
    timer_gen: AtomicU64,
    session: Mutex<NotchSession>,
    placed: Mutex<Option<Placed>>,
}

fn animation_config(value: Option<&Value>) -> (u64, u64, bool) {
    let config = value.and_then(Value::as_object);
    let enter_ms = config
        .and_then(|v| v.get("enterMs"))
        .and_then(Value::as_u64)
        .unwrap_or(ENTER_MS)
        .min(2_000);
    let exit_ms = config
        .and_then(|v| v.get("exitMs"))
        .and_then(Value::as_u64)
        .unwrap_or(EXIT_MS)
        .min(2_000);
    let instant = config.and_then(|v| v.get("mode")).and_then(Value::as_str) == Some("instant");
    (enter_ms, exit_ms, instant)
}

#[derive(Default)]
struct NotchSession {
    active: Option<Value>,
    queue: Vec<Value>,
    expanded: bool,
}

impl NotchSession {
    /// Whether an activity with this ID is active or queued.
    fn has_activity(&self, id: &str) -> bool {
        self.active
            .iter()
            .chain(self.queue.iter())
            .any(|v| v.get("id").and_then(Value::as_str) == Some(id))
    }
}

/// Queue order: higher `priority` first, then FIFO by `sequence`.
fn queue_order(a: &Value, b: &Value) -> std::cmp::Ordering {
    let priority = |v: &Value| v.get("priority").and_then(Value::as_i64).unwrap_or(0);
    let sequence = |v: &Value| v.get("sequence").and_then(Value::as_u64);
    priority(b)
        .cmp(&priority(a))
        .then_with(|| sequence(a).cmp(&sequence(b)))
}

/// Runs `f` on the main thread (AppKit) and waits for it. Only from a
/// command running off it (async commands run on the async runtime).
fn on_main<R: Runtime, T: Send + 'static>(
    app: &AppHandle<R>,
    f: impl FnOnce(&AppHandle<R>) -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(f(&handle));
    })
    .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())
}

fn hide_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.hide();
    }
}

/// Interpolates the window frame on a timer thread (AppKit's own
/// `animate:` frame animation is not reliably smooth for borderless
/// transparent windows). Aborts as soon as the generation moves on, so a
/// newer notification always wins. `ease_in` = exit curve (accelerating);
/// entrance uses decelerating ease-out cubic.
#[cfg(target_os = "macos")]
fn animate_frame<R: Runtime>(
    app: &AppHandle<R>,
    from: FrameRect,
    to: FrameRect,
    dur_ms: u64,
    gen: u64,
    ease_in: bool,
    hide_at_end: bool,
) {
    let handle = app.clone();
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        loop {
            if handle.state::<NotchState>().gen.load(Ordering::SeqCst) != gen {
                return;
            }
            let t = (start.elapsed().as_millis() as f64 / dur_ms.max(1) as f64).min(1.0);
            let e = if ease_in {
                t * t * t
            } else {
                1.0 - (1.0 - t).powi(3)
            };
            let f = FrameRect {
                x: from.x + (to.x - from.x) * e,
                y: from.y + (to.y - from.y) * e,
                w: from.w + (to.w - from.w) * e,
                h: from.h + (to.h - from.h) * e,
            };
            let post = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                if let Some(w) = post.get_webview_window(LABEL) {
                    if let Ok(ns) = w.ns_window() {
                        native::set_frame(ns, &f);
                    }
                }
            });
            if t >= 1.0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        if hide_at_end && handle.state::<NotchState>().gen.load(Ordering::SeqCst) == gen {
            let hide_app = handle.clone();
            let _ = handle.run_on_main_thread(move || hide_window(&hide_app));
        }
    });
}

/// Collapse exit: shrink the window back into the notch/pill (animated),
/// then hide it once the morph lands — unless a newer show superseded this
/// generation meanwhile. `gen_after` is the generation after the caller's
/// dismiss bump. Instant hide when nothing was placed or motion is reduced.
fn shrink_and_hide<R: Runtime>(app: &AppHandle<R>, gen_after: u64) {
    #[cfg(target_os = "macos")]
    {
        let placed = app
            .state::<NotchState>()
            .placed
            .lock()
            .ok()
            .and_then(|p| *p);
        if let Some(p) = placed {
            if !p.reduce_motion && p.floating && p.exit_ms > 0 {
                let timer_app = app.clone();
                let exit_ms = p.exit_ms;
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(exit_ms));
                    if timer_app.state::<NotchState>().gen.load(Ordering::SeqCst) == gen_after {
                        let hide_app = timer_app.clone();
                        let _ = timer_app.run_on_main_thread(move || hide_window(&hide_app));
                    }
                });
                return;
            }
            if !p.reduce_motion && p.exit_ms > 0 {
                animate_frame(app, p.full, p.collapsed, p.exit_ms, gen_after, true, true);
                return;
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = gen_after;
    hide_window(app);
}

fn start_hide_timer<R: Runtime>(app: &AppHandle<R>, state_gen: u64, timeout_ms: u64) {
    let timer_gen = app
        .state::<NotchState>()
        .timer_gen
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    if timeout_ms == 0 {
        return;
    }
    let timeout_ms = timeout_ms.min(MAX_TIMEOUT_MS);
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(timeout_ms));
        if handle
            .state::<NotchState>()
            .timer_gen
            .load(Ordering::SeqCst)
            != timer_gen
        {
            return;
        }
        let _ = handle.emit_to(LABEL, "notch-expiring", json!({}));
        finish_active(&handle, state_gen);
    });
}

fn finish_active<R: Runtime>(app: &AppHandle<R>, expected_gen: u64) {
    let state = app.state::<NotchState>();
    let (next, after) = {
        let Ok(mut session) = state.session.lock() else {
            return;
        };
        if session
            .active
            .as_ref()
            .and_then(|v| v.get("gen"))
            .and_then(Value::as_u64)
            != Some(expected_gen)
            || state.gen.load(Ordering::SeqCst) != expected_gen
        {
            return;
        }
        let after = state.gen.fetch_add(1, Ordering::SeqCst) + 1;
        state.timer_gen.fetch_add(1, Ordering::SeqCst);
        session.active = if session.queue.is_empty() {
            None
        } else {
            Some(session.queue.remove(0))
        };
        session.expanded = true;
        if let Some(payload) = session.active.as_mut() {
            payload["gen"] = json!(after);
        }
        (session.active.clone(), after)
    };
    if let Some(payload) = next {
        if present_payload(app, payload).is_err() {
            // Could not present the promoted item (e.g. no screen right now).
            // Put it back at the head of the queue so the next successful
            // show promotes it, instead of leaving it stuck as "active".
            if let Ok(mut session) = state.session.lock() {
                let still_ours = session
                    .active
                    .as_ref()
                    .and_then(|v| v.get("gen"))
                    .and_then(Value::as_u64)
                    == Some(after);
                if still_ours {
                    if let Some(failed) = session.active.take() {
                        session.queue.insert(0, failed);
                    }
                }
            }
            hide_window(app);
        }
    } else {
        shrink_and_hide(app, after);
    }
}

fn present_payload<R: Runtime>(app: &AppHandle<R>, mut payload: Value) -> Result<(), String> {
    let state = app.state::<NotchState>();
    let gen = payload.get("gen").and_then(Value::as_u64).unwrap_or(0);
    let (enter_ms, exit_ms, instant) = animation_config(payload.get("animation"));
    let timeout_ms = payload
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(SHOW_MS)
        .min(MAX_TIMEOUT_MS);
    if state.gen.load(Ordering::SeqCst) != gen {
        return Ok(());
    }
    // (notch height, floating, no motion); `None` when a newer item superseded this one.
    let geometry: Option<(f64, bool, bool)> = on_main(app, move |app| {
        if app.state::<NotchState>().gen.load(Ordering::SeqCst) != gen {
            return Ok(None);
        }
        #[cfg(target_os = "macos")]
        {
            let notch = native::find().ok_or_else(|| "no screen available".to_string())?;
            let window = ensure_window(app)?;
            let ns = window.ns_window().map_err(|e| e.to_string())?;
            native::configure(ns);
            let width = CARD_W.max(notch.width);
            let height = notch.height + CARD_EXTRA_H;
            let (collapsed, full) = native::frames(&notch, width, height);
            let system_reduce_motion = native::reduce_motion();
            let reduce_motion = system_reduce_motion || instant;
            if reduce_motion || notch.floating || enter_ms == 0 {
                native::set_frame(ns, &full);
                native::order_front(ns);
            } else {
                native::set_frame(ns, &collapsed);
                native::order_front(ns);
                animate_frame(app, collapsed, full, enter_ms, gen, false, false);
            }
            if let Ok(mut placed) = app.state::<NotchState>().placed.lock() {
                *placed = Some(Placed {
                    collapsed,
                    full,
                    reduce_motion,
                    system_reduce_motion,
                    floating: notch.floating,
                    enter_ms,
                    exit_ms,
                });
            }
            Ok::<Option<(f64, bool, bool)>, String>(Some((
                notch.height,
                notch.floating,
                reduce_motion,
            )))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = app;
            Err("notch notifications are macOS only".to_string())
        }
    })??;
    let Some((notch_h, floating, no_motion)) = geometry else {
        return Ok(());
    };
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("notchHeight".into(), json!(notch_h));
        obj.insert("floating".into(), json!(floating));
        obj.insert("timeoutMs".into(), json!(timeout_ms));
        obj.insert("noMotion".into(), json!(no_motion));
        obj.insert(
            "animation".into(),
            json!({
                "mode": if instant { "instant" } else { "auto" },
                "enterMs": enter_ms,
                "exitMs": exit_ms,
            }),
        );
    }
    let Ok(mut session) = state.session.lock() else {
        return Ok(());
    };
    let is_current = session.active.as_ref().and_then(|v| v.get("id")) == payload.get("id")
        && session
            .active
            .as_ref()
            .and_then(|v| v.get("gen"))
            .and_then(Value::as_u64)
            == Some(gen)
        && state.gen.load(Ordering::SeqCst) == gen;
    if !is_current {
        return Ok(());
    }
    session.active = Some(payload.clone());
    session.expanded = true;
    drop(session);
    let _ = app.emit_to(LABEL, "notch-show", payload);
    let _ = app.emit_to(LABEL, "notch-state", json!({"state": "expanded"}));
    start_hide_timer(app, gen, timeout_ms);
    Ok(())
}

/// Show one notification at the top of the picked screen (notch island or
/// notchless pill). Errs only when there is no screen (or no webview), so
/// the caller can fall back to the toast.
mod commands {
    use super::*;

    #[tauri::command]
    #[allow(clippy::too_many_arguments)] // each argument is a JS parameter
    pub(crate) async fn show_notch_notification<R: Runtime>(
        app: AppHandle<R>,
        state: tauri::State<'_, NotchState>,
        title: String,
        message: String,
        level: Option<String>,
        action_label: Option<String>,
        action: Option<Value>,
        id: Option<String>,
        priority: Option<i32>,
        content: Option<Value>,
        timeout_ms: Option<u64>,
        animation: Option<Value>,
        dismissible: Option<bool>,
    ) -> Result<Value, String> {
        let sequence = state.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let activity_id = id.unwrap_or_else(|| format!("activity-{sequence}"));
        let payload = json!({
            "gen": 0,
            "sequence": sequence,
            "id": activity_id,
            "priority": priority.unwrap_or(0),
            "timeoutMs": timeout_ms.unwrap_or(SHOW_MS).min(MAX_TIMEOUT_MS),
            "animation": animation.unwrap_or(Value::Null),
            // null = auto: Dismiss button only on persistent (timeoutMs 0) items.
            "dismissible": dismissible,
            "title": title,
            "message": message,
            "level": level.unwrap_or_default(),
            "actionLabel": action_label.unwrap_or_default(),
            "action": action.unwrap_or(Value::Null),
            "content": content.unwrap_or(Value::Null),
        });
        let (active, payload) = {
            let mut session = state.session.lock().map_err(|e| e.to_string())?;
            if session.has_activity(&activity_id) {
                return Err(format!(
                    "notch activity \"{activity_id}\" is already active or queued; use update_notch_activity to change it"
                ));
            }
            if session.active.is_none() {
                let mut active_payload = payload.clone();
                let gen = state.gen.fetch_add(1, Ordering::SeqCst) + 1;
                active_payload["gen"] = json!(gen);
                session.active = Some(active_payload.clone());
                (true, active_payload)
            } else {
                if session.queue.len() >= MAX_QUEUED_ACTIVITIES {
                    return Err(format!(
                        "notch activity queue is full ({MAX_QUEUED_ACTIVITIES} pending items)"
                    ));
                }
                session.queue.push(payload.clone());
                session.queue.sort_by(queue_order);
                (false, payload.clone())
            }
        };
        if active {
            if let Err(error) = present_payload(&app, payload) {
                // Only drop the item that failed; anything queued meanwhile
                // stays queued.
                if let Ok(mut session) = state.session.lock() {
                    if session.active.as_ref().and_then(|v| v.get("id"))
                        == Some(&json!(activity_id))
                    {
                        session.active = None;
                    }
                }
                return Err(error);
            }
        }
        Ok(json!({"shown": active, "queued": !active, "id": activity_id}))
    }

    /// The notch webview pulls this on load (the emit above can race its
    /// listener registration when the window is first created).
    #[tauri::command]
    pub(crate) fn notch_latest(state: tauri::State<'_, NotchState>) -> Option<Value> {
        state.session.lock().ok().and_then(|s| s.active.clone())
    }

    #[tauri::command]
    pub(crate) fn notch_hide<R: Runtime>(app: AppHandle<R>, state: tauri::State<'_, NotchState>) {
        let gen = state.session.lock().ok().and_then(|s| {
            s.active
                .as_ref()
                .and_then(|v| v.get("gen"))
                .and_then(Value::as_u64)
        });
        if let Some(gen) = gen {
            finish_active(&app, gen);
        }
    }

    #[tauri::command]
    #[allow(clippy::too_many_arguments)] // each argument is a JS parameter
    pub(crate) fn update_notch_activity<R: Runtime>(
        app: AppHandle<R>,
        state: tauri::State<'_, NotchState>,
        activity_id: String,
        title: Option<String>,
        message: Option<String>,
        level: Option<String>,
        action_label: Option<String>,
        action: Option<Value>,
        content: Option<Value>,
        timeout_ms: Option<u64>,
        animation: Option<Value>,
        dismissible: Option<bool>,
    ) -> Result<bool, String> {
        let reset_timer = timeout_ms.is_some() || animation.is_some();
        let (active_payload, timer_config) = {
            let mut session = state.session.lock().map_err(|e| e.to_string())?;
            let is_active = session
                .active
                .as_ref()
                .and_then(|v| v.get("id"))
                .and_then(Value::as_str)
                == Some(&activity_id);
            let target = if is_active {
                session.active.as_mut()
            } else {
                session
                    .queue
                    .iter_mut()
                    .find(|v| v.get("id").and_then(Value::as_str) == Some(&activity_id))
            };
            let Some(target) = target else {
                return Ok(false);
            };
            let obj = target.as_object_mut().ok_or("invalid activity payload")?;
            if let Some(value) = title {
                obj.insert("title".into(), json!(value));
            }
            if let Some(value) = message {
                obj.insert("message".into(), json!(value));
            }
            if let Some(value) = level {
                obj.insert("level".into(), json!(value));
            }
            if let Some(value) = action_label {
                obj.insert("actionLabel".into(), json!(value));
            }
            if let Some(value) = action {
                obj.insert("action".into(), value);
            }
            if let Some(value) = content {
                obj.insert("content".into(), value);
            }
            if let Some(value) = timeout_ms {
                obj.insert("timeoutMs".into(), json!(value.min(MAX_TIMEOUT_MS)));
            }
            if let Some(value) = animation {
                obj.insert("animation".into(), value);
            }
            if let Some(value) = dismissible {
                obj.insert("dismissible".into(), json!(value));
            }
            if is_active {
                let mut payload = session.active.clone();
                if let Some(payload) = payload.as_mut() {
                    let (enter_ms, exit_ms, instant) = animation_config(payload.get("animation"));
                    let system_reduce_motion = state
                        .placed
                        .lock()
                        .ok()
                        .and_then(|p| *p)
                        .map(|p| p.system_reduce_motion)
                        .unwrap_or(false);
                    payload["animation"] = json!({
                        "mode": if instant { "instant" } else { "auto" },
                        "enterMs": enter_ms,
                        "exitMs": exit_ms,
                    });
                    payload["noMotion"] = json!(instant || system_reduce_motion);
                    if let Ok(mut placed) = state.placed.lock() {
                        if let Some(placed) = placed.as_mut() {
                            placed.enter_ms = enter_ms;
                            placed.exit_ms = exit_ms;
                            placed.reduce_motion = instant || placed.system_reduce_motion;
                        }
                    }
                }
                let timer = if reset_timer {
                    payload.as_ref().map(|payload| {
                        (
                            payload.get("gen").and_then(Value::as_u64).unwrap_or(0),
                            payload
                                .get("timeoutMs")
                                .and_then(Value::as_u64)
                                .unwrap_or(SHOW_MS),
                        )
                    })
                } else {
                    None
                };
                session.active = payload.clone();
                (payload, timer)
            } else {
                (None, None)
            }
        };
        if let Some(payload) = active_payload {
            let _ = app.emit_to(LABEL, "notch-update", payload);
        }
        if let Some((gen, timeout_ms)) = timer_config {
            start_hide_timer(&app, gen, timeout_ms);
        }
        Ok(true)
    }

    #[tauri::command]
    pub(crate) fn expand_notch<R: Runtime>(
        app: AppHandle<R>,
        state: tauri::State<'_, NotchState>,
    ) -> Result<(), String> {
        transition_notch(&app, &state, true)
    }

    #[tauri::command]
    pub(crate) fn collapse_notch<R: Runtime>(
        app: AppHandle<R>,
        state: tauri::State<'_, NotchState>,
    ) -> Result<(), String> {
        transition_notch(&app, &state, false)
    }

    fn transition_notch<R: Runtime>(
        app: &AppHandle<R>,
        state: &NotchState,
        expanded: bool,
    ) -> Result<(), String> {
        // `dur_ms` is the entrance duration when expanding, exit when compacting.
        let (from, to, gen, timeout_ms, dur_ms, reduce_motion) = {
            let mut session = state.session.lock().map_err(|e| e.to_string())?;
            if session.active.is_none() {
                return Ok(());
            }
            if session.expanded == expanded {
                return Ok(());
            }
            let placed = state
                .placed
                .lock()
                .map_err(|e| e.to_string())?
                .ok_or("notch window is not placed")?;
            let gen = state.gen.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(payload) = session.active.as_mut() {
                payload["gen"] = json!(gen);
            }
            session.expanded = expanded;
            let active = session.active.as_ref().unwrap();
            let timeout_ms = active
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .unwrap_or(SHOW_MS);
            if expanded {
                (
                    placed.collapsed,
                    placed.full,
                    gen,
                    timeout_ms,
                    placed.enter_ms,
                    placed.reduce_motion,
                )
            } else {
                (
                    placed.full,
                    placed.collapsed,
                    gen,
                    timeout_ms,
                    placed.exit_ms,
                    placed.reduce_motion,
                )
            }
        };
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (app, from, to, gen, timeout_ms, dur_ms, reduce_motion);
            Err("notch notifications are macOS only".into())
        }
        #[cfg(target_os = "macos")]
        {
            if reduce_motion || dur_ms == 0 {
                on_main(app, move |app| {
                    if let Some(w) = app.get_webview_window(LABEL) {
                        if let Ok(ns) = w.ns_window() {
                            native::set_frame(ns, &to);
                        }
                    }
                })?;
            } else {
                animate_frame(app, from, to, dur_ms, gen, !expanded, false);
            }
            finish_transition(app, expanded, gen, timeout_ms);
            Ok(())
        }
    }

    #[cfg(target_os = "macos")]
    fn finish_transition<R: Runtime>(
        app: &AppHandle<R>,
        expanded: bool,
        gen: u64,
        timeout_ms: u64,
    ) {
        let _ = app.emit_to(
            LABEL,
            "notch-state",
            json!({"state": if expanded {"expanded"} else {"compact"}}),
        );
        start_hide_timer(app, gen, timeout_ms);
    }

    /// Action button, custom button, or toggle in the island: emits
    /// `notch-action` with the given (or the activity's default) opaque
    /// `action` value. Dismisses the activity unless `dismiss` is `false`
    /// (toggles keep it open). Host apps listen and react (e.g. bring their
    /// window forward and deep-link).
    #[tauri::command]
    pub(crate) fn notch_action<R: Runtime>(
        app: AppHandle<R>,
        state: tauri::State<'_, NotchState>,
        action_id: Option<Value>,
        dismiss: Option<bool>,
    ) {
        let (default_action, id, gen) = state
            .session
            .lock()
            .ok()
            .and_then(|s| {
                s.active.as_ref().map(|v| {
                    (
                        v.get("action").cloned().unwrap_or(Value::Null),
                        v.get("id").cloned().unwrap_or(Value::Null),
                        v.get("gen").and_then(Value::as_u64).unwrap_or(0),
                    )
                })
            })
            .unwrap_or((Value::Null, Value::Null, 0));
        let action = action_id.unwrap_or(default_action);
        let _ = app.emit("notch-action", json!({"action": action, "activityId": id}));
        if dismiss.unwrap_or(true) && gen > 0 {
            finish_active(&app, gen);
        }
    }
}

/// Creates the (hidden) window on first use. Main thread only.
#[cfg(target_os = "macos")]
fn ensure_window<R: Runtime>(app: &AppHandle<R>) -> Result<tauri::WebviewWindow<R>, String> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};

    if let Some(w) = app.get_webview_window(LABEL) {
        return Ok(w);
    }
    WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::CustomProtocol(tauri::Url::parse("notch://localhost/index.html").unwrap()),
    )
    .title("Notch")
    .inner_size(CARD_W, CARD_EXTRA_H)
    .visible(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .closable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .accept_first_mouse(true)
    .visible_on_all_workspaces(true)
    .build()
    .map_err(|e| e.to_string())
}

fn embedded_asset(path: &str) -> tauri::http::Response<Vec<u8>> {
    let (content_type, body): (&str, &[u8]) = match path {
        "/" | "/index.html" => (
            "text/html; charset=utf-8",
            include_bytes!("../assets/notch.html"),
        ),
        "/notch.js" => (
            "text/javascript; charset=utf-8",
            include_bytes!("../assets/notch.js"),
        ),
        "/notch.css" => (
            "text/css; charset=utf-8",
            include_bytes!("../assets/notch.css"),
        ),
        _ => {
            return tauri::http::Response::builder()
                .status(tauri::http::StatusCode::NOT_FOUND)
                .body(Vec::new())
                .unwrap();
        }
    };

    tauri::http::Response::builder()
        .header(tauri::http::header::CONTENT_TYPE, content_type)
        .body(body.to_vec())
        .unwrap()
}

/// Registers the notch window, commands, embedded UI assets, and state.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("notch")
        .invoke_handler(tauri::generate_handler![
            commands::show_notch_notification,
            commands::notch_latest,
            commands::notch_hide,
            commands::notch_action,
            commands::update_notch_activity,
            commands::expand_notch,
            commands::collapse_notch,
        ])
        .register_uri_scheme_protocol("notch", |_ctx, request| {
            embedded_asset(request.uri().path())
        })
        .setup(|app, _api| {
            app.manage(NotchState::default());
            Ok(())
        })
        .build()
}

#[cfg(target_os = "macos")]
pub(crate) mod native {
    use std::ffi::c_void;

    use objc2::encode::{Encode, Encoding};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, sel};

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CGPoint {
        pub x: f64,
        pub y: f64,
    }
    unsafe impl Encode for CGPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CGSize {
        pub width: f64,
        pub height: f64,
    }
    unsafe impl Encode for CGSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CGRect {
        pub origin: CGPoint,
        pub size: CGSize,
    }
    unsafe impl Encode for CGRect {
        const ENCODING: Encoding =
            Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSEdgeInsets {
        top: f64,
        left: f64,
        bottom: f64,
        right: f64,
    }
    unsafe impl Encode for NSEdgeInsets {
        const ENCODING: Encoding = Encoding::Struct(
            "NSEdgeInsets",
            &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING],
        );
    }

    pub struct Notch {
        /// The whole screen, in AppKit coordinates (origin bottom-left of
        /// the main screen; frames of other screens are offset accordingly).
        screen: CGRect,
        /// Collapsed width: the real notch width, or the 300pt floating
        /// backup width on a notchless screen.
        pub width: f64,
        /// Collapsed height: notch height, or the menu-bar reserve when
        /// floating.
        pub height: f64,
        /// Notchless presentation (floating card below the menu bar).
        pub floating: bool,
    }

    /// Target screen + style: the main screen (`screens[0]`) is the target;
    /// a notch there gives
    /// the island style, otherwise the floating style is the default.
    /// None only when there is no screen at all — the caller then falls
    /// back to the toast.
    pub fn find() -> Option<Notch> {
        unsafe {
            let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
            let screens = screens.as_ref()?;
            let count: usize = msg_send![screens, count];
            if count == 0 {
                return None;
            }
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: 0usize];
            let screen = screen.as_ref()?;
            let frame: CGRect = msg_send![screen, frame];
            if frame.size.width <= 0.0 {
                return None;
            }
            // Both auxiliary areas beside the camera housing must be present.
            let has_aux: bool = msg_send![screen, respondsToSelector: sel!(auxiliaryTopLeftArea)];
            if has_aux {
                let left: CGRect = msg_send![screen, auxiliaryTopLeftArea];
                let right: CGRect = msg_send![screen, auxiliaryTopRightArea];
                if left.size.width > 0.0 && right.size.width > 0.0 {
                    let has_insets: bool =
                        msg_send![screen, respondsToSelector: sel!(safeAreaInsets)];
                    let height = if has_insets {
                        let insets: NSEdgeInsets = msg_send![screen, safeAreaInsets];
                        if insets.top > 0.0 {
                            insets.top
                        } else {
                            left.size.height
                        }
                    } else {
                        left.size.height
                    };
                    let width = frame.size.width - left.size.width - right.size.width;
                    return Some(Notch {
                        screen: frame,
                        width: if width > 60.0 && width < frame.size.width / 2.0 {
                            width
                        } else {
                            200.0
                        },
                        height,
                        floating: false,
                    });
                }
            }
            // On a notchless screen, use a 300pt-wide strip the height of
            // the menu bar — the morph starts here and the card floats below.
            let visible: CGRect = msg_send![screen, visibleFrame];
            let menubar =
                (frame.origin.y + frame.size.height) - (visible.origin.y + visible.size.height);
            Some(Notch {
                screen: frame,
                width: 300.0,
                height: if menubar > 0.0 { menubar } else { 24.0 },
                floating: true,
            })
        }
    }

    /// Above the menu bar (its level is 24) so the card wings sit over it;
    /// on every Space and over fullscreen apps; out of Cmd-Tab cycling.
    pub fn configure(ns_window: *mut c_void) {
        unsafe {
            let Some(w) = (ns_window as *mut AnyObject).as_ref() else {
                return;
            };
            let _: () = msg_send![w, setLevel: 25isize];
            // canJoinAllSpaces | stationary | ignoresCycle | fullScreenAuxiliary
            let behavior: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);
            let _: () = msg_send![w, setCollectionBehavior: behavior];
            let _: () = msg_send![w, setHasShadow: false];
        }
    }

    /// Collapsed (notch/pill strip) and full frames, top-centered on the
    /// screen. The full frame is padded 32pt left/right/bottom beyond the
    /// card so its box-shadow fades inside the window instead of being
    /// hard-clipped at the window edge (visible wedge artifact).
    pub fn frames(n: &Notch, width: f64, height: f64) -> (super::FrameRect, super::FrameRect) {
        let full_w = (width + 64.0).min(n.screen.size.width);
        let full = super::FrameRect {
            x: (n.screen.origin.x + (n.screen.size.width - full_w) / 2.0).round(),
            y: n.screen.origin.y + n.screen.size.height - (height + 32.0),
            w: full_w,
            h: height + 32.0,
        };
        // Keep enough room for the compact content gutters beside a physical
        // camera cutout. On notchless displays the compact capsule stays 300pt.
        let collapsed_w = if n.floating {
            n.width.min(width)
        } else {
            width.max(n.width).min(n.screen.size.width)
        };
        let collapsed = super::FrameRect {
            x: (n.screen.origin.x + (n.screen.size.width - collapsed_w) / 2.0).round(),
            y: n.screen.origin.y + n.screen.size.height - n.height,
            w: collapsed_w,
            h: n.height,
        };
        (collapsed, full)
    }

    pub fn set_frame(ns_window: *mut c_void, f: &super::FrameRect) {
        unsafe {
            let Some(w) = (ns_window as *mut AnyObject).as_ref() else {
                return;
            };
            let frame = CGRect {
                origin: CGPoint { x: f.x, y: f.y },
                size: CGSize {
                    width: f.w,
                    height: f.h,
                },
            };
            let _: () = msg_send![w, setFrame: frame, display: true, animate: false];
        }
    }

    /// Show without taking focus from the app in front.
    pub fn order_front(ns_window: *mut c_void) {
        unsafe {
            let Some(w) = (ns_window as *mut AnyObject).as_ref() else {
                return;
            };
            let _: () = msg_send![w, orderFrontRegardless];
        }
    }

    /// System Reduce Motion setting (Accessibility).
    pub fn reduce_motion() -> bool {
        unsafe {
            let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            let Some(ws) = ws.as_ref() else { return false };
            let has: bool =
                msg_send![ws, respondsToSelector: sel!(accessibilityDisplayShouldReduceMotion)];
            if !has {
                return false;
            }
            let reduce: bool = msg_send![ws, accessibilityDisplayShouldReduceMotion];
            reduce
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, priority: i64, sequence: u64) -> Value {
        json!({"id": id, "priority": priority, "sequence": sequence})
    }

    fn ids(queue: &[Value]) -> Vec<&str> {
        queue.iter().map(|v| v["id"].as_str().unwrap()).collect()
    }

    #[test]
    fn queue_orders_by_priority_then_fifo() {
        let mut queue = vec![
            item("low", 0, 1),
            item("high-late", 10, 4),
            item("high-early", 10, 2),
            item("negative", -5, 3),
            item("low-late", 0, 5),
        ];
        queue.sort_by(queue_order);
        assert_eq!(
            ids(&queue),
            ["high-early", "high-late", "low", "low-late", "negative"]
        );
    }

    #[test]
    fn missing_priority_counts_as_zero() {
        let mut queue = vec![json!({"id": "none", "sequence": 1}), item("pos", 1, 2)];
        queue.sort_by(queue_order);
        assert_eq!(ids(&queue), ["pos", "none"]);
    }

    #[test]
    fn has_activity_checks_active_and_queue() {
        let session = NotchSession {
            active: Some(item("active", 0, 1)),
            queue: vec![item("queued", 0, 2)],
            expanded: true,
        };
        assert!(session.has_activity("active"));
        assert!(session.has_activity("queued"));
        assert!(!session.has_activity("other"));
        assert!(!NotchSession::default().has_activity("active"));
    }

    #[test]
    fn animation_config_defaults() {
        assert_eq!(animation_config(None), (ENTER_MS, EXIT_MS, false));
        assert_eq!(
            animation_config(Some(&Value::Null)),
            (ENTER_MS, EXIT_MS, false)
        );
    }

    #[test]
    fn animation_config_clamps_and_reads_mode() {
        let config = json!({"enterMs": 9_000, "exitMs": 50, "mode": "instant"});
        assert_eq!(animation_config(Some(&config)), (2_000, 50, true));
        let auto = json!({"mode": "auto", "enterMs": 0});
        assert_eq!(animation_config(Some(&auto)), (0, EXIT_MS, false));
    }

    #[test]
    fn animation_config_ignores_invalid_values() {
        let config = json!({"enterMs": -1, "exitMs": "fast", "mode": 3});
        assert_eq!(animation_config(Some(&config)), (ENTER_MS, EXIT_MS, false));
    }
}
