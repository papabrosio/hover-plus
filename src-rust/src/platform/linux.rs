//! Linux desktop adapter: AT-SPI2 for reading the active window and the
//! xdg-desktop-portal RemoteDesktop/ScreenCast/Screenshot interfaces for
//! input and pixels. Built and tested against KDE Plasma Wayland; the same
//! portals exist on GNOME and wlroots desktops with varying fidelity.
//!
//! Honest limits, by design:
//! - Wayland gives an ordinary application no way to observe physical
//!   mouse/keyboard input, so there is NO takeover detection here and
//!   `takeover_monitor` stays false. Stop still works three ways: the
//!   in-app stop (the Interlock ticket is checked before and during every
//!   dispatch), stopping the share from KDE's sharing indicator (the portal
//!   session `Closed` signal stops the run), and a GlobalShortcuts-portal
//!   "stop" action the user can bind in System Settings.
//! - Input needs one portal consent dialog per app run (persist_mode 0).
//!   The dialog appears on the first input dispatch, never from a
//!   permissions poll. A declined dialog is latched briefly so a run cannot
//!   re-prompt in a loop.
//! - AT-SPI extents are supposed to be screen coordinates, but some
//!   Wayland toolkits report window-relative geometry because the client
//!   does not know where the compositor placed it. Clicks therefore prefer
//!   the AT-SPI Action interface (no coordinates at all) and only fall back
//!   to portal pointer motion, whose absolute coordinates are mapped
//!   through the ScreenCast stream the user approved.
//!
//! `zbus` is used directly instead of `ashpd`/`atspi`: the portal and
//! AT-SPI calls needed here are a small, stable subset, and one blocking
//! D-Bus dependency keeps the Linux build free of extra async runtimes.

use super::*;
use anyhow::{anyhow, bail, Context};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const DECLINE_COOLDOWN: Duration = Duration::from_secs(8);

pub struct Native;

/// Locale territory ("US" from en_US.UTF-8) for region-gated navigation.
pub(crate) fn region() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find_map(|v| territory(&v))
        .unwrap_or_default()
}

fn territory(locale: &str) -> Option<String> {
    let (_, rest) = locale.split_once('_')?;
    let code: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    (code.len() == 2).then(|| code.to_ascii_uppercase())
}

// ---------------------------------------------------------------------------
// Shared state. `Native` is a unit struct constructed in several places, so
// the adapter state lives in process-wide statics, like the macOS monitor.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Probe {
    session_bus: bool,
    atspi: bool,
    remote_desktop: bool,
    screencast: bool,
    screenshot: bool,
    global_shortcuts: bool,
}

#[derive(Default)]
struct Shared {
    probe: Option<(Instant, Probe)>,
    declined_at: Option<Instant>,
    screenshot_declined_at: Option<Instant>,
    monitor_lock: Option<Arc<Interlock>>,
    stop_shortcut: Option<String>,
    stop_shortcut_error: Option<String>,
    last_window: Option<WindowRef>,
}

fn shared() -> &'static Mutex<Shared> {
    static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
    SHARED.get_or_init(|| Mutex::new(Shared::default()))
}

#[derive(Default)]
struct Conns {
    session: Option<Connection>,
    atspi: Option<Connection>,
}

fn conns() -> &'static Mutex<Conns> {
    static CONNS: OnceLock<Mutex<Conns>> = OnceLock::new();
    CONNS.get_or_init(|| Mutex::new(Conns::default()))
}

#[derive(Clone, Debug)]
struct StreamInfo {
    node: u32,
    position: (i32, i32),
    size: (i32, i32),
}

struct PortalSession {
    conn: Connection,
    handle: OwnedObjectPath,
    devices: u32,
    stream: Option<StreamInfo>,
}

fn session_slot() -> &'static Mutex<Option<PortalSession>> {
    static SESSION: OnceLock<Mutex<Option<PortalSession>>> = OnceLock::new();
    SESSION.get_or_init(|| Mutex::new(None))
}

fn session_active() -> bool {
    match session_slot().try_lock() {
        Ok(slot) => slot.is_some(),
        // Locked means a dispatch is creating or using the session.
        Err(_) => true,
    }
}

// ---------------------------------------------------------------------------
// D-Bus plumbing
// ---------------------------------------------------------------------------

/// Test-only session-bus override so the fake-portal test can run against
/// a private dbus-daemon without mutating process environment.
#[cfg(test)]
static TEST_BUS: Mutex<Option<String>> = Mutex::new(None);

fn session_conn() -> Result<Connection> {
    let mut guard = conns().lock().unwrap();
    if let Some(conn) = &guard.session {
        return Ok(conn.clone());
    }
    #[cfg(test)]
    if let Some(address) = TEST_BUS.lock().unwrap().clone() {
        let conn = zbus::blocking::connection::Builder::address(address.as_str())
            .and_then(|b| b.method_timeout(Duration::from_secs(5)).build())
            .map_err(|e| anyhow!("test bus: {e}"))?;
        guard.session = Some(conn.clone());
        return Ok(conn);
    }
    let conn = zbus::blocking::connection::Builder::session()
        .and_then(|b| b.method_timeout(Duration::from_secs(5)).build())
        .map_err(|e| {
            anyhow!(
                "No D-Bus session bus is reachable ({e}). Hover's Linux desktop control needs a logged-in desktop session."
            )
        })?;
    guard.session = Some(conn.clone());
    Ok(conn)
}

fn atspi_conn() -> Result<Connection> {
    {
        let guard = conns().lock().unwrap();
        if let Some(conn) = &guard.atspi {
            return Ok(conn.clone());
        }
    }
    let session = session_conn()?;
    let address: String = call(
        &session,
        "org.a11y.Bus",
        "/org/a11y/bus",
        "org.a11y.Bus",
        "GetAddress",
        &(),
    )
    .map_err(|e| {
        anyhow!(
            "The AT-SPI accessibility bus is not available ({e}). Install at-spi2-core, turn on accessibility in your desktop settings (KDE: System Settings → Accessibility; Qt apps may also need QT_ACCESSIBILITY=1), then log in again."
        )
    })?;
    let conn = zbus::blocking::connection::Builder::address(address.as_str())
        .and_then(|b| b.method_timeout(Duration::from_secs(6)).build())
        .map_err(|e| anyhow!("Could not connect to the AT-SPI accessibility bus: {e}"))?;
    conns().lock().unwrap().atspi = Some(conn.clone());
    Ok(conn)
}

fn forget_atspi() {
    conns().lock().unwrap().atspi = None;
}

/// One blocking method call, deserialized. Errors keep the D-Bus error name
/// so callers can tell "interface missing" from "declined".
fn call<T, B>(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
    method: &str,
    body: &B,
) -> Result<T>
where
    T: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let msg = conn
        .call_method(Some(dest), path, Some(iface), method, body)
        .map_err(|e| anyhow!("{e}"))?;
    msg.body()
        .deserialize::<T>()
        .map_err(|e| anyhow!("Unexpected reply from {iface}.{method}: {e}"))
}

fn call_unit<B>(
    conn: &Connection,
    dest: &str,
    path: &str,
    iface: &str,
    method: &str,
    body: &B,
) -> Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    conn.call_method(Some(dest), path, Some(iface), method, body)
        .map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

type Vardict = HashMap<String, Value<'static>>;
type Results = HashMap<String, OwnedValue>;

fn vardict(pairs: &[(&str, Value<'static>)]) -> Vardict {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

fn result_u32(results: &Results, key: &str) -> Option<u32> {
    results.get(key).and_then(|v| u32::try_from(v).ok())
}

fn owned_string(value: &OwnedValue) -> Option<String> {
    match &**value {
        Value::Str(text) => Some(text.to_string()),
        Value::ObjectPath(path) => Some(path.to_string()),
        _ => None,
    }
}

fn result_string(results: &Results, key: &str) -> Option<String> {
    results.get(key).and_then(owned_string)
}

fn next_token(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    format!(
        "hover_{prefix}_{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// The request object path the portal will use, so the Response signal can
/// be subscribed before the method call that may answer immediately.
fn request_path(conn: &Connection, token: &str) -> Result<String> {
    let unique = conn
        .unique_name()
        .ok_or_else(|| anyhow!("The D-Bus connection has no unique name"))?
        .to_string();
    Ok(format!(
        "/org/freedesktop/portal/desktop/request/{}/{token}",
        unique.trim_start_matches(':').replace('.', "_")
    ))
}

enum PortalReply {
    Ok(Results),
    Cancelled,
    Failed,
}

/// Call a portal method that answers through a Request Response signal.
/// `still_wanted` is polled while waiting (the Interlock ticket during
/// dispatch); returning false closes the request and errors as stopped.
fn portal_request<B>(
    conn: &Connection,
    iface: &str,
    method: &str,
    token: &str,
    body: &B,
    timeout: Duration,
    still_wanted: &dyn Fn() -> bool,
) -> Result<PortalReply>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let path = request_path(conn, token)?;
    let proxy = Proxy::new(
        conn,
        PORTAL_DEST,
        path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .map_err(|e| anyhow!("{e}"))?;
    let mut signals = proxy
        .receive_signal("Response")
        .map_err(|e| anyhow!("{e}"))?;
    let (tx, rx) = mpsc::channel::<(u32, Results)>();
    std::thread::spawn(move || {
        if let Some(msg) = signals.next() {
            if let Ok(reply) = msg.body().deserialize::<(u32, Results)>() {
                let _ = tx.send(reply);
            }
        }
    });
    let handle: OwnedObjectPath = call(conn, PORTAL_DEST, PORTAL_PATH, iface, method, body)?;
    let deadline = Instant::now() + timeout;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok((0, results)) => return Ok(PortalReply::Ok(results)),
            Ok((1, _)) => return Ok(PortalReply::Cancelled),
            Ok(_) => return Ok(PortalReply::Failed),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                bail!("The desktop portal closed the {method} request without answering")
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !still_wanted() {
                    let _ = call_unit(
                        conn,
                        PORTAL_DEST,
                        handle.as_str(),
                        "org.freedesktop.portal.Request",
                        "Close",
                        &(),
                    );
                    bail!("Stopped or paused");
                }
                if Instant::now() >= deadline {
                    let _ = call_unit(
                        conn,
                        PORTAL_DEST,
                        handle.as_str(),
                        "org.freedesktop.portal.Request",
                        "Close",
                        &(),
                    );
                    bail!(
                        "The desktop portal did not answer {method} in time. If a permission dialog is open, approve or dismiss it, then try again."
                    );
                }
            }
        }
    }
}

fn probe() -> Probe {
    if let Some((at, cached)) = shared().lock().unwrap().probe {
        if at.elapsed() < Duration::from_millis(2000) {
            return cached;
        }
    }
    let found = probe_now();
    shared().lock().unwrap().probe = Some((Instant::now(), found));
    found
}

fn probe_now() -> Probe {
    let Ok(conn) = session_conn() else {
        return Probe::default();
    };
    let version = |iface: &str| -> bool {
        call::<OwnedValue, _>(
            &conn,
            PORTAL_DEST,
            PORTAL_PATH,
            "org.freedesktop.DBus.Properties",
            "Get",
            &(iface, "version"),
        )
        .is_ok()
    };
    Probe {
        session_bus: true,
        atspi: call::<String, _>(
            &conn,
            "org.a11y.Bus",
            "/org/a11y/bus",
            "org.a11y.Bus",
            "GetAddress",
            &(),
        )
        .is_ok(),
        remote_desktop: version("org.freedesktop.portal.RemoteDesktop"),
        screencast: version("org.freedesktop.portal.ScreenCast"),
        screenshot: version("org.freedesktop.portal.Screenshot"),
        global_shortcuts: version("org.freedesktop.portal.GlobalShortcuts"),
    }
}

const NO_ATSPI: &str = "Hover cannot read other windows: the AT-SPI accessibility bus is not answering. Install at-spi2-core, turn on accessibility (KDE: System Settings → Accessibility; Qt apps may need QT_ACCESSIBILITY=1 in the session environment), then log in again and retry.";
const NO_PORTAL: &str = "Hover cannot send clicks or keys: the RemoteDesktop portal is not available. Install xdg-desktop-portal and xdg-desktop-portal-kde (KDE Plasma), log in again, then retry. On the first attempt KDE shows a dialog asking to share your screen and allow remote control — approve it.";
const DECLINED: &str = "Remote control was not approved, so Hover sent no input. Try again and approve the KDE dialog that asks to share your screen and allow remote control (choose your main display, and allow both keyboard and pointer). If no dialog appears, check KDE's sharing indicator in the system tray.";

// ---------------------------------------------------------------------------
// AT-SPI tree reading
// ---------------------------------------------------------------------------

mod role {
    pub const ALERT: u32 = 2;
    pub const CHECK_BOX: u32 = 7;
    pub const CHECK_MENU_ITEM: u32 = 8;
    pub const COMBO_BOX: u32 = 11;
    pub const DIALOG: u32 = 16;
    pub const FILE_CHOOSER: u32 = 19;
    pub const FRAME: u32 = 23;
    pub const LABEL: u32 = 29;
    pub const LIST_ITEM: u32 = 32;
    pub const MENU: u32 = 33;
    pub const MENU_ITEM: u32 = 35;
    pub const PAGE_TAB: u32 = 37;
    pub const PASSWORD_TEXT: u32 = 40;
    pub const PUSH_BUTTON: u32 = 43;
    pub const RADIO_BUTTON: u32 = 44;
    pub const RADIO_MENU_ITEM: u32 = 45;
    pub const SLIDER: u32 = 51;
    pub const SPIN_BUTTON: u32 = 52;
    pub const TABLE_CELL: u32 = 56;
    pub const TERMINAL: u32 = 60;
    pub const TEXT: u32 = 61;
    pub const TOGGLE_BUTTON: u32 = 62;
    pub const WINDOW: u32 = 69;
    pub const PARAGRAPH: u32 = 73;
    pub const EDITBAR: u32 = 77;
    pub const ENTRY: u32 = 79;
    pub const DOCUMENT_FRAME: u32 = 82;
    pub const HEADING: u32 = 83;
    pub const LINK: u32 = 88;
    pub const TREE_ITEM: u32 = 91;
    pub const DOCUMENT_WEB: u32 = 95;
    pub const STATIC: u32 = 116;
    pub const SWITCH: u32 = 130;
}

mod state {
    pub const ACTIVE: u32 = 1;
    pub const EDITABLE: u32 = 7;
    pub const ENABLED: u32 = 8;
    pub const FOCUSED: u32 = 12;
    pub const ICONIFIED: u32 = 15;
    pub const SENSITIVE: u32 = 24;
    pub const SHOWING: u32 = 25;
    pub const VISIBLE: u32 = 30;
}

/// GetState returns a bitfield split over u32 words: state n is bit n%32 of
/// word n/32.
fn has_state(states: &[u32], state: u32) -> bool {
    states
        .get((state / 32) as usize)
        .is_some_and(|word| word & (1u32 << (state % 32)) != 0)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ObjRef {
    bus: String,
    path: String,
}

#[derive(Clone, Debug)]
struct Node {
    obj: ObjRef,
    parent: Option<ObjRef>,
    interfaces: Vec<String>,
    name: String,
    description: String,
    role: u32,
    states: Vec<u32>,
}

impl Node {
    fn has(&self, state: u32) -> bool {
        has_state(&self.states, state)
    }
    fn is_window(&self) -> bool {
        matches!(
            self.role,
            role::FRAME | role::DIALOG | role::WINDOW | role::ALERT | role::FILE_CHOOSER
        )
    }
    fn label(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return short(name, 420);
        }
        let description = self.description.trim();
        if !description.is_empty() {
            return short(description, 420);
        }
        match self.role {
            role::PUSH_BUTTON | role::TOGGLE_BUTTON | role::SWITCH => "Button",
            role::LINK => "Link",
            role::ENTRY | role::EDITBAR | role::TEXT => "Text field",
            role::PASSWORD_TEXT => "Password field",
            role::CHECK_BOX => "Check box",
            role::RADIO_BUTTON => "Radio button",
            role::COMBO_BOX => "Drop-down",
            role::MENU | role::MENU_ITEM => "Menu item",
            role::PAGE_TAB => "Tab",
            role::TERMINAL => "Terminal",
            _ => "Control",
        }
        .into()
    }
}

type CacheItem = (
    (String, OwnedObjectPath),
    (String, OwnedObjectPath),
    (String, OwnedObjectPath),
    i32,
    i32,
    Vec<String>,
    String,
    u32,
    String,
    Vec<u32>,
);

fn obj_ref(pair: (String, OwnedObjectPath)) -> ObjRef {
    ObjRef {
        bus: pair.0,
        path: pair.1.to_string(),
    }
}

/// One application's nodes via the bulk Cache interface. Qt builds with the
/// pre-2015 cache signature fail here and fall back to walking.
fn cache_nodes(conn: &Connection, app: &ObjRef) -> Result<Vec<Node>> {
    let items: Vec<CacheItem> = call(
        conn,
        &app.bus,
        &app.path,
        "org.a11y.atspi.Cache",
        "GetItems",
        &(),
    )?;
    Ok(items
        .into_iter()
        .take(30_000)
        .map(
            |(
                obj,
                _app,
                parent,
                _index,
                _children,
                interfaces,
                name,
                role,
                description,
                states,
            )| {
                let parent = obj_ref(parent);
                Node {
                    obj: obj_ref(obj),
                    parent: (!parent.path.is_empty() && parent.path != "/org/a11y/atspi/null")
                        .then_some(parent),
                    interfaces,
                    name,
                    description,
                    role,
                    states,
                }
            },
        )
        .collect())
}

fn node_property(conn: &Connection, obj: &ObjRef, name: &str) -> Option<OwnedValue> {
    call::<OwnedValue, _>(
        conn,
        &obj.bus,
        &obj.path,
        "org.freedesktop.DBus.Properties",
        "Get",
        &("org.a11y.atspi.Accessible", name),
    )
    .ok()
}

fn read_node(conn: &Connection, obj: &ObjRef, parent: Option<ObjRef>) -> Result<Node> {
    let role: u32 = call(
        conn,
        &obj.bus,
        &obj.path,
        "org.a11y.atspi.Accessible",
        "GetRole",
        &(),
    )?;
    let states: Vec<u32> = call(
        conn,
        &obj.bus,
        &obj.path,
        "org.a11y.atspi.Accessible",
        "GetState",
        &(),
    )
    .unwrap_or_default();
    let interfaces: Vec<String> = call(
        conn,
        &obj.bus,
        &obj.path,
        "org.a11y.atspi.Accessible",
        "GetInterfaces",
        &(),
    )
    .unwrap_or_default();
    let name = node_property(conn, obj, "Name")
        .and_then(|v| owned_string(&v))
        .unwrap_or_default();
    let description = node_property(conn, obj, "Description")
        .and_then(|v| owned_string(&v))
        .unwrap_or_default();
    Ok(Node {
        obj: obj.clone(),
        parent,
        interfaces,
        name,
        description,
        role,
        states,
    })
}

fn children(conn: &Connection, obj: &ObjRef) -> Vec<ObjRef> {
    call::<Vec<(String, OwnedObjectPath)>, _>(
        conn,
        &obj.bus,
        &obj.path,
        "org.a11y.atspi.Accessible",
        "GetChildren",
        &(),
    )
    .unwrap_or_default()
    .into_iter()
    .map(obj_ref)
    .collect()
}

/// Depth-first walk with hard caps; used when Cache is unavailable and to
/// read one window's subtree.
fn walk_nodes(conn: &Connection, root: &ObjRef, budget: Duration) -> Vec<Node> {
    let started = Instant::now();
    let mut out = Vec::new();
    let mut stack: Vec<(ObjRef, Option<ObjRef>, usize)> = vec![(root.clone(), None, 0)];
    let mut seen: HashSet<ObjRef> = HashSet::new();
    while let Some((obj, parent, depth)) = stack.pop() {
        if out.len() >= 3000 || started.elapsed() > budget {
            break;
        }
        if !seen.insert(obj.clone()) {
            continue;
        }
        let Ok(node) = read_node(conn, &obj, parent) else {
            continue;
        };
        if depth < 48 {
            for child in children(conn, &obj).into_iter().rev() {
                stack.push((child, Some(obj.clone()), depth + 1));
            }
        }
        out.push(node);
    }
    out
}

fn extents(conn: &Connection, obj: &ObjRef, coord_type: u32) -> Option<Rect> {
    let (x, y, w, h): (i32, i32, i32, i32) = call(
        conn,
        &obj.bus,
        &obj.path,
        "org.a11y.atspi.Component",
        "GetExtents",
        &(coord_type,),
    )
    .ok()?;
    // Unmapped components report i32::MIN origins; treat as no geometry.
    if x == i32::MIN || y == i32::MIN {
        return None;
    }
    let rect = Rect {
        x: x as f64,
        y: y as f64,
        w: w as f64,
        h: h as f64,
    };
    rect.valid().then_some(rect)
}

/// Screen extents, falling back to window-relative extents offset by the
/// window origin. Some Wayland toolkits only populate the latter.
fn node_rect(conn: &Connection, node: &Node, window: Rect) -> Option<Rect> {
    if let Some(rect) = extents(conn, &node.obj, 0) {
        // A (0,0) screen origin with a smaller-than-window size usually
        // means the toolkit reported window-relative geometry as screen
        // geometry. Prefer the explicit window-relative reading then.
        let looks_relative = rect.x == 0.0
            && rect.y == 0.0
            && (window.x != 0.0 || window.y != 0.0)
            && rect.w <= window.w
            && rect.h <= window.h;
        if !looks_relative {
            return Some(rect);
        }
    }
    extents(conn, &node.obj, 1).map(|r| Rect {
        x: window.x + r.x,
        y: window.y + r.y,
        ..r
    })
}

fn pid_of(conn: &Connection, bus_name: &str) -> u32 {
    call::<u32, _>(
        conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetConnectionUnixProcessID",
        &(bus_name,),
    )
    .unwrap_or(0)
}

#[derive(Clone, Debug)]
struct WindowRef {
    obj: ObjRef,
    app_name: String,
    pid: u32,
    title: String,
    bounds: Rect,
    active: bool,
}

impl WindowRef {
    fn info(&self) -> WindowInfo {
        WindowInfo {
            id: window_id(&self.obj),
            pid: self.pid,
            app: self.app_name.clone(),
            title: self.title.clone(),
            bounds: self.bounds,
        }
    }
}

fn window_id(obj: &ObjRef) -> u64 {
    // Stable per (bus name, object path) for the life of the application.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in obj.bus.bytes().chain(obj.path.bytes()) {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash.max(1)
}

struct Scan {
    window: WindowRef,
    nodes: Vec<Node>,
    partial: bool,
}

/// Pick the window to read/control: the active one, else the last window
/// Hover used if it is still showing (the widget itself is excluded, so a
/// run started from Hover still targets the app behind it), else the
/// largest showing window. Returns that application's nodes with it.
fn scan(prefer: Option<&WindowRef>) -> Result<Scan> {
    let conn = atspi_conn()?;
    let result = scan_on(&conn, prefer);
    if result.is_err() {
        // A stale cached connection (accessibility bus restarted) should
        // not poison every later attempt.
        forget_atspi();
    }
    result
}

fn scan_on(conn: &Connection, prefer: Option<&WindowRef>) -> Result<Scan> {
    let registry = ObjRef {
        bus: "org.a11y.atspi.Registry".into(),
        path: "/org/a11y/atspi/accessible/root".into(),
    };
    let apps = children(conn, &registry);
    ensure!(
        !apps.is_empty(),
        "No accessible applications are registered. Bring the window you want to control to the front; if it never appears, the app may not expose accessibility (Chromium/Electron may need --force-renderer-accessibility, Qt apps QT_ACCESSIBILITY=1)."
    );
    let own_pid = std::process::id();
    let mut best: Option<(i64, WindowRef, Vec<Node>, bool)> = None;
    for app in &apps {
        let pid = pid_of(conn, &app.bus);
        if pid == own_pid {
            continue;
        }
        let app_name = node_property(conn, app, "Name")
            .and_then(|v| owned_string(&v))
            .unwrap_or_default();
        let (nodes, partial) = match cache_nodes(conn, app) {
            Ok(nodes) if !nodes.is_empty() => (nodes, false),
            _ => {
                // Walk only the top level here; the chosen window's subtree
                // is walked after selection.
                let mut top = Vec::new();
                for child in children(conn, app) {
                    if let Ok(node) = read_node(conn, &child, Some(app.clone())) {
                        top.push(node);
                    }
                }
                (top, true)
            }
        };
        for node in nodes.iter().filter(|n| n.is_window()) {
            if node.has(state::ICONIFIED) {
                continue;
            }
            let active = node.has(state::ACTIVE);
            let showing = node.has(state::SHOWING) || node.has(state::VISIBLE);
            if !active && !showing {
                continue;
            }
            let Some(bounds) = extents(conn, &node.obj, 0)
                .or_else(|| extents(conn, &node.obj, 1))
                .filter(|r| r.w > 96.0 && r.h > 60.0)
            else {
                continue;
            };
            let mut score = (bounds.w * bounds.h / 10_000.0) as i64;
            if active {
                score += 1_000_000;
            }
            if showing {
                score += 10_000;
            }
            if prefer.is_some_and(|p| p.obj == node.obj) && !active {
                // Only a tie-breaker behind any genuinely active window.
                score += 500_000;
            }
            let candidate = WindowRef {
                obj: node.obj.clone(),
                app_name: app_name.clone(),
                pid,
                title: node.name.clone(),
                bounds,
                active,
            };
            if best.as_ref().is_none_or(|(s, ..)| score > *s) {
                best = Some((score, candidate, nodes.clone(), partial));
            }
        }
    }
    let (_, window, mut nodes, partial) = best.ok_or_else(|| {
        anyhow!(
            "No accessible window found. Bring the window you want to control to the front; if it never appears, the app may not expose accessibility (Chromium/Electron may need --force-renderer-accessibility, Qt apps QT_ACCESSIBILITY=1)."
        )
    })?;
    if partial {
        // Cache was unavailable: walk the chosen window now.
        nodes = walk_nodes(conn, &window.obj, Duration::from_millis(1200));
    } else {
        // Keep only the chosen window's subtree.
        let mut keep: HashSet<ObjRef> = HashSet::from([window.obj.clone()]);
        let mut grew = true;
        while grew {
            grew = false;
            for node in &nodes {
                if node.parent.as_ref().is_some_and(|p| keep.contains(p))
                    && keep.insert(node.obj.clone())
                {
                    grew = true;
                }
            }
        }
        nodes.retain(|n| keep.contains(&n.obj));
    }
    shared().lock().unwrap().last_window = Some(window.clone());
    Ok(Scan {
        window,
        nodes,
        partial,
    })
}

fn editable_role(node: &Node) -> bool {
    node.role != role::PASSWORD_TEXT
        && (matches!(node.role, role::ENTRY | role::EDITBAR)
            || (node.role == role::TEXT && node.has(state::EDITABLE))
            || node.role == role::TERMINAL)
}

fn interactive_role(node: &Node) -> bool {
    matches!(
        node.role,
        role::PUSH_BUTTON
            | role::TOGGLE_BUTTON
            | role::SWITCH
            | role::CHECK_BOX
            | role::RADIO_BUTTON
            | role::LINK
            | role::MENU
            | role::MENU_ITEM
            | role::CHECK_MENU_ITEM
            | role::RADIO_MENU_ITEM
            | role::PAGE_TAB
            | role::LIST_ITEM
            | role::TREE_ITEM
            | role::TABLE_CELL
            | role::COMBO_BOX
            | role::SLIDER
            | role::SPIN_BUTTON
    )
}

fn frame_from_scan(conn: &Connection, scan: &Scan) -> Frame {
    let started = Instant::now();
    let window = scan.window.info();
    let mut frame = Frame {
        window: window.clone(),
        source: "AT-SPI".into(),
        ..Default::default()
    };
    if scan.partial {
        frame.source.push_str(" (partial)");
    }
    let mut seen: HashSet<(String, i64, i64, i64, i64)> = HashSet::new();
    for node in &scan.nodes {
        if node.obj == scan.window.obj {
            continue;
        }
        if node.has(state::ICONIFIED) {
            continue;
        }
        let protected = node.role == role::PASSWORD_TEXT;
        if protected {
            // Same rule as the other adapters: a password field on screen
            // restricts the whole frame. Its value is never read.
            frame.restricted = true;
        }
        let editable = editable_role(node);
        let interactive = interactive_role(node);
        let textual = matches!(
            node.role,
            role::LABEL | role::HEADING | role::STATIC | role::PARAGRAPH
        ) || (node.role == role::TEXT && !editable);
        if !protected && !editable && !interactive && !textual {
            if matches!(node.role, role::DOCUMENT_FRAME | role::DOCUMENT_WEB)
                && frame.document.is_none()
            {
                frame.document = node_rect(conn, node, window.bounds)
                    .filter(|r| window.bounds.contains(r.center()));
            }
            continue;
        }
        if (interactive || editable)
            && !node.has(state::SENSITIVE)
            && !node.has(state::ENABLED)
            && !protected
        {
            continue;
        }
        let Some(rect) = node_rect(conn, node, window.bounds) else {
            continue;
        };
        if !window.bounds.contains(rect.center()) {
            continue;
        }
        if textual && !interactive && !editable {
            let text = node.name.trim();
            if !text.is_empty() && frame.spans.len() < 400 {
                frame.spans.push(Span {
                    text: short(text, 1600),
                    rect,
                });
            }
            continue;
        }
        if frame.targets.len() >= 600 {
            if !frame.source.contains("(partial)") {
                frame.source.push_str(" (partial)");
            }
            break;
        }
        let label = node.label();
        let key = (
            label.clone(),
            rect.x as i64,
            rect.y as i64,
            rect.w as i64,
            rect.h as i64,
        );
        if !seen.insert(key) {
            continue;
        }
        if editable
            && node.interfaces.iter().any(|i| i == "org.a11y.atspi.Text")
            && frame.field_values.len() < 24
        {
            if let Ok(value) = call::<String, _>(
                conn,
                &node.obj.bus,
                &node.obj.path,
                "org.a11y.atspi.Text",
                "GetText",
                &(0i32, -1i32),
            ) {
                frame.field_values.push(short(&value, 1600));
            }
        }
        frame.targets.push(Target {
            role: if editable || protected {
                "textbox".into()
            } else if node.role == role::LINK {
                "link".into()
            } else {
                "button".into()
            },
            label,
            context: if node.description.trim().is_empty()
                || node.description.trim() == node.name.trim()
            {
                String::new()
            } else {
                short(node.description.trim(), 360)
            },
            rect,
            editable,
            protected,
            ..Default::default()
        });
    }
    frame.clocks.ax_scan = elapsed(started);
    frame
}

// ---------------------------------------------------------------------------
// Portal remote-desktop session (input) and screenshot (pixels)
// ---------------------------------------------------------------------------

/// OwnedValue downcasts only cover simple types; portal results nest
/// arrays of structs of dicts, so walk the zvariant tree directly.
fn value_array(value: &OwnedValue) -> Option<Vec<Value<'static>>> {
    match &**value {
        Value::Array(array) => Some(array.iter().cloned().collect()),
        _ => None,
    }
}

fn value_struct(value: &Value<'_>) -> Option<Vec<Value<'static>>> {
    match value {
        Value::Structure(structure) => structure
            .fields()
            .iter()
            .map(|f| OwnedValue::try_from(f.clone()).ok().map(Value::from))
            .collect(),
        _ => None,
    }
}

fn value_dict(value: &Value<'_>) -> Option<Results> {
    match value {
        Value::Dict(dict) => {
            let mut out = Results::new();
            for (key, val) in dict.iter() {
                if let Value::Str(key) = key {
                    // a{sv} values arrive variant-wrapped.
                    let inner = match val {
                        Value::Value(inner) => (**inner).clone(),
                        other => other.clone(),
                    };
                    out.insert(key.to_string(), OwnedValue::try_from(inner).ok()?);
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn value_pair_i32(value: &OwnedValue) -> Option<(i32, i32)> {
    let fields = value_struct(value)?;
    match (fields.first(), fields.get(1)) {
        (Some(Value::I32(x)), Some(Value::I32(y))) => Some((*x, *y)),
        _ => None,
    }
}

fn parse_streams(results: &Results) -> Option<StreamInfo> {
    let first = value_array(results.get("streams")?)?.into_iter().next()?;
    let fields = value_struct(&first)?;
    let node = match fields.first() {
        Some(Value::U32(node)) => *node,
        _ => return None,
    };
    let props = fields.get(1).and_then(value_dict).unwrap_or_default();
    let pair =
        |key: &str| -> (i32, i32) { props.get(key).and_then(value_pair_i32).unwrap_or((0, 0)) };
    // ScreenCast stream properties: position/size are compositor logical
    // coordinates; newer portals also send logical_size.
    let size = match pair("size") {
        (0, 0) => pair("logical_size"),
        size => size,
    };
    Some(StreamInfo {
        node,
        position: pair("position"),
        size,
    })
}

fn close_session(conn: &Connection, handle: &OwnedObjectPath) {
    let _ = call_unit(
        conn,
        PORTAL_DEST,
        handle.as_str(),
        "org.freedesktop.portal.Session",
        "Close",
        &(),
    );
}

/// Establish (once per app run) the combined RemoteDesktop + ScreenCast
/// session. This is the only place the consent dialog can appear, and it is
/// reached only from dispatch, with a live Interlock ticket.
fn ensure_session(lock: &Interlock, ticket: u64) -> Result<()> {
    let mut slot = session_slot().lock().unwrap();
    if slot.is_some() {
        return Ok(());
    }
    ensure!(lock.live(ticket), "Stopped or paused");
    if let Some(at) = shared().lock().unwrap().declined_at {
        if at.elapsed() < DECLINE_COOLDOWN {
            bail!("{DECLINED}");
        }
    }
    let probe = probe();
    ensure!(probe.remote_desktop, "{NO_PORTAL}");
    let conn = session_conn()?;
    let wanted = || lock.live(ticket);

    let token = next_token("create");
    let options = vardict(&[
        ("handle_token", Value::from(token.clone())),
        ("session_handle_token", Value::from(next_token("session"))),
    ]);
    let created = portal_request(
        &conn,
        "org.freedesktop.portal.RemoteDesktop",
        "CreateSession",
        &token,
        &(options,),
        Duration::from_secs(30),
        &wanted,
    )?;
    let results = match created {
        PortalReply::Ok(results) => results,
        PortalReply::Cancelled => {
            shared().lock().unwrap().declined_at = Some(Instant::now());
            bail!("{DECLINED}")
        }
        PortalReply::Failed => bail!("{NO_PORTAL}"),
    };
    let handle_text = result_string(&results, "session_handle")
        .context("The portal did not return a remote-desktop session")?;
    let handle = OwnedObjectPath::try_from(handle_text.as_str())
        .map_err(|e| anyhow!("The portal returned an invalid session handle: {e}"))?;

    let attempt = (|| -> Result<PortalSession> {
        // Keyboard (1) + pointer (2), no persistence: consent is per run.
        let token = next_token("devices");
        let options = vardict(&[
            ("handle_token", Value::from(token.clone())),
            ("types", Value::from(3u32)),
            ("persist_mode", Value::from(0u32)),
        ]);
        match portal_request(
            &conn,
            "org.freedesktop.portal.RemoteDesktop",
            "SelectDevices",
            &token,
            &(handle.clone(), options),
            Duration::from_secs(30),
            &wanted,
        )? {
            PortalReply::Ok(_) => {}
            PortalReply::Cancelled => {
                shared().lock().unwrap().declined_at = Some(Instant::now());
                bail!("{DECLINED}")
            }
            PortalReply::Failed => bail!("{NO_PORTAL}"),
        }
        // ScreenCast sources on the same session give the stream geometry
        // absolute pointer motion is measured in, in the same dialog.
        if probe.screencast {
            let token = next_token("sources");
            let options = vardict(&[
                ("handle_token", Value::from(token.clone())),
                ("types", Value::from(1u32)), // monitor
                ("multiple", Value::from(false)),
                ("cursor_mode", Value::from(2u32)), // embedded
            ]);
            let _ = portal_request(
                &conn,
                "org.freedesktop.portal.ScreenCast",
                "SelectSources",
                &token,
                &(handle.clone(), options),
                Duration::from_secs(30),
                &wanted,
            );
        }
        ensure!(lock.live(ticket), "Stopped or paused");
        let token = next_token("start");
        let options = vardict(&[("handle_token", Value::from(token.clone()))]);
        let started = portal_request(
            &conn,
            "org.freedesktop.portal.RemoteDesktop",
            "Start",
            &token,
            &(handle.clone(), "", options),
            Duration::from_secs(180),
            &wanted,
        )?;
        let results = match started {
            PortalReply::Ok(results) => results,
            PortalReply::Cancelled => {
                shared().lock().unwrap().declined_at = Some(Instant::now());
                bail!("{DECLINED}")
            }
            PortalReply::Failed => bail!(
                "KDE could not start the remote-desktop session. Approve the sharing dialog (main display, keyboard and pointer), or check that xdg-desktop-portal-kde is installed, then try again."
            ),
        };
        let devices = result_u32(&results, "devices").unwrap_or(0);
        ensure!(
            devices & 3 == 3,
            "The approved session does not include both keyboard and pointer (granted mask {devices}). Stop the share from KDE's sharing indicator, try again, and allow both in the dialog."
        );
        Ok(PortalSession {
            conn: conn.clone(),
            handle: handle.clone(),
            devices,
            stream: parse_streams(&results),
        })
    })();
    match attempt {
        Ok(session) => {
            watch_session_closed(session.conn.clone(), session.handle.clone());
            *slot = Some(session);
            shared().lock().unwrap().declined_at = None;
            Ok(())
        }
        Err(error) => {
            close_session(&conn, &handle);
            Err(error)
        }
    }
}

/// If the user stops the share from KDE's indicator, that is a stop: clear
/// the session and stop the run, exactly like the in-app stop button.
fn watch_session_closed(conn: Connection, handle: OwnedObjectPath) {
    std::thread::spawn(move || {
        let Ok(proxy) = Proxy::new(
            &conn,
            PORTAL_DEST,
            handle.as_str(),
            "org.freedesktop.portal.Session",
        ) else {
            return;
        };
        let Ok(mut signals) = proxy.receive_signal("Closed") else {
            return;
        };
        if signals.next().is_some() {
            let mut slot = session_slot().lock().unwrap();
            if slot
                .as_ref()
                .is_some_and(|session| session.handle == handle)
            {
                *slot = None;
                drop(slot);
                if let Some(lock) = shared().lock().unwrap().monitor_lock.clone() {
                    lock.stop();
                }
            }
        }
    });
}

fn notify<B>(session: &PortalSession, method: &str, body: &B) -> Result<()>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    call_unit(
        &session.conn,
        PORTAL_DEST,
        PORTAL_PATH,
        "org.freedesktop.portal.RemoteDesktop",
        method,
        body,
    )
    .map_err(|e| {
        anyhow!(
            "The remote-desktop session refused {method} ({e}). If you stopped the share from KDE's indicator, start the task again and approve the dialog."
        )
    })
}

fn empty_options() -> Vardict {
    HashMap::new()
}

/// Map a screen-logical point into the approved stream's logical space.
fn stream_point(stream: &StreamInfo, point: (f64, f64)) -> Result<(f64, f64)> {
    let local = (
        point.0 - stream.position.0 as f64,
        point.1 - stream.position.1 as f64,
    );
    ensure!(
        stream.size.0 > 0
            && stream.size.1 > 0
            && local.0 >= 0.0
            && local.1 >= 0.0
            && local.0 < stream.size.0 as f64
            && local.1 < stream.size.1 as f64,
        "That control is outside the display you approved for Hover. Approve the display the window is on, or move the window to the approved display."
    );
    Ok(local)
}

fn pointer_move(session: &PortalSession, point: (f64, f64)) -> Result<()> {
    let stream = session.stream.as_ref().ok_or_else(|| {
        anyhow!(
            "Hover has keyboard/pointer permission but no approved display, so it cannot aim the pointer. Stop the share from KDE's sharing indicator, try again, and approve your main display in the dialog."
        )
    })?;
    let (x, y) = stream_point(stream, point)?;
    notify(
        session,
        "NotifyPointerMotionAbsolute",
        &(session.handle.clone(), empty_options(), stream.node, x, y),
    )
}

const BTN_LEFT: i32 = 0x110;

fn pointer_button(session: &PortalSession, pressed: bool) -> Result<()> {
    notify(
        session,
        "NotifyPointerButton",
        &(
            session.handle.clone(),
            empty_options(),
            BTN_LEFT,
            u32::from(pressed),
        ),
    )
}

fn keysym(session: &PortalSession, keysym: i32, pressed: bool) -> Result<()> {
    notify(
        session,
        "NotifyKeyboardKeysym",
        &(
            session.handle.clone(),
            empty_options(),
            keysym,
            u32::from(pressed),
        ),
    )
}

fn tap_keysym(session: &PortalSession, sym: i32) -> Result<()> {
    keysym(session, sym, true)?;
    keysym(session, sym, false)
}

/// X11 keysym for a character. Latin-1 maps to itself; everything else uses
/// the Unicode keysym range (0x01000000 + codepoint), which KWin/xkb
/// translates, including any modifiers the layout needs.
fn char_keysym(c: char) -> Option<i32> {
    match c {
        '\n' | '\r' => Some(0xff0d),
        '\t' => Some(0xff09),
        c if c.is_control() => None,
        c if (c as u32) < 0x100 => Some(c as i32),
        c => i32::try_from(0x0100_0000u32 + c as u32).ok(),
    }
}

/// (keysym, ctrl, alt) for the named shortcuts the model may request.
fn shortcut_keys(name: &str) -> Option<(i32, bool, bool)> {
    let plain = |sym: i32| Some((sym, false, false));
    let ctrl = |c: char| Some((c as i32, true, false));
    match name {
        "find" => ctrl('f'),
        "select_all" => ctrl('a'),
        "undo" => ctrl('z'),
        "copy" => ctrl('c'),
        "paste" => ctrl('v'),
        "save" => ctrl('s'),
        "address_bar" => ctrl('l'),
        "new_tab" => ctrl('t'),
        "close_tab" => ctrl('w'),
        "reload" => ctrl('r'),
        "back" => Some((0xff51, false, true)),
        "forward" => Some((0xff53, false, true)),
        "escape" => plain(0xff1b),
        "tab" => plain(0xff09),
        "enter" => plain(0xff0d),
        "backspace" => plain(0xff08),
        "space" => plain(0x20),
        "left" => plain(0xff51),
        "up" => plain(0xff52),
        "right" => plain(0xff53),
        "down" => plain(0xff54),
        _ => None,
    }
}

const KEYSYM_CONTROL: i32 = 0xffe3;
const KEYSYM_ALT: i32 = 0xffe9;

fn send_shortcut(session: &PortalSession, name: &str) -> Result<()> {
    let (sym, ctrl, alt) =
        shortcut_keys(name).ok_or_else(|| anyhow!("Unsupported shortcut {name}"))?;
    let mut held: Vec<i32> = Vec::new();
    let mut result = Ok(());
    for modifier in [ctrl.then_some(KEYSYM_CONTROL), alt.then_some(KEYSYM_ALT)]
        .into_iter()
        .flatten()
    {
        result = keysym(session, modifier, true);
        if result.is_err() {
            break;
        }
        held.push(modifier);
    }
    if result.is_ok() {
        result = tap_keysym(session, sym);
    }
    for modifier in held.into_iter().rev() {
        let _ = keysym(session, modifier, false);
    }
    result
}

/// Portal discrete axis steps: positive scrolls down (Wayland convention),
/// while Hover's gesture lines are positive-up.
fn scroll_steps(lines: i32) -> i32 {
    -lines
}

fn screenshot_jpeg(window: &WindowInfo) -> Result<String> {
    if let Some(at) = shared().lock().unwrap().screenshot_declined_at {
        if at.elapsed() < DECLINE_COOLDOWN {
            bail!("Screenshot permission was declined. Approve the KDE screenshot dialog to let Hover see pixels, or continue without pixels.");
        }
    }
    ensure!(
        probe().screenshot,
        "The Screenshot portal is not available. Install xdg-desktop-portal and xdg-desktop-portal-kde to let Hover capture pixels."
    );
    let conn = session_conn()?;
    let token = next_token("shot");
    let options = vardict(&[
        ("handle_token", Value::from(token.clone())),
        ("modal", Value::from(false)),
        ("interactive", Value::from(false)),
    ]);
    let reply = portal_request(
        &conn,
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        &token,
        &("", options),
        Duration::from_secs(60),
        &|| true,
    )?;
    let results = match reply {
        PortalReply::Ok(results) => results,
        PortalReply::Cancelled => {
            shared().lock().unwrap().screenshot_declined_at = Some(Instant::now());
            bail!("Screenshot permission was declined. Approve the KDE screenshot dialog to let Hover see pixels, or continue without pixels.")
        }
        PortalReply::Failed => {
            bail!("The Screenshot portal could not capture the screen on this desktop.")
        }
    };
    let uri = result_string(&results, "uri").context("The Screenshot portal returned no image")?;
    let path = file_uri_path(&uri)
        .ok_or_else(|| anyhow!("The Screenshot portal returned an unexpected location"))?;
    let bytes = std::fs::read(&path)
        .with_context(|| format!("Could not read the screenshot at {}", path.display()))?;
    // Non-interactive capture: the file exists only for Hover, wherever the
    // desktop put it. Remove it so runs do not litter Pictures with screen
    // captures.
    let _ = std::fs::remove_file(&path);
    encode_crop(&bytes, window)
}

fn file_uri_path(uri: &str) -> Option<std::path::PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let mut out = Vec::with_capacity(rest.len());
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(std::path::PathBuf::from(String::from_utf8(out).ok()?))
}

/// Crop a full-screen capture to the window and encode like the other
/// adapters (thumbnail to 1024, JPEG quality 65, base64).
fn encode_crop(bytes: &[u8], window: &WindowInfo) -> Result<String> {
    let image =
        image::load_from_memory(bytes).context("The screenshot was not a readable image")?;
    let (img_w, img_h) = (image.width() as f64, image.height() as f64);
    let stream = session_slot()
        .try_lock()
        .ok()
        .and_then(|slot| slot.as_ref().and_then(|s| s.stream.clone()));
    let (origin_x, origin_y, scale_x, scale_y) = match &stream {
        Some(stream) if stream.size.0 > 0 && stream.size.1 > 0 => (
            stream.position.0 as f64,
            stream.position.1 as f64,
            img_w / stream.size.0 as f64,
            img_h / stream.size.1 as f64,
        ),
        _ => (0.0, 0.0, 1.0, 1.0),
    };
    let b = window.bounds;
    let left = ((b.x - origin_x) * scale_x).round().clamp(0.0, img_w - 1.0) as u32;
    let top = ((b.y - origin_y) * scale_y).round().clamp(0.0, img_h - 1.0) as u32;
    let width = ((b.w * scale_x).round() as u32).clamp(1, image.width() - left);
    let height = ((b.h * scale_y).round() as u32).clamp(1, image.height() - top);
    let cropped = image.crop_imm(left, top, width, height);
    let small = cropped.thumbnail(1024, 1024);
    let mut buf = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 65)
        .encode_image(&small)
        .context("Could not encode the screenshot")?;
    Ok(STANDARD.encode(buf))
}

// ---------------------------------------------------------------------------
// Dispatch helpers
// ---------------------------------------------------------------------------

/// Find the AT-SPI node a frame target came from, by label/role/geometry.
fn find_node<'a>(conn: &Connection, scan: &'a Scan, target: &Target) -> Option<&'a Node> {
    let mut fallback = None;
    for node in &scan.nodes {
        if node.label() != target.label {
            continue;
        }
        let role_matches = if target.editable || target.protected {
            editable_role(node) || node.role == role::PASSWORD_TEXT
        } else if target.role == "link" {
            node.role == role::LINK
        } else {
            interactive_role(node)
        };
        if !role_matches {
            continue;
        }
        match node_rect(conn, node, scan.window.bounds) {
            Some(rect) if rect == target.rect => return Some(node),
            Some(rect) if rect.contains(target.rect.center()) => {
                fallback = fallback.or(Some(node));
            }
            _ => {}
        }
    }
    fallback
}

/// Click through the AT-SPI Action interface: exact, and immune to the
/// Wayland window-position problem. Returns false when the control has no
/// usable action, so the caller can fall back to the pointer.
fn action_click(conn: &Connection, node: &Node) -> bool {
    if !node.interfaces.iter().any(|i| i == "org.a11y.atspi.Action") {
        return false;
    }
    let actions: Vec<(String, String, String)> = call(
        conn,
        &node.obj.bus,
        &node.obj.path,
        "org.a11y.atspi.Action",
        "GetActions",
        &(),
    )
    .unwrap_or_default();
    let index = actions.iter().position(|(name, ..)| {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "click" | "press" | "activate" | "toggle" | "jump" | "open"
        )
    });
    let Some(index) = index else {
        return false;
    };
    call::<bool, _>(
        conn,
        &node.obj.bus,
        &node.obj.path,
        "org.a11y.atspi.Action",
        "DoAction",
        &(index as i32,),
    )
    .unwrap_or(false)
}

fn grab_focus(conn: &Connection, node: &Node) -> bool {
    call::<bool, _>(
        conn,
        &node.obj.bus,
        &node.obj.path,
        "org.a11y.atspi.Component",
        "GrabFocus",
        &(),
    )
    .unwrap_or(false)
}

/// Before typing, confirm where the keyboard will land. A focused password
/// field or a focused non-editable control refuses; no focus information at
/// all (some toolkits) proceeds on the strength of the validated target.
fn verify_typing_destination(scan: &Scan, target: &Target) -> Result<()> {
    ensure!(!target.protected, "Protected surface");
    ensure!(target.editable, "Target is not editable");
    if let Some(focused) = scan.nodes.iter().find(|n| n.has(state::FOCUSED)) {
        ensure!(
            focused.role != role::PASSWORD_TEXT,
            "Protected surface: a password field has focus"
        );
        if focused.obj != scan.window.obj
            && !editable_role(focused)
            && focused.role != role::DOCUMENT_WEB
            && focused.role != role::DOCUMENT_FRAME
        {
            bail!(
                "Typing destination changed: focus is on {} now",
                focused.label()
            );
        }
    }
    Ok(())
}

fn valid_http_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url.trim()).context("Invalid URL")?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https")
            && parsed.host_str().is_some()
            && parsed.username().is_empty()
            && parsed.password().is_none(),
        "Only public HTTP or HTTPS URLs are allowed"
    );
    Ok(())
}

fn spawn_argv(program: &str, args: &[&str]) -> Result<()> {
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| anyhow!("Could not run {program}: {e}"))
}

pub(crate) fn open_browser(url: &str) -> Result<()> {
    ensure!(
        url.starts_with("https://"),
        "Only secure addresses can be opened"
    );
    valid_http_url(url)?;
    spawn_argv("xdg-open", &[url]).map_err(|_| {
        anyhow!(
            "Could not open your default browser. Install xdg-utils or open the address yourself."
        )
    })
}

struct DesktopEntry {
    id: String,
    name: String,
    path: std::path::PathBuf,
}

fn desktop_entries() -> Vec<DesktopEntry> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(home) = dirs::data_dir() {
        dirs.push(home.join("applications"));
    }
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for dir in data_dirs.split(':').filter(|d| !d.is_empty()) {
        dirs.push(std::path::Path::new(dir).join("applications"));
    }
    let mut entries = Vec::new();
    for dir in dirs {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(parsed) = parse_desktop_entry(&path, &text) {
                entries.push(parsed);
            }
        }
    }
    entries
}

/// Parse the [Desktop Entry] group. Only Name/NoDisplay/Type are read; the
/// Exec line is never interpreted by Hover (`gio launch` runs it).
fn parse_desktop_entry(path: &std::path::Path, text: &str) -> Option<DesktopEntry> {
    let mut in_entry = false;
    let mut name = String::new();
    let mut kind = String::new();
    let mut no_display = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            match key.trim() {
                "Name" if name.is_empty() => name = value.trim().to_string(),
                "Type" => kind = value.trim().to_string(),
                "NoDisplay" => no_display = value.trim() == "true",
                _ => {}
            }
        }
    }
    if kind != "Application" || name.is_empty() {
        return None;
    }
    let _ = no_display;
    Some(DesktopEntry {
        id: path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        name,
        path: path.to_path_buf(),
    })
}

fn find_desktop_entry(app: &str) -> Option<DesktopEntry> {
    let wanted = app.trim().to_ascii_lowercase();
    desktop_entries().into_iter().find(|entry| {
        entry.name.to_ascii_lowercase() == wanted
            || entry.id.to_ascii_lowercase() == wanted
            || entry
                .id
                .to_ascii_lowercase()
                .trim_end_matches(".desktop")
                .rsplit('.')
                .next()
                .is_some_and(|tail| tail == wanted.replace(' ', "-"))
    })
}

fn launch_app(app: &str) -> Result<()> {
    let trimmed = app.trim();
    ensure!(
        !trimmed.is_empty()
            && trimmed.len() <= 80
            && !trimmed.contains("..")
            && !trimmed.starts_with(['-', '.', '/'])
            && trimmed
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '+')),
        "Invalid application name"
    );
    if let Some(entry) = find_desktop_entry(trimmed) {
        let path = entry.path.to_string_lossy().into_owned();
        return spawn_argv("gio", &["launch", &path]).map_err(|_| {
            anyhow!("Found {} but could not launch it (gio is missing). Open it from your application launcher.", entry.name)
        });
    }
    // A plain executable name on PATH, argv only, never a shell.
    let executable = trimmed.to_ascii_lowercase().replace(' ', "-");
    if executable
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '.'))
        && !executable.contains("..")
    {
        if spawn_argv(&executable, &[]).is_ok() {
            return Ok(());
        }
    }
    bail!(
        "No installed application matches “{trimmed}”. Use the name shown in your application launcher."
    )
}

// ---------------------------------------------------------------------------
// GlobalShortcuts stop action (KDE). Best effort, once per process: KDE
// registers the action and the user assigns a key in System Settings →
// Shortcuts if none was granted. Failure is recorded for doctor, never
// retried in a loop, and never blocks control.
// ---------------------------------------------------------------------------

fn start_stop_shortcut() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        if let Err(error) = bind_stop_shortcut() {
            shared().lock().unwrap().stop_shortcut_error = Some(error.to_string());
        }
    });
}

fn bind_stop_shortcut() -> Result<()> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    ensure!(
        desktop.to_ascii_uppercase().contains("KDE"),
        "GlobalShortcuts stop action is only attempted on KDE; bind `reflexdesk --toggle` or a stop command in your compositor instead"
    );
    ensure!(
        probe().global_shortcuts,
        "The GlobalShortcuts portal is not available; bind a stop key in KDE System Settings → Shortcuts instead"
    );
    let conn = session_conn()?;
    // Newer portals want host apps to register their desktop-file id first.
    let _ = call_unit(
        &conn,
        PORTAL_DEST,
        PORTAL_PATH,
        "org.freedesktop.portal.Registry",
        "Register",
        &("app.reflexdesk.desktop", empty_options()),
    );
    let token = next_token("shortcuts");
    let options = vardict(&[
        ("handle_token", Value::from(token.clone())),
        (
            "session_handle_token",
            Value::from(next_token("shortcut_session")),
        ),
    ]);
    let created = portal_request(
        &conn,
        "org.freedesktop.portal.GlobalShortcuts",
        "CreateSession",
        &token,
        &(options,),
        Duration::from_secs(30),
        &|| true,
    )?;
    let results = match created {
        PortalReply::Ok(results) => results,
        _ => bail!("KDE refused a GlobalShortcuts session for the stop action"),
    };
    let handle_text = result_string(&results, "session_handle")
        .context("The portal returned no GlobalShortcuts session")?;
    let handle = OwnedObjectPath::try_from(handle_text.as_str())
        .map_err(|e| anyhow!("Invalid GlobalShortcuts session handle: {e}"))?;
    let shortcut = (
        "stop-hover".to_string(),
        vardict(&[
            ("description", Value::from("Stop Hover desktop control")),
            ("preferred_trigger", Value::from("CTRL+ALT+Escape")),
        ]),
    );
    let token = next_token("bind");
    let options = vardict(&[("handle_token", Value::from(token.clone()))]);
    let bound = portal_request(
        &conn,
        "org.freedesktop.portal.GlobalShortcuts",
        "BindShortcuts",
        &token,
        &(handle.clone(), vec![shortcut], "", options),
        Duration::from_secs(60),
        &|| true,
    )?;
    let trigger = match bound {
        PortalReply::Ok(results) => results
            .get("shortcuts")
            .and_then(value_array)
            .and_then(|list| list.into_iter().next())
            .and_then(|item| value_struct(&item))
            .and_then(|fields| fields.get(1).and_then(value_dict))
            .and_then(|props| result_string(&props, "trigger_description"))
            .unwrap_or_default(),
        _ => bail!("KDE refused to bind the Hover stop shortcut"),
    };
    shared().lock().unwrap().stop_shortcut = Some(if trigger.is_empty() {
        "registered, no key assigned yet — assign one in KDE System Settings → Shortcuts (search “Stop Hover”)".into()
    } else {
        trigger
    });
    let proxy = Proxy::new(
        &conn,
        PORTAL_DEST,
        PORTAL_PATH,
        "org.freedesktop.portal.GlobalShortcuts",
    )
    .map_err(|e| anyhow!("{e}"))?;
    let mut signals = proxy
        .receive_signal("Activated")
        .map_err(|e| anyhow!("{e}"))?;
    while let Some(msg) = signals.next() {
        if let Ok((_session, id, _timestamp, _options)) =
            msg.body()
                .deserialize::<(OwnedObjectPath, String, u64, Results)>()
        {
            if id == "stop-hover" {
                if let Some(lock) = shared().lock().unwrap().monitor_lock.clone() {
                    lock.stop();
                }
            }
        }
    }
    Ok(())
}

/// Honest Linux detail for `reflexdesk doctor`. No secrets, no window titles.
pub(crate) fn linux_report() -> serde_json::Value {
    let probe = probe();
    let shared = shared().lock().unwrap();
    serde_json::json!({
        "session_bus": probe.session_bus,
        "atspi": probe.atspi,
        "portal_remote_desktop": probe.remote_desktop,
        "portal_screencast": probe.screencast,
        "portal_screenshot": probe.screenshot,
        "portal_global_shortcuts": probe.global_shortcuts,
        "input_devices": session_slot().try_lock().ok().and_then(|slot| slot.as_ref().map(|s| s.devices)),
        "input_session": if session_active() {
            "granted"
        } else if shared.declined_at.is_some_and(|at| at.elapsed() < DECLINE_COOLDOWN) {
            "declined"
        } else {
            "not requested yet (KDE dialog on first input)"
        },
        "takeover_monitor": false,
        "takeover_note": "Wayland does not let Hover observe physical mouse/keyboard input, so moving the mouse does not pause a run. Stop with the in-app stop button, KDE's sharing indicator, or the stop shortcut.",
        "stop_shortcut": shared.stop_shortcut.clone(),
        "stop_shortcut_error": shared.stop_shortcut_error.clone(),
        "global_shortcut_note": "On Wayland Hover cannot register Ctrl+Alt+Space itself. Bind `reflexdesk --toggle` in KDE System Settings → Shortcuts → Custom Shortcuts.",
    })
}

// ---------------------------------------------------------------------------
// DesktopDriver
// ---------------------------------------------------------------------------

impl DesktopDriver for Native {
    fn permissions(&self) -> Permissions {
        let probe = probe();
        Permissions {
            capture: probe.screenshot,
            accessibility: probe.atspi,
            // Honest: no physical-input takeover detection exists on
            // Wayland, and this adapter does not claim one on X11 either.
            monitor: false,
            // The input path exists; consent is granted per run through
            // the portal dialog at first dispatch.
            monitor_allowed: probe.remote_desktop,
            microphone: false,
        }
    }

    fn drive_ready(&self) -> bool {
        // Consent is obtained inside dispatch (spawn_blocking, ticket
        // checked while the dialog is open), so readiness is "the pieces
        // exist", not "already consented" — otherwise the first run could
        // never reach the dialog.
        let probe = probe();
        probe.atspi && probe.remote_desktop
    }

    fn require_control(&self) -> Result<()> {
        let probe = probe();
        ensure!(probe.atspi, "{NO_ATSPI}");
        ensure!(probe.remote_desktop, "{NO_PORTAL}");
        Ok(())
    }

    fn permissions_page(&self, kind: &str) -> Result<()> {
        match kind {
            "accessibility" => spawn_argv("systemsettings", &["kcm_accessibility"])
                .map_err(|_| anyhow!("Open KDE System Settings → Accessibility and turn accessibility on, then log in again.")),
            "capture" | "monitor" => bail!(
                "There is no settings page for this: KDE asks in a dialog the first time Hover sends input in a run. Start a desktop task and approve sharing your main display with keyboard and pointer. You can stop it any time from KDE's sharing indicator in the system tray."
            ),
            "microphone" => bail!(
                "Open KDE System Settings → Sound and check the microphone input device and its permissions."
            ),
            _ => bail!("Unknown permission"),
        }
    }

    fn observe(&self, pixels: bool) -> Result<Frame> {
        let prefer = shared().lock().unwrap().last_window.clone();
        let scan = scan(prefer.as_ref())?;
        let conn = atspi_conn()?;
        let mut frame = frame_from_scan(&conn, &scan);
        ensure!(
            !crate::guard::private_window(&frame.window),
            "Incognito or private window excluded"
        );
        let want_pixels = pixels || frame.targets.is_empty();
        if want_pixels && !frame.restricted {
            let started = Instant::now();
            match screenshot_jpeg(&frame.window) {
                Ok(encoded) => {
                    frame.observe_visual(&encoded);
                    if pixels || frame.targets.is_empty() {
                        frame.jpeg = encoded;
                    }
                    frame.source.push_str(" + portal screenshot");
                }
                Err(error) if frame.targets.is_empty() => return Err(error),
                Err(_) => frame.source.push_str(" (pixels withheld)"),
            }
            frame.clocks.capture = elapsed(started);
        }
        grid(&mut frame);
        annotate(&mut frame);
        frame.index()?;
        Ok(frame)
    }

    fn monitor(&self, lock: Arc<Interlock>) -> Result<()> {
        // Called from UI polls as well as mode switches, so it must never
        // prompt. It records the lock for the session-closed and
        // stop-shortcut paths, and starts the one-time KDE stop-shortcut
        // registration. It does not detect physical takeover; nothing on
        // Wayland can, and permissions().monitor stays false.
        shared().lock().unwrap().monitor_lock = Some(lock);
        start_stop_shortcut();
        Ok(())
    }

    fn focus(&self, window: &WindowInfo) -> Result<()> {
        let prefer = shared().lock().unwrap().last_window.clone();
        let scan = scan(prefer.as_ref())?;
        ensure!(
            scan.window.pid == window.pid && window_id(&scan.window.obj) == window.id,
            "Bring {} to the front, then try again",
            window.app
        );
        if !scan.window.active {
            // Best effort: some toolkits raise on GrabFocus, Wayland
            // compositors may ignore it. The dispatch re-check decides.
            if let Ok(conn) = atspi_conn() {
                let _ = grab_focus(
                    &conn,
                    &Node {
                        obj: scan.window.obj.clone(),
                        parent: None,
                        interfaces: Vec::new(),
                        name: String::new(),
                        description: String::new(),
                        role: role::FRAME,
                        states: Vec::new(),
                    },
                );
            }
        }
        Ok(())
    }

    fn open_url(&self, url: &str) -> Result<()> {
        valid_http_url(url)?;
        spawn_argv("xdg-open", &[url.trim()])
            .map_err(|_| anyhow!("Could not open your default browser. Install xdg-utils or open the address yourself."))
    }

    fn open_url_in(&self, url: &str, browser: Option<&str>) -> Result<()> {
        valid_http_url(url)?;
        match browser {
            None => self.open_url(url),
            Some(browser) => {
                let entry = find_desktop_entry(browser).ok_or_else(|| {
                    anyhow!(
                        "The chosen browser ({browser}) is not installed as a desktop application"
                    )
                })?;
                let path = entry.path.to_string_lossy().into_owned();
                spawn_argv("gio", &["launch", &path, url.trim()])
                    .map_err(|_| anyhow!("Could not launch {}", entry.name))
            }
        }
    }

    fn open_app(&self, app: &str) -> Result<()> {
        launch_app(app)
    }

    fn launch_info(&self, expected_browser: Option<u32>) -> Result<LaunchInfo> {
        let prefer = shared().lock().unwrap().last_window.clone();
        let Ok(scan) = scan(prefer.as_ref()) else {
            return Ok(LaunchInfo::default());
        };
        if expected_browser.is_some_and(|pid| pid != scan.window.pid) {
            return Ok(LaunchInfo::default());
        }
        let is_browser = crate::navigation::is_browser(&scan.window.app_name);
        Ok(LaunchInfo {
            app: scan.window.app_name.clone(),
            pid: scan.window.pid,
            title: if is_browser {
                scan.window.title.clone()
            } else {
                String::new()
            },
            document: String::new(),
            window: 0,
        })
    }

    fn dispatch(
        &self,
        window: &WindowInfo,
        action: &Action,
        lock: &Interlock,
        ticket: u64,
    ) -> Result<()> {
        ensure!(lock.live(ticket), "Stopped or paused");
        ensure!(!action.target.protected, "Protected surface");
        match &action.gesture {
            Gesture::OpenUrl { url } => {
                ensure!(lock.live(ticket), "Stopped or paused");
                return self.open_url(url);
            }
            Gesture::OpenApp { app } => {
                ensure!(lock.live(ticket), "Stopped or paused");
                return self.open_app(app);
            }
            _ => {}
        }
        // Bounds/protected/ticket validation against a fresh frame of the
        // same window, before any consent dialog or input.
        let prefer = shared().lock().unwrap().last_window.clone();
        let scan = scan(prefer.as_ref())?;
        ensure!(
            scan.window.pid == window.pid && window_id(&scan.window.obj) == window.id,
            "Focus changed: bring {} to the front, then try again",
            window.app
        );
        let conn = atspi_conn()?;
        let frame = frame_from_scan(&conn, &scan);
        validate(&frame, action, lock, ticket)?;

        // One consent dialog per run, ticket checked while it is open.
        ensure_session(lock, ticket)?;
        ensure!(lock.live(ticket), "Stopped or paused");

        let slot = session_slot().lock().unwrap();
        let session = slot.as_ref().ok_or_else(|| anyhow!("{DECLINED}"))?;
        let check = || -> Result<()> {
            ensure!(lock.live(ticket), "Stopped or paused");
            Ok(())
        };
        let center = action.target.rect.center();
        let click_pointer = |session: &PortalSession| -> Result<()> {
            check()?;
            pointer_move(session, center)?;
            check()?;
            pointer_button(session, true)?;
            let released = pointer_button(session, false);
            released
        };
        match &action.gesture {
            Gesture::Click => {
                check()?;
                let acted = find_node(&conn, &scan, &action.target)
                    .is_some_and(|node| action_click(&conn, node));
                if !acted {
                    click_pointer(session)?;
                }
            }
            Gesture::Double => {
                click_pointer(session)?;
                std::thread::sleep(Duration::from_millis(40));
                check()?;
                click_pointer(session)?;
            }
            Gesture::Enter => {
                check()?;
                tap_keysym(session, 0xff0d)?;
            }
            Gesture::Scroll { lines } => {
                check()?;
                pointer_move(session, center)?;
                check()?;
                notify(
                    session,
                    "NotifyPointerAxisDiscrete",
                    &(
                        session.handle.clone(),
                        empty_options(),
                        0u32,
                        scroll_steps(*lines),
                    ),
                )?;
            }
            Gesture::Type { text, submit } => {
                verify_typing_destination(&scan, &action.target)?;
                // Focus the field first: AT-SPI GrabFocus where possible,
                // otherwise a pointer click on the validated target.
                let node = find_node(&conn, &scan, &action.target);
                let focused = node.is_some_and(|node| grab_focus(&conn, node));
                if !focused {
                    click_pointer(session)?;
                }
                std::thread::sleep(Duration::from_millis(45));
                check()?;
                // Re-read focus after focusing; the field that will receive
                // keys must still be editable and unprotected.
                let after = crate::platform::linux::scan(Some(&scan.window))?;
                ensure!(
                    after.window.pid == window.pid && window_id(&after.window.obj) == window.id,
                    "Focus changed before typing"
                );
                verify_typing_destination(&after, &action.target)?;
                for c in text.chars() {
                    check()?;
                    let sym = char_keysym(c).ok_or_else(|| {
                        anyhow!("Hover cannot type the character {c:?} through the portal keyboard")
                    })?;
                    tap_keysym(session, sym)?;
                }
                if *submit {
                    std::thread::sleep(Duration::from_millis(35));
                    check()?;
                    tap_keysym(session, 0xff0d)?;
                }
            }
            Gesture::Drag { to } => {
                check()?;
                pointer_move(session, center)?;
                check()?;
                pointer_button(session, true)?;
                let dest = to.center();
                let mut result = Ok(());
                let mut last = center;
                for step in 1..=12 {
                    let t = step as f64 / 12.0;
                    let next = (
                        center.0 + (dest.0 - center.0) * t,
                        center.1 + (dest.1 - center.1) * t,
                    );
                    result = check().and_then(|_| pointer_move(session, next));
                    if result.is_err() {
                        break;
                    }
                    last = next;
                    std::thread::sleep(Duration::from_millis(8));
                }
                let _ = last;
                // Always release, even when stopped mid-drag.
                let released = pointer_button(session, false);
                result.and(released)?;
            }
            Gesture::Shortcut { key } => {
                check()?;
                send_shortcut(session, key)?;
            }
            Gesture::OpenUrl { .. } | Gesture::OpenApp { .. } => unreachable!(),
        }
        check()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: u32, name: &str, states: Vec<u32>) -> Node {
        Node {
            obj: ObjRef {
                bus: ":1.42".into(),
                path: "/org/a11y/atspi/accessible/1".into(),
            },
            parent: None,
            interfaces: Vec::new(),
            name: name.into(),
            description: String::new(),
            role,
            states,
        }
    }

    fn states(list: &[u32]) -> Vec<u32> {
        let mut words = vec![0u32; 2];
        for state in list {
            words[(state / 32) as usize] |= 1u32 << (state % 32);
        }
        words
    }

    #[test]
    fn state_bitfield_spans_words() {
        let set = states(&[state::ACTIVE, state::EDITABLE, state::VISIBLE]);
        assert!(has_state(&set, state::ACTIVE));
        assert!(has_state(&set, state::EDITABLE));
        assert!(has_state(&set, state::VISIBLE));
        assert!(!has_state(&set, state::FOCUSED));
        assert!(!has_state(&[], state::ACTIVE));
    }

    #[test]
    fn password_and_editable_roles_are_classified() {
        let password = node(role::PASSWORD_TEXT, "Password", states(&[state::EDITABLE]));
        assert!(!editable_role(&password));
        assert!(interactive_role(&node(role::PUSH_BUTTON, "OK", vec![])));
        assert!(interactive_role(&node(role::LINK, "Docs", vec![])));
        assert!(editable_role(&node(
            role::ENTRY,
            "Search",
            states(&[state::EDITABLE])
        )));
        assert!(!editable_role(&node(role::TEXT, "Article", vec![])));
        assert!(editable_role(&node(
            role::TEXT,
            "Notes",
            states(&[state::EDITABLE])
        )));
        assert_eq!(node(role::PUSH_BUTTON, "", vec![]).label(), "Button");
        assert_eq!(
            node(role::PASSWORD_TEXT, "", vec![]).label(),
            "Password field"
        );
    }

    #[test]
    fn typing_refuses_a_focused_password_field() {
        let window = WindowRef {
            obj: ObjRef {
                bus: ":1.42".into(),
                path: "/win".into(),
            },
            app_name: "Browser".into(),
            pid: 42,
            title: "Sign in".into(),
            bounds: Rect {
                x: 0.0,
                y: 0.0,
                w: 800.0,
                h: 600.0,
            },
            active: true,
        };
        let scan = Scan {
            window,
            nodes: vec![node(
                role::PASSWORD_TEXT,
                "Password",
                states(&[state::FOCUSED, state::EDITABLE]),
            )],
            partial: false,
        };
        let target = Target {
            label: "Email".into(),
            role: "textbox".into(),
            editable: true,
            ..Default::default()
        };
        let error = verify_typing_destination(&scan, &target).unwrap_err();
        assert!(error.to_string().contains("password"), "{error}");
        let protected = Target {
            protected: true,
            ..target.clone()
        };
        assert!(verify_typing_destination(&scan, &protected).is_err());
    }

    #[test]
    fn stream_point_maps_and_bounds_checks() {
        let stream = StreamInfo {
            node: 7,
            position: (1920, 0),
            size: (1920, 1080),
        };
        assert_eq!(
            stream_point(&stream, (2000.0, 100.0)).unwrap(),
            (80.0, 100.0)
        );
        assert!(stream_point(&stream, (100.0, 100.0)).is_err());
        assert!(stream_point(&stream, (4000.0, 100.0)).is_err());
    }

    #[test]
    fn parse_streams_reads_position_and_size() {
        let mut props = Results::new();
        props.insert(
            "position".into(),
            OwnedValue::try_from(Value::from((1920i32, 0i32))).unwrap(),
        );
        props.insert(
            "size".into(),
            OwnedValue::try_from(Value::from((1920i32, 1080i32))).unwrap(),
        );
        let mut results = Results::new();
        results.insert(
            "streams".into(),
            OwnedValue::try_from(Value::from(vec![(55u32, props)])).unwrap(),
        );
        let stream = parse_streams(&results).unwrap();
        assert_eq!(stream.node, 55);
        assert_eq!(stream.position, (1920, 0));
        assert_eq!(stream.size, (1920, 1080));
        assert!(parse_streams(&Results::new()).is_none());
    }

    #[test]
    fn keysyms_cover_ascii_latin1_and_unicode() {
        assert_eq!(char_keysym('a'), Some(0x61));
        assert_eq!(char_keysym('A'), Some(0x41));
        assert_eq!(char_keysym(' '), Some(0x20));
        assert_eq!(char_keysym('é'), Some(0xe9));
        assert_eq!(char_keysym('€'), Some(0x0100_0000 + 0x20ac));
        assert_eq!(char_keysym('\u{7}'), None);
        assert_eq!(shortcut_keys("copy"), Some(('c' as i32, true, false)));
        assert_eq!(shortcut_keys("back"), Some((0xff51, false, true)));
        assert_eq!(shortcut_keys("escape"), Some((0xff1b, false, false)));
        assert_eq!(shortcut_keys("launch_missiles"), None);
    }

    #[test]
    fn scroll_direction_is_portal_convention() {
        // Gesture lines are positive-up; portal steps positive-down.
        assert_eq!(scroll_steps(6), -6);
        assert_eq!(scroll_steps(-6), 6);
    }

    #[test]
    fn file_uri_decoding_rejects_remote_hosts() {
        assert_eq!(
            file_uri_path("file:///home/user/Pictures/a%20b.png").unwrap(),
            std::path::PathBuf::from("/home/user/Pictures/a b.png")
        );
        assert_eq!(
            file_uri_path("file://localhost/tmp/x.png").unwrap(),
            std::path::PathBuf::from("/tmp/x.png")
        );
        assert!(file_uri_path("file://evil.example/tmp/x.png").is_none());
        assert!(file_uri_path("https://example.com/x.png").is_none());
    }

    #[test]
    fn desktop_entry_parser_reads_name_and_type_only() {
        let entry = parse_desktop_entry(
            std::path::Path::new("/usr/share/applications/org.kde.dolphin.desktop"),
            "[Desktop Entry]\nType=Application\nName=Dolphin\nExec=dolphin %u\n\n[Desktop Action new-window]\nName=New Window\n",
        )
        .unwrap();
        assert_eq!(entry.name, "Dolphin");
        assert_eq!(entry.id, "org.kde.dolphin");
        assert!(parse_desktop_entry(
            std::path::Path::new("/x/y.desktop"),
            "[Desktop Entry]\nType=Link\nName=Site\n"
        )
        .is_none());
    }

    #[test]
    fn territory_parsing() {
        assert_eq!(territory("en_US.UTF-8").as_deref(), Some("US"));
        assert_eq!(territory("pt_BR").as_deref(), Some("BR"));
        assert_eq!(territory("C"), None);
        assert_eq!(territory("en"), None);
    }

    #[test]
    fn request_path_uses_unique_name() {
        // The portal convention: :1.42 -> 1_42 under .../request/.
        let unique = ":1.42";
        let path = format!(
            "/org/freedesktop/portal/desktop/request/{}/{}",
            unique.trim_start_matches(':').replace('.', "_"),
            "hover_create_1_0"
        );
        assert_eq!(
            path,
            "/org/freedesktop/portal/desktop/request/1_42/hover_create_1_0"
        );
    }

    #[test]
    fn declined_and_missing_portal_errors_are_actionable() {
        assert!(DECLINED.contains("approve the KDE dialog"));
        assert!(NO_PORTAL.contains("xdg-desktop-portal-kde"));
        assert!(NO_ATSPI.contains("at-spi2-core"));
    }

    #[test]
    fn window_id_is_stable_and_nonzero() {
        let obj = ObjRef {
            bus: ":1.42".into(),
            path: "/org/a11y/atspi/accessible/9".into(),
        };
        assert_eq!(window_id(&obj), window_id(&obj));
        assert!(window_id(&obj) > 0);
    }
}

/// End-to-end adapter test against a fake AT-SPI registry + fake portal on
/// a private dbus-daemon. The fake services run in a child copy of this
/// test binary so their pid differs from Hover's (the adapter excludes its
/// own windows). This proves the D-Bus signatures and flows; it does not
/// prove KDE's dialogs, a real AT-SPI tree, or PipeWire frames.
#[cfg(test)]
mod fake_bus {
    use super::*;
    use std::io::{BufRead, Write as _};

    fn record(line: &str) {
        if let Ok(path) = std::env::var("HOVER_FAKE_EVENTS") {
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
            {
                let _ = writeln!(file, "{line}");
            }
        }
    }

    fn state_words(list: &[u32]) -> Vec<u32> {
        let mut words = vec![0u32; 2];
        for state in list {
            words[(state / 32) as usize] |= 1u32 << (state % 32);
        }
        words
    }

    struct FakeBus {
        address: String,
    }
    #[zbus::interface(name = "org.a11y.Bus")]
    impl FakeBus {
        fn get_address(&self) -> String {
            self.address.clone()
        }
    }

    struct FakeRegistry {
        unique: String,
    }
    #[zbus::interface(name = "org.a11y.atspi.Accessible")]
    impl FakeRegistry {
        fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
            vec![(
                self.unique.clone(),
                OwnedObjectPath::try_from("/app").unwrap(),
            )]
        }
        #[zbus(property)]
        fn name(&self) -> String {
            "Desktop".into()
        }
    }

    struct FakeAppName;
    #[zbus::interface(name = "org.a11y.atspi.Accessible")]
    impl FakeAppName {
        #[zbus(property)]
        fn name(&self) -> String {
            "FakeApp".into()
        }
    }
    struct FakeApp {
        unique: String,
    }
    #[zbus::interface(name = "org.a11y.atspi.Cache")]
    impl FakeApp {
        fn get_items(&self) -> Vec<CacheItem> {
            let obj = |path: &str| {
                (
                    self.unique.clone(),
                    OwnedObjectPath::try_from(path).unwrap(),
                )
            };
            let item = |path: &str,
                        parent: &str,
                        name: &str,
                        role: u32,
                        states: Vec<u32>,
                        interfaces: &[&str]| {
                (
                    obj(path),
                    obj("/app"),
                    obj(parent),
                    0i32,
                    0i32,
                    interfaces.iter().map(|i| i.to_string()).collect(),
                    name.to_string(),
                    role,
                    String::new(),
                    states,
                )
            };
            vec![
                item(
                    "/app",
                    "/org/a11y/atspi/null",
                    "FakeApp",
                    75,
                    state_words(&[state::SHOWING, state::VISIBLE]),
                    &["org.a11y.atspi.Accessible", "org.a11y.atspi.Cache"],
                ),
                item(
                    "/win",
                    "/app",
                    "Fake Window",
                    role::FRAME,
                    state_words(&[state::ACTIVE, state::SHOWING, state::VISIBLE]),
                    &["org.a11y.atspi.Accessible", "org.a11y.atspi.Component"],
                ),
                item(
                    "/label",
                    "/win",
                    "Welcome",
                    role::LABEL,
                    state_words(&[state::SHOWING, state::VISIBLE]),
                    &["org.a11y.atspi.Accessible", "org.a11y.atspi.Component"],
                ),
                item(
                    "/button",
                    "/win",
                    "Save",
                    role::PUSH_BUTTON,
                    state_words(&[
                        state::SENSITIVE,
                        state::ENABLED,
                        state::SHOWING,
                        state::VISIBLE,
                    ]),
                    &[
                        "org.a11y.atspi.Accessible",
                        "org.a11y.atspi.Component",
                        "org.a11y.atspi.Action",
                    ],
                ),
                item(
                    "/entry",
                    "/win",
                    "Name",
                    role::ENTRY,
                    state_words(&[
                        state::EDITABLE,
                        state::FOCUSED,
                        state::SENSITIVE,
                        state::ENABLED,
                        state::SHOWING,
                        state::VISIBLE,
                    ]),
                    &[
                        "org.a11y.atspi.Accessible",
                        "org.a11y.atspi.Component",
                        "org.a11y.atspi.Text",
                    ],
                ),
            ]
        }
    }

    struct FakeComponent {
        extents: (i32, i32, i32, i32),
        label: String,
    }
    #[zbus::interface(name = "org.a11y.atspi.Component")]
    impl FakeComponent {
        fn get_extents(&self, _coord_type: u32) -> (i32, i32, i32, i32) {
            self.extents
        }
        fn grab_focus(&self) -> bool {
            record(&format!("grab_focus:{}", self.label));
            true
        }
    }

    struct FakeAction;
    #[zbus::interface(name = "org.a11y.atspi.Action")]
    impl FakeAction {
        fn get_actions(&self) -> Vec<(String, String, String)> {
            vec![("click".into(), "Click".into(), String::new())]
        }
        fn do_action(&self, index: i32) -> bool {
            record(&format!("do_action:{index}"));
            true
        }
    }

    struct FakeText;
    #[zbus::interface(name = "org.a11y.atspi.Text")]
    impl FakeText {
        fn get_text(&self, _start: i32, _end: i32) -> String {
            String::new()
        }
    }

    struct PortalState {
        conn: Connection,
        screenshot: String,
    }

    impl PortalState {
        fn respond(
            &self,
            header: &zbus::message::Header<'_>,
            options: &Results,
            code: u32,
            results: Results,
        ) -> OwnedObjectPath {
            let token = result_string(options, "handle_token").unwrap_or_default();
            let sender = header
                .sender()
                .map(|name| name.to_string())
                .unwrap_or_default();
            let path = format!(
                "/org/freedesktop/portal/desktop/request/{}/{token}",
                sender.trim_start_matches(':').replace('.', "_")
            );
            let conn = self.conn.clone();
            let emit_path = path.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(30));
                let _ = conn.emit_signal(
                    None::<&str>,
                    emit_path.as_str(),
                    "org.freedesktop.portal.Request",
                    "Response",
                    &(code, results),
                );
            });
            OwnedObjectPath::try_from(path.as_str()).unwrap()
        }
    }

    struct FakeRemoteDesktop(std::sync::Arc<PortalState>);
    #[zbus::interface(name = "org.freedesktop.portal.RemoteDesktop")]
    impl FakeRemoteDesktop {
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            2
        }
        fn create_session(
            &self,
            options: Results,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) -> OwnedObjectPath {
            let mut results = Results::new();
            results.insert(
                "session_handle".into(),
                OwnedValue::try_from(Value::from("/org/freedesktop/portal/desktop/session/fake"))
                    .unwrap(),
            );
            self.0.respond(&header, &options, 0, results)
        }
        fn select_devices(
            &self,
            _session: OwnedObjectPath,
            options: Results,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) -> OwnedObjectPath {
            self.0.respond(&header, &options, 0, Results::new())
        }
        fn start(
            &self,
            _session: OwnedObjectPath,
            _parent: String,
            options: Results,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) -> OwnedObjectPath {
            if std::env::var_os("HOVER_FAKE_CANCEL")
                .is_some_and(|p| std::path::Path::new(&p).exists())
            {
                return self.0.respond(&header, &options, 1, Results::new());
            }
            let mut props = Results::new();
            props.insert(
                "position".into(),
                OwnedValue::try_from(Value::from((0i32, 0i32))).unwrap(),
            );
            props.insert(
                "size".into(),
                OwnedValue::try_from(Value::from((800i32, 600i32))).unwrap(),
            );
            let mut results = Results::new();
            results.insert(
                "devices".into(),
                OwnedValue::try_from(Value::from(3u32)).unwrap(),
            );
            results.insert(
                "streams".into(),
                OwnedValue::try_from(Value::from(vec![(55u32, props)])).unwrap(),
            );
            self.0.respond(&header, &options, 0, results)
        }
        fn notify_pointer_motion_absolute(
            &self,
            _session: OwnedObjectPath,
            _options: Results,
            stream: u32,
            x: f64,
            y: f64,
        ) {
            record(&format!("pointer:{stream}:{x:.0}:{y:.0}"));
        }
        fn notify_pointer_button(
            &self,
            _session: OwnedObjectPath,
            _options: Results,
            button: i32,
            state: u32,
        ) {
            record(&format!("button:{button}:{state}"));
        }
        fn notify_pointer_axis_discrete(
            &self,
            _session: OwnedObjectPath,
            _options: Results,
            axis: u32,
            steps: i32,
        ) {
            record(&format!("axis:{axis}:{steps}"));
        }
        #[zbus(name = "NotifyKeyboardKeysym")]
        fn notify_keyboard_keysym(
            &self,
            _session: OwnedObjectPath,
            _options: Results,
            keysym: i32,
            state: u32,
        ) {
            record(&format!("keysym:{keysym}:{state}"));
        }
    }

    struct FakeScreenCast(std::sync::Arc<PortalState>);
    #[zbus::interface(name = "org.freedesktop.portal.ScreenCast")]
    impl FakeScreenCast {
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            4
        }
        fn select_sources(
            &self,
            _session: OwnedObjectPath,
            options: Results,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) -> OwnedObjectPath {
            self.0.respond(&header, &options, 0, Results::new())
        }
    }

    struct FakeScreenshot(std::sync::Arc<PortalState>);
    #[zbus::interface(name = "org.freedesktop.portal.Screenshot")]
    impl FakeScreenshot {
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            2
        }
        fn screenshot(
            &self,
            _parent: String,
            options: Results,
            #[zbus(header)] header: zbus::message::Header<'_>,
        ) -> OwnedObjectPath {
            let mut results = Results::new();
            results.insert(
                "uri".into(),
                OwnedValue::try_from(Value::from(format!("file://{}", self.0.screenshot))).unwrap(),
            );
            self.0.respond(&header, &options, 0, results)
        }
    }

    struct FakeGlobalShortcuts;
    #[zbus::interface(name = "org.freedesktop.portal.GlobalShortcuts")]
    impl FakeGlobalShortcuts {
        #[zbus(property, name = "version")]
        fn version(&self) -> u32 {
            2
        }
    }

    struct FakeSession;
    #[zbus::interface(name = "org.freedesktop.portal.Session")]
    impl FakeSession {
        fn close(&self) {
            record("session_close");
        }
    }

    /// Child-process entry point; a no-op in a normal test run.
    #[test]
    fn fake_server_main() {
        let Ok(address) = std::env::var("HOVER_FAKE_BUS") else {
            return;
        };
        let screenshot = std::env::var("HOVER_FAKE_SHOT").unwrap();
        let image = image::RgbImage::from_pixel(800, 600, image::Rgb([40, 80, 120]));
        image.save(&screenshot).unwrap();
        let conn = zbus::blocking::connection::Builder::address(address.as_str())
            .unwrap()
            .build()
            .unwrap();
        let unique = conn.unique_name().unwrap().to_string();
        let portal_state = std::sync::Arc::new(PortalState {
            conn: conn.clone(),
            screenshot: screenshot.clone(),
        });
        let server = conn.object_server();
        server
            .at(
                "/org/a11y/bus",
                FakeBus {
                    address: address.clone(),
                },
            )
            .unwrap();
        server
            .at(
                "/org/a11y/atspi/accessible/root",
                FakeRegistry {
                    unique: unique.clone(),
                },
            )
            .unwrap();
        server.at("/app", FakeAppName).unwrap();
        server
            .at(
                "/app",
                FakeApp {
                    unique: unique.clone(),
                },
            )
            .unwrap();
        for (path, extents, label) in [
            ("/win", (0, 0, 800, 600), "window"),
            ("/label", (100, 50, 200, 30), "label"),
            ("/button", (100, 100, 120, 40), "Save"),
            ("/entry", (100, 200, 300, 40), "Name"),
        ] {
            server
                .at(
                    path,
                    FakeComponent {
                        extents,
                        label: label.into(),
                    },
                )
                .unwrap();
        }
        server.at("/button", FakeAction).unwrap();
        server.at("/entry", FakeText).unwrap();
        server
            .at(PORTAL_PATH, FakeRemoteDesktop(portal_state.clone()))
            .unwrap();
        server
            .at(PORTAL_PATH, FakeScreenCast(portal_state.clone()))
            .unwrap();
        server
            .at(PORTAL_PATH, FakeScreenshot(portal_state.clone()))
            .unwrap();
        server.at(PORTAL_PATH, FakeGlobalShortcuts).unwrap();
        server
            .at("/org/freedesktop/portal/desktop/session/fake", FakeSession)
            .unwrap();
        for name in ["org.a11y.Bus", "org.a11y.atspi.Registry", PORTAL_DEST] {
            conn.request_name(name).unwrap();
        }
        std::fs::write(std::env::var("HOVER_FAKE_READY").unwrap(), "ready").unwrap();
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[test]
    fn fake_portal_and_atspi_end_to_end() {
        if std::process::Command::new("dbus-daemon")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let dir = std::env::temp_dir().join(format!("hover-fake-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = dir.join("events.log");
        let ready = dir.join("ready");
        let cancel = dir.join("cancel");
        let shot = dir.join("shot.png");
        std::fs::write(&cancel, "1").unwrap();

        let mut daemon = std::process::Command::new("dbus-daemon")
            .args(["--session", "--print-address=1", "--nofork"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut lines = std::io::BufReader::new(daemon.stdout.take().unwrap());
        let mut address = String::new();
        lines.read_line(&mut address).unwrap();
        let address = address.trim().to_string();
        assert!(address.starts_with("unix:"), "{address}");

        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "platform::linux::fake_bus::fake_server_main",
                "--exact",
                "--nocapture",
            ])
            .env("HOVER_FAKE_BUS", &address)
            .env("HOVER_FAKE_EVENTS", &events)
            .env("HOVER_FAKE_READY", &ready)
            .env("HOVER_FAKE_CANCEL", &cancel)
            .env("HOVER_FAKE_SHOT", &shot)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            assert!(Instant::now() < deadline, "fake server did not start");
            std::thread::sleep(Duration::from_millis(50));
        }

        *TEST_BUS.lock().unwrap() = Some(address);
        *conns().lock().unwrap() = Conns::default();
        *session_slot().lock().unwrap() = None;
        *shared().lock().unwrap() = Shared::default();

        let native = Native;
        let permissions = native.permissions();
        assert!(permissions.accessibility, "{permissions:?}");
        assert!(permissions.monitor_allowed);
        assert!(permissions.capture);
        assert!(!permissions.monitor, "takeover must not be claimed");
        assert!(native.drive_ready());
        native.require_control().unwrap();

        let mut frame = native.observe(false).unwrap();
        frame.index().unwrap();
        assert_eq!(frame.window.app, "FakeApp");
        assert_eq!(frame.window.title, "Fake Window");
        let save = frame
            .targets
            .iter()
            .find(|t| t.label == "Save")
            .expect("Save target")
            .clone();
        assert_eq!(save.role, "button");
        let entry = frame
            .targets
            .iter()
            .find(|t| t.label == "Name")
            .expect("Name target")
            .clone();
        assert!(entry.editable && !entry.protected);
        assert!(frame.spans.iter().any(|s| s.text == "Welcome"));

        let lock = Interlock::default();
        let ticket = lock.begin().unwrap();
        let click = Action {
            target: save.clone(),
            gesture: Gesture::Click,
        };
        // Declined consent: clear error, no input recorded.
        let error = native
            .dispatch(&frame.window, &click, &lock, ticket)
            .unwrap_err();
        assert!(error.to_string().contains("not approved"), "{error}");
        std::fs::remove_file(&cancel).unwrap();
        shared().lock().unwrap().declined_at = None;

        native
            .dispatch(&frame.window, &click, &lock, ticket)
            .unwrap();
        let typing = Action {
            target: entry,
            gesture: Gesture::Type {
                text: "Hi".into(),
                submit: false,
            },
        };
        native
            .dispatch(&frame.window, &typing, &lock, ticket)
            .unwrap();
        let scroll = Action {
            target: save,
            gesture: Gesture::Scroll { lines: 6 },
        };
        native
            .dispatch(&frame.window, &scroll, &lock, ticket)
            .unwrap();

        let shot_frame = native.observe(true).unwrap();
        assert!(!shot_frame.jpeg.is_empty());
        let decoded = image::load_from_memory(&STANDARD.decode(&shot_frame.jpeg).unwrap()).unwrap();
        assert!(decoded.width() <= 1024 && decoded.height() <= 1024);

        // Stopped ticket refuses before any input.
        lock.stop();
        assert!(native
            .dispatch(&frame.window, &click, &lock, ticket)
            .is_err());

        let recorded = std::fs::read_to_string(&events).unwrap_or_default();
        assert!(recorded.contains("do_action:0"), "{recorded}");
        assert!(recorded.contains("grab_focus:Name"), "{recorded}");
        assert!(recorded.contains("keysym:72:1"), "{recorded}"); // 'H'
        assert!(recorded.contains("keysym:105:1"), "{recorded}"); // 'i'
        assert!(recorded.contains("pointer:55:160:120"), "{recorded}");
        assert!(recorded.contains("axis:0:-6"), "{recorded}");

        *TEST_BUS.lock().unwrap() = None;
        *conns().lock().unwrap() = Conns::default();
        *session_slot().lock().unwrap() = None;
        *shared().lock().unwrap() = Shared::default();
        let _ = child.kill();
        let _ = daemon.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
