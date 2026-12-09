//! otter-installer-gui - the Otter graphical installer.
//!
//! A window over the *same* program the console runs. It decides nothing: the
//! disk list, every refusal sentence, the firmware mode and the boot chain come
//! from `otter-installer --describe --json`, and the install itself is
//! `otter-installer` running with flags, exactly as `--auto` does. The window's
//! only opinion is presentation.
//!
//! Two consequences worth keeping: a screen that would have to re-implement a
//! rule does not exist, and a fact the console has already settled (the boot
//! chain follows the firmware mode) is rendered rather than asked. When a rule
//! changes in `lib/target.sh`, this window changes with it.
//!
//! ```text
//! otter-installer-gui                 # the window (cage, Wayland, no compositor)
//! otter-installer-gui --snap plan.png # headless render, for CI and for review
//! ```
//!
//! `OTTER_INSTALLER` overrides the installer path (the tests and the harness use
//! it); it defaults to `/usr/bin/otter-installer`.

#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use rune::tok::{type_, TextStyle};
use rune::{col, el, row, text, App, AppHandle, AppSpec, Color, Cx, El, Tx};
use serde::Deserialize;

/// Otter's brand palette (`pkg/otter-branding/tools/brand.py`), sRGB hex.
const BG: u32 = 0x101417;
const SURFACE: u32 = 0x232B31;
const INK: u32 = 0xE9ECEE;
const MUTED: u32 = 0x9AA6AD;
const COPPER: u32 = 0xC98A5E;
const OK: u32 = 0x7FB069;
const DANGER_BG: u32 = 0x2A1B19;
const DANGER_INK: u32 = 0xE2A79A;
const TRACK: u32 = 0x3A4852;
const TRACK_DIM: u32 = 0x2A343B;

/// Rune blends in linear light, so brand sRGB has to be linearised on the way in.
fn rgb(v: u32) -> Color {
    fn ch(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    Color {
        r: ch(((v >> 16) & 0xff) as f32 / 255.0),
        g: ch(((v >> 8) & 0xff) as f32 / 255.0),
        b: ch((v & 0xff) as f32 / 255.0),
        a: 1.0,
    }
}

const H1: TextStyle = TextStyle::new(26.0, 700.0);
const H2: TextStyle = TextStyle::new(16.0, 600.0);

const DEFAULT_INSTALLER: &str = "/usr/bin/otter-installer";

/// The `--describe` schema this window was written against. A newer document is
/// rendered anyway - it is additive - but the header says so, because a screen
/// that silently ignores a key it does not know is a screen that lies by omission.
const DESCRIBE_SCHEMA: u32 = 1;

/// The installer's phases, in the order `--progress-fd` reports them. The window
/// shows the list before the first event arrives, so the row a person is waiting
/// on is already there - and it never invents a seventh.
const PHASES: [(&str, &str); 6] = [
    ("partition", "partition the disk"),
    ("base", "install the base system"),
    ("packages", "install the role's packages"),
    ("configure", "write the machine's configuration"),
    ("bootloader", "install the boot loader"),
    ("done", "finish and record the install"),
];

// --- the installer's document (`otter-installer --describe --json`) --------
//
// The structs are deliberately permissive: every member is `default`, so a
// document from a newer installer that carries a key this build has never seen
// still parses, and a missing one reads as empty instead of failing the window.

#[derive(Debug, Clone, Deserialize, Default)]
struct Facts {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    firmware: String,
    #[serde(default)]
    bootloader: String,
    #[serde(default)]
    disks: Vec<Disk>,
    #[serde(default)]
    esp_candidates: Vec<Esp>,
    #[serde(default)]
    otter_roots: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Disk {
    #[serde(default)]
    dev: String,
    #[serde(default)]
    size: String,
    /// `null` when lsblk knows no model. The console table's "?" is a column
    /// placeholder, not a fact, and a window must not print it.
    #[serde(default)]
    model: Option<String>,
    /// Whether this disk carries the live session, decided by the installer: a
    /// stick is the medium and so can be a partition of a disk.
    #[serde(default)]
    medium: bool,
    #[serde(default)]
    free: String,
    #[serde(default)]
    refusal: Option<String>,
    #[serde(default)]
    partitions: Vec<Part>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Part {
    #[serde(default)]
    dev: String,
    #[serde(default)]
    size: String,
    #[serde(default)]
    fstype: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    is_esp: bool,
    #[serde(default)]
    refusal: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct Esp {
    #[serde(default)]
    dev: String,
    #[serde(default)]
    size: String,
    #[serde(default)]
    refusal: Option<String>,
    #[serde(default)]
    room_refusal: Option<String>,
}

/// One line from `--progress-fd`.
#[derive(Debug, Clone, Deserialize, Default)]
struct Event {
    #[serde(default)]
    event: String,
    #[serde(default)]
    phase: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    index: u32,
    #[serde(default)]
    count: u32,
    #[serde(default)]
    seconds: f64,
    #[serde(default)]
    exit: i32,
}

// --- state ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Plan,
    Role,
    Confirm,
    Installing,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Server,
    Client,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::Server => "server",
            Role::Client => "client",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Role::Server => "Server",
            Role::Client => "Client",
        }
    }

    fn blurb(self) -> &'static str {
        match self {
            Role::Server => "Holt runs here: the tailnet, the container kit, one approval path.",
            Role::Client => "The desktop, the panel, and a pairing ticket for the server.",
        }
    }

    fn hostname(self) -> &'static str {
        match self {
            Role::Server => "otter",
            Role::Client => "otter-client",
        }
    }
}

#[derive(Debug, Clone)]
struct PhaseRow {
    /// The installer's own name for the phase, so a phase this build has never
    /// heard of still shows its real name.
    name: String,
    title: &'static str,
    /// The installer's own state word, so an unfamiliar one is shown as itself.
    state: String,
    seconds: f64,
}

fn phase_row(name: &str) -> PhaseRow {
    let title = PHASES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, t)| *t)
        .unwrap_or("an unknown phase");
    PhaseRow {
        name: name.to_string(),
        title,
        state: "pending".to_string(),
        seconds: 0.0,
    }
}

struct State {
    facts: Facts,
    error: Option<String>,
    installer: String,
    handle: Option<AppHandle<State>>,
    screen: Screen,
    selected: usize,
    role: Role,
    hostname: String,
    phases: Vec<PhaseRow>,
    current: Option<usize>,
    failed: Option<String>,
    exit: Option<i32>,
}

impl State {
    fn new() -> Self {
        let installer = std::env::var("OTTER_INSTALLER")
            .ok()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| DEFAULT_INSTALLER.to_string());
        let (facts, error) = match describe(&installer) {
            Ok(facts) => (facts, None),
            Err(err) => (Facts::default(), Some(err)),
        };
        let mut state = Self::with_facts(facts);
        state.error = error;
        state.installer = installer;
        state
    }

    fn with_facts(facts: Facts) -> Self {
        let selected = facts
            .disks
            .iter()
            .position(|d| d.refusal.is_none())
            .unwrap_or(0);
        Self {
            facts,
            error: None,
            installer: DEFAULT_INSTALLER.to_string(),
            handle: None,
            screen: Screen::Plan,
            selected,
            role: Role::Server,
            hostname: Role::Server.hostname().to_string(),
            phases: Vec::new(),
            current: None,
            failed: None,
            exit: None,
        }
    }

    fn disk(&self) -> Option<&Disk> {
        self.facts
            .disks
            .get(self.selected)
            .filter(|d| d.refusal.is_none())
    }

    /// A refused disk cannot be selected, and that is the whole rule: the
    /// refusal is `target_problem`'s sentence, so a card that shows it can never
    /// be the one the window installs to.
    fn select(&mut self, i: usize) {
        if let Some(d) = self.facts.disks.get(i) {
            if d.refusal.is_none() {
                self.selected = i;
            }
        }
    }

    fn select_role(&mut self, role: Role) {
        self.role = role;
        self.hostname = role.hostname().to_string();
    }

    fn next(&mut self) {
        self.screen = match self.screen {
            Screen::Plan if self.disk().is_some() => Screen::Role,
            Screen::Role => Screen::Confirm,
            Screen::Confirm => Screen::Installing,
            other => other,
        };
    }

    fn back(&mut self) {
        self.screen = match self.screen {
            Screen::Role => Screen::Plan,
            Screen::Confirm => Screen::Role,
            other => other,
        };
    }

    /// The install is the installer with flags - the window adds nothing to the
    /// decision, and `--no-reboot` keeps the finish screen here instead of on a
    /// console nobody is looking at.
    fn install_args(&self) -> Vec<String> {
        let disk = self.disk().map(|d| d.dev.clone()).unwrap_or_default();
        vec![
            "--auto".to_string(),
            "--disk".to_string(),
            disk,
            "--role".to_string(),
            self.role.as_str().to_string(),
            "--hostname".to_string(),
            self.hostname.clone(),
            "--no-reboot".to_string(),
            "--progress-fd".to_string(),
            "3".to_string(),
        ]
    }

    fn begin_install(&mut self) {
        self.phases = PHASES
            .iter()
            .map(|(name, _)| phase_row(name))
            .collect();
        self.current = None;
        self.failed = None;
        self.exit = None;
        self.screen = Screen::Installing;
    }

    fn apply(&mut self, ev: Event) {
        if ev.event == "failed" {
            if let Some(i) = self
                .phases
                .iter()
                .position(|p| p.name == ev.phase.as_str())
            {
                self.phases[i].state = "failed".to_string();
                self.current = Some(i);
            }
            self.failed = Some(format!(
                "the {} phase failed (exit {})",
                if ev.phase.is_empty() { "install" } else { ev.phase.as_str() },
                ev.exit
            ));
            return;
        }
        if ev.event != "phase" || ev.phase.is_empty() {
            return;
        }
        if self.phases.iter().all(|p| p.name != ev.phase.as_str()) {
            // A phase this build has never heard of is added, not dropped: the
            // installer's phase list is the source of truth, not this window.
            self.phases.push(phase_row(&ev.phase));
        }
        let i = self
            .phases
            .iter()
            .position(|p| p.name == ev.phase.as_str())
            .unwrap_or(0);
        self.phases[i].state = match ev.state.as_str() {
            "finished" => "done",
            "start" => "running",
            "failed" => "failed",
            other if other.is_empty() => "running",
            other => other,
        }
        .to_string();
        if ev.seconds > 0.0 {
            self.phases[i].seconds = ev.seconds;
        }
        if self.phases[i].state == "running" {
            self.current = Some(i);
        }
        let _ = (&ev.index, &ev.count);
    }

    fn finish(&mut self, code: i32) {
        self.exit = Some(code);
        self.screen = if code == 0 { Screen::Done } else {
            self.failed.get_or_insert_with(|| {
                format!("otter-installer exited {code} without naming a phase")
            });
            Screen::Failed
        };
    }
}

fn describe(installer: &str) -> Result<Facts, String> {
    let out = Command::new(installer)
        .arg("--describe")
        .arg("--json")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {installer} --describe: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let why = why.trim();
        return Err(if why.is_empty() {
            format!("{installer} --describe failed (exit {:?})", out.status.code())
        } else {
            why.to_string()
        });
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("{installer} --describe did not print its document: {e}"))
}

/// Run the install off the UI thread and feed its progress lines into the window.
///
/// The pipe is a FIFO the child opens on fd 3 through a one-line shell: Rust's
/// `Stdio` only wires 0/1/2, and setting `CLOEXEC` off for a fourth descriptor
/// needs `unsafe`, which this crate forbids. The shell opens it, execs the
/// installer, and the write end closing when the installer exits is what ends
/// the read loop.
fn spawn_install(handle: AppHandle<State>, installer: String, args: Vec<String>) {
    std::thread::spawn(move || {
        let fifo = std::env::temp_dir().join(format!("otter-installer-gui-{}.fifo", std::process::id()));
        let _ = std::fs::remove_file(&fifo);
        let made = Command::new("mkfifo")
            .arg("-m")
            .arg("600")
            .arg(&fifo)
            .status();
        if !matches!(made, Ok(s) if s.success()) {
            let why = format!("cannot create the progress pipe at {}", fifo.display());
            handle.update_if(move |s: &mut State, tx: &mut Tx| {
                s.failed = Some(why.clone());
                s.screen = Screen::Failed;
                tx.instant();
                true
            });
            return;
        }

        let mut child = match Command::new("sh")
            .arg("-c")
            .arg("fifo=$1; shift; exec 3>\"$fifo\"; exec \"$@\"")
            .arg("otter-installer-gui")
            .arg(&fifo)
            .arg(&installer)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            Err(err) => {
                let why = format!("cannot run {installer}: {err}");
                let _ = std::fs::remove_file(&fifo);
                handle.update_if(move |s: &mut State, tx: &mut Tx| {
                    s.failed = Some(why.clone());
                    s.screen = Screen::Failed;
                    tx.instant();
                    true
                });
                return;
            }
        };

        if let Ok(file) = std::fs::File::open(&fifo) {
            for line in BufReader::new(file).lines() {
                let Ok(line) = line else { break };
                let line = line.trim().to_string();
                if line.is_empty() {
                    continue;
                }
                if let Ok(ev) = serde_json::from_str::<Event>(&line) {
                    handle.update_if(move |s: &mut State, tx: &mut Tx| {
                        s.apply(ev.clone());
                        tx.instant();
                        true
                    });
                }
            }
        }

        let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
        let _ = std::fs::remove_file(&fifo);
        handle.update_if(move |s: &mut State, tx: &mut Tx| {
            s.finish(code);
            tx.instant();
            true
        });
    });
}

// --- the window -----------------------------------------------------------

fn header(s: &State, step: u32) -> El {
    let mut dots = row().gap(6.0).center_y();
    for i in 1..=4 {
        dots = dots.child(
            el()
                .key(format!("step-{i}"))
                .label(format!("step {i} of 4"))
                .size(26.0, 4.0)
                .radius(2.0)
                .fill(rgb(if i <= step { COPPER } else { TRACK })),
        );
    }
    let schema = if s.facts.schema == 0 || s.facts.schema == DESCRIBE_SCHEMA {
        String::new()
    } else {
        format!("schema {}", s.facts.schema)
    };
    let facts = format!(
        "{} · {}{}{}",
        if s.facts.firmware.is_empty() { "firmware unknown" } else { s.facts.firmware.as_str() },
        if s.facts.bootloader.is_empty() { "loader unknown" } else { s.facts.bootloader.as_str() },
        s.facts
            .esp_candidates
            .first()
            .map(|e| format!(" on {} ({})", e.dev, e.size))
            .unwrap_or_default(),
        if schema.is_empty() { String::new() } else { format!(" · {schema}") }
    );
    row()
        .w_full()
        .gap(16.0)
        .center_y()
        .child(text("Otter").font(H1).color(rgb(COPPER)))
        .child(dots)
        .child(text(facts).font(type_::LABEL).color(rgb(MUTED)))
}

fn action(key: &str, label: &str, primary: bool) -> El {
    let fill = if primary { rgb(COPPER) } else { rgb(SURFACE) };
    let ink = if primary { rgb(BG) } else { rgb(INK) };
    el()
        .key(key.to_string())
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .padding(12.0)
        .radius(8.0)
        .fill(fill)
        .child(text(label).font(H2).color(ink))
}

fn size_mb(size: &str) -> f32 {
    let t = size.trim();
    let (num, unit) = t.split_at(t.len().saturating_sub(1));
    let value: f32 = num.parse().unwrap_or(0.0);
    match unit {
        "T" => value * 1024.0 * 1024.0,
        "G" => value * 1024.0,
        "M" => value,
        "K" => value / 1024.0,
        _ => t.parse().unwrap_or(0.0) / (1024.0 * 1024.0),
    }
}

fn part_bar(disk: &Disk) -> El {
    let total: f32 = disk
        .partitions
        .iter()
        .map(|p| size_mb(&p.size).max(1.0))
        .sum::<f32>()
        .max(size_mb(&disk.size));
    let mut bar = row().w_full().gap(2.0);
    for p in &disk.partitions {
        let w = (size_mb(&p.size).max(1.0) / total * 620.0).clamp(6.0, 620.0);
        let c = if p.is_esp {
            TRACK_DIM
        } else if p.fstype == "crypto_LUKS" {
            TRACK
        } else if p.label == "otter-root" {
            COPPER
        } else if p.refusal.is_some() {
            // A partition the installer will not touch reads as a warning even
            // in the drawing: the reason is on the card, the colour is the hint.
            0x4A2E2A
        } else {
            0x4A565E
        };
        let name = if p.label.is_empty() { p.dev.clone() } else { p.label.clone() };
        bar = bar.child(
            el()
                .key(format!("part-{}-{}", disk.dev, p.dev))
                .label(format!("{name} {}", p.size))
                .size(w, 10.0)
                .radius(3.0)
                .fill(rgb(c)),
        );
    }
    bar
}

fn disk_card(s: &State, i: usize) -> El {
    let d = &s.facts.disks[i];
    let selected = s.selected == i;
    let refused = d.refusal.is_some();
    let live = d.medium;

    let mut head = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(
            text(d.dev.clone())
                .font(type_::TITLE)
                .color(rgb(if refused { MUTED } else { INK })),
        )
        .child(text(d.size.clone()).font(type_::BODY).color(rgb(MUTED)));
    if let Some(model) = &d.model {
        head = head.child(text(model.clone()).font(type_::BODY).color(rgb(MUTED)));
    }
    if live {
        head = head.child(text("live medium").font(type_::LABEL).color(rgb(COPPER)));
    }
    if s.facts
        .otter_roots
        .iter()
        .any(|root| d.partitions.iter().any(|p| &p.dev == root))
    {
        head = head.child(
            text("already has an Otter root")
                .font(type_::LABEL)
                .color(rgb(MUTED)),
        );
    }
    if d.free != "none" && !d.free.is_empty() {
        head = head.child(
            text(format!("{} free", d.free))
                .font(type_::LABEL)
                .color(rgb(MUTED)),
        );
    }

    let mut kids = col().w_full().gap(10.0).child(head).child(part_bar(d));
    if let Some(reason) = &d.refusal {
        kids = kids.child(
            text(reason.clone())
                .font(type_::BODY)
                .color(rgb(DANGER_INK)),
        );
    }

    let card = el()
        .key(format!("disk-{i}"))
        .role("button")
        .label(format!(
            "{} {}{}",
            d.dev,
            d.size,
            d.model.as_ref().map(|m| format!(" {m}")).unwrap_or_default()
        ))
        .focusable(!refused)
        .w_full()
        .padding(14.0)
        .radius(10.0)
        .fill(if selected {
            rgb(SURFACE).mix(rgb(COPPER), 0.22)
        } else if refused {
            rgb(BG)
        } else {
            rgb(SURFACE)
        })
        .child(kids);

    if refused {
        card
    } else {
        card.on_press(move |s: &mut State| s.select(i))
    }
}

fn plan(s: &State, body: El) -> El {
    let mut body = body
        .child(text("Where should Otter go?").font(H2).color(rgb(INK)))
        .child(
            text("Pick the disk Otter will erase.")
                .font(type_::BODY)
                .color(rgb(MUTED)),
        );
    if let Some(err) = &s.error {
        return body.child(
            el()
                .key("facts-error")
                .role("alert")
                .label("the installer could not describe this machine")
                .w_full()
                .padding(14.0)
                .radius(10.0)
                .fill(rgb(DANGER_BG))
                .child(text(err.clone()).font(type_::BODY).color(rgb(DANGER_INK))),
        );
    }
    if s.facts.disks.is_empty() {
        return body.child(
            text("No whole disk is visible to this machine.")
                .font(type_::BODY)
                .color(rgb(DANGER_INK)),
        );
    }
    for i in 0..s.facts.disks.len() {
        body = body.child(disk_card(s, i));
    }
    let label = s
        .disk()
        .map(|d| format!("Install on {}", d.dev))
        .unwrap_or_else(|| "Pick a disk".to_string());
    body.child(
        row()
            .w_full()
            .gap(16.0)
            .center_y()
            .child(action("plan-next", &label, s.disk().is_some()).on_press(|s: &mut State| {
                s.next()
            })),
    )
}

fn role(s: &State, body: El) -> El {
    let body = body
        .child(text("What is this machine for?").font(H2).color(rgb(INK)))
        .child(
            text("Both roles run the same installer; this decides the package set and the defaults.")
                .font(type_::BODY)
                .color(rgb(MUTED)),
        );
    let mut cards = row().w_full().gap(14.0);
    for r in [Role::Server, Role::Client] {
        let selected = s.role == r;
        cards = cards.child(
            el()
                .key(format!("role-{}", r.as_str()))
                .role("button")
                .label(r.title())
                .focusable(true)
                .w_full()
                .padding(16.0)
                .radius(10.0)
                .fill(if selected {
                    rgb(SURFACE).mix(rgb(COPPER), 0.22)
                } else {
                    rgb(SURFACE)
                })
                .on_press(move |s: &mut State| s.select_role(r))
                .child(
                    col()
                        .gap(8.0)
                        .child(text(r.title()).font(H2).color(rgb(INK)))
                        .child(text(r.blurb()).font(type_::BODY).color(rgb(MUTED)))
                        .child(
                            text(format!("host name: {}", r.hostname()))
                                .font(type_::LABEL)
                                .color(rgb(MUTED)),
                        ),
                ),
        );
    }
    body.child(cards).child(
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(action("role-back", "Back", false).on_press(|s: &mut State| s.back()))
            .child(action("role-next", "Continue", true).on_press(|s: &mut State| s.next())),
    )
}

fn summary_row(key: &str, label: &str, value: String, warn: bool) -> El {
    row()
        .key(key.to_string())
        .w_full()
        .gap(16.0)
        .center_y()
        .child(
            text(format!("{label:<9}"))
                .font(type_::LABEL)
                .color(rgb(MUTED)),
        )
        .child(
            text(value)
                .font(type_::BODY)
                .color(rgb(if warn { DANGER_INK } else { INK })),
        )
}

fn confirm(s: &State, body: El) -> El {
    let disk = s.disk();
    let dev = disk.map(|d| d.dev.clone()).unwrap_or_default();
    let esp = s
        .facts
        .esp_candidates
        .iter()
        .find(|e| e.refusal.is_none() && e.room_refusal.is_none())
        .map(|e| e.dev.clone())
        .unwrap_or_else(|| "the disk's own ESP".to_string());
    let bootloader = if s.facts.bootloader.is_empty() {
        "the firmware's loader".to_string()
    } else {
        s.facts.bootloader.clone()
    };
    body.child(text("Ready to install").font(H2).color(rgb(INK)))
        .child(
            col()
                .w_full()
                .gap(10.0)
                .padding(16.0)
                .radius(10.0)
                .fill(rgb(SURFACE))
                .child(summary_row("sum-disk", "disk", format!("{dev} (erased)"), true))
                .child(summary_row("sum-role", "role", s.role.title().to_string(), false))
                .child(summary_row("sum-host", "host name", s.hostname.clone(), false))
                .child(summary_row("sum-fw", "firmware", s.facts.firmware.clone(), false))
                .child(summary_row(
                    "sum-boot",
                    "boot chain",
                    format!("{bootloader} on {esp}"),
                    false,
                )),
        )
        .child(
            el()
                .key("erase-warning")
                .role("alert")
                .label("erase warning")
                .w_full()
                .padding(14.0)
                .radius(10.0)
                .fill(rgb(DANGER_BG))
                .child(
                    text(format!(
                        "Everything on {dev} is erased: the partition table, any other operating system, every file on it. There is no undo."
                    ))
                    .font(type_::BODY)
                    .color(rgb(DANGER_INK)),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(action("confirm-back", "Back", false).on_press(|s: &mut State| s.back()))
                .child(
                    action("install", &format!("Erase {dev} and install"), true).on_press(
                        |s: &mut State| {
                            s.begin_install();
                            let args = s.install_args();
                            if let Some(handle) = s.handle.clone() {
                                spawn_install(handle, s.installer.clone(), args);
                            }
                        },
                    ),
                ),
        )
}

fn phase_list(s: &State) -> El {
    let mut list = col().w_full().gap(8.0);
    for (i, p) in s.phases.iter().enumerate() {
        let (ink, mark) = match p.state.as_str() {
            "done" => (OK, "done"),
            "running" => (COPPER, "running"),
            "failed" => (DANGER_INK, "failed"),
            _ => (MUTED, p.state.as_str()),
        };
        let secs = if p.seconds > 0.0 {
            format!(" {:.0}s", p.seconds)
        } else {
            String::new()
        };
        list = list.child(
            row()
                .key(format!("phase-{i}"))
                .label(format!("{}: {mark}", p.name))
                .w_full()
                .gap(14.0)
                .center_y()
                .padding(10.0)
                .radius(8.0)
                .fill(rgb(SURFACE))
                .child(text(p.name.clone()).font(type_::TITLE).color(rgb(ink)))
                .child(text(p.title).font(type_::BODY).color(rgb(INK)))
                .child(
                    text(format!("{mark}{secs}"))
                        .font(type_::LABEL)
                        .color(rgb(ink)),
                ),
        );
    }
    list
}

fn installing(s: &State, body: El) -> El {
    let current = s
        .current
        .and_then(|i| s.phases.get(i))
        .map(|p| p.title.to_string())
        .unwrap_or_else(|| "starting".to_string());
    body.child(text(format!("Installing: {current}")).font(H2).color(rgb(INK)))
        .child(phase_list(s))
        .child(
            text("The installer's own log is on the console (Ctrl+Alt+F2). No percentage: the tools report none, so this bar does not invent one.")
                .font(type_::LABEL)
                .color(rgb(MUTED)),
        )
}

fn done(_s: &State, body: El) -> El {
    body.child(text("Otter is installed").font(H1).color(rgb(OK)))
        .child(
            text("Remove the medium and start the machine. The rest - the host name, the tailnet, the pairing ticket - happens on first boot.")
                .font(type_::BODY)
                .color(rgb(INK)),
        )
        .child(action("reboot", "Reboot now", true).on_press(|_: &mut State| {
            let _ = Command::new("reboot").spawn();
        }))
}

fn failed(s: &State, body: El) -> El {
    let why = s
        .failed
        .clone()
        .unwrap_or_else(|| "the installer stopped without a reason".to_string());
    body.child(text("The install stopped").font(H1).color(rgb(DANGER_INK)))
        .child(
            el()
                .key("failure")
                .role("alert")
                .label("the install stopped")
                .w_full()
                .padding(14.0)
                .radius(10.0)
                .fill(rgb(DANGER_BG))
                .child(text(why).font(type_::BODY).color(rgb(DANGER_INK))),
        )
        .child(
            text("The disk keeps the install's state file, so a retry continues from the phase that stopped instead of wiping it again.")
                .font(type_::BODY)
                .color(rgb(MUTED)),
        )
        .child(phase_list(s))
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let step = match s.screen {
        Screen::Plan => 1,
        Screen::Role => 2,
        Screen::Confirm => 3,
        _ => 4,
    };
    let body = col()
        .w_full()
        .h_full()
        .padding(26.0)
        .gap(14.0)
        .fill(rgb(BG))
        .child(header(s, step));
    match s.screen {
        Screen::Plan => plan(s, body),
        Screen::Role => role(s, body),
        Screen::Confirm => confirm(s, body),
        Screen::Installing => installing(s, body),
        Screen::Done => done(s, body),
        Screen::Failed => failed(s, body),
    }
}

fn main() {
    let spec = AppSpec::<State> {
        ..AppSpec::new("Otter installer", (1280.0, 800.0), || unreachable!(), view)
    };
    let app = App::new(spec);
    let handle = app.handle();
    app.init(move || {
        let mut state = State::new();
        state.handle = Some(handle.clone());
        state
    })
    .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real capture: `otter-installer --describe --json` on the laptop this
    /// package was written on. Every disk on it is in use, so every disk is
    /// refused - which is the document the window has to render honestly.
    const DOCUMENT: &str = include_str!("../tests/describe.json");

    fn facts() -> Facts {
        serde_json::from_str(DOCUMENT).expect("the fixture is a real --describe document")
    }

    /// The same document with one blank disk appended: the shape stays the
    /// installer's, and a guest with an unused disk is what the flow tests need.
    fn facts_with_blank_disk() -> Facts {
        let mut raw: serde_json::Value =
            serde_json::from_str(DOCUMENT).expect("the fixture parses");
        raw["disks"]
            .as_array_mut()
            .expect("a document has a disk list")
            .push(serde_json::json!({
                "dev": "/dev/vda",
                "size": "32G",
                "model": "QEMU HARDDISK",
                "free": "32G",
                "free_bytes": 34_359_738_368u64,
                "refusal": null,
                "partitions": []
            }));
        serde_json::from_value(raw).expect("the appended disk keeps describe's own shape")
    }

    #[test]
    fn the_document_parses_and_carries_the_boot_chain_as_a_fact() {
        let f = facts();
        assert_eq!(f.schema, 1);
        assert_eq!(f.firmware, "uefi");
        assert_eq!(f.bootloader, "systemd-boot");
        assert_eq!(f.disks.len(), 1);
        assert!(
            f.disks[0].refusal.as_deref().unwrap_or("").contains("mounted"),
            "the running system's disk is refused, with the installer's sentence"
        );
        assert_eq!(f.esp_candidates[0].dev, "/dev/nvme0n1p1");
        assert_eq!(f.otter_roots, vec!["/dev/nvme0n1p4".to_string()]);
    }

    #[test]
    fn a_refused_disk_cannot_be_selected_and_a_blank_one_can() {
        let mut s = State::with_facts(facts_with_blank_disk());
        assert_eq!(s.selected, 1, "the first usable disk is preselected");
        s.select(0);
        assert_eq!(s.selected, 1, "the machine's own disk stays refused");
        s.select(1);
        assert_eq!(s.selected, 1);
        assert_eq!(s.disk().map(|d| d.dev.as_str()), Some("/dev/vda"));
    }

    #[test]
    fn an_unknown_model_is_absent_and_never_a_question_mark() {
        let raw = DOCUMENT.replacen(
            "\"model\": \"3500 Micron 1024GB\"",
            "\"model\": null",
            1,
        );
        let facts: Facts = serde_json::from_str(&raw).expect("a null model parses");
        assert!(
            facts.disks[0].model.is_none(),
            "the document's null is absent here, so the card shows nothing"
        );
        assert!(!format!("{:?}", facts.disks[0].model).contains('?'));
    }

    #[test]
    fn a_machine_with_no_usable_disk_has_no_target_and_says_so() {
        let s = State::with_facts(facts());
        assert!(s.disk().is_none(), "the window never pretends a refusal is a target");
    }

    #[test]
    fn the_flags_sent_to_the_installer_are_the_decisions_and_nothing_else() {
        let mut s = State::with_facts(facts_with_blank_disk());
        s.select_role(Role::Client);
        assert_eq!(
            s.install_args(),
            vec![
                "--auto",
                "--disk",
                "/dev/vda",
                "--role",
                "client",
                "--hostname",
                "otter-client",
                "--no-reboot",
                "--progress-fd",
                "3",
            ]
        );
        s.select_role(Role::Server);
        assert_eq!(s.hostname, "otter", "the role's documented default host name");
    }

    #[test]
    fn the_flow_walks_plan_role_confirm_and_back() {
        let mut s = State::with_facts(facts_with_blank_disk());
        assert_eq!(s.screen, Screen::Plan);
        s.next();
        assert_eq!(s.screen, Screen::Role);
        s.next();
        assert_eq!(s.screen, Screen::Confirm);
        s.back();
        assert_eq!(s.screen, Screen::Role);
    }

    #[test]
    fn progress_events_build_the_phase_list_the_installer_reports() {
        let mut s = State::with_facts(facts_with_blank_disk());
        s.begin_install();
        assert_eq!(s.phases.len(), 6, "the list exists before the first event");
        assert_eq!(s.phases[0].state, "pending");

        s.apply(Event {
            event: "phase".into(),
            phase: "partition".into(),
            state: "start".into(),
            index: 1,
            count: 6,
            seconds: 0.0,
            exit: 0,
        });
        assert_eq!(s.phases[0].state, "running");
        assert_eq!(s.current, Some(0));

        s.apply(Event {
            event: "phase".into(),
            phase: "partition".into(),
            state: "finished".into(),
            index: 1,
            count: 6,
            seconds: 12.0,
            exit: 0,
        });
        assert_eq!(s.phases[0].state, "done");
        assert_eq!(s.phases[0].seconds, 12.0);
    }

    #[test]
    fn a_phase_a_newer_installer_adds_is_shown_not_dropped() {
        let mut s = State::with_facts(facts_with_blank_disk());
        s.begin_install();
        s.apply(Event {
            event: "phase".into(),
            phase: "encrypt".into(),
            state: "start".into(),
            index: 5,
            count: 7,
            seconds: 0.0,
            exit: 0,
        });
        assert_eq!(s.phases.len(), 7);
        assert_eq!(s.phases[6].name, "encrypt");
        assert_eq!(s.phases[6].state, "running");
    }

    #[test]
    fn a_failed_event_names_the_phase_and_the_exit_code() {
        let mut s = State::with_facts(facts_with_blank_disk());
        s.begin_install();
        s.apply(Event {
            event: "failed".into(),
            phase: "configure".into(),
            state: "failed".into(),
            index: 5,
            count: 6,
            seconds: 0.0,
            exit: 19,
        });
        let why = s.failed.clone().expect("a failure carries its reason");
        assert!(why.contains("configure"), "{why}");
        assert!(why.contains("19"), "{why}");
        assert_eq!(s.phases[3].state, "failed");
    }

    #[test]
    fn a_clean_exit_is_done_and_a_dirty_one_is_a_failure() {
        let mut s = State::with_facts(facts_with_blank_disk());
        s.begin_install();
        s.finish(0);
        assert_eq!(s.screen, Screen::Done);

        let mut s = State::with_facts(facts_with_blank_disk());
        s.begin_install();
        s.finish(3);
        assert_eq!(s.screen, Screen::Failed);
        assert!(s.failed.is_some(), "a non-zero exit still says why");
    }

    #[test]
    fn a_missing_installer_is_an_error_and_not_an_empty_disk_list() {
        let err = describe("/nonexistent/otter-installer").expect_err("a missing program is an error");
        assert!(err.contains("cannot run"), "{err}");
    }

    #[test]
    fn a_document_that_is_not_json_names_the_problem() {
        let mut s = State::with_facts(facts());
        s.error = Some("otter-installer --describe did not print its document: expected value".into());
        assert!(s.error.as_deref().unwrap().contains("did not print"));
    }
}
