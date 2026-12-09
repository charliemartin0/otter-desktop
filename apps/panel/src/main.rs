//! otter-panel-gui - one window over `otter-panel`'s view: every node on the
//! tailnet, what each one says about itself, and nothing that can change them.
//!
//! READ-ONLY, BY DECISION. There is no shell, no start/stop, no "restart the
//! kit", no button anywhere that changes a node - not a disabled one, not a
//! future one. A window that can act on every machine on a tailnet is the most
//! valuable thing in the system to steal, and v1 does not need to be it. The
//! header says so, and the only thing this program writes is its own state.
//!
//! It reads one object: `GET /` on the collector's unix socket
//! (the view in charliemartin0/otter `docs/panel.md`). It never reads `tailscale` and never classifies a node's
//! tailnet: the header's state is `otter-tailnet`'s five states, carried by the
//! collector, and the detail pane is the node's own contract.
//!
//! `cargo run -p otter-panel-gui` opens the window; `-- --snap panel.png`
//! renders it headless against whatever the socket answers.

#![forbid(unsafe_code)]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use rune::tok::{self, radius, type_};
use rune::{col, el, row, text, App, AppHandle, AppSpec, Cx, El, ScrollSpec, Tx};
use serde::Deserialize;

const DEFAULT_SOCKET: &str = "/run/otter/panel.sock";
const REFRESH: Duration = Duration::from_secs(2);

// --- the collector's view, as charliemartin0/otter `docs/panel.md` documents it ---

#[derive(Debug, Clone, Deserialize, Default)]
struct View {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    generated_at: String,
    #[serde(default)]
    collector: Collector,
    #[serde(default)]
    tailnet: Option<Tailnet>,
    #[serde(default)]
    sessions: Option<FleetSessions>,
    #[serde(default)]
    unavailable: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    counts: Counts,
    #[serde(default)]
    nodes: Vec<Node>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Collector {
    #[serde(default)]
    hostname: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    interval_seconds: u64,
    #[serde(default)]
    socket: Option<String>,
    #[serde(default)]
    read_only: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Tailnet {
    #[serde(default)]
    state: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    node: Option<String>,
    #[serde(default)]
    ip: Option<String>,
    #[serde(default)]
    tailnet: Option<String>,
    #[serde(default)]
    dns_name: Option<String>,
}

/// What the *collector* knows about sessions, from Capy's API. `scope` is
/// `"fleet"`: the API lists threads but not the machine each runs on, so this
/// number is never printed against a node - the node's own contract says null
/// with its reason, and this says which of the two facts it is.
#[derive(Debug, Clone, Deserialize, Default)]
struct FleetSessions {
    #[serde(default)]
    configured: bool,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    as_of: Option<String>,
    #[serde(default)]
    age_seconds: Option<i64>,
    #[serde(default)]
    stale: bool,
    #[serde(default)]
    unavailable: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    threads: Option<u64>,
    #[serde(default)]
    working: Option<u64>,
    #[serde(default)]
    waiting: Option<u64>,
    #[serde(default)]
    idle: Option<u64>,
    #[serde(default)]
    failed: Option<u64>,
    #[serde(default)]
    approvals_waiting: Option<u64>,
    #[serde(default)]
    needs_you: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Counts {
    #[serde(default)]
    nodes: u64,
    #[serde(default)]
    online: u64,
    #[serde(default)]
    reachable: u64,
    #[serde(default)]
    stale: u64,
    #[serde(default)]
    sessions_known: u64,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Node {
    #[serde(default)]
    key: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    fqdn: Option<String>,
    #[serde(default)]
    ip: Option<String>,
    #[serde(default)]
    self_: bool,
    #[serde(default)]
    online: bool,
    #[serde(default)]
    reachable: bool,
    #[serde(default)]
    last_seen: Option<String>,
    #[serde(default)]
    age_seconds: Option<i64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    report: Option<Report>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Report {
    #[serde(default)]
    role: String,
    #[serde(default)]
    hostname: String,
    #[serde(default)]
    os: Os,
    #[serde(default)]
    tailscale: Option<Tailnet>,
    #[serde(default)]
    kit: Kit,
    #[serde(default)]
    power: Option<Power>,
    #[serde(default)]
    network: Option<Network>,
    #[serde(default)]
    sessions: Option<Sessions>,
    #[serde(default)]
    storage: Option<Storage>,
    #[serde(default)]
    uptime_seconds: Option<u64>,
    #[serde(default)]
    unavailable: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Os {
    #[serde(default)]
    pretty: Option<String>,
    #[serde(default)]
    build: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Kit {
    #[serde(default)]
    present: bool,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    services: std::collections::BTreeMap<String, String>,
}

/// `otter-power status --json`'s answer, projected by `otter-status` (#124):
/// the profile and the reason are otter-power's, and this window only shows
/// them. `ac` and `battery` are null on a machine that reads no power supply -
/// a server - which is a state to draw, not a gap to fill in.
#[derive(Debug, Clone, Deserialize, Default)]
struct Power {
    #[serde(default)]
    driver: Option<String>,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    wanted: Option<String>,
    #[serde(default)]
    ac: Option<bool>,
    #[serde(default)]
    battery: Option<u64>,
    #[serde(default)]
    reason: Option<String>,
}

/// Whether the machine has a radio at all (otter#151), from the contract's own
/// `network` member: the bus is read, not the interface list, so a card whose
/// firmware never loaded still counts as wireless. `false` is a machine with a
/// cable, and it is what tells "its link is down" from "it has no way onto the
/// network".
#[derive(Debug, Clone, Deserialize, Default)]
struct Network {
    #[serde(default)]
    wireless: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Sessions {
    #[serde(default)]
    threads: Option<u64>,
    #[serde(default)]
    working: Option<u64>,
    #[serde(default)]
    idle: Option<u64>,
    #[serde(default)]
    approvals_waiting: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Storage {
    #[serde(default)]
    root_used_pct: Option<u64>,
    #[serde(default)]
    home_free_bytes: Option<u64>,
}

// --- reading the collector ------------------------------------------------

/// One HTTP/1.1 GET over the unix socket. `Connection: close`, so the answer is
/// "everything until EOF" and there is no chunked body to parse.
fn read_view(socket: &str) -> Result<View, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => format!(
            "the collector is not answering on {socket}: start it with\n\
             sudo systemctl enable --now otter-panel.service otter-panel.socket\n({e})"
        ),
        _ => format!("cannot reach the collector on {socket}: {e}"),
    })?;
    let timeout = Some(REFRESH * 2);
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .map_err(|e| format!("cannot ask the collector on {socket}: {e}"))?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("cannot read the collector's answer: {e}"))?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "the collector answered without headers".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let status = head.lines().next().unwrap_or_default();
    if !status.contains(" 200 ") {
        let body = String::from_utf8_lossy(&raw[split + 4..]);
        return Err(format!("the collector answered {status}: {}", body.trim()));
    }
    serde_json::from_slice(&raw[split + 4..])
        .map_err(|e| format!("the collector's answer is not the documented view: {e}"))
}

/// The collector is polled off the UI thread and the newest answer replaces the
/// last; `AppHandle::update_if` wakes the window. A failed read keeps the last
/// view and shows the error: the window must not blank because the collector
/// restarted, exactly as the collector must not blank because a node dropped.
fn spawn_refresh(handle: AppHandle<State>, socket: String) {
    std::thread::spawn(move || loop {
        let answer = read_view(&socket);
        handle.update_if(move |s: &mut State, tx: &mut Tx| {
            s.attempts += 1;
            match answer {
                Ok(view) => {
                    s.view = Some(view);
                    s.error = None;
                }
                Err(err) => s.error = Some(err),
            }
            s.refreshed = Some(Instant::now());
            tx.instant();
            true
        });
        std::thread::sleep(REFRESH);
    });
}

// --- state ----------------------------------------------------------------

struct State {
    view: Option<View>,
    error: Option<String>,
    socket: String,
    selected: Option<String>,
    refreshed: Option<Instant>,
    attempts: u64,
}

impl State {
    /// The first read is synchronous, so the very first frame is the current
    /// view instead of an empty one - and a headless `--snap` (which renders
    /// before a background thread could run) shows the real window.
    fn new(socket: String) -> Self {
        let (view, error) = match read_view(&socket) {
            Ok(view) => (Some(view), None),
            Err(err) => (None, Some(err)),
        };
        Self { view, error, socket, selected: None, refreshed: Some(Instant::now()), attempts: 1 }
    }

    /// The node the detail pane shows: the selected one while it still exists,
    /// otherwise the first node. The list is the source of truth, so a node that
    /// leaves the tailnet does not leave the selection pointing at nothing.
    fn current(&self) -> Option<&Node> {
        let view = self.view.as_ref()?;
        match &self.selected {
            Some(key) => view.nodes.iter().find(|n| &n.key == key).or_else(|| view.nodes.first()),
            None => view.nodes.first(),
        }
    }
}

// --- small pieces ---------------------------------------------------------

fn chip(label: impl Into<String>, color: rune::Color, t: tok::Theme, dark: bool) -> El {
    let _ = t;
    el()
        .px(8.0)
        .py(2.0)
        .radius(radius::SM)
        .fill(color.alpha(if dark { 0.16 } else { 0.12 }))
        .child(text(label).font(type_::LABEL).color(color))
}

fn tint(t: tok::Theme) -> rune::Color {
    t.card
}

fn status_color(state: &str, dark: bool) -> rune::Color {
    match state {
        "running" => tok::accent(4, dark),
        "needs_login" | "expired" => tok::accent(3, dark),
        _ => tok::accent(2, dark),
    }
}

fn kv(label: &str, value: impl Into<String>, t: tok::Theme) -> El {
    row()
        .w_full()
        .gap(12.0)
        .child(text(label.to_string()).font(type_::LABEL).color(t.text_secondary).w(120.0))
        .child(text(value.into()).font(type_::BODY).color(t.text).grow(1.0))
}

fn human_age(seconds: i64) -> String {
    match seconds {
        s if s < 5 => "just now".to_string(),
        s if s < 60 => format!("{s}s ago"),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86400 => format!("{}h {}m ago", s / 3600, (s % 3600) / 60),
        s => format!("{}d ago", s / 86400),
    }
}

fn human_uptime(seconds: u64) -> String {
    match seconds {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86400 => format!("{}h {}m", s / 3600, (s % 3600) / 60),
        s => format!("{}d {}h", s / 86400, (s % 86400) / 3600),
    }
}

fn human_bytes(bytes: u64) -> String {
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

fn sessions_text(sessions: &Sessions) -> String {
    match (sessions.threads, sessions.working, sessions.idle, sessions.approvals_waiting) {
        (Some(threads), Some(working), Some(idle), approvals) => {
            let waiting = approvals.unwrap_or(0);
            if waiting > 0 {
                format!("{threads} threads · {working} working · {idle} idle · {waiting} waiting on approval")
            } else {
                format!("{threads} threads · {working} working · {idle} idle")
            }
        }
        _ => "not reported by this node".to_string(),
    }
}

// --- the view -------------------------------------------------------------

/// One line for the detail pane. A server has a profile and no battery, so it
/// reads "performance - no battery"; a machine whose otter-status predates the
/// block says so instead of pretending to have no battery.
fn power_text(power: &Option<Power>, report: &Report) -> String {
    let Some(p) = power else {
        return format!(
            "not reported - {}",
            report
                .unavailable
                .get("power")
                .cloned()
                .unwrap_or_else(|| "this node runs an otter-status without the power block".into())
        );
    };
    let profile = p.profile.clone().unwrap_or_else(|| "no profile".into());
    let supply = match (p.ac, p.battery) {
        (Some(true), Some(pct)) => format!("on AC, {pct}%"),
        (Some(false), Some(pct)) => format!("on battery, {pct}%"),
        (None, Some(pct)) => format!("{pct}%"),
        (Some(true), None) => "on AC".into(),
        (Some(false), None) => "on battery".into(),
        (None, None) => "no battery".into(),
    };
    match &p.reason {
        Some(reason) => format!("{profile} - {supply} - {reason}"),
        None => format!("{profile} - {supply}"),
    }
}

/// One word, because that is the whole answer: a radio or a cable. Unknown when
/// the node predates the member or could not read its bus, with its reason.
fn network_text(network: &Option<Network>, report: &Report) -> String {
    match network.as_ref().and_then(|n| n.wireless) {
        Some(true) => "wireless".into(),
        Some(false) => "wired".into(),
        None => format!(
            "not reported - {}",
            report
                .unavailable
                .get("network")
                .cloned()
                .unwrap_or_else(|| "this node runs an otter-status without the network member".into())
        ),
    }
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let t = tok::theme(dark);
    let fill = t.bg;
    let mut page = col().w_full().h_full().padding(20.0).gap(14.0).fill(fill);
    page = page.child(header(s, dark, t));
    if let Some(err) = &s.error {
        page = page.child(error_banner(err, s.view.is_some(), dark, t));
    }
    page = match &s.view {
        Some(view) => page.child(body(s, view, dark, t)),
        None => page.child(empty(dark, t)),
    };
    page.child(footer(s, dark, t))
}

fn header(s: &State, dark: bool, t: tok::Theme) -> El {
    let mut title = row().w_full().gap(10.0).center_y();
    title = title.child(text("Otter panel").font(type_::TITLE).color(t.text));
    if let Some(view) = &s.view {
        let state = view.tailnet.as_ref().map(|t| t.state.as_str()).unwrap_or("unknown");
        title = title.child(chip(tailnet_label(state, view.tailnet.as_ref()), status_color(state, dark), t, dark));
        let detail = match view.tailnet.as_ref() {
            Some(tn) if tn.state == "running" => format!(
                "{}{}{}",
                tn.node.clone().unwrap_or_else(|| "this node".into()),
                tn.ip.clone().map(|ip| format!(" · {ip}")).unwrap_or_default(),
                tn.tailnet.clone().map(|n| format!(" · {n}")).unwrap_or_default(),
            ),
            Some(tn) => tn.reason.clone().unwrap_or_else(|| "no reason reported".into()),
            None => view
                .unavailable
                .get("tailnet")
                .cloned()
                .unwrap_or_else(|| "the collector did not report a tailnet state".into()),
        };
        title = title.child(text(detail).font(type_::BODY).color(t.text_secondary));
    } else {
        title = title.child(text("waiting for the collector").font(type_::BODY).color(t.text_secondary));
    }
    title = title.child(rune::spacer()).child(chip("read-only", tok::accent(5, dark), t, dark));

    let mut sub = row().w_full().gap(16.0).center_y();
    if let Some(view) = &s.view {
        let c = &view.counts;
        let cached = view.unavailable.contains_key("inventory");
        let line = format!(
            "{}{} nodes · {} online · {} answering · {} stale",
            if cached { "last known view · " } else { "" },
            c.nodes,
            c.online,
            c.reachable,
            c.stale,
        );
        sub = sub.child(text(line).font(type_::LABEL).color(t.text_secondary));
        sub = sub.child(sessions_chip(view.sessions.as_ref(), dark, t));
        if let Some(at) = s.refreshed {
            let age = at.elapsed().as_secs() as i64;
            sub = sub.child(text(format!("refreshed {}", human_age(age))).font(type_::LABEL).color(t.text_secondary));
        }
    }
    col().w_full().gap(6.0).child(title).child(sub)
}

/// The fleet's session count, labelled as the collector's knowledge: a
/// configured count with its age when it is cached, "not configured" when no
/// key or project is set, and "not reported" when the collector did not say.
fn sessions_chip(sessions: Option<&FleetSessions>, dark: bool, t: tok::Theme) -> El {
    let Some(f) = sessions else {
        return chip("sessions: not reported", tok::accent(5, dark), t, dark);
    };
    if !f.configured || f.unavailable {
        let why = f.reason.clone().or_else(|| f.error.clone()).unwrap_or_default();
        let label = if why.is_empty() {
            "sessions: not configured".to_string()
        } else {
            format!("sessions: not configured - {why}")
        };
        return chip(label, tok::accent(5, dark), t, dark);
    }
    let mut label = match f.threads {
        Some(n) => format!("{n} sessions"),
        None => "sessions unavailable".to_string(),
    };
    if let Some(w) = f.working.filter(|w| *w > 0) {
        label.push_str(&format!(" · {w} working"));
    }
    if let Some(a) = f.approvals_waiting.filter(|a| *a > 0) {
        label.push_str(&format!(" · {a} waiting on approval"));
    }
    if f.stale {
        let age = f.age_seconds.map(human_age).unwrap_or_else(|| "earlier".into());
        label.push_str(&format!(" · last known {age}"));
    }
    label.push_str(&format!(" · {}", f.source.clone().unwrap_or_else(|| "capy-api".into())));
    chip(
        label,
        if f.stale { tok::accent(3, dark) } else { tok::accent(0, dark) },
        t,
        dark,
    )
}

fn tailnet_label(state: &str, tn: Option<&Tailnet>) -> String {
    match state {
        "running" => "on the tailnet".to_string(),
        "needs_login" => match tn.and_then(|t| t.reason.as_deref()) {
            Some("stopped") => "tailnet down".to_string(),
            Some("starting") => "tailnet starting".to_string(),
            _ => "not on a tailnet".to_string(),
        },
        "expired" => "tailnet key expired".to_string(),
        "absent" => "no tailscale".to_string(),
        "error" => "tailnet error".to_string(),
        other => other.to_string(),
    }
}

fn error_banner(err: &str, stale: bool, dark: bool, t: tok::Theme) -> El {
    let color = tok::accent(3, dark);
    col()
        .w_full()
        .gap(6.0)
        .padding(12.0)
        .radius(radius::MD)
        .fill(color.alpha(if dark { 0.12 } else { 0.10 }))
        .child(
            text(if stale { "The collector stopped answering - this is the last view it gave" } else { "No view from the collector yet" })
                .font(type_::SECTION)
                .color(color),
        )
        .child(text(err.to_string()).font(type_::BODY.mono()).color(t.text))
}

fn empty(dark: bool, t: tok::Theme) -> El {
    col()
        .w_full()
        .grow(1.0)
        .center()
        .gap(8.0)
        .radius(radius::LG)
        .fill(t.card)
        .child(text("Listening on the collector's unix socket").font(type_::TITLE).color(t.text))
        .child(
            text("Nothing has been served yet. The collector fills this window every few seconds.")
                .font(type_::BODY)
                .color(t.text_secondary),
        )
        .child(
            text(format!("socket {}", std::env::var("OTTER_PANEL_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into())))
                .font(type_::BODY.mono())
                .color(t.text_secondary),
        )
        .child(chip("read-only", tok::accent(5, dark), t, dark))
}

fn body(s: &State, view: &View, dark: bool, t: tok::Theme) -> El {
    if view.nodes.is_empty() {
        return no_nodes(view, t);
    }
    let list = node_list(s, view, dark, t);
    let detail = match s.current() {
        Some(node) => detail_pane(node, dark, t),
        None => col(),
    };
    row().w_full().grow(1.0).gap(14.0).child(list).child(detail)
}

fn no_nodes(view: &View, t: tok::Theme) -> El {
    let why = view
        .unavailable
        .get("inventory")
        .cloned()
        .unwrap_or_else(|| "the tailnet has no member carrying an Otter tag".into());
    col()
        .w_full()
        .grow(1.0)
        .center()
        .gap(8.0)
        .child(text("No Otter nodes in the view").font(type_::TITLE).color(t.text))
        .child(text(why).font(type_::BODY).color(t.text_secondary))
}

fn node_list(s: &State, view: &View, dark: bool, t: tok::Theme) -> El {
    let mut list = col().key("nodes").w(330.0).h_full().gap(6.0).scroll(ScrollSpec::default());
    for node in &view.nodes {
        let key = node.key.clone();
        let selected = s.current().map(|n| n.key == node.key).unwrap_or(false);
        let status = if !node.reachable {
            "stale".to_string()
        } else if node.online {
            "online".to_string()
        } else {
            "offline".to_string()
        };
        let status_color = if node.reachable && node.online {
            tok::accent(4, dark)
        } else {
            tok::accent(3, dark)
        };
        let role = node.report.as_ref().map(|r| r.role.clone()).unwrap_or_else(|| "unknown".into());
        let kit = node
            .report
            .as_ref()
            .and_then(|r| r.kit.version.clone())
            .unwrap_or_else(|| if node.report.as_ref().map(|r| r.kit.present).unwrap_or(false) { "kit".into() } else { "-".into() });
        let sessions = match node.report.as_ref().and_then(|r| r.sessions.as_ref()) {
            Some(sessions) if sessions.threads.is_some() => format!("{} sessions", sessions.threads.unwrap_or(0)),
            _ => "sessions -".to_string(),
        };
        let second = format!(
            "{} · {} · {} · {}",
            role,
            node.ip.clone().unwrap_or_else(|| "no address".into()),
            kit,
            sessions,
        );
        let mut row = row().key(format!("node-{}", node.key)).w_full().padding(10.0).gap(10.0).center_y()
            .radius(radius::MD)
            .fill(if selected { t.card } else { tint(t) })
            .on_press(move |s: &mut State| s.selected = Some(key.clone()))
            .child(el().size(8.0, 8.0).radius(4.0).fill(status_color))
            .child(
                col().gap(2.0).grow(1.0)
                    .child(text(node.name.clone()).font(type_::TITLE).color(t.text))
                    .child(text(second).font(type_::LABEL).color(t.text_secondary)),
            );
        if node.self_ {
            row = row.child(chip("collector", tok::accent(0, dark), t, dark));
        }
        if status != "online" {
            row = row.child(chip(status, status_color, t, dark));
        }
        list = list.child(row);
    }
    list
}

/// The node's own MagicDNS name, when it reported one: the collector's `fqdn`
/// is the inventory's view, this is the node's.
fn report_dns(node: &Node) -> Option<String> {
    node.report
        .as_ref()
        .and_then(|r| r.tailscale.as_ref())
        .and_then(|tn| tn.dns_name.clone())
}

fn detail_pane(node: &Node, dark: bool, t: tok::Theme) -> El {
    let mut head = row().w_full().gap(8.0).center_y()
        .child(text(node.name.clone()).font(type_::TITLE).color(t.text));
    head = head.child(chip(
        if node.report.is_some() { node.report.as_ref().map(|r| r.role.as_str()).unwrap_or("unknown") } else { "no report" },
        tok::accent(0, dark),
        t,
        dark,
    ));
    if node.self_ {
        head = head.child(chip("this collector", tok::accent(5, dark), t, dark));
    }
    if !node.reachable {
        head = head.child(chip("last seen", tok::accent(3, dark), t, dark));
    }
    let mut pane = col().key("detail").grow(1.0).h_full().gap(10.0).padding(16.0).radius(radius::LG)
        .fill(t.card).scroll(ScrollSpec::default())
        .child(head);
    if let Some(fqdn) = node.fqdn.clone().or_else(|| report_dns(node)) {
        pane = pane.child(text(fqdn).font(type_::BODY.mono()).color(t.text_secondary));
    }
    if let Some(err) = &node.error {
        let color = tok::accent(3, dark);
        pane = pane.child(
            col().w_full().gap(4.0).padding(10.0).radius(radius::SM).fill(color.alpha(0.12))
                .child(text(if node.reachable { "The node reported an error" } else { "Unreachable" }).font(type_::SECTION).color(color))
                .child(text(err.clone()).font(type_::BODY.mono()).color(t.text)),
        );
    }
    let Some(report) = &node.report else {
        return pane.child(
            text("This node has never answered. Its contract appears here once it does.")
                .font(type_::BODY)
                .color(t.text_secondary),
        );
    };

    pane = pane.child(rune::hairline(t.separator));
    let os = match (&report.os.pretty, &report.os.build) {
        (Some(pretty), Some(build)) => format!("{pretty} · build {build}"),
        (Some(pretty), None) => pretty.clone(),
        _ => "not reported".into(),
    };
    pane = pane.child(kv("hostname", report.hostname.clone(), t));
    pane = pane.child(kv("os", os, t));
    let tailnet = match &report.tailscale {
        Some(tn) if tn.state == "running" => format!(
            "running · {}{}",
            tn.ip.clone().unwrap_or_else(|| "no address".into()),
            tn.tailnet.clone().map(|n| format!(" · {n}")).unwrap_or_default()
        ),
        Some(tn) => format!(
            "{}{}",
            tn.state.clone(),
            tn.reason.clone().map(|r| format!(" · {r}")).unwrap_or_default()
        ),
        None => report
            .unavailable
            .get("tailscale")
            .cloned()
            .unwrap_or_else(|| "not reported".into()),
    };
    pane = pane.child(kv("tailnet", tailnet, t));
    pane = pane.child(kv("power", power_text(&report.power, report), t));
    pane = pane.child(kv("network", network_text(&report.network, report), t));

    pane = pane.child(rune::hairline(t.separator));
    if report.kit.present {
        let services = if report.kit.services.is_empty() {
            String::new()
        } else {
            format!(
                " · {}",
                report
                    .kit
                    .services
                    .iter()
                    .map(|(unit, state)| format!("{unit} {state}"))
                    .collect::<Vec<_>>()
                    .join(" · ")
            )
        };
        pane = pane.child(kv("kit", format!("otter-holt {}", report.kit.version.clone().unwrap_or_else(|| "?".into())), t));
        pane = pane.child(kv(
            "image",
            format!("{}{}", report.kit.image.clone().unwrap_or_else(|| "-".into()), services),
            t,
        ));
    } else {
        pane = pane.child(kv("kit", "not installed (this is a client)", t));
    }

    pane = pane.child(match &report.sessions {
        Some(sessions) if sessions.threads.is_some() => kv("sessions", sessions_text(sessions), t),
        _ => kv(
            "sessions",
            format!(
                "not reported - {}",
                report
                    .unavailable
                    .get("sessions")
                    .cloned()
                    .unwrap_or_else(|| "this node keeps no session record".into())
            ),
            t,
        ),
    });

    let storage = match &report.storage {
        Some(st) => match (st.root_used_pct, st.home_free_bytes) {
            (Some(pct), Some(free)) => format!("{pct}% of / used · {} free in home", human_bytes(free)),
            (Some(pct), None) => format!("{pct}% of / used"),
            _ => "not reported".into(),
        },
        None => report
            .unavailable
            .get("storage.root_used_pct")
            .cloned()
            .unwrap_or_else(|| "not reported".into()),
    };
    pane = pane.child(kv("storage", storage, t));
    pane = pane.child(kv(
        "uptime",
        report.uptime_seconds.map(human_uptime).unwrap_or_else(|| "not reported".into()),
        t,
    ));
    pane = pane.child(kv(
        "last seen",
        match (node.age_seconds.map(human_age), &node.last_seen) {
            (Some(age), Some(at)) => format!("{age} ({at})"),
            (Some(age), None) => age,
            _ => "never".into(),
        },
        t,
    ));
    if !report.unavailable.is_empty() {
        pane = pane.child(rune::hairline(t.separator));
        pane = pane.child(
            text("Not reported by this node, with its reasons").font(type_::SECTION).color(t.text_secondary),
        );
        for (field, reason) in &report.unavailable {
            pane = pane.child(kv(field, reason.clone(), t));
        }
    }
    pane
}

fn footer(s: &State, dark: bool, t: tok::Theme) -> El {
    let mut line = String::new();
    if let Some(view) = &s.view {
        line = format!(
            "{} {} · {} · every {}s{}",
            "otter-panel",
            view.collector.version.clone(),
            view.collector.hostname.clone(),
            view.collector.interval_seconds,
            if view.schema == 1 { String::new() } else { format!(" · view schema {} (this window knows 1)", view.schema) },
        );
    }
    if line.is_empty() {
        line = String::from("no view yet");
    }
    let _ = s.attempts;
    let read_only = s.view.as_ref().map(|v| v.collector.read_only).unwrap_or(true);
    let socket = s
        .view
        .as_ref()
        .and_then(|v| v.collector.socket.clone())
        .unwrap_or_else(|| s.socket.clone());
    row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(text(line).font(type_::LABEL).color(t.text_secondary))
        .child(rune::spacer())
        .child(text(socket).font(type_::LABEL.mono()).color(t.text_secondary))
        .child(chip(
            if read_only { "read-only: this window cannot change a node" } else { "the collector reported a writable view - refusing to guess" },
            tok::accent(5, dark),
            t,
            dark,
        ))
}

// --- main -----------------------------------------------------------------

fn socket_path() -> String {
    std::env::var("OTTER_PANEL_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.to_string())
}

fn main() {
    let socket = socket_path();
    let spec = AppSpec::<State> {
        // `--scene stale` selects the first node the collector could not reach,
        // so a headless render shows what a person would click to see.
        scenes: &[
            // `--scene stale` selects the first node the collector could not
            // reach, so a headless render shows what a person would click to see.
            ("stale", |s: &mut State| {
                s.selected = s
                    .view
                    .as_ref()
                    .and_then(|v| v.nodes.iter().find(|n| !n.reachable))
                    .map(|n| n.key.clone());
            }),
            // `--scene client` selects the first client, which is the machine
            // that has a battery to show (a server reads none).
            ("client", |s: &mut State| {
                s.selected = s
                    .view
                    .as_ref()
                    .and_then(|v| {
                        v.nodes.iter().find(|n| {
                            n.report.as_ref().map(|r| r.role == "client").unwrap_or(false)
                        })
                    })
                    .map(|n| n.key.clone());
            }),
        ],
        ..AppSpec::new("Otter panel", (1100.0, 680.0), || unreachable!(), view)
    };
    let app = App::new(spec);
    let handle = app.handle();
    let init_socket = socket.clone();
    let ready_handle = handle.clone();
    let ready_socket = socket.clone();
    app.init(move || State::new(init_socket))
        .on_ready(move |_| spawn_refresh(ready_handle.clone(), ready_socket.clone()))
        .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view_of(raw: &str) -> View {
        serde_json::from_str(raw).expect("a collector fixture must parse")
    }

    #[test]
    fn a_full_view_parses_with_its_nodes_and_its_fleet_sessions() {
        let v = view_of(include_str!("../tests/fixtures/pool.json"));
        assert_eq!(v.schema, 1);
        assert_eq!(v.counts.nodes, 4);
        assert_eq!(v.counts.reachable, 4);
        assert_eq!(v.tailnet.as_ref().map(|t| t.state.as_str()), Some("running"));
        let f = v.sessions.as_ref().expect("a configured fixture has sessions");
        assert!(f.configured, "the fixture carries a key");
        assert_eq!(f.scope.as_deref(), Some("fleet"));
        assert_eq!(f.threads, Some(5));
        assert_eq!(f.approvals_waiting, Some(1));
        // Every node's own contract still says it cannot count.
        assert!(v.nodes.iter().all(|n| n
            .report
            .as_ref()
            .map(|r| r.sessions.is_none())
            .unwrap_or(true)));
    }

    #[test]
    fn a_server_reads_as_a_profile_with_no_battery_and_an_old_node_as_unknown() {
        let v = view_of(include_str!("../tests/fixtures/pool.json"));
        let server = v.nodes.iter().find(|n| n.name == "otter-1").unwrap();
        let report = server.report.as_ref().expect("the fixture has a report");
        assert_eq!(
            network_text(&report.network, report),
            "wired",
            "a server with a cable says so in one word"
        );
        assert_eq!(
            power_text(&report.power, report),
            "performance - no battery - server: the rule wants performance on AC or battery"
        );
        let client = v.nodes.iter().find(|n| n.name == "otter-client-b").unwrap();
        let report = client.report.as_ref().expect("the fixture has a report");
        assert_eq!(network_text(&report.network, report), "wireless");
        assert_eq!(
            power_text(&report.power, report),
            "balanced - on AC, 82% - on AC: the client rule wants balanced"
        );
        // raft-client's otter-status predates the block: unknown, not battery-less.
        let old = v.nodes.iter().find(|n| n.name == "raft-client").unwrap();
        let report = old.report.as_ref().expect("the fixture has a report");
        assert!(report.power.is_none());
        assert!(power_text(&report.power, report).starts_with("not reported - "));
        assert_eq!(network_text(&report.network, report), "not reported - this node runs an otter-status without the network member");
    }

    #[test]
    fn a_newer_member_is_ignored_not_a_reason_to_drop_a_node() {
        // otter#148: inside a known schema the contract is additive. A collector
        // that grows a member, or a node whose report carries one this window has
        // never seen, must not make it refuse the view or lose a node.
        let raw = include_str!("../tests/fixtures/pool.json")
            .replacen("\"schema\": 1", "\"schema\": 1, \"network\": {\"wireless\": true}", 1)
            .replacen(
                "\"role\": \"server\"",
                "\"role\": \"server\", \"future\": \"a member from a newer otter\"",
                1,
            );
        let v = view_of(&raw);
        assert_eq!(v.nodes.len(), 4, "no node is dropped for an unknown member");
        let server = v.nodes.iter().find(|n| n.name == "otter-1").unwrap();
        let report = server.report.as_ref().expect("the report still parses");
        assert_eq!(report.power.as_ref().and_then(|p| p.profile.as_deref()), Some("performance"));
    }

    #[test]
    fn an_unreachable_node_keeps_its_report_its_error_and_its_age() {
        let v = view_of(include_str!("../tests/fixtures/stale.json"));
        let stale = v
            .nodes
            .iter()
            .find(|n| !n.reachable)
            .expect("the fixture has one unreachable node");
        assert!(stale.report.is_some(), "the last good report is kept");
        assert!(stale.error.is_some(), "and the reason it is stale");
        assert!(stale.age_seconds.unwrap_or(0) >= 60, "and its age");
    }

    #[test]
    fn a_machine_off_the_tailnet_says_so_instead_of_listing_nothing() {
        let v = view_of(include_str!("../tests/fixtures/no-tailnet.json"));
        let t = v.tailnet.as_ref().expect("the state is carried, not dropped");
        assert_eq!(t.state, "needs_login");
        assert!(v.unavailable.contains_key("inventory"));
        assert!(!v.nodes.is_empty(), "the cache is still the list");
    }

    #[test]
    fn no_key_is_not_configured_rather_than_zero() {
        let v = view_of(include_str!("../tests/fixtures/unconfigured.json"));
        let f = v.sessions.as_ref().expect("the state is carried");
        assert!(!f.configured);
        assert_eq!(f.threads, None, "never a fabricated zero");
        assert!(f.reason.as_deref().unwrap_or("").contains("not reported"));
    }

    #[test]
    fn formatting_is_honest_about_ages_and_sizes() {
        assert_eq!(human_age(3), "just now");
        assert_eq!(human_age(42), "42s ago");
        assert_eq!(human_age(262), "4m ago");
        assert_eq!(human_age(7200), "2h 0m ago");
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1536), "1.5 KiB");
        assert_eq!(human_uptime(3600), "1h 0m");
    }

    #[test]
    fn a_node_report_with_no_sessions_reads_as_not_reported() {
        let sessions = Sessions { threads: None, working: None, idle: None, approvals_waiting: None };
        assert_eq!(sessions_text(&sessions), "not reported by this node");
    }
}
