//! Notch banner: a borderless transparent window at the top-center of the
//! main screen, showing a workflow notification as an expanded island.
//! Style is automatic: island over the camera housing on a notched screen,
//! floating card below the menu bar otherwise. Rust
//! picks the screen/style and places the window; the `notch` webview draws
//! the card. Created lazily on first use and kept alive (hidden) afterwards.
//! Only when there is no screen at all do callers fall back to the toast.
//!
//! Integration (Tauri 2, macOS):
//!   1. Copy this file to `src-tauri/src/notch.rs`, declare `mod notch;`.
//!   2. Copy `frontend/notch.html|js|css` into your frontend root.
//!   3. `app.manage(notch::NotchState::default())` in setup, and register
//!      `show_notch_notification`, `notch_latest`, `notch_hide`,
//!      `notch_action` in the invoke handler.
//!   4. Add a capability for the runtime-created `notch` window
//!      (see `capabilities/notch.json` in this repo).
//!   5. From JS: `invoke("show_notch_notification", {title, message, level,
//!      actionLabel, action})`; listen for `notch-action` events carrying
//!      your opaque `action` value. On non-macOS / no screen it errors —
//!      fall back to your own toast/notification path.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub(crate) const LABEL: &str = "notch";

/// Card width in points (never narrower than the notch itself).
const CARD_W: f64 = 400.0;
/// Window height below the notch area (title + message + buttons).
const CARD_EXTRA_H: f64 = 118.0;
/// How long the island stays up before the Rust timer hides it.
const SHOW_MS: u64 = 6000;
/// Entrance morph duration (card enter, Corporate 200-350ms).
const ENTER_MS: u64 = 300;
/// Exit morph duration (~70% of entrance, ease-in).
/// Floating exit: time allowed for the CSS fly-out before Rust hides.
const FLY_OUT_MS: u64 = 400;
const EXIT_MS: u64 = 210;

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
    floating: bool,
}

#[derive(Default)]
pub(crate) struct NotchState {
    gen: AtomicU64,
    latest: Mutex<Option<Value>>,
    placed: Mutex<Option<Placed>>,
}

/// Runs `f` on the main thread (AppKit) and waits for it. Only from a
/// command running off it (async commands run on the async runtime).
fn on_main<R: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce(&AppHandle) -> R + Send + 'static,
) -> Result<R, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(f(&handle));
    })
    .map_err(|e| e.to_string())?;
    rx.recv().map_err(|e| e.to_string())
}

fn hide_window(app: &AppHandle) {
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
fn animate_frame(app: &AppHandle, from: FrameRect, to: FrameRect, dur_ms: u64, gen: u64, ease_in: bool, hide_at_end: bool) {
    let handle = app.clone();
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        loop {
            if handle.state::<NotchState>().gen.load(Ordering::SeqCst) != gen {
                return;
            }
            let t = (start.elapsed().as_millis() as f64 / dur_ms.max(1) as f64).min(1.0);
            let e = if ease_in { t * t * t } else { 1.0 - (1.0 - t).powi(3) };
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
fn shrink_and_hide(app: &AppHandle, gen_after: u64) {
    #[cfg(target_os = "macos")]
    {
        let placed = app.state::<NotchState>().placed.lock().ok().and_then(|p| *p);
        if let Some(p) = placed {
            if !p.reduce_motion && p.floating {
                // The card flies up in CSS (JS adds .leaving on dismiss and
                // just before the show timer ends); Rust only waits it out.
                let timer_app = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(FLY_OUT_MS));
                    if timer_app.state::<NotchState>().gen.load(Ordering::SeqCst) == gen_after {
                        let hide_app = timer_app.clone();
                        let _ = timer_app.run_on_main_thread(move || hide_window(&hide_app));
                    }
                });
                return;
            }
            if !p.reduce_motion {
                animate_frame(app, p.full, p.collapsed, EXIT_MS, gen_after, true, true);
                return;
            }
        }
    }
    hide_window(app);
}

fn start_hide_timer(app: &AppHandle, state_gen: u64) {
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(SHOW_MS));
        let state = handle.state::<NotchState>();
        if state.gen.load(Ordering::SeqCst) != state_gen {
            return; // superseded or dismissed already
        }
        if let Ok(mut latest) = state.latest.lock() {
            let ours = latest.as_ref().and_then(|v| v.get("gen")).and_then(Value::as_u64) == Some(state_gen);
            if ours {
                *latest = None;
            }
        }
        let after = state.gen.fetch_add(1, Ordering::SeqCst) + 1;
        shrink_and_hide(&handle, after);
    });
}

/// Show one notification at the top of the picked screen (notch island or
/// notchless pill). Errs only when there is no screen (or no webview), so
/// the caller can fall back to the toast.
#[tauri::command]
pub(crate) async fn show_notch_notification(
    app: AppHandle,
    state: tauri::State<'_, NotchState>,
    title: String,
    message: String,
    level: Option<String>,
    action_label: Option<String>,
    action: Option<Value>,
) -> Result<Value, String> {
    let payload_base = (title, message, level, action_label, action);
    let gen = state.gen.fetch_add(1, Ordering::SeqCst) + 1;
    let (notch_h, floating) = on_main(&app, move |app| {
        #[cfg(target_os = "macos")]
        {
            let notch = native::find().ok_or_else(|| "no screen available".to_string())?;
            let window = ensure_window(app)?;
            let ns = window.ns_window().map_err(|e| e.to_string())?;
            native::configure(ns);
            let width = CARD_W.max(notch.width);
            let height = notch.height + CARD_EXTRA_H;
            let (collapsed, full) = native::frames(&notch, width, height);
            let reduce_motion = native::reduce_motion();
            // Island: snap to the collapsed pill (only the black strip
            // shows, so no stale content flashes), then morph out.
            // Floating: place full-size at once — the card flies in via
            // CSS transform inside the transparent window.
            if reduce_motion || notch.floating {
                native::set_frame(ns, &full);
                native::order_front(ns);
            } else {
                native::set_frame(ns, &collapsed);
                native::order_front(ns);
                animate_frame(app, collapsed, full, ENTER_MS, gen, false, false);
            }
            if let Ok(mut placed) = app.state::<NotchState>().placed.lock() {
                *placed = Some(Placed { collapsed, full, reduce_motion, floating: notch.floating });
            }
            Ok::<(f64, bool), String>((notch.height, notch.floating))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = app;
            let _ = payload_base;
            Err("notch notifications are macOS only".to_string())
        }
    })??;

    let (title, message, level, action_label, action) = payload_base;
    let payload = json!({
        "gen": gen,
        "title": title,
        "message": message,
        "level": level.unwrap_or_default(),
        "actionLabel": action_label.unwrap_or_default(),
        "action": action.unwrap_or(Value::Null),
        "notchHeight": notch_h,
        "floating": floating,
        "showMs": SHOW_MS,
    });
    if let Ok(mut latest) = state.latest.lock() {
        *latest = Some(payload.clone());
    }
    let _ = app.emit_to(LABEL, "notch-show", payload);
    start_hide_timer(&app, gen);
    Ok(json!({"shown": true, "gen": gen}))
}

/// The notch webview pulls this on load (the emit above can race its
/// listener registration when the window is first created).
#[tauri::command]
pub(crate) fn notch_latest(state: tauri::State<'_, NotchState>) -> Option<Value> {
    state.latest.lock().ok().and_then(|l| l.clone())
}

#[tauri::command]
pub(crate) fn notch_hide(app: AppHandle, state: tauri::State<'_, NotchState>) {
    let after = state.gen.fetch_add(1, Ordering::SeqCst) + 1;
    shrink_and_hide(&app, after);
}

/// Action button in the island: shrink away and emit `notch-action` with
/// the shown payload's opaque `action` value. Host apps listen and react
/// (e.g. bring their window forward and deep-link).
#[tauri::command]
pub(crate) fn notch_action(app: AppHandle, state: tauri::State<'_, NotchState>) {
    let action = state
        .latest
        .lock()
        .ok()
        .and_then(|l| l.as_ref().and_then(|v| v.get("action")).cloned())
        .unwrap_or(Value::Null);
    let after = state.gen.fetch_add(1, Ordering::SeqCst) + 1;
    shrink_and_hide(&app, after);
    let _ = app.emit("notch-action", json!({"action": action}));
}

/// Creates the (hidden) window on first use. Main thread only.
#[cfg(target_os = "macos")]
fn ensure_window(app: &AppHandle) -> Result<tauri::WebviewWindow, String> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Ok(w);
    }
    WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("notch.html".into()))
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
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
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
        const ENCODING: Encoding =
            Encoding::Struct("NSEdgeInsets", &[f64::ENCODING, f64::ENCODING, f64::ENCODING]);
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
                    let has_insets: bool = msg_send![screen, respondsToSelector: sel!(safeAreaInsets)];
                    let height = if has_insets {
                        let insets: NSEdgeInsets = msg_send![screen, safeAreaInsets];
                        if insets.top > 0.0 { insets.top } else { left.size.height }
                    } else {
                        left.size.height
                    };
                    let width = frame.size.width - left.size.width - right.size.width;
                    return Some(Notch {
                        screen: frame,
                        width: if width > 60.0 && width < frame.size.width / 2.0 { width } else { 200.0 },
                        height,
                        floating: false,
                    });
                }
            }
            // On a notchless screen, use a 300pt-wide strip the height of
            // the menu bar — the morph starts here and the card floats below.
            let visible: CGRect = msg_send![screen, visibleFrame];
            let menubar = (frame.origin.y + frame.size.height) - (visible.origin.y + visible.size.height);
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
            let Some(w) = (ns_window as *mut AnyObject).as_ref() else { return };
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
        let collapsed_w = if n.width > 0.0 { n.width.min(width) } else { width };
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
            let Some(w) = (ns_window as *mut AnyObject).as_ref() else { return };
            let frame = CGRect {
                origin: CGPoint { x: f.x, y: f.y },
                size: CGSize { width: f.w, height: f.h },
            };
            let _: () = msg_send![w, setFrame: frame, display: true, animate: false];
        }
    }

    /// Show without taking focus from the app in front.
    pub fn order_front(ns_window: *mut c_void) {
        unsafe {
            let Some(w) = (ns_window as *mut AnyObject).as_ref() else { return };
            let _: () = msg_send![w, orderFrontRegardless];
        }
    }

    /// System Reduce Motion setting (Accessibility).
    pub fn reduce_motion() -> bool {
        unsafe {
            let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
            let Some(ws) = ws.as_ref() else { return false };
            let has: bool = msg_send![ws, respondsToSelector: sel!(accessibilityDisplayShouldReduceMotion)];
            if !has {
                return false;
            }
            let reduce: bool = msg_send![ws, accessibilityDisplayShouldReduceMotion];
            reduce
        }
    }
}
