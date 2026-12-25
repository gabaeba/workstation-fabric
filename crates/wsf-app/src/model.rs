//! What the app shows, computed from the service's [`Snapshot`]: the tray menu,
//! labels, the console line behind each action, list order and the settings
//! rows. No GPUI types here, so another toolkit could reuse it (D11).

use std::path::Path;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use wsf_core::audio::{AudioSource, Destination, VirtualMicrophone};
use wsf_core::clip::{
    ClipInfo, ClipKind, ClipPeer, ClipProblem, ClipState, MAX_CLIP_BYTES, MAX_CLIP_FILES, is_going,
};
use wsf_core::context::{
    self, Action, ContextAction, ContextItem, ContextPlan, ContextReport, DeviceOutcome,
    DeviceReport, Difference, ItemKind, ItemReport, KeepVolume, MAX_ACTION_TEXT, MAX_ARGS,
    MAX_CONTEXT_DEVICES, MAX_CONTEXT_NAME, MAX_CONTEXTS, Playing, Shown,
};
use wsf_core::control::{
    AudioInfo, ContextInfo, DisplayInfo, EventLine, KeyMapInfo, LineKind, OwnershipInfo,
    PairingPrompt, PeerInfo, ServiceSettings, Snapshot,
};
use wsf_core::ddc;
use wsf_core::desktop::{Area, DesktopAbilities, Monitor};
use wsf_core::files::{Direction, KEEP_FREE, LIMITS_GB, Problem, TransferInfo, TransferState};
use wsf_core::keymap::PRESETS;
use wsf_core::kvm::Side;
use wsf_core::protocol::ScreenInfo;
use wsf_core::video::{DisplayMode, DisplayTarget, VirtualCameraState};
use wsf_core::{AudioRole, Capability, DeviceId, DiscoveredPeer, DisplayRole};
pub use wsf_platform::mac_microphone::Change;
use wsf_platform::{lock_screen, mac_microphone};

use crate::i18n::{self, decimal, size_parts, size_text};
use crate::{msg, tr, trn};

/// The emergency hotkey as people press it on this OS (D16).
pub fn hotkey(os: &str) -> &'static str {
    if os == "macos" {
        "Control+Option+Shift+F12"
    } else {
        "Ctrl+Alt+Shift+F12"
    }
}

/// The tray's Control item while nothing captures local input.
pub const CONTROL_NEEDS_CAPTURE: &str = msg!("Control (needs Settings: control other devices)");

/// The Settings switch that turns local capture on.
pub const CAPTURE_SETTING: &str = msg!("Control other devices from this keyboard and mouse");

/// What this device is called in sentences: "this Mac", "this PC".
pub fn device_kind(os: &str) -> &'static str {
    if os == "macos" { "Mac" } else { tr!("PC") }
}

/// `windows/x86_64 ...` as people name the OS.
pub fn platform_label(platform: &str) -> String {
    let os = platform.split(['/', ' ']).next().unwrap_or_default();
    match os {
        "windows" => "Windows".into(),
        "macos" => "macOS".into(),
        "linux" => "Linux".into(),
        "" => tr!("Unknown system").into(),
        other => other.into(),
    }
}

/// The first characters of an ID, as the mockups show it.
pub fn short_id(id: &DeviceId) -> String {
    let mut short = id.short();
    short.truncate(6);
    short + "…"
}

/// An action of the app, as the console line the service runs. Device IDs
/// are always written in full, so a prefix can never pick the wrong device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Control(DeviceId),
    Stop,
    Release,
    /// Show the device on local monitor `monitor`, counted from 1.
    View {
        peer: DeviceId,
        monitor: usize,
    },
    /// Show a new virtual display of this mode on local monitor `monitor`.
    ViewMode {
        peer: DeviceId,
        monitor: usize,
        mode: DisplayMode,
    },
    /// Show the device's screen `screen`, counted from 1, on `monitor`.
    ViewScreen {
        peer: DeviceId,
        monitor: usize,
        screen: usize,
    },
    Unview(usize),
    /// `None`: the device sits nowhere.
    Place {
        peer: DeviceId,
        side: Option<Side>,
    },
    /// Pause the outer edges, or let them lead to the placed devices again.
    PauseEdges(bool),
    /// Replace the key map with these presets, merged in order.
    KeymapUse {
        peer: DeviceId,
        presets: Vec<&'static str>,
    },
    KeymapClear(DeviceId),
    KeymapFkeys {
        peer: DeviceId,
        mac: bool,
    },
    /// Remove the entry of a key, named as [`KeyMapInfo`] names it.
    KeymapUnset {
        peer: DeviceId,
        key: String,
    },
    Allow {
        peer: DeviceId,
        what: Capability,
        on: bool,
    },
    /// Play a sound of the device here, or stop.
    Listen {
        peer: DeviceId,
        source: AudioSource,
        on: bool,
    },
    /// How loud a sound of the device plays here, 0 to 100.
    Volume {
        peer: DeviceId,
        source: AudioSource,
        volume: u8,
    },
    Mute {
        peer: DeviceId,
        source: AudioSource,
        muted: bool,
    },
    /// Play a sound of the device on another destination.
    PlayOn {
        peer: DeviceId,
        source: AudioSource,
        to: Destination,
    },
    /// Use the camera of the device here, or stop.
    Camera {
        peer: DeviceId,
        on: bool,
    },
    Pair(DeviceId),
    /// Open the pairing window for this many seconds.
    Accept(u64),
    Unpair(DeviceId),
    Ping(DeviceId),
    /// Turn the display of the device on.
    Wake(DeviceId),
    Setting {
        what: Setting,
        on: bool,
    },
    /// Save this setup as a new context with this name, here and on the devices
    /// `with`; `None`: on every connected one, all that an older service can.
    ContextSave {
        name: String,
        with: Option<Vec<DeviceId>>,
    },
    /// Contexts are named by their full ID, 32 hex digits.
    ContextUpdate(String),
    ContextSwitch(String),
    ContextRename {
        id: String,
        name: String,
    },
    ContextDelete(String),
    /// Share the clipboard with `peer` while the context is active, as the
    /// permission allows, or pause it.
    ContextClipboard {
        id: String,
        peer: DeviceId,
        share: bool,
    },
    /// Save the volume a sound has now in the active context, if all is still
    /// as it was shown.
    ContextKeep {
        id: String,
        keep: KeepVolume,
    },
    /// Remove `peer` from the devices the context names here.
    ContextForget {
        id: String,
        peer: DeviceId,
    },
    /// Open `program` (a full path) when switching to the context.
    ContextLaunch {
        id: String,
        program: String,
        /// As typed: the console splits them into words.
        args: String,
    },
    /// Place `program`'s windows on local screen `screen`, counted from 1.
    ContextPlace {
        id: String,
        program: String,
        screen: usize,
        area: Area,
    },
    /// Switch the monitor with this key to `input` (VCP 0x60).
    ContextInput {
        id: String,
        monitor: String,
        input: u16,
    },
    ContextQuiet {
        id: String,
        on: bool,
    },
    /// Remove action `number`, counted from 1.
    ContextRemoveAction {
        id: String,
        number: usize,
    },
    /// Ask the monitors for their inputs over DDC/CI.
    FindMonitors,
    /// Send the file at `path` (a full path) to `peer`.
    SendFile {
        peer: DeviceId,
        path: String,
    },
    CancelTransfer(u32),
    /// Forget the finished transfers.
    ClearTransfers,
    /// Put a copy of the history on the clipboard again, and send it to every
    /// device that shares it: all that an older service can.
    CopyClip(u32),
    /// The same for this device alone.
    CopyClipHere(u32),
    /// The same for these devices too, if they are the ones that share it.
    CopyClipTo {
        id: u32,
        devices: Vec<DeviceId>,
    },
    CancelClip(u32),
    /// Forget the clipboard history.
    ClearClips,
    /// Save received files in this folder (a full path).
    FilesFolder(String),
    /// The largest file a device may send, in GB.
    FilesLimit(u32),
}

/// How the line of [`Command::SendFile`] begins.
pub const FILE_SEND: &str = "file send ";

/// A switch of `service.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Kvm,
    Inject,
    Discovery,
    Notices,
    SharedControl,
}

fn capability_word(what: Capability) -> &'static str {
    match what {
        Capability::Control => "control",
        Capability::View => "view",
        Capability::Extend => "extend",
        Capability::Clipboard => "clipboard",
        Capability::Audio => "audio",
        Capability::Microphone => "microphone",
        Capability::Contexts => "contexts",
        Capability::Files => "files",
        Capability::Awake => "awake",
        Capability::Camera => "camera",
    }
}

impl Command {
    /// Whether the app marks the change as on its way until the service shows
    /// it: access, control, pairing, what plays or runs here, paused edges and a
    /// kept volume.
    pub fn needs_confirmation(&self) -> bool {
        matches!(
            self,
            Command::Allow { .. }
                | Command::Control(_)
                | Command::Stop
                | Command::Release
                | Command::Pair(_)
                | Command::Unpair(_)
                | Command::Listen { .. }
                | Command::Mute { .. }
                | Command::Camera { .. }
                | Command::Setting { .. }
                | Command::PauseEdges(_)
                | Command::ContextKeep { .. }
        )
    }

    pub fn line(&self) -> String {
        match self {
            Command::Control(id) => format!("control {id}"),
            Command::Stop => "stop".into(),
            Command::Release => "release".into(),
            Command::View { peer, monitor } => format!("view {peer} on {monitor}"),
            Command::ViewMode {
                peer,
                monitor,
                mode,
            } => {
                let hidpi = if mode.scale_milli >= 2000 { "x2" } else { "" };
                format!(
                    "view {peer} on {monitor} {}x{}@{}{hidpi}",
                    mode.width,
                    mode.height,
                    hz_label(mode.refresh_mhz)
                )
            }
            Command::ViewScreen {
                peer,
                monitor,
                screen,
            } => format!("view {peer} on {monitor} screen {screen}"),
            Command::Unview(monitor) => format!("unview {monitor}"),
            Command::Place { peer, side: None } => format!("unplace {peer}"),
            Command::Place {
                peer,
                side: Some(side),
            } => format!("place {peer} {side}"),
            Command::PauseEdges(true) => "edges pause".into(),
            Command::PauseEdges(false) => "edges resume".into(),
            Command::KeymapUse { peer, presets } => {
                format!("keymap {peer} use {}", presets.join(" "))
            }
            Command::KeymapClear(peer) => format!("keymap {peer} clear"),
            Command::KeymapFkeys { peer, mac } => {
                format!("keymap {peer} fkeys {}", if *mac { "mac" } else { "plain" })
            }
            // The console splits at spaces; `parse_key` ignores `-`.
            Command::KeymapUnset { peer, key } => {
                format!("keymap {peer} unset {}", key.replace(' ', "-"))
            }
            Command::Allow { peer, what, on } => {
                let verb = if *on { "allow" } else { "deny" };
                format!("{verb} {peer} {}", capability_word(*what))
            }
            Command::Listen { peer, source, on } => {
                let verb = if *on { "listen" } else { "unlisten" };
                format!("{verb} {peer} {}", source.word())
            }
            Command::Volume {
                peer,
                source,
                volume,
            } => format!("volume {peer} {} {volume}", source.word()),
            Command::Mute {
                peer,
                source,
                muted,
            } => {
                let verb = if *muted { "mute" } else { "unmute" };
                format!("{verb} {peer} {}", source.word())
            }
            Command::PlayOn { peer, source, to } => {
                format!("listen {peer} {} {}", source.word(), to.word())
            }
            Command::Camera { peer, on: true } => format!("camera {peer}"),
            Command::Camera { on: false, .. } => "camera off".into(),
            Command::Pair(id) => format!("pair {id}"),
            Command::Accept(secs) => format!("accept {secs}"),
            Command::Unpair(id) => format!("unpair {id}"),
            Command::Ping(id) => format!("ping {id}"),
            Command::Wake(id) => format!("wake {id}"),
            Command::Setting { what, on } => {
                let what = match what {
                    Setting::Kvm => "kvm",
                    Setting::Inject => "inject",
                    Setting::Discovery => "discovery",
                    Setting::Notices => "notices",
                    Setting::SharedControl => "shared-control",
                };
                format!("settings {what} {}", if *on { "on" } else { "off" })
            }
            Command::ContextSave { name, with: None } => format!("context save {name}"),
            Command::ContextSave {
                name,
                with: Some(devices),
            } => match devices.is_empty() {
                true => format!("context save-here {name}"),
                false => format!("context save-with {} {name}", ids(devices)),
            },
            Command::ContextUpdate(id) => format!("context update {id}"),
            Command::ContextSwitch(id) => format!("context switch {id}"),
            Command::ContextRename { id, name } => format!("context rename {id} {name}"),
            Command::ContextDelete(id) => format!("context delete {id}"),
            Command::ContextClipboard { id, peer, share } => {
                let on = if *share { "on" } else { "off" };
                format!("context {id} clipboard {peer} {on}")
            }
            Command::ContextKeep { id, keep } => {
                let KeepVolume {
                    peer,
                    source,
                    to,
                    saved,
                    now,
                } = keep;
                let (source, to) = (source.word(), to.word());
                format!("context {id} keep {peer} {source} {to} {saved} {now}")
            }
            Command::ContextForget { id, peer } => format!("context {id} forget {peer}"),
            Command::ContextLaunch { id, program, args } => match args.is_empty() {
                true => format!("context {id} launch \"{program}\""),
                false => format!("context {id} launch \"{program}\" {args}"),
            },
            Command::ContextPlace {
                id,
                program,
                screen,
                area,
            } => {
                let area = match area {
                    Area::Full => "full",
                    Area::Left => "left",
                    Area::Right => "right",
                };
                format!("context {id} place \"{program}\" on {screen} {area}")
            }
            Command::ContextInput { id, monitor, input } => {
                format!("context {id} input \"{monitor}\" {input}")
            }
            Command::ContextQuiet { id, on } => {
                format!("context {id} quiet {}", if *on { "on" } else { "off" })
            }
            Command::ContextRemoveAction { id, number } => format!("context {id} remove {number}"),
            Command::FindMonitors => "monitors".into(),
            Command::SendFile { peer, path } => format!("{FILE_SEND}{peer} \"{path}\""),
            Command::CancelTransfer(id) => format!("file cancel {id}"),
            Command::ClearTransfers => "file clear".into(),
            Command::CopyClip(id) => format!("clipboard copy {id}"),
            Command::CopyClipHere(id) => format!("clipboard copy {id} here"),
            Command::CopyClipTo { id, devices } => {
                format!("clipboard copy {id} to {}", ids(devices))
            }
            Command::CancelClip(id) => format!("clipboard cancel {id}"),
            Command::ClearClips => "clipboard clear".into(),
            Command::FilesFolder(path) => format!("file folder \"{path}\""),
            Command::FilesLimit(gb) => format!("file limit {gb}"),
        }
    }
}

/// Devices as the console takes several.
fn ids(devices: &[DeviceId]) -> String {
    let ids: Vec<String> = devices.iter().map(ToString::to_string).collect();
    ids.join(",")
}

/// What a tray menu item does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAction {
    Run(Command),
    Open,
    /// Open the window on the Contexts page with the name field open.
    SaveContext,
    /// Choose files with the OS chooser and send them to this device; the
    /// window may stay closed.
    SendFile(DeviceId),
    Quit,
}

/// One entry of the tray or menu bar menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// `action: None` is a disabled line of text.
    Item {
        label: String,
        action: Option<TrayAction>,
    },
    Check {
        label: String,
        checked: bool,
        /// `None`: shown, but cannot be changed.
        action: Option<TrayAction>,
    },
    Submenu {
        label: String,
        entries: Vec<MenuEntry>,
    },
    Separator,
}

fn item(label: impl Into<String>, action: Option<TrayAction>) -> MenuEntry {
    MenuEntry::Item {
        label: label.into(),
        action,
    }
}

fn run(command: Command) -> Option<TrayAction> {
    Some(TrayAction::Run(command))
}

pub fn online_count(snapshot: &Snapshot) -> usize {
    snapshot
        .peers
        .iter()
        .filter(|p| p.session.is_some())
        .count()
}

fn count_label(n: usize) -> String {
    trn!("1 device online", "{n} devices online", n)
}

pub fn rtt_label(rtt_ms: f64) -> String {
    tr!("{time} ms", time = decimal(rtt_ms, 1))
}

/// The status line of a paired device.
pub fn peer_status(peer: &PeerInfo) -> String {
    match (&peer.session, peer.peer.addrs.first()) {
        (Some(s), _) => format!("{} · {}", tr!("Connected"), rtt_label(s.rtt_ms)),
        (None, Some(address)) => {
            format!("{} · {}", tr!("Offline"), tr!("last {address}", address))
        }
        (None, None) => tr!("Offline").into(),
    }
}

/// The name of a paired device, or its short ID if it is not paired.
pub fn peer_name(snapshot: &Snapshot, id: &DeviceId) -> String {
    let peer = snapshot.peers.iter().find(|p| p.peer.id == *id);
    peer.map_or_else(|| id.short(), |p| p.peer.name.clone())
}

/// Every device that controls this one now.
pub fn controllers(s: &Snapshot) -> Vec<DeviceId> {
    match s.ownership {
        OwnershipInfo::ControlledBy { peer } => {
            let others = s.also_controlling.iter().filter(|id| **id != peer);
            std::iter::once(&peer).chain(others).copied().collect()
        }
        _ => Vec::new(),
    }
}

/// The names of [`controllers`]: `Mac`, `Mac and Laptop`, `Mac, Laptop and TV`.
pub fn controllers_words(s: &Snapshot) -> String {
    let names: Vec<String> = controllers(s).iter().map(|id| peer_name(s, id)).collect();
    i18n::list(&names)
}

/// A paired device's name, with its short ID if another one has the same.
pub fn peer_label(snapshot: &Snapshot, peer: &PeerInfo) -> String {
    let mut others = snapshot.peers.iter();
    match others.any(|p| p.peer.id != peer.peer.id && p.peer.name == peer.peer.name) {
        true => format!("{} ({})", peer.peer.name, short_id(&peer.peer.id)),
        false => peer.peer.name.clone(),
    }
}

/// The local monitors that show `id`, counted from 1 as `view` takes them.
pub fn monitors_showing(snapshot: &Snapshot, id: &DeviceId) -> Vec<usize> {
    let mut monitors: Vec<usize> = snapshot
        .displays
        .iter()
        .filter(|d| d.role == DisplayRole::Viewer && d.peer == *id)
        .filter_map(|d| monitor_number(snapshot, d.screen.as_ref()?))
        .collect();
    monitors.sort_unstable();
    monitors.dedup();
    monitors
}

/// The number of the local monitor at that place, counted from 1 as `screens`
/// prints them, whatever its scale is now and whichever is the main one: as the
/// service finds the monitor of a display.
fn monitor_number(snapshot: &Snapshot, screen: &ScreenInfo) -> Option<usize> {
    let mut screens = snapshot.local_screens.iter();
    Some(screens.position(|s| s.same_place(screen))? + 1)
}

/// Show on, or stop showing on, each local monitor, as the tray and the
/// Arrangement page offer them. Showing needs a local display viewer and the
/// device online.
pub fn monitor_actions(snapshot: &Snapshot, peer: &PeerInfo) -> Vec<(String, Command)> {
    let id = peer.peer.id;
    let showing = monitors_showing(snapshot, &id);
    let mut actions = Vec::new();
    if snapshot.running.display_viewer && peer.session.is_some() {
        for monitor in 1..=snapshot.local_screens.len() {
            if !showing.contains(&monitor) {
                let command = Command::View { peer: id, monitor };
                actions.push((tr!("Show on monitor {n}", n = monitor), command));
            }
        }
    }
    for monitor in showing {
        let label = tr!("Stop showing on monitor {n}", n = monitor);
        actions.push((label, Command::Unview(monitor)));
    }
    actions
}

/// The four permissions this device gives a peer, with their texts.
pub struct PermissionRow {
    pub what: Capability,
    pub title: String,
    pub detail: String,
    pub on: bool,
    /// Shown, but cannot be changed on this device.
    pub locked: bool,
}

impl PermissionRow {
    /// The line that flips it.
    pub fn toggle(&self, peer: DeviceId) -> Command {
        Command::Allow {
            peer,
            what: self.what,
            on: !self.on,
        }
    }
}

/// A permission in the few words of the Devices page, which shows the four
/// that matter most; the rest stands in the dialog with all of them.
pub fn permission_in_short(what: Capability) -> Option<&'static str> {
    match what {
        Capability::Control => Some(tr!("Keyboard & mouse")),
        Capability::View => Some(tr!("View screens")),
        Capability::Clipboard => Some(tr!("Share clipboard")),
        Capability::Microphone => Some(tr!("Microphone")),
        _ => None,
    }
}

/// What an entry of "Live activity" is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    /// A display of the device here.
    Shown,
    /// A screen of this device there.
    Viewed,
    Sound,
    Microphone,
    Camera,
    Clipboard,
}

/// Something that runs with a device now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow {
    pub kind: ActivityKind,
    pub title: String,
    pub detail: String,
    /// The device hears this one's microphone or sees through its camera.
    pub warn: bool,
}

/// What runs with a connected device now, from the sessions the service
/// reports. A permission alone is no activity: nobody may be using it.
pub fn activity_rows(snapshot: &Snapshot, peer: &PeerInfo, os: &str) -> Vec<ActivityRow> {
    if peer.session.is_none() {
        return Vec::new();
    }
    let kind = device_kind(os);
    let (id, name) = (peer.peer.id, &peer.peer.name);
    let row = |kind, title: String, detail: String| ActivityRow {
        kind,
        title,
        detail,
        warn: false,
    };
    let runs = |state: &str| state == "running";
    let mut rows = Vec::new();
    let displays = snapshot.displays.iter();
    for d in displays.filter(|d| d.peer == id && runs(&d.state)) {
        let monitor = d.screen.as_ref().and_then(|s| monitor_number(snapshot, s));
        rows.push(match (d.role, &d.target) {
            (DisplayRole::Viewer, DisplayTarget::Camera) => row(
                ActivityKind::Camera,
                tr!("{name}'s camera on this {kind}", name, kind),
                tr!("Call apps get it from the OBS Virtual Camera").into(),
            ),
            (DisplayRole::Source, DisplayTarget::Camera) => ActivityRow {
                warn: true,
                ..row(
                    ActivityKind::Camera,
                    tr!("Uses this {kind}'s camera", kind),
                    tr!("{name} can see through it", name),
                )
            },
            (DisplayRole::Viewer, target) => row(
                ActivityKind::Shown,
                match monitor {
                    Some(n) => tr!("{name} on monitor {n}", name, n),
                    None => tr!("A display of {name}", name),
                },
                capitalized(&shown_words(snapshot, &id, target)),
            ),
            (DisplayRole::Source, DisplayTarget::Virtual(_)) => row(
                ActivityKind::Viewed,
                tr!("Sharing a virtual display").into(),
                tr!("{name} shows it on a monitor of its own", name),
            ),
            (DisplayRole::Source, DisplayTarget::Screen(screen)) => row(
                ActivityKind::Viewed,
                match monitor_number(snapshot, screen) {
                    Some(n) => tr!("Sharing monitor {n}", n),
                    None => tr!("Sharing a screen").into(),
                },
                tr!("{name} sees this screen", name),
            ),
        });
    }
    let sounds = snapshot.audio.iter();
    for a in sounds.filter(|a| a.peer == id && runs(&a.state)) {
        rows.push(match (a.role, a.source) {
            (AudioRole::Listener, source) => row(
                match source {
                    AudioSource::System => ActivityKind::Sound,
                    AudioSource::Microphone => ActivityKind::Microphone,
                },
                match source {
                    AudioSource::System => tr!("{name}'s sound on this {kind}", name, kind),
                    AudioSource::Microphone => {
                        tr!("{name}'s microphone on this {kind}", name, kind)
                    }
                },
                format!(
                    "{} · {}",
                    destination_title(a.to),
                    match a.muted {
                        true => tr!("Muted").to_string(),
                        false => tr!("{n}% volume", n = a.volume),
                    }
                ),
            ),
            (AudioRole::Source, AudioSource::Microphone) => ActivityRow {
                warn: true,
                ..row(
                    ActivityKind::Microphone,
                    tr!("Microphone live").into(),
                    tr!("{name} can hear this {kind}", name, kind),
                )
            },
            (AudioRole::Source, AudioSource::System) => row(
                ActivityKind::Sound,
                tr!("Sending this {kind}'s sound", kind),
                tr!("{name} plays it", name),
            ),
        });
    }
    if peer.clipboard_shared {
        rows.push(row(
            ActivityKind::Clipboard,
            tr!("Shared clipboard").into(),
            tr!("Copy and paste in both directions").into(),
        ));
    }
    rows
}

/// Where a sound plays, as a choice: "Speakers".
pub fn destination_title(to: Destination) -> &'static str {
    match to {
        Destination::Speakers => tr!("Speakers"),
        Destination::VirtualMicrophone => i18n::text(VIRTUAL_MICROPHONE),
    }
}

/// The permission switches of the Devices page, as in the mockup.
pub fn permission_rows(snapshot: &Snapshot, peer: &PeerInfo, os: &str) -> Vec<PermissionRow> {
    let kind = device_kind(os);
    let p = &peer.peer;
    let name = &p.name;
    let display_host = snapshot.running.display_host;
    let captures = |source| snapshot.audio_capture.contains(&source);
    vec![
        PermissionRow {
            what: Capability::Control,
            title: tr!("Control this keyboard and mouse").into(),
            detail: tr!(
                "Its keys and pointer act here while it controls this {kind}",
                kind
            ),
            on: p.allow_control,
            locked: false,
        },
        PermissionRow {
            what: Capability::View,
            title: tr!("View this {kind}'s screens", kind),
            detail: tr!("Show a monitor of this {kind} on one of its own", kind),
            on: p.allow_view,
            locked: false,
        },
        PermissionRow {
            what: Capability::Extend,
            title: tr!("Add virtual displays").into(),
            detail: if display_host {
                tr!(
                    "A new display of this {kind}, shown on one of its monitors",
                    kind
                )
            } else {
                tr!("This device cannot create virtual displays").into()
            },
            on: p.allow_extend,
            locked: !display_host,
        },
        PermissionRow {
            what: Capability::Clipboard,
            title: tr!("Share the clipboard").into(),
            detail: tr!(
                "Text, formatting, images and files up to {size}, only while {name} allows it too. \
                 Files also need \u{201c}Send files here\u{201d} on the receiving device. Copied \
                 passwords never leave.",
                size = size_text(MAX_CLIP_BYTES),
                name
            ),
            on: p.allow_clipboard,
            locked: false,
        },
        PermissionRow {
            what: Capability::Audio,
            title: tr!("Hear this {kind}'s sound", kind),
            detail: match captures(AudioSource::System) {
                // The tap takes it off the Mac's speakers (D73).
                true if os == "macos" => {
                    tr!("Plays on {name} instead of here while it listens", name)
                }
                true => tr!(
                    "What this {kind} plays, played on {name} when it asks",
                    kind,
                    name
                ),
                false => tr!("This device cannot capture its sound").into(),
            },
            on: p.allow_audio,
            locked: !captures(AudioSource::System),
        },
        PermissionRow {
            what: Capability::Microphone,
            title: tr!("Hear this {kind}'s microphone", kind),
            detail: match captures(AudioSource::Microphone) {
                true => tr!("Played on {name} when it asks", name),
                false => tr!("This device cannot capture its microphone").into(),
            },
            on: p.allow_microphone,
            locked: !captures(AudioSource::Microphone),
        },
        PermissionRow {
            what: Capability::Camera,
            title: tr!("Use this {kind}'s camera", kind),
            detail: match snapshot.running.camera {
                true => tr!("Turned on and seen on {name} when it asks", name),
                false => tr!("This device cannot share a camera").into(),
            },
            on: p.allow_camera,
            locked: !snapshot.running.camera,
        },
        files_permission(snapshot, peer),
        PermissionRow {
            what: Capability::Contexts,
            title: tr!("May switch contexts here").into(),
            detail: tr!(
                "Saves, switches, renames and deletes this {kind}'s part of contexts that name \
                 {name}, and runs the actions this {kind} saved in them",
                kind,
                name
            ),
            on: p.allow_contexts,
            locked: false,
        },
        PermissionRow {
            what: Capability::Awake,
            title: i18n::text(STAY_AWAKE).into(),
            detail: tr!(
                "This {kind} does not lock from inactivity while {name} is in use, and tells \
                 {name} when it is in use itself. Only while {name} allows it too",
                kind,
                name
            ),
            on: p.allow_awake,
            locked: false,
        },
    ]
}

/// The listen of `source` of `peer`: this device plays it now or wants to.
pub fn listen_of<'a>(
    snapshot: &'a Snapshot,
    peer: &DeviceId,
    source: AudioSource,
) -> Option<&'a AudioInfo> {
    let mut listens = snapshot.audio.iter();
    listens.find(|a| a.role == AudioRole::Listener && a.peer == *peer && a.source == source)
}

/// A "Play it here" switch of `source`. Locked on a device that cannot play
/// sound.
pub fn sound_switch(
    snapshot: &Snapshot,
    peer: &PeerInfo,
    source: AudioSource,
) -> (bool, bool, Command) {
    let on = listen_of(snapshot, &peer.peer.id, source).is_some();
    let command = Command::Listen {
        peer: peer.peer.id,
        source,
        on: !on,
    };
    (on, !snapshot.running.audio, command)
}

/// A volume one step of 10 quieter or louder, on the steps of 10.
pub fn volume_step(volume: u8, louder: bool) -> u8 {
    let volume = volume.min(100);
    match louder {
        true => (volume / 10 * 10 + 10).min(100),
        false => volume.div_ceil(10).saturating_sub(1) * 10,
    }
}

/// The state of a listen in plain words, from the state the service gives.
pub fn sound_state(state: &str) -> String {
    stream_state(state, tr!("Playing"))
}

/// A stream's state in plain words; `running` names the running state.
fn stream_state(state: &str, running: &str) -> String {
    match state {
        "running" => return running.into(),
        "opening" => return tr!("Starting").into(),
        "ending" => return tr!("Stopping").into(),
        _ => {}
    }
    let why = state
        .strip_prefix("waiting (")
        .and_then(|w| w.strip_suffix(')'));
    match why {
        Some(why)
            if why.starts_with("refused: ")
                || why.starts_with("would make a loop")
                || why.starts_with("the peer's version cannot") =>
        {
            capitalized(&i18n::service(why))
        }
        Some(why) => tr!("Waiting: {why}", why = i18n::service(why)),
        None => capitalized(&i18n::service(state)),
    }
}

/// A sound of a paired device on the "Sound and camera" page: its sound or its
/// microphone.
pub struct SoundRow {
    pub peer: DeviceId,
    pub source: AudioSource,
    /// "MacBook Pro's sound".
    pub title: String,
    pub on: bool,
    /// This device plays no sound: the switch cannot be changed.
    pub locked: bool,
    /// While on, in plain words.
    pub state: Option<String>,
    /// It plays now.
    pub running: bool,
    pub volume: u8,
    pub muted: bool,
    pub to: Destination,
    /// "Play on" is shown (the virtual microphone is not unsupported), with
    /// the reason it cannot be picked when it is not ready.
    pub play_on: Option<Option<String>>,
    /// The counters while it plays.
    pub stats: Vec<String>,
    /// It waits because the device hears this one's microphone: playing it here
    /// too would feed each into the other.
    pub echo: bool,
}

impl SoundRow {
    pub fn toggle(&self) -> Command {
        Command::Listen {
            peer: self.peer,
            source: self.source,
            on: !self.on,
        }
    }

    pub fn mute(&self) -> Command {
        Command::Mute {
            peer: self.peer,
            source: self.source,
            muted: !self.muted,
        }
    }

    pub fn play_on(&self, to: Destination) -> Command {
        Command::PlayOn {
            peer: self.peer,
            source: self.source,
            to,
        }
    }
}

/// "Played here" of the "Sound and camera" page: the sound and the microphone of each
/// paired device, online first.
pub fn sound_rows(snapshot: &Snapshot) -> Vec<SoundRow> {
    let play_on = match &snapshot.virtual_microphone {
        VirtualMicrophone::Unsupported(_) => None,
        VirtualMicrophone::Ready => Some(None),
        VirtualMicrophone::NotInstalled => {
            Some(Some(tr!("The virtual microphone is not installed").into()))
        }
    };
    let mut rows = Vec::new();
    for peer in paired_in_order(snapshot) {
        for source in [AudioSource::System, AudioSource::Microphone] {
            let listen = listen_of(snapshot, &peer.peer.id, source);
            let running = listen.is_some_and(|l| l.state == "running");
            rows.push(SoundRow {
                peer: peer.peer.id,
                source,
                title: sound_title(&peer.peer.name, source),
                on: listen.is_some(),
                locked: !snapshot.running.audio,
                state: listen.map(|l| sound_state(&l.state)),
                running,
                volume: listen.map_or(100, |l| l.volume),
                muted: listen.is_some_and(|l| l.muted),
                to: listen.map_or_else(Destination::default, |l| l.to),
                play_on: play_on.clone(),
                stats: match listen {
                    Some(l) if running => l.stats.clone(),
                    _ => Vec::new(),
                },
                echo: listen.is_some_and(|l| l.state.starts_with("waiting (would make a loop")),
            });
        }
    }
    rows
}

/// "MacBook Pro's sound".
fn sound_title(name: &str, source: AudioSource) -> String {
    match source {
        AudioSource::System => tr!("{name}'s sound", name),
        AudioSource::Microphone => tr!("{name}'s microphone", name),
    }
}

/// The camera of a paired device on the "Sound and camera" page.
pub struct CameraRow {
    pub peer: DeviceId,
    pub on: bool,
    /// Nothing here takes a camera: the switch cannot be turned on.
    pub locked: bool,
    pub running: bool,
    /// The state in plain words, or why it is locked.
    pub detail: String,
    /// Said below while it can be turned on.
    pub note: Option<&'static str>,
}

impl CameraRow {
    pub fn toggle(&self) -> Command {
        Command::Camera {
            peer: self.peer,
            on: !self.on,
        }
    }
}

pub fn camera_row(snapshot: &Snapshot, peer: &PeerInfo, os: &str) -> CameraRow {
    let camera = camera_stream(snapshot, &peer.peer.id, DisplayRole::Viewer);
    let ready = snapshot.virtual_camera == VirtualCameraState::Ready;
    CameraRow {
        peer: peer.peer.id,
        on: camera.is_some(),
        locked: !ready && camera.is_none(),
        running: camera.is_some_and(|c| c.state == "running"),
        detail: match (camera, &snapshot.virtual_camera) {
            (Some(camera), _) => stream_state(
                &camera.state,
                tr!("On. Choose OBS Virtual Camera in your call app"),
            ),
            (None, VirtualCameraState::Ready) => tr!("Off").into(),
            (None, VirtualCameraState::NotInstalled) => tr!("Needs OBS Studio, see below").into(),
            (None, VirtualCameraState::Unsupported(_)) => {
                tr!(
                    "This {kind} cannot use cameras of peers",
                    kind = device_kind(os)
                )
            }
        },
        // Unless OBS started its own camera once, call apps cannot open it on
        // Windows while nothing feeds it.
        note: (ready && os == "windows")
            .then_some(tr!("Turn this on before you choose the camera in a call.")),
    }
}

/// The camera of `peer` used here, or the one of this device that it uses.
fn camera_stream<'a>(
    snapshot: &'a Snapshot,
    peer: &DeviceId,
    role: DisplayRole,
) -> Option<&'a DisplayInfo> {
    let mut streams = snapshot.displays.iter();
    streams.find(|d| d.role == role && d.peer == *peer && d.target == DisplayTarget::Camera)
}

pub const VIRTUAL_CAMERA: &str = msg!("Virtual camera");

/// How to get the virtual camera; `None` while it is there or cannot be.
pub fn camera_setup(snapshot: &Snapshot, os: &str) -> Option<String> {
    if snapshot.virtual_camera != VirtualCameraState::NotInstalled {
        return None;
    }
    let mut text = tr!(
        "Call apps see a camera of another device through OBS Studio, a free program. Install it, \
         open it once, click Start Virtual Camera and then Stop Virtual Camera, and close it. It \
         does not have to run afterwards."
    )
    .to_string();
    if os == "macos" {
        text.push(' ');
        text.push_str(tr!(
            "macOS asks you to allow its camera extension in System Settings."
        ));
    }
    Some(text)
}

/// Whether a device may hear a sound of this one or use its camera, and whether
/// it does now.
pub struct HeardRow {
    pub permission: PermissionRow,
    /// "Allow this PC's microphone".
    pub title: String,
    pub detail: String,
    /// It hears or sees it now.
    pub live: bool,
}

/// Whether a device gets this one's sound, microphone or camera right now. That it
/// may, or that a stream waits or was refused, is not it.
fn gets_now(s: &Snapshot, id: &DeviceId, what: Capability) -> bool {
    let sound = |source| {
        let mut streams = s.audio.iter().filter(|a| a.state == "running");
        streams.any(|a| a.role == AudioRole::Source && a.peer == *id && a.source == source)
    };
    match what {
        Capability::Audio => sound(AudioSource::System),
        Capability::Microphone => sound(AudioSource::Microphone),
        Capability::Camera => {
            camera_stream(s, id, DisplayRole::Source).is_some_and(|c| c.state == "running")
        }
        _ => false,
    }
}

/// What a device may have of this one: its sound, its microphone, then its
/// camera.
pub fn heard_rows(snapshot: &Snapshot, peer: &PeerInfo, os: &str) -> Vec<HeardRow> {
    let kind = device_kind(os);
    let name = &peer.peer.name;
    let rows = permission_rows(snapshot, peer, os).into_iter();
    rows.filter_map(|permission| {
        let live = gets_now(snapshot, &peer.peer.id, permission.what);
        let (source, title, hears) = match permission.what {
            Capability::Audio => (
                AudioSource::System,
                tr!("Allow this {kind}'s sound", kind),
                tr!("{name} hears this {kind}'s sound", name, kind),
            ),
            Capability::Microphone => (
                AudioSource::Microphone,
                tr!("Allow this {kind}'s microphone", kind),
                tr!("{name} hears this {kind}'s microphone", name, kind),
            ),
            Capability::Camera => {
                let camera = camera_stream(snapshot, &peer.peer.id, DisplayRole::Source);
                return Some(HeardRow {
                    title: tr!("Allow this {kind}'s camera", kind),
                    detail: match camera {
                        Some(camera) => stream_state(&camera.state, tr!("In use now")),
                        None if permission.locked => permission.detail.clone(),
                        None if permission.on => tr!("Allowed").into(),
                        None => tr!("Off for this device").into(),
                    },
                    live,
                    permission,
                });
            }
            _ => return None,
        };
        let mut streams = snapshot.audio.iter();
        let stream = streams
            .find(|a| a.role == AudioRole::Source && a.peer == peer.peer.id && a.source == source);
        let detail = match stream {
            Some(_) if live => format!("{} · {hears}", tr!("Live")),
            Some(a) => sound_state(&a.state),
            None if permission.on && !permission.locked => {
                tr!("Allowed. {name} does not listen now.", name)
            }
            None => permission.detail.clone(),
        };
        Some(HeardRow {
            permission,
            title,
            detail,
            live,
        })
    })
    .collect()
}

/// The configuration and counters of every sound that runs, for the
/// diagnostics of the "Sound and camera" page.
pub fn sound_counters(snapshot: &Snapshot) -> Vec<(String, String)> {
    let running = snapshot.audio.iter().filter(|a| !a.stats.is_empty());
    running
        .map(|a| {
            let name = peer_name(snapshot, &a.peer);
            let title = match (a.role, a.source) {
                (AudioRole::Listener, source) => sound_title(&name, source),
                (AudioRole::Source, AudioSource::System) => tr!("To {name}: sound", name),
                (AudioRole::Source, AudioSource::Microphone) => {
                    tr!("To {name}: microphone", name)
                }
            };
            let lines: Vec<&str> = (a.config.iter().chain(&a.stats))
                .map(String::as_str)
                .collect();
            (title, lines.join("; "))
        })
        .collect()
}

/// "This device" of the "Sound and camera" page: what it can do with sound, and the gaps
/// of each open destination.
pub fn sound_abilities(snapshot: &Snapshot, os: &str) -> Vec<(String, String)> {
    let kind = device_kind(os);
    let audio = snapshot.running.audio;
    let offers = |source| match (audio, snapshot.audio_capture.contains(&source)) {
        (_, true) => tr!("Yes").to_string(),
        (false, _) => tr!("No: no audio here").into(),
        (true, false) if source == AudioSource::System => {
            tr!(
                "No: this {kind} cannot leave out what Workstation Fabric plays",
                kind
            )
        }
        (true, false) => tr!("No: this {kind} cannot capture its microphone", kind),
    };
    let mut rows = vec![
        (
            tr!("Plays sound of peers").to_string(),
            if audio {
                tr!("Yes")
            } else {
                tr!("No: no audio here")
            }
            .to_string(),
        ),
        (tr!("Offers its sound").into(), offers(AudioSource::System)),
        (
            tr!("Offers its microphone").into(),
            offers(AudioSource::Microphone),
        ),
        (
            i18n::text(VIRTUAL_MICROPHONE).into(),
            match &snapshot.virtual_microphone {
                VirtualMicrophone::Ready => tr!("Ready").into(),
                VirtualMicrophone::NotInstalled => tr!("Not installed").into(),
                VirtualMicrophone::Unsupported(why) => {
                    tr!("Not available: {why}", why = i18n::service(why))
                }
            },
        ),
    ];
    for output in &snapshot.audio_outputs {
        let gaps = trn!("Open, 1 gap", "Open, {n} gaps", n = output.gaps);
        rows.push((destination_title(output.to).into(), gaps));
    }
    rows
}

/// The row of the virtual microphone in "This device" of the "Sound and camera" page.
pub const VIRTUAL_MICROPHONE: &str = msg!("Virtual microphone");

/// The macOS virtual microphone's plug-in as the app reads it from disk
/// (D56). The service reports whether the HAL has its device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MicrophonePlugIn {
    /// The version of the bundle this app carries; `None`: it carries none,
    /// as a development build.
    pub bundled: Option<String>,
    /// The version of the installed bundle, empty if unreadable; `None`: not
    /// installed.
    pub installed: Option<String>,
    /// A change waits for the administrator prompt.
    pub busy: bool,
    /// Why the last change failed or was cancelled.
    pub error: Option<String>,
    /// Until when the "Sound and camera" page asks for the service's state every second
    /// after a change, while `coreaudiod` starts again.
    pub settle_until: Option<std::time::Instant>,
}

/// The row of something that an administrator installs: a sentence and the
/// changes it offers, each with whether it can be clicked now.
#[derive(Debug, PartialEq, Eq)]
pub struct InstallRow {
    pub detail: String,
    pub actions: Vec<(Change, bool)>,
}

/// The virtual microphone's row on macOS; `None` elsewhere.
pub fn microphone_row(
    plugin: &MicrophonePlugIn,
    status: &VirtualMicrophone,
    os: &str,
) -> Option<InstallRow> {
    if os != "macos" {
        return None;
    }
    let mut detail = match (&plugin.installed, &plugin.bundled) {
        (None, Some(_)) => tr!(
            "Installs a plug-in in /Library/Audio/Plug-Ins/HAL; macOS asks for an \
                 administrator."
        )
        .to_string(),
        (None, None) => tr!("This copy of the app carries no plug-in to install.").to_string(),
        (Some(installed), bundled) => {
            let mut text = match (installed.as_str(), status) {
                ("", VirtualMicrophone::Ready) => {
                    tr!("Installed, of an unknown version.").to_string()
                }
                ("", _) => {
                    tr!("Installed, of an unknown version, but macOS has not loaded it.").into()
                }
                (version, VirtualMicrophone::Ready) => {
                    tr!("Installed, version {version}.", version)
                }
                (version, _) => tr!(
                    "Installed, version {version}, but macOS has not loaded it.",
                    version
                ),
            };
            if let Some(version) = bundled.as_ref().filter(|b| *b != installed) {
                text.push(' ');
                text.push_str(&tr!("This app carries version {version}.", version));
            }
            text
        }
    };
    if plugin.busy {
        detail.push(' ');
        detail.push_str(tr!("Waiting for the administrator prompt."));
    }
    if let Some(error) = &plugin.error {
        detail.push(' ');
        detail.push_str(&i18n::service(error));
    }
    let offers = mac_microphone::offers(plugin.bundled.as_deref(), plugin.installed.as_deref());
    Some(InstallRow {
        detail,
        actions: offers.into_iter().map(|c| (c, !plugin.busy)).collect(),
    })
}

/// Whether the "Sound and camera" page should ask for the service's state every second:
/// for a while after a change of the plug-in.
pub fn microphone_settling(plugin: &MicrophonePlugIn, now: std::time::Instant) -> bool {
    plugin.settle_until.is_some_and(|until| now < until)
}

/// Whether a sound plays here or is heard, so its counters change.
pub fn sound_running(snapshot: &Snapshot) -> bool {
    snapshot.audio.iter().any(|a| a.state == "running")
}

/// This device's contexts as the tray lists them: the active one first, then by
/// name.
pub fn contexts_in_order(snapshot: &Snapshot) -> Vec<&ContextInfo> {
    let mut contexts: Vec<&ContextInfo> = snapshot.contexts.iter().collect();
    contexts.sort_by_key(|c| (!c.active, c.name.to_lowercase(), c.id.clone()));
    contexts
}

/// One item of a context on the Contexts page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRow {
    pub text: String,
    /// The live state of a display or sound of the active context.
    pub state: Option<String>,
    /// It shows or plays now.
    pub running: bool,
}

/// A switch of a context: a clipboard switch (shared as the permission
/// allows, or paused while the context is active) or the quiet switch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchRow {
    pub title: String,
    pub detail: String,
    pub on: bool,
    /// It cannot be changed: the clipboard permission is off, or this OS
    /// cannot hold notifications.
    pub locked: bool,
    pub command: Command,
}

/// A device the context names: its name, whether it is connected, what a
/// switch means for it, and the line that removes it from the context here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextDevice {
    pub name: String,
    pub connected: bool,
    pub part: String,
    pub forget: Command,
}

/// A context on the Contexts page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextCard {
    /// 32 hex digits, as the console takes it.
    pub id: String,
    pub name: String,
    pub active: bool,
    /// How far this device is from it, or that it only shows.
    pub state: String,
    /// "Reapply Work" or "Switch to Gaming".
    pub switch_label: String,
    /// What "Update from current setup" saves and whom it asks.
    pub update_note: String,
    pub devices: Vec<ContextDevice>,
    /// What switching to it sets on this device.
    pub items: Vec<ItemRow>,
    /// A switch per paired device.
    pub clipboard: Vec<SwitchRow>,
    /// What switching runs on this device after the setup, in order.
    pub actions: Vec<ActionRow>,
    /// The programs of its launch actions, for "Place an app's windows…".
    pub programs: Vec<String>,
    /// "Quiet while another device controls this PC".
    pub quiet: SwitchRow,
}

impl ContextCard {
    pub fn switch(&self) -> Command {
        Command::ContextSwitch(self.id.clone())
    }

    pub fn update(&self) -> Command {
        Command::ContextUpdate(self.id.clone())
    }

    pub fn delete(&self) -> Command {
        Command::ContextDelete(self.id.clone())
    }
}

/// The contexts to choose from, in the order they were saved, which a switch
/// does not change: the ID and "Work · Active".
pub fn context_choices(snapshot: &Snapshot) -> Vec<(String, String)> {
    let label = |c: &ContextInfo| match c.active {
        true => tr!("{name} · Active", name = c.name),
        false => c.name.clone(),
    };
    let contexts = snapshot.contexts.iter();
    contexts.map(|c| (c.id.clone(), label(c))).collect()
}

/// The context the page shows: the chosen one while it is here, else the
/// active one, else the first.
pub fn chosen_context<'a>(snapshot: &'a Snapshot, chosen: Option<&str>) -> Option<&'a ContextInfo> {
    let find = |wanted: &dyn Fn(&ContextInfo) -> bool| {
        let mut contexts = snapshot.contexts.iter();
        contexts.find(|c| wanted(c))
    };
    find(&|c| Some(c.id.as_str()) == chosen)
        .or_else(|| find(&|c| c.active))
        .or(snapshot.contexts.first())
}

/// A context on the Contexts page, without what a switch would change
/// ([`context_preview`]).
pub fn context_card(snapshot: &Snapshot, c: &ContextInfo, os: &str) -> ContextCard {
    let (kind, name) = (device_kind(os), &c.name);
    let id = c.id.clone();
    let me = &snapshot.device.name;
    let connected =
        |d: &DeviceId| (snapshot.peers.iter()).any(|p| p.peer.id == *d && p.session.is_some());
    let devices = c.devices.iter().map(|d| ContextDevice {
        name: peer_name(snapshot, d),
        connected: connected(d),
        part: match connected(d) {
            true => tr!(
                "Will be asked to apply its own setup. This preview covers {me} only.",
                me
            ),
            false => tr!(
                "Cannot be asked while it is offline. This preview covers {me} only.",
                me
            ),
        },
        forget: Command::ContextForget {
            id: id.clone(),
            peer: *d,
        },
    });
    let clipboard = paired_in_order(snapshot).into_iter().map(|p| {
        let (peer, allowed) = (p.peer.id, p.peer.allow_clipboard);
        let shared = !c.clipboard_off.contains(&peer);
        SwitchRow {
            title: tr!("Share with {name}", name = p.peer.name),
            detail: match (allowed, shared) {
                (false, _) => tr!("Not allowed on this {kind}", kind),
                (true, true) => tr!("Shared as the permission allows").into(),
                (true, false) => tr!("Paused while {name} is active", name),
            },
            on: allowed && shared,
            locked: !allowed,
            command: Command::ContextClipboard {
                id: id.clone(),
                peer,
                share: !shared,
            },
        }
    });
    let active = snapshot.contexts.iter().find(|c| c.active);
    ContextCard {
        id: id.clone(),
        name: name.clone(),
        active: c.active,
        state: match (active, &c.plan) {
            (None, _) => tr!("Preview only · no context is active").into(),
            (Some(active), _) if !c.active => {
                tr!("Preview only · {name} is still active", name = active.name)
            }
            _ if c.matches => tr!("The saved setup matches this {kind}", kind),
            (_, Some(plan)) => trn!(
                "1 setting differs on this {kind}",
                "{n} settings differ on this {kind}",
                n = plan.differences.len(),
                kind
            ),
            (_, None) => tr!("Active, changed since").into(),
        },
        switch_label: match c.active {
            true => tr!("Reapply {name}", name),
            false => tr!("Switch to {name}", name),
        },
        update_note: update_note(snapshot, c, os),
        devices: devices.collect(),
        items: c.items.iter().map(item_row).collect(),
        clipboard: clipboard.collect(),
        actions: (c.actions.iter().enumerate())
            .map(|(i, a)| action_row(&id, i + 1, a, &snapshot.desktop))
            .collect(),
        programs: launch_programs(&c.actions),
        quiet: quiet_row(&id, c.quiet, &snapshot.desktop, os),
    }
}

fn update_note(snapshot: &Snapshot, c: &ContextInfo, os: &str) -> String {
    let (kind, context) = (device_kind(os), &c.name);
    let online = |d: &&DeviceId| {
        let mut peers = snapshot.peers.iter();
        peers.any(|p| p.peer.id == **d && p.session.is_some())
    };
    let (asked, offline): (Vec<_>, Vec<_>) = c.devices.iter().partition(online);
    let names = |devices: Vec<&DeviceId>| {
        let names: Vec<String> = devices.iter().map(|d| peer_name(snapshot, d)).collect();
        i18n::list(&names)
    };
    let mut parts = vec![match asked.is_empty() {
        true => tr!(
            "Replaces this {kind}'s part of {context} with the setup it has now.",
            kind,
            context
        ),
        false => tr!(
            "Replaces this {kind}'s part of {context} with the setup it has now, and asks {names} \
             to do the same.",
            kind,
            context,
            names = names(asked)
        ),
    }];
    if !offline.is_empty() {
        parts.push(trn!(
            "{names} is offline and keeps its part.",
            "{names} are offline and keep their parts.",
            n = offline.len(),
            names = names(offline)
        ));
    }
    parts.push(tr!("Actions, the clipboard and notifications stay as they are.").into());
    parts.join(" ")
}

/// Something that switching to a context changes on this device.
pub struct ChangeRow {
    pub of: Difference,
    pub title: String,
    /// What is now and what the context has, where the title does not say it.
    pub detail: String,
    /// "Keep 35% in Work": saves the volume of now in the context instead.
    pub keep: Option<(String, Command)>,
}

/// What a context asks for that does not show or play here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingRow {
    pub title: String,
    pub why: String,
}

/// What switching to a context does on this device.
pub struct ContextPreview {
    /// The snapshot with the placements and pictures of the context, for the
    /// drawing of the monitors.
    pub desk: Snapshot,
    pub changes: Vec<ChangeRow>,
    pub missing: Vec<MissingRow>,
}

/// `None` from a service that does not say what would change.
pub fn context_preview(snapshot: &Snapshot, c: &ContextInfo, os: &str) -> Option<ContextPreview> {
    let plan = c.plan.as_ref()?;
    let away = |view: &Difference| match view {
        // A row of its own says it.
        Difference::View {
            monitor,
            to: Some(_),
            ..
        } => monitor_number(snapshot, monitor).is_none(),
        _ => false,
    };
    let differences = plan.differences.iter().filter(|d| !away(d));
    Some(ContextPreview {
        desk: planned(snapshot, plan),
        changes: differences
            .map(|d| change_row(snapshot, c, *d, os))
            .collect(),
        missing: missing_rows(snapshot, c, plan),
    })
}

fn planned(snapshot: &Snapshot, plan: &ContextPlan) -> Snapshot {
    let mut desk = snapshot.clone();
    for p in &mut desk.peers {
        let placed = plan.placements.iter().find(|to| to.id == p.peer.id);
        p.placement = placed.map(|to| to.side);
    }
    let shown = plan.views.iter().filter_map(|v| {
        let n = monitor_number(snapshot, &v.monitor)?;
        Some(DisplayInfo {
            role: DisplayRole::Viewer,
            peer: v.peer,
            target: v.target,
            screen: Some(snapshot.local_screens[n - 1]),
            state: String::new(),
            config: None,
            stats: Vec::new(),
        })
    });
    desk.displays = shown.collect();
    // The pause ends with the service; the places are what the context keeps.
    desk.edges_paused = None;
    desk
}

fn missing_rows(snapshot: &Snapshot, c: &ContextInfo, plan: &ContextPlan) -> Vec<MissingRow> {
    let stopped = |item: &ContextItem| {
        let row = item_row(item);
        row.state.filter(|_| !row.running)
    };
    // The items name a monitor by its place; the plan has the same displays in
    // the same order.
    let displays = c.items.iter().filter(|i| i.kind == ItemKind::Display);
    let mut rows = Vec::new();
    for (view, item) in plan.views.iter().zip(displays) {
        let name = peer_name(snapshot, &view.peer);
        let (title, why) = match (monitor_number(snapshot, &view.monitor), stopped(item)) {
            (None, _) => (
                tr!("{name} on a monitor that is not connected", name),
                tr!(
                    "A monitor of {size}. {name} shows there once it is connected again.",
                    size = size_label(view.monitor.width, view.monitor.height),
                    name
                ),
            ),
            (Some(n), Some(why)) => (tr!("{name} on monitor {n}", name, n), why),
            (Some(_), None) => continue,
        };
        rows.push(MissingRow { title, why });
    }
    let sounds = c.items.iter().filter(|i| i.kind == ItemKind::Sound);
    rows.extend(sounds.filter_map(|item| {
        Some(MissingRow {
            title: item_row(item).text,
            why: stopped(item)?,
        })
    }));
    rows
}

fn change_row(snapshot: &Snapshot, c: &ContextInfo, of: Difference, os: &str) -> ChangeRow {
    let (kind, context) = (device_kind(os), &c.name);
    let comma = tr!("list|, ");
    let now = |what: &str| i18n::labeled(tr!("Now"), what);
    let mut keep = None;
    let (title, detail) = match of {
        Difference::Place { peer, from, to } => {
            let name = peer_name(snapshot, &peer);
            let title = match to {
                Some(Side::Left) => tr!("Place {name} on the left", name),
                Some(Side::Right) => tr!("Place {name} on the right", name),
                Some(Side::Above) => tr!("Place {name} above", name),
                Some(Side::Below) => tr!("Place {name} below", name),
                None => tr!("Stop crossing to {name} at an edge", name),
            };
            (title, now(from.map_or(tr!("Nowhere"), side_title)))
        }
        Difference::KeyMap { peer, from, to } => {
            let name = peer_name(snapshot, &peer);
            let title = match (from, to) {
                (true, true) => tr!("Use another key map for {name}", name),
                (_, true) => tr!("Use a key map for {name}", name),
                (_, false) => tr!("Use no key map for {name}", name),
            };
            (title, String::new())
        }
        Difference::View { monitor, from, to } => {
            let what = |s: &Shown| shown_words(snapshot, &s.peer, &s.target);
            let named = |s: &Shown| [peer_name(snapshot, &s.peer), what(s)].join(comma);
            match (to, monitor_number(snapshot, &monitor)) {
                (Some(to), n) => {
                    let mut detail = vec![capitalized(&what(&to))];
                    detail.extend(from.map(|from| now(&named(&from))));
                    let (name, n) = (peer_name(snapshot, &to.peer), n.unwrap_or_default());
                    (
                        tr!("Show {name} on monitor {n}", name, n),
                        detail.join(" · "),
                    )
                }
                (None, n) => {
                    let peer = from.map(|f| f.peer);
                    let name = peer.map_or_else(String::new, |id| peer_name(snapshot, &id));
                    match n {
                        Some(n) => (
                            tr!("Stop showing {name} on monitor {n}", name, n),
                            tr!("This {kind} uses it again", kind),
                        ),
                        None => (
                            tr!(
                                "Stop showing {name} on a monitor that is not connected",
                                name
                            ),
                            size_label(monitor.width, monitor.height),
                        ),
                    }
                }
            }
        }
        Difference::Sound {
            peer,
            source,
            from,
            to,
        } => {
            let name = peer_name(snapshot, &peer);
            match (from, to) {
                (Some(from), Some(to)) => {
                    let place = from.to != to.to;
                    if c.active && !place && from.volume != to.volume {
                        let label = tr!("Keep {n}% in {context}", n = from.volume, context);
                        let keep_volume = Command::ContextKeep {
                            id: c.id.clone(),
                            keep: KeepVolume {
                                peer,
                                source,
                                to: to.to,
                                saved: to.volume,
                                now: from.volume,
                            },
                        };
                        keep = Some((label, keep_volume));
                    }
                    let saved = i18n::labeled(context, &playing_words(&to, place));
                    (
                        sound_title(&name, source),
                        [now(&playing_words(&from, place)), saved].join(" · "),
                    )
                }
                (None, Some(to)) => (
                    match source {
                        AudioSource::System => tr!("Play {name}'s sound", name),
                        AudioSource::Microphone => tr!("Play {name}'s microphone", name),
                    },
                    playing_words(&to, true),
                ),
                (from, None) => (
                    match source {
                        AudioSource::System => tr!("Stop {name}'s sound", name),
                        AudioSource::Microphone => tr!("Stop {name}'s microphone", name),
                    },
                    from.map_or_else(String::new, |from| now(&playing_words(&from, true))),
                ),
            }
        }
        Difference::Clipboard { peer, paused } => {
            let name = peer_name(snapshot, &peer);
            match paused {
                true => (
                    tr!("Pause the clipboard with {name}", name),
                    tr!("Paused while {name} is active", name = context),
                ),
                false => (
                    tr!("Share the clipboard with {name} again", name),
                    tr!("Both devices must still allow it").into(),
                ),
            }
        }
        Difference::Quiet { on: true } => (
            tr!("Hold this {kind}'s notifications", kind),
            reason(&snapshot.desktop.quiet).unwrap_or_else(|| {
                tr!(
                    "While {context} is active and another device controls this {kind}",
                    context,
                    kind
                )
            }),
        ),
        Difference::Quiet { on: false } => (
            tr!("Stop holding this {kind}'s notifications", kind),
            String::new(),
        ),
    };
    ChangeRow {
        of,
        title,
        detail,
        keep,
    }
}

/// "Speakers, 35% volume, Muted", with where it plays only if `place`.
fn playing_words(p: &Playing, place: bool) -> String {
    let mut words = Vec::new();
    if place {
        words.push(destination_title(p.to).to_string());
    }
    words.push(tr!("{n}% volume", n = p.volume));
    if p.muted {
        words.push(tr!("Muted").into());
    }
    words.join(tr!("list|, "))
}

/// What a switch runs on this device after the setup, in order and in
/// sentences, then why this device cannot run some of it.
pub fn actions_in_words(snapshot: &Snapshot, c: &ContextInfo) -> (String, Vec<String>) {
    let program = |path: &str| {
        let stem = Path::new(path).file_stem();
        stem.map_or_else(|| path.into(), |s| s.to_string_lossy().into_owned())
    };
    let sentence = |action: &Action| match action {
        Action::Launch { program: path, .. } => {
            tr!(
                "Open {program} unless it runs already.",
                program = program(path)
            )
        }
        Action::Place {
            program: path,
            monitor,
            area,
        } => {
            let program = program(path);
            match (monitor_number(snapshot, monitor), area) {
                (None, _) => tr!(
                    "Move the windows of {program} to a monitor that is not connected.",
                    program
                ),
                (Some(n), Area::Full) => {
                    tr!("Move the windows of {program} to monitor {n}.", program, n)
                }
                (Some(n), Area::Left) => tr!(
                    "Move the windows of {program} to the left half of monitor {n}.",
                    program,
                    n
                ),
                (Some(n), Area::Right) => tr!(
                    "Move the windows of {program} to the right half of monitor {n}.",
                    program,
                    n
                ),
            }
        }
        Action::MonitorInput { .. } => reason(&Some(action.to_string())).unwrap_or_default(),
    };
    let words: Vec<String> = c.actions.iter().map(sentence).collect();
    let mut cannot: Vec<String> = Vec::new();
    for action in &c.actions {
        if let Some(why) = why_not(action, &snapshot.desktop)
            && !cannot.contains(&why)
        {
            cannot.push(why);
        }
    }
    (words.join(" "), cannot)
}

fn item_row(item: &ContextItem) -> ItemRow {
    let running = match item.kind {
        ItemKind::Sound => tr!("Playing"),
        _ => tr!("Showing"),
    };
    ItemRow {
        text: capitalized(&i18n::service(&item.text)),
        state: item.state.as_deref().map(|s| stream_state(s, running)),
        running: item.state.as_deref() == Some("running"),
    }
}

/// A local action of a context, numbered as `context <ctx> remove` takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRow {
    /// "1. Open "C:\Program Files\App\app.exe"".
    pub text: String,
    /// Why this device cannot run it, if it cannot.
    pub cannot: Option<String>,
    pub remove: Command,
}

/// Why this device cannot run an action, if it cannot.
fn why_not(action: &Action, can: &DesktopAbilities) -> Option<String> {
    reason(match ItemKind::from(action) {
        ItemKind::Launch => &can.launch,
        ItemKind::Place => &can.place,
        _ => &can.monitors,
    })
}

fn action_row(id: &str, number: usize, action: &Action, can: &DesktopAbilities) -> ActionRow {
    ActionRow {
        text: format!(
            "{number}. {}",
            capitalized(&i18n::service(&action.to_string()))
        ),
        cannot: why_not(action, can),
        remove: Command::ContextRemoveAction {
            id: id.to_string(),
            number,
        },
    }
}

/// What the app shows for a reason the service gives: capitalized, with a
/// full stop.
pub fn reason(why: &Option<String>) -> Option<String> {
    let why = capitalized(&i18n::service(why.as_deref()?));
    Some(tr!("{why}.", why))
}

/// The programs of the launch actions, once each.
fn launch_programs(actions: &[Action]) -> Vec<String> {
    let mut programs: Vec<String> = Vec::new();
    for action in actions {
        if let Action::Launch { program, .. } = action
            && !programs.contains(program)
        {
            programs.push(program.clone());
        }
    }
    programs
}

fn quiet_row(id: &str, on: bool, can: &DesktopAbilities, os: &str) -> SwitchRow {
    let kind = device_kind(os);
    SwitchRow {
        title: tr!("Quiet while another device controls this {kind}", kind),
        detail: reason(&can.quiet).unwrap_or_else(|| {
            tr!(
                "Holds this {kind}'s notifications while this context is active and a peer \
                 controls it",
                kind
            )
        }),
        on,
        locked: can.quiet.is_some(),
        command: Command::ContextQuiet {
            id: id.to_string(),
            on: !on,
        },
    }
}

/// A path as a console line takes it, in double quotes: the console has no
/// escapes, so a path with a double quote is refused.
fn console_text(text: &str) -> Result<String, &'static str> {
    match text.contains('"') {
        true => Err(tr!(
            "A path or name with a double quote cannot go in a console line."
        )),
        false => Ok(text.to_string()),
    }
}

fn console_path(path: &Path) -> Result<String, &'static str> {
    console_text(
        path.to_str()
            .ok_or(tr!("This path is not valid Unicode."))?,
    )
}

/// "Open an app…": what the Arguments field adds the chosen program to, or
/// why the path cannot go in a console line.
pub fn launch_field(id: &str, program: &Path) -> Result<NameFor, &'static str> {
    Ok(NameFor::Launch {
        id: id.to_string(),
        program: console_path(program)?,
    })
}

/// "Place an app's windows…": the line that adds the placement.
pub fn place_command(
    id: &str,
    program: &Path,
    screen: usize,
    area: Area,
) -> Result<Command, &'static str> {
    Ok(Command::ContextPlace {
        id: id.to_string(),
        program: console_path(program)?,
        screen,
        area,
    })
}

/// "Switch a monitor's input…": the line that adds the switch.
pub fn input_command(id: &str, monitor: &str, input: u16) -> Result<Command, &'static str> {
    Ok(Command::ContextInput {
        id: id.to_string(),
        monitor: console_text(monitor)?,
        input,
    })
}

/// The local screens a program's windows can go to, as the Displays page
/// numbers them.
pub fn place_screens(snapshot: &Snapshot) -> Vec<String> {
    let screens = snapshot.local_screens.iter().enumerate();
    let label = |(i, s): (usize, &ScreenInfo)| {
        tr!(
            "Monitor {n}, {size}",
            n = i + 1,
            size = size_label(s.width, s.height)
        )
    };
    screens.map(label).collect()
}

/// A monitor that answered DDC/CI, with the inputs it offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorRow {
    pub key: String,
    pub name: String,
    /// "Input now: HDMI 1".
    pub current: String,
    /// Each input its capabilities list, with its name.
    pub inputs: Vec<(u16, String)>,
    /// The standard inputs it does not list: some monitors list none or not
    /// all.
    pub other_inputs: Vec<(u16, String)>,
}

/// The MCCS inputs offered when a monitor does not list them, and USB-C,
/// which has no standard value; 0x1b is the one monitors use most.
const STANDARD_INPUTS: [u16; 9] = [0x0F, 0x10, 0x11, 0x12, 0x03, 0x04, 0x01, 0x02, 0x1B];

fn input_name(value: u16) -> String {
    i18n::service(&ddc::input_name(value))
}

fn input_label(value: u16) -> String {
    match value {
        0x1B => tr!("USB-C (input 0x1b, not standard)").into(),
        v => input_name(v),
    }
}

/// The monitors the last "Find monitors" found.
pub fn monitor_rows(snapshot: &Snapshot) -> Vec<MonitorRow> {
    let row = |m: &Monitor| MonitorRow {
        key: m.key.clone(),
        name: m.name.clone(),
        current: match m.current {
            Some(input) => tr!("Input now: {input}", input = input_name(input)),
            None => tr!("Input now: unknown").into(),
        },
        inputs: m.inputs.iter().map(|v| (*v, input_name(*v))).collect(),
        other_inputs: (STANDARD_INPUTS.into_iter())
            .filter(|s| !m.inputs.iter().any(|v| ddc::same_input(*v, *s)))
            .map(|s| (s, input_label(s)))
            .collect(),
    };
    snapshot.monitors.iter().map(row).collect()
}

/// What the input chooser says above its list: that finding takes a while,
/// why it found nothing, or that it was not asked yet.
pub fn monitors_note(snapshot: &Snapshot, finding: bool, error: Option<&str>) -> Option<String> {
    if finding {
        return Some(tr!("Finding monitors takes a few seconds…").into());
    }
    if let Some(error) = error {
        return Some(tr!("No monitors found: {why}.", why = i18n::service(error)));
    }
    match (snapshot.monitors_at, snapshot.monitors.is_empty()) {
        (None, _) => {
            Some(tr!("Find monitors asks each monitor over DDC/CI which inputs it has.").into())
        }
        (Some(_), true) => Some(tr!("No monitor answered over DDC/CI.").into()),
        (Some(_), false) => None,
    }
}

/// What the one-line field of the Contexts page is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameFor {
    /// A new context: "Save current setup…".
    Save,
    /// The context with this ID.
    Rename(String),
    /// The arguments of a program chosen with "Open an app…", which the
    /// field's line adds to the context with this ID.
    Launch { id: String, program: String },
}

impl NameFor {
    /// The field's label, placeholder and the most characters it keeps.
    pub fn field(&self) -> (&'static str, &'static str, usize) {
        match self {
            NameFor::Launch { .. } => (tr!("Arguments"), tr!("None"), MAX_ARGS * MAX_ACTION_TEXT),
            _ => (tr!("Name"), tr!("Work, Gaming, Calls…"), MAX_CONTEXT_NAME),
        }
    }

    /// The line under the field.
    pub fn hint(&self, os: &str) -> Option<&'static str> {
        match (self, os) {
            (NameFor::Launch { .. }, "macos") => Some(tr!(
                "Optional. Separate arguments with spaces; put one with spaces in double \
                 quotes. To turn on a Focus, open /usr/bin/shortcuts with: run \"Shortcut name\""
            )),
            (NameFor::Launch { .. }, _) => Some(tr!(
                "Optional. Separate arguments with spaces; put one with spaces in double quotes."
            )),
            _ => None,
        }
    }
}

/// The words of a console line as the console splits them: at spaces, a
/// part in double quotes is one word without them, no escapes (a copy of
/// `wsf-cli`'s `words`, which the app does not link).
fn console_words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quoted) = (Vec::new(), None::<String>, false);
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_with(String::new);
            }
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    words.extend(word);
    words
}

/// Typed arguments, checked as the core checks a launch (`Action::validate`):
/// no control characters, at most [`MAX_ARGS`] of at most
/// [`MAX_ACTION_TEXT`] characters each, and every double quote closed.
fn launch_args(text: &str) -> Result<String, &'static str> {
    let text = text.trim();
    if text.chars().any(char::is_control) {
        return Err(tr!("Arguments cannot contain control characters."));
    }
    if text.matches('"').count() % 2 == 1 {
        return Err(tr!("A double quote in the arguments is not closed."));
    }
    let words = console_words(text);
    if words.len() > MAX_ARGS {
        return Err(tr!("A program takes at most 32 arguments here."));
    }
    if words.iter().any(|w| w.chars().count() > MAX_ACTION_TEXT) {
        return Err(tr!("An argument has at most 1024 characters."));
    }
    Ok(text.to_string())
}

/// The line the one-line field sends, or why its text is refused: a name to
/// save or rename (spaces collapse as the console splits words; a double
/// quote is refused because the console groups quoted words), or a launch's
/// arguments.
pub fn name_command(name_for: &NameFor, text: &str) -> Result<Command, &'static str> {
    let rename = match name_for {
        NameFor::Launch { id, program } => {
            return Ok(Command::ContextLaunch {
                id: id.clone(),
                program: console_text(program)?,
                args: launch_args(text)?,
            });
        }
        NameFor::Save => None,
        NameFor::Rename(id) => Some(id.clone()),
    };
    let name = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(tr!("Type a name."));
    }
    if name.contains('"') {
        return Err(tr!("A name cannot contain a double quote."));
    }
    if name.chars().count() > MAX_CONTEXT_NAME {
        return Err(tr!("A name has at most 40 characters."));
    }
    Ok(match rename {
        None => Command::ContextSave { name, with: None },
        Some(id) => Command::ContextRename { id, name },
    })
}

/// The devices besides this one that a context can name.
const MAX_MEMBERS: usize = MAX_CONTEXT_DEVICES - 1;

/// A device that can save its own part of a new context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberRow {
    pub id: DeviceId,
    pub name: String,
    pub detail: String,
    pub connected: bool,
    pub on: bool,
    /// Why it cannot be chosen: there are as many as a context can name.
    pub full: Option<String>,
}

/// "Save current setup": what this device saves, and who saves with it.
pub struct SaveForm {
    /// The setup of this device in words.
    pub here: String,
    /// The connected devices, and the chosen ones that went away.
    pub members: Vec<MemberRow>,
    /// That a device used here need not save anything itself.
    pub note: Option<String>,
    /// "2 computers selected".
    pub count: String,
}

/// The chosen devices that are still paired.
fn members<'a>(s: &'a Snapshot, chosen: &'a [DeviceId]) -> impl Iterator<Item = DeviceId> + 'a {
    let paired = |id: &DeviceId| s.peers.iter().any(|p| p.peer.id == *id);
    chosen.iter().copied().filter(paired)
}

/// `None` from a service that asks every connected device.
pub fn save_form(s: &Snapshot, chosen: &[DeviceId], os: &str) -> Option<SaveForm> {
    if !s.context_save_with {
        return None;
    }
    let kind = device_kind(os);
    let count = members(s, chosen).count();
    let rows = s.peers.iter().filter_map(|p| {
        let on = chosen.contains(&p.peer.id);
        let session = p.session.as_ref();
        (on || session.is_some()).then(|| MemberRow {
            id: p.peer.id,
            name: peer_label(s, p),
            detail: match session {
                Some(session) => {
                    format!(
                        "{} · {}",
                        tr!("Connected"),
                        platform_label(&session.platform)
                    )
                }
                None => tr!("Offline. It stays on the list for a later update.").into(),
            },
            connected: session.is_some(),
            on,
            full: (!on && count >= MAX_MEMBERS).then(|| {
                tr!(
                    "A context has at most {n} computers",
                    n = MAX_CONTEXT_DEVICES
                )
            }),
        })
    });
    let mut rows: Vec<MemberRow> = rows.collect();
    // By name, so that a row keeps its place when a device connects or leaves.
    rows.sort_by_key(|r| (r.name.to_lowercase(), r.id));
    let shows = |id: &DeviceId| {
        let mut displays = s.displays.iter().filter(is_display);
        displays.any(|d| d.role == DisplayRole::Viewer && d.peer == *id)
            || (s.audio.iter()).any(|a| a.role == AudioRole::Listener && a.peer == *id)
    };
    let unchosen = |p: &&PeerInfo| shows(&p.peer.id) && !chosen.contains(&p.peer.id);
    let used: Vec<&PeerInfo> = s.peers.iter().filter(unchosen).collect();
    Some(SaveForm {
        here: setup_words(s),
        members: rows,
        note: match used.as_slice() {
            [] => None,
            [one] => Some(tr!(
                "{name} need not be selected to show its screen or play its sound here. Its own \
                 setup then stays as it is when you switch.",
                name = one.peer.name
            )),
            _ => Some(
                tr!(
                    "Computers need not be selected to show their screens or play their sound here. \
                     Their own setups then stay as they are when you switch."
                )
                .into(),
            ),
        },
        count: match count {
            0 => tr!("Only this {kind}", kind),
            n => trn!("1 computer selected", "{n} computers selected", n = n + 1),
        },
    })
}

/// What a save keeps of this device, in words: where devices sit, what its
/// monitors show, what it plays and which keys it changes. Never a camera.
fn setup_words(s: &Snapshot) -> String {
    let mut words = Vec::new();
    for p in paired_in_order(s) {
        if let Some(side) = p.placement {
            words.push(i18n::labeled(&p.peer.name, side_title(side)));
        }
    }
    let displays = s.displays.iter().filter(is_display);
    for d in displays.filter(|d| d.role == DisplayRole::Viewer) {
        let name = peer_name(s, &d.peer);
        let n = d.screen.as_ref().and_then(|m| monitor_number(s, m));
        words.push(match n {
            Some(n) => tr!("{name} on monitor {n}", name, n),
            None => tr!("{name} on a monitor that is not connected", name),
        });
    }
    for a in s.audio.iter().filter(|a| a.role == AudioRole::Listener) {
        let playing = Playing {
            to: a.to,
            volume: a.volume,
            muted: a.muted,
        };
        let title = sound_title(&peer_name(s, &a.peer), a.source);
        words.push(i18n::labeled(&title, &playing_words(&playing, true)));
    }
    for map in &s.keymaps {
        let text = format!("key map for {}", peer_name(s, &map.peer));
        words.push(capitalized(&i18n::service(&text)));
    }
    match words.is_empty() {
        true => capitalized(&i18n::service("nothing set")),
        false => words.join(" · "),
    }
}

/// [`name_command`] with what it needs of the snapshot: a name that no other
/// context has here, because the service's refusal comes after the field is gone,
/// and for a new context the devices that save with this one.
pub fn typed_command(
    s: &Snapshot,
    name_for: &NameFor,
    text: &str,
    chosen: &[DeviceId],
) -> Result<Command, &'static str> {
    let mut command = name_command(name_for, text)?;
    let (name, own) = match &command {
        Command::ContextSave { name, .. } => (name, None),
        Command::ContextRename { id, name } => (name, Some(id)),
        _ => return Ok(command),
    };
    let lower = name.to_lowercase();
    let mut others = s.contexts.iter().filter(|c| Some(&c.id) != own);
    if others.any(|c| c.name.to_lowercase() == lower) {
        return Err(tr!("Another context here has this name."));
    }
    if let Command::ContextSave { with, .. } = &mut command {
        if s.contexts.len() >= MAX_CONTEXTS {
            return Err(tr!("There are 32 contexts already. Delete one first."));
        }
        *with = s.context_save_with.then(|| members(s, chosen).collect());
    }
    Ok(command)
}

/// What the Contexts page says while `command`, sent from the app, waits for
/// devices; `None` for a line that does not ask devices, or about a context
/// that is gone.
pub fn context_busy_label(command: &Command, snapshot: &Snapshot) -> Option<String> {
    let name = |id: &String| {
        let found = snapshot.contexts.iter().find(|c| c.id == *id);
        found.map(|c| &c.name)
    };
    Some(match command {
        Command::ContextSave { name, .. } => tr!("Saving {name}…", name),
        Command::ContextUpdate(id) => tr!("Saving {name} again…", name = name(id)?),
        Command::ContextSwitch(id) => tr!("Switching to {name}…", name = name(id)?),
        Command::ContextRename { id, name: new } => {
            tr!("Renaming {name} to {new}…", name = name(id)?, new)
        }
        Command::ContextDelete(id) => tr!("Deleting {name}…", name = name(id)?),
        _ => return None,
    })
}

/// The app's last context operation: what to say while it waits, and the
/// report there was when it was sent.
pub type ContextSent = (String, Option<ContextReport>);

/// What the Contexts page says while an operation waits for devices: the
/// label of the one the app sent, until its report arrives, else a general
/// line (the console or a peer started it).
pub fn context_busy(snapshot: &Snapshot, sent: Option<&ContextSent>) -> Option<String> {
    if !snapshot.context_busy {
        return None;
    }
    Some(match sent {
        Some((label, before)) if *before == snapshot.context_report => label.clone(),
        _ => tr!("Waiting for devices…").into(),
    })
}

/// One device of the last context operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportRow {
    /// "This PC", or the device's name.
    pub who: String,
    pub summary: String,
    /// The summary is not what was asked: refused, offline, failed.
    pub warn: bool,
    /// Each item that failed, with its error.
    pub failures: Vec<String>,
    /// How a device that did not do its part gets one.
    pub hint: Option<String>,
}

/// The last context operation started on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastResult {
    /// "Last switch: Work".
    pub title: String,
    /// What this device did, and on which others it was not or only partly done.
    pub headline: String,
    /// A device did not do all of it.
    pub warn: bool,
    /// A row per device, this device first.
    pub rows: Vec<ReportRow>,
}

pub fn context_report(snapshot: &Snapshot, os: &str) -> Option<LastResult> {
    let report = snapshot.context_report.as_ref()?;
    let kind = device_kind(os);
    let name = &report.name;
    let title = match report.op {
        ContextAction::Save => tr!("Last save: {name}", name),
        ContextAction::Update => tr!("Last update: {name}", name),
        ContextAction::Switch => tr!("Last switch: {name}", name),
        ContextAction::Rename => tr!("Last rename: {name}", name),
        ContextAction::Delete => tr!("Last delete: {name}", name),
    };
    let rows = report.devices.iter().enumerate().map(|(i, d)| {
        let who = match i {
            0 => tr!("This {kind}", kind),
            _ => d.name.clone(),
        };
        let mut failures = Vec::new();
        let (summary, warn) = match &d.outcome {
            DeviceOutcome::Done { items } => {
                let failed = items.iter().filter(|i| i.error.is_some());
                failures = failed
                    .map(|i| {
                        let why = i.error.as_deref().unwrap_or_default();
                        let what = capitalized(&i18n::service(&i.item));
                        i18n::labeled(&what, &i18n::service(why))
                    })
                    .collect();
                (done_summary(report.op, items), false)
            }
            other => (refusal(other, &d.name, &snapshot.device.name), true),
        };
        ReportRow {
            who,
            summary: capitalized(&summary),
            warn,
            failures,
            hint: match (&d.outcome, report.op) {
                (DeviceOutcome::Unknown, _) => Some(tr!(
                    "To include it, set it up, then open More here and use \u{201c}Update from current \
                     setup\u{201d}. That saves this {kind} again too.",
                    kind
                )),
                (DeviceOutcome::Done { .. }, _) => None,
                (_, ContextAction::Save | ContextAction::Update) => Some(
                    tr!("It stays in the context: a later update saves its part.").into(),
                ),
                _ => None,
            },
        }
    });
    let rows: Vec<ReportRow> = rows.collect();
    Some(LastResult {
        headline: report_headline(report, &title, os),
        title,
        warn: rows.iter().any(|r| r.warn || !r.failures.is_empty()),
        rows,
    })
}

fn report_headline(report: &ContextReport, title: &str, os: &str) -> String {
    let kind = device_kind(os);
    // How many items were done and how many failed; `None`: it did nothing.
    let done = |d: &DeviceReport| match &d.outcome {
        DeviceOutcome::Done { items } => Some(context::counts(items)),
        _ => None,
    };
    let here = report.devices.first().and_then(done);
    let mut parts = vec![match (report.op, here) {
        (ContextAction::Save | ContextAction::Update, _) => tr!("Saved on this {kind}", kind),
        (ContextAction::Rename, _) => tr!("Renamed on this {kind}", kind),
        (ContextAction::Delete, _) => title.to_string(),
        (ContextAction::Switch, Some((_, 0))) => tr!("Applied on this {kind}", kind),
        (ContextAction::Switch, Some((0, _)) | None) => tr!("Not applied on this {kind}", kind),
        (ContextAction::Switch, _) => tr!("Partly applied on this {kind}", kind),
    }];
    let names = |wanted: &dyn Fn(&DeviceReport) -> bool| {
        let others = report.devices.iter().skip(1).filter(|d| wanted(d));
        let names: Vec<String> = others.map(|d| d.name.clone()).collect();
        (!names.is_empty()).then(|| i18n::list(&names))
    };
    let partly = names(&|d| done(d).is_some_and(|(_, failed)| failed > 0));
    parts.extend(partly.map(|names| tr!("Not all of it on {names}", names)));
    parts.extend(names(&|d| done(d).is_none()).map(|names| tr!("Not on {names}", names)));
    parts.join(" · ")
}

/// A switch counts its changes; other operations say what they did.
fn done_summary(op: ContextAction, items: &[ItemReport]) -> String {
    let (changed, failed) = context::counts(items);
    if op == ContextAction::Switch {
        if changed + failed == 0 {
            return tr!("Nothing to change").into();
        }
        let mut counts = vec![trn!("1 change", "{n} changes", n = changed)];
        if failed > 0 {
            counts.push(trn!("1 failed", "{n} failed", n = failed));
        }
        return counts.join(tr!("list|, "));
    }
    let done: Vec<String> = (items.iter())
        .filter(|i| i.error.is_none())
        .map(|i| i18n::service(&i.item))
        .collect();
    match (done.is_empty(), failed) {
        (false, _) => done.join("; "),
        (true, 0) => tr!("Done").into(),
        (true, _) => tr!("Not done").into(),
    }
}

/// Why a device did not do its part. `me` is this device's name.
fn refusal(outcome: &DeviceOutcome, name: &str, me: &str) -> String {
    match outcome {
        DeviceOutcome::NotAllowed => {
            tr!(
                "Not allowed: on {name}, allow {me} to switch contexts",
                name,
                me
            )
        }
        DeviceOutcome::Unknown => tr!("Does not have this context").into(),
        DeviceOutcome::TooMany => tr!("Has too many contexts").into(),
        DeviceOutcome::NotConnected => tr!("Not connected").into(),
        DeviceOutcome::OlderVersion => tr!("Its version does not know contexts").into(),
        DeviceOutcome::TimedOut => tr!("No answer in time").into(),
        DeviceOutcome::Failed(why) => tr!("Failed: {why}", why = i18n::service(why)),
        DeviceOutcome::Done { .. } => tr!("Done").into(),
    }
}

/// The tray's Contexts submenu: a check per context, the active one ticked,
/// that switches to it, then "Save current setup…".
fn contexts_submenu(s: &Snapshot) -> MenuEntry {
    let mut entries: Vec<MenuEntry> = contexts_in_order(s)
        .into_iter()
        .map(|c| MenuEntry::Check {
            label: c.name.clone(),
            checked: c.active,
            action: (!s.context_busy)
                .then(|| TrayAction::Run(Command::ContextSwitch(c.id.clone()))),
        })
        .collect();
    if entries.is_empty() {
        entries.push(item(tr!("No contexts yet"), None));
    }
    entries.push(MenuEntry::Separator);
    entries.push(item(
        i18n::text(SAVE_CONTEXT),
        Some(TrayAction::SaveContext),
    ));
    MenuEntry::Submenu {
        label: tr!("Contexts").into(),
        entries,
    }
}

/// The button of the Contexts page and the tray's item that open the name
/// field.
pub const SAVE_CONTEXT: &str = msg!("Save current setup…");

/// What the tray knows about the service.
#[derive(Debug, Clone, Copy)]
pub enum ServiceView<'a> {
    Connected(&'a Snapshot),
    Connecting,
    Stopped,
    /// It speaks another control protocol version.
    OtherVersion,
}

/// The tray or menu bar menu.
pub fn tray_menu(service: ServiceView<'_>, os: &str) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    let s = match service {
        ServiceView::Connected(s) => s,
        other => {
            let state = match other {
                ServiceView::Connecting => tr!("connecting…"),
                ServiceView::OtherVersion => tr!("service is another version"),
                _ => tr!("service stopped"),
            };
            entries.push(item(format!("Workstation Fabric · {state}"), None));
            entries.push(MenuEntry::Separator);
            entries.push(item(
                tr!("Take input back: {keys}", keys = hotkey(os)),
                None,
            ));
            entries.push(item(tr!("Open Workstation Fabric"), Some(TrayAction::Open)));
            entries.push(item(tr!("Quit"), Some(TrayAction::Quit)));
            return entries;
        }
    };
    let header = format!("Workstation Fabric · {}", count_label(online_count(s)));
    entries.push(item(header, None));
    let peers = paired_in_order(s);
    let live: Vec<MenuEntry> = peers.iter().filter_map(|p| live_submenu(s, p)).collect();
    if !live.is_empty() {
        entries.push(MenuEntry::Separator);
        entries.extend(live);
    }
    if !peers.is_empty() {
        entries.push(MenuEntry::Separator);
    }
    for peer in peers {
        entries.push(device_submenu(s, peer, os));
    }
    let transfers = transfer_submenus(s);
    if !transfers.is_empty() {
        entries.push(MenuEntry::Separator);
        entries.extend(transfers);
    }
    entries.push(MenuEntry::Separator);
    entries.push(contexts_submenu(s));
    entries.push(MenuEntry::Separator);
    if !controllers(s).is_empty() {
        entries.push(item(
            tr!("Release control by {name}", name = controllers_words(s)),
            run(Command::Release),
        ));
    }
    if let Some(edges) = edges_switch(s, os) {
        let action = edges.blocked.is_none().then(|| edges.toggle());
        entries.push(item(edges.label, action.and_then(run)));
    }
    entries.push(item(
        tr!("Take input back: {keys}", keys = hotkey(os)),
        None,
    ));
    entries.push(MenuEntry::Separator);
    entries.push(item(tr!("Open Workstation Fabric"), Some(TrayAction::Open)));
    entries.push(item(tr!("Quit"), Some(TrayAction::Quit)));
    entries
}

/// That a device gets this one's camera or microphone now, and the commands that
/// end it. They withdraw the permission, so a menu that is out of date can only
/// take access away.
fn live_submenu(s: &Snapshot, peer: &PeerInfo) -> Option<MenuEntry> {
    let id = peer.peer.id;
    let name = peer_label(s, peer);
    let camera = gets_now(s, &id, Capability::Camera);
    let microphone = gets_now(s, &id, Capability::Microphone);
    let label = match (camera, microphone) {
        (true, true) => tr!("Camera and microphone live to {name}", name),
        (true, false) => tr!("Camera live to {name}", name),
        (false, true) => tr!("Microphone live to {name}", name),
        (false, false) => return None,
    };
    let revoke = |label, what| {
        let on = false;
        item(label, run(Command::Allow { peer: id, what, on }))
    };
    let mut entries = vec![item(
        tr!("Access stays off until you allow it again."),
        None,
    )];
    if camera {
        let label = tr!("Revoke camera access for {name}", name);
        entries.push(revoke(label, Capability::Camera));
    }
    if microphone {
        let label = tr!("Revoke microphone access for {name}", name);
        entries.push(revoke(label, Capability::Microphone));
    }
    Some(MenuEntry::Submenu { label, entries })
}

fn device_submenu(s: &Snapshot, peer: &PeerInfo, os: &str) -> MenuEntry {
    let p = &peer.peer;
    let id = p.id;
    let online = peer.session.is_some();
    let label = match &peer.session {
        Some(session) => format!("{} · {}", p.name, rtt_label(session.rtt_ms)),
        None => format!("{} · {}", p.name, tr!("offline")),
    };
    let mut entries = Vec::new();
    if s.ownership == (OwnershipInfo::Controlling { peer: id }) {
        entries.push(item(tr!("Stop controlling"), run(Command::Stop)));
    } else if !s.running.capture {
        // Without local capture a control episode would start but carry no input.
        entries.push(item(i18n::text(CONTROL_NEEDS_CAPTURE), None));
    } else {
        entries.push(item(
            tr!("Control"),
            online.then_some(Command::Control(id)).and_then(run),
        ));
    }
    for (label, command) in monitor_actions(s, peer) {
        entries.push(item(label, run(command)));
    }
    let wake = wake_block(peer).is_none().then_some(Command::Wake(id));
    entries.push(item(tr!("Wake"), wake.and_then(run)));
    let send = send_file_block(s, peer).is_none();
    entries.push(item(
        i18n::text(SEND_FILE),
        send.then_some(TrayAction::SendFile(id)),
    ));
    let check = |label: String, what: Capability, on: bool, locked: bool| MenuEntry::Check {
        label,
        checked: on,
        action: (!locked).then_some(TrayAction::Run(Command::Allow {
            peer: id,
            what,
            on: !on,
        })),
    };
    entries.push(check(
        tr!("Share the clipboard").into(),
        Capability::Clipboard,
        p.allow_clipboard,
        false,
    ));
    entries.push(check(
        i18n::text(STAY_AWAKE).into(),
        Capability::Awake,
        p.allow_awake,
        false,
    ));
    for source in [AudioSource::System, AudioSource::Microphone] {
        let (playing, locked, command) = sound_switch(s, peer, source);
        entries.push(MenuEntry::Check {
            label: match source {
                AudioSource::System => tr!("Play its sound here"),
                AudioSource::Microphone => tr!("Play its microphone here"),
            }
            .into(),
            checked: playing,
            action: (!locked).then_some(TrayAction::Run(command)),
        });
    }
    let camera = camera_row(s, peer, os);
    entries.push(MenuEntry::Check {
        label: tr!("Use its camera here").into(),
        checked: camera.on,
        action: (!camera.locked).then(|| TrayAction::Run(camera.toggle())),
    });
    for listen in [AudioSource::System, AudioSource::Microphone]
        .into_iter()
        .filter_map(|source| listen_of(s, &id, source))
    {
        entries.push(volume_submenu(listen));
    }
    entries.push(MenuEntry::Separator);
    let kind = device_kind(os);
    entries.push(check(
        tr!("May control this {kind}", kind),
        Capability::Control,
        p.allow_control,
        false,
    ));
    entries.push(check(
        tr!("May view its screens").into(),
        Capability::View,
        p.allow_view,
        false,
    ));
    entries.push(check(
        tr!("May add virtual displays").into(),
        Capability::Extend,
        p.allow_extend,
        !s.running.display_host,
    ));
    let captures = |source| s.audio_capture.contains(&source);
    entries.push(check(
        tr!("May hear this {kind}'s sound", kind),
        Capability::Audio,
        p.allow_audio,
        !captures(AudioSource::System),
    ));
    entries.push(check(
        tr!("May hear this {kind}'s microphone", kind),
        Capability::Microphone,
        p.allow_microphone,
        !captures(AudioSource::Microphone),
    ));
    entries.push(check(
        tr!("May use this {kind}'s camera", kind),
        Capability::Camera,
        p.allow_camera,
        !s.running.camera,
    ));
    MenuEntry::Submenu { label, entries }
}

/// The tray's submenu of a sound that plays here: "Muted" and four volumes.
fn volume_submenu(listen: &AudioInfo) -> MenuEntry {
    let (peer, source) = (listen.peer, listen.source);
    let mut entries = vec![MenuEntry::Check {
        label: tr!("Muted").into(),
        checked: listen.muted,
        action: run(Command::Mute {
            peer,
            source,
            muted: !listen.muted,
        }),
    }];
    entries.push(MenuEntry::Separator);
    for volume in [25, 50, 75, 100] {
        entries.push(MenuEntry::Check {
            label: tr!("Volume {n}", n = volume),
            checked: listen.volume == volume,
            action: run(Command::Volume {
                peer,
                source,
                volume,
            }),
        });
    }
    MenuEntry::Submenu {
        label: match (source, listen.muted) {
            (AudioSource::System, true) => tr!("Its sound: muted").into(),
            (AudioSource::System, false) => tr!("Its sound: volume {n}", n = listen.volume),
            (AudioSource::Microphone, true) => tr!("Its microphone: muted").into(),
            (AudioSource::Microphone, false) => {
                tr!("Its microphone: volume {n}", n = listen.volume)
            }
        },
        entries,
    }
}

/// Paired devices as listed: online first, then by name.
pub fn paired_in_order(snapshot: &Snapshot) -> Vec<&PeerInfo> {
    let mut peers: Vec<&PeerInfo> = snapshot.peers.iter().collect();
    peers.sort_by_key(|p| {
        (
            p.session.is_none(),
            p.peer.name.to_lowercase(),
            p.peer.id.to_string(),
        )
    });
    peers
}

/// Devices on the network that are neither paired nor this device, by name.
pub fn unpaired_discovered(snapshot: &Snapshot) -> Vec<&DiscoveredPeer> {
    let mut found: Vec<&DiscoveredPeer> = snapshot
        .discovered
        .iter()
        .filter(|d| !d.paired && d.id != snapshot.device.id)
        .filter(|d| !snapshot.peers.iter().any(|p| p.peer.id == d.id))
        .collect();
    found.sort_by_key(|d| (d.name.to_lowercase(), d.id.to_string()));
    found
}

/// The status line of a discovered device.
pub fn discovered_status(d: &DiscoveredPeer) -> String {
    match d.addrs.first() {
        Some(addr) => format!("{} · {addr}", tr!("Not paired")),
        None => tr!("Not paired").into(),
    }
}

/// The digits of a pairing code in groups of three, to read aloud.
pub fn code_groups(code: &str) -> Vec<Vec<char>> {
    let digits: Vec<char> = code.chars().filter(char::is_ascii_digit).collect();
    digits.chunks(3).map(<[char]>::to_vec).collect()
}

/// `m:ss`.
pub fn countdown(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The last `ping` result line for a device, if any.
pub fn last_ping<'a>(lines: &'a [EventLine], id: &DeviceId) -> Option<&'a str> {
    let prefix = format!("ping {}", id.short());
    lines
        .iter()
        .rev()
        .map(|l| l.text.as_str())
        .find(|t| t.starts_with(&prefix))
}

/// A `ping <id> min/avg/max a/b/c ms` line for people; any other line as is.
pub fn ping_summary(line: &str) -> String {
    let parsed = line
        .split_once(" min/avg/max ")
        .and_then(|(_, rest)| rest.strip_suffix(" ms"))
        .and_then(|values| {
            let values = values.split('/').map(|v| Some(decimal(v.parse().ok()?, 2)));
            values.collect::<Option<Vec<_>>>()
        });
    match parsed.as_deref() {
        Some([min, avg, max]) => {
            tr!(
                "Last ping: {min} / {avg} / {max} ms (min / avg / max)",
                min,
                avg,
                max
            )
        }
        _ => line.to_string(),
    }
}

/// A date for people from seconds since the Unix epoch, in UTC: `16 Dec 2026`.
pub fn date_label(unix_secs: u64) -> String {
    // Days to a civil date: Howard Hinnant's algorithm.
    let days = (unix_secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    date_text(day, month as usize, year)
}

/// `16 Dec 2026`; the months count from 1.
fn date_text(day: i64, month: usize, year: i64) -> String {
    const MONTHS: [&str; 12] = [
        msg!("month|Jan"),
        msg!("month|Feb"),
        msg!("month|Mar"),
        msg!("month|Apr"),
        msg!("month|May"),
        msg!("month|Jun"),
        msg!("month|Jul"),
        msg!("month|Aug"),
        msg!("month|Sep"),
        msg!("month|Oct"),
        msg!("month|Nov"),
        msg!("month|Dec"),
    ];
    let month = i18n::text(MONTHS[month - 1]);
    tr!("{day} {month} {year}", day, month, year)
}

/// The texts of the pairing dialog for a prompt.
pub struct PairingTexts {
    pub title: String,
    pub body: String,
    pub note: String,
    pub accept: &'static str,
    pub reject: &'static str,
}

pub fn pairing_texts(prompt: &PairingPrompt) -> PairingTexts {
    let name = &prompt.name;
    if prompt.initiated {
        PairingTexts {
            title: tr!("Pair with {name}?", name),
            body: tr!("Check that {name} shows the same code.", name),
            note: tr!(
                "After pairing, {name} may do nothing here until you allow it under Devices.",
                name
            ),
            accept: tr!("Codes match, pair"),
            reject: tr!("Cancel"),
        }
    } else {
        PairingTexts {
            title: tr!("{name} wants to pair", name),
            body: tr!("Pair only if {name} shows the same code.", name),
            note: tr!(
                "Pairing stores the other device's key on both machines. Unpair removes it on both."
            )
            .into(),
            accept: tr!("Pair"),
            reject: tr!("Don't pair"),
        }
    }
}

/// A switch of the Settings page that `service.json` keeps.
pub struct SettingRow {
    pub what: Setting,
    pub title: String,
    pub detail: String,
    /// What the switch shows: the saved value (inverted where the title is).
    pub on: bool,
    /// Saved and running differ: the change applies after a restart.
    pub restart: bool,
}

impl SettingRow {
    /// The line that flips the switch.
    pub fn toggle(&self) -> Command {
        let on = !self.on;
        Command::Setting {
            what: self.what,
            // "Never let peers control" is `inject off`.
            on: if self.what == Setting::Inject {
                !on
            } else {
                on
            },
        }
    }
}

pub fn settings_rows(snapshot: &Snapshot, os: &str) -> Vec<SettingRow> {
    let kind = device_kind(os);
    let (saved, running): (ServiceSettings, ServiceSettings) = (snapshot.saved, snapshot.settings);
    vec![
        SettingRow {
            what: Setting::Kvm,
            title: i18n::text(CAPTURE_SETTING).into(),
            detail: tr!("Hooks this {kind}'s input while the service runs", kind),
            on: saved.kvm,
            restart: saved.kvm != running.kvm,
        },
        SettingRow {
            what: Setting::Inject,
            title: tr!("Never let peers control this {kind}", kind),
            detail: tr!("Overrides every Control permission").into(),
            on: !saved.inject,
            restart: saved.inject != running.inject,
        },
        SettingRow {
            what: Setting::Discovery,
            title: tr!("Find devices on this network").into(),
            detail: tr!("mDNS on the local network").into(),
            on: saved.discovery,
            restart: saved.discovery != running.discovery,
        },
        SettingRow {
            what: Setting::Notices,
            title: tr!("Notify me about copied files").into(),
            detail: tr!("When images and files copied here can be pasted on the other device")
                .into(),
            on: saved.notices,
            restart: saved.notices != running.notices,
        },
        SettingRow {
            what: Setting::SharedControl,
            title: tr!("Let several devices control this {kind} at once", kind),
            detail: tr!("Each needs the Control permission; the last one to move wins").into(),
            on: saved.shared_control,
            restart: saved.shared_control != running.shared_control,
        },
    ]
}

/// The Settings row of the Windows lock screen service (D85).
pub const LOCK_SCREEN: &str = msg!("Type on this PC's lock screen");

/// The Windows lock screen service as the app finds it on disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LockScreenService {
    /// Its version, empty if unreadable; `None`: not installed.
    pub installed: Option<String>,
    /// A change waits for Windows' question for an administrator.
    pub busy: bool,
    /// Why the last change failed or was cancelled.
    pub error: Option<String>,
}

/// The lock screen service's row on Windows; `None` elsewhere.
pub fn lock_screen_row(service: &LockScreenService, os: &str) -> Option<InstallRow> {
    if os != "windows" {
        return None;
    }
    let offers = lock_screen::offers(service.installed.as_deref());
    let mut detail = match service.installed {
        None => {
            tr!(
                "Lets devices that may control this PC type your password when it is locked. \
                 Installs a Windows service; Windows asks for an administrator."
            )
        }
        Some(_) if offers.contains(&Change::Update) => {
            tr!("Installed, but this app needs another version of it.")
        }
        Some(_) => tr!("Installed. It never answers when Windows asks for an administrator."),
    }
    .to_string();
    if service.busy {
        detail.push(' ');
        detail.push_str(tr!("Waiting for the administrator prompt."));
    }
    if let Some(error) = &service.error {
        detail.push(' ');
        detail.push_str(&i18n::service(error));
    }
    Some(InstallRow {
        detail,
        actions: offers.into_iter().map(|c| (c, !service.busy)).collect(),
    })
}

/// The Settings switch that starts the app at sign-in.
pub const START_AT_SIGN_IN: &str = msg!("Start when I sign in");

/// What the app knows of its sign-in entry, which the OS keeps, not
/// `service.json`. It is off until the user turns it on (D40).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartAtSignIn {
    /// Whether the entry exists; `None` while it could not be read.
    pub on: Option<bool>,
    /// Why the last read or change failed.
    pub error: Option<String>,
}

/// The "Start when I sign in" switch as the Settings page shows it.
#[derive(Debug, PartialEq, Eq)]
pub struct StartRow {
    pub title: &'static str,
    pub detail: String,
    pub on: bool,
    /// Whether a click can change it: only when its state is known.
    pub usable: bool,
}

pub fn start_row(state: &StartAtSignIn) -> StartRow {
    let mut detail = tr!("Runs in the tray.").to_string();
    if let Some(error) = &state.error {
        detail.push(' ');
        detail.push_str(error);
    }
    StartRow {
        title: i18n::text(START_AT_SIGN_IN),
        detail,
        on: state.on == Some(true),
        usable: state.on.is_some(),
    }
}

/// What the Updates card knows: how this copy was installed, the last check and an install under
/// way. Nothing checks by itself; the user's click does.
#[derive(Debug, Clone, Default)]
pub struct Updates {
    /// This copy's install kind, or why it cannot update itself; `None` until read.
    pub kind: Option<Result<wsf_update::Kind, String>>,
    /// The last check.
    pub report: Option<wsf_update::Report>,
    pub checking: bool,
    pub installing: bool,
    /// Why the last check or install failed, as a sentence.
    pub error: Option<String>,
}

/// Shown above the Install button.
pub const INSTALL_WARNING: &str = msg!(
    "Installing stops the background service: connections, control and display streams end \
     until the new version starts."
);

/// The last line of a log that is not blank.
pub fn last_line(log: &str) -> Option<&str> {
    log.lines().map(str::trim).rfind(|line| !line.is_empty())
}

/// The heading of the card shown when the service stopped over its identity
/// key; `line` is the last line of service.log.
pub fn key_problem_title(line: &str) -> &'static str {
    if line.starts_with("the identity key of this device is missing") {
        tr!("This device's identity key is missing")
    } else {
        tr!("This device's identity key cannot be read")
    }
}

/// What the card asks before "Make a new identity…" runs.
pub const NEW_IDENTITY_QUESTION: &str = msg!(
    "Make a new identity? This device gets a new ID, and every paired device must be paired \
     again."
);

/// What the tray's Quit says while an update is being installed.
pub const QUIT_WHILE_INSTALLING: &str = msg!(
    "An update is being installed. Workstation Fabric quits and starts again when it is done."
);

/// The arguments the new app starts with after an update: this app's `args`, with `--home`
/// given as `home`, the absolute home this app uses, since the new app starts in another
/// folder. `--home` is added too when the home came from `WSF_HOME` (`from_env`): an app that
/// macOS's `open` starts does not inherit the caller's environment. A sign-in's `--tray` is
/// left out: the update was installed from the window, which comes back.
pub fn relaunch_args(
    args: &[std::ffi::OsString],
    home: &std::path::Path,
    from_env: bool,
) -> Vec<std::ffi::OsString> {
    let mut out = Vec::new();
    let mut named = from_env;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if arg == "--home" {
            rest.next();
            named = true;
        } else if arg != wsf_platform::autostart::TRAY {
            out.push(arg.clone());
        }
    }
    if named {
        out.extend(["--home".into(), home.as_os_str().to_owned()]);
    }
    out
}

/// The Updates card as the Settings page shows it.
#[derive(Debug, PartialEq, Eq)]
pub struct UpdateCard {
    /// `Workstation Fabric 0.1.0`.
    pub title: String,
    /// How this copy was installed, or why it cannot update itself.
    pub detail: String,
    /// Whether Check for updates can be clicked.
    pub check: bool,
    /// What the last check found, or what is happening.
    pub lines: Vec<String>,
    /// The newer release's notes, plain text, one entry per line.
    pub notes: Vec<String>,
    /// The Install button's label and whether it can be clicked; only for a release this copy
    /// can install itself.
    pub install: Option<(String, bool)>,
}

pub fn update_card(u: &Updates) -> UpdateCard {
    use wsf_update::{Asset, Kind, Latest};
    let busy = u.checking || u.installing;
    let detail = match &u.kind {
        Some(Ok(kind)) => match kind {
            Kind::Nsis => tr!("Installed as Windows setup"),
            Kind::Deb => tr!("Installed as Debian package"),
            Kind::Rpm => tr!("Installed as RPM package"),
            Kind::Pacman => tr!("Installed as Arch package"),
            Kind::AppImage => tr!("Installed as AppImage"),
            Kind::App => tr!("Installed as macOS app"),
            Kind::Archive => tr!("Installed as archive"),
        }
        .into(),
        Some(Err(why)) => capitalized(&i18n::service(why)),
        None => String::new(),
    };
    let mut lines = Vec::new();
    let mut notes = Vec::new();
    if u.checking {
        lines.push(tr!("Checking for updates.").to_string());
    }
    if let Some(r) = u.report.as_ref().filter(|_| !u.checking) {
        match &r.latest {
            Latest::NoInformation => lines.push(
                tr!("No update information yet: the latest release does not publish it.").into(),
            ),
            Latest::UpToDate { .. } => {
                lines.push(tr!("Up to date: this is the latest release.").into());
            }
            Latest::NothingNewer { version } => lines.push(tr!(
                "The latest release, {version}, is not newer: nothing to update.",
                version
            )),
            Latest::Newer(feed) => {
                let version = &feed.version;
                lines.push(match &feed.day {
                    Some(day) => tr!(
                        "Workstation Fabric {version} is available, published {day}.",
                        version,
                        day
                    ),
                    None => tr!("Workstation Fabric {version} is available.", version),
                });
                notes = feed.notes.lines().map(String::from).collect();
                match (&r.asset, &r.unavailable) {
                    (Some(Asset::Notice { manager, name, url, command }), _) => lines.push(tr!(
                        "{manager} manages this copy: download {name} from {url}, install it with \
                         `{command}`, then quit Workstation Fabric at the end of Settings and open it \
                         again.",
                        manager,
                        name,
                        url,
                        command
                    )),
                    (_, Some(why)) => lines.push(tr!(
                        "It cannot be installed here: {why}.",
                        why = i18n::service(why)
                    )),
                    _ => {}
                }
            }
            Latest::Failed { why } => {
                lines.push(tr!("The check failed: {why}.", why = i18n::service(why)));
            }
        }
    }
    let installable = u
        .report
        .as_ref()
        .and_then(wsf_update::Report::installable)
        .filter(|_| !u.checking)
        .map(|(feed, _)| feed.version.as_str());
    if u.installing
        && let Some(version) = installable
    {
        lines.push(tr!(
            "Installing Workstation Fabric {version}. The app quits and starts again when it is \
             done.",
            version
        ));
    }
    lines.extend(u.error.clone());
    let label = |version| tr!("Install Workstation Fabric {version}", version);
    let install = installable.map(|version| (label(version), !busy));
    UpdateCard {
        title: format!("Workstation Fabric {}", wsf_update::INSTALLED),
        detail,
        check: !busy,
        lines,
        notes,
        install,
    }
}

/// `2560×1440`.
pub fn size_label(width: u32, height: u32) -> String {
    format!("{width}×{height}")
}

/// A refresh rate in Hz as the console writes it: `60`, `59.94`.
pub fn hz_label(refresh_mhz: u32) -> String {
    format!("{}", f64::from(refresh_mhz) / 1000.0)
}

/// The same for the reader.
fn hz_text(refresh_mhz: u32) -> String {
    let digits = (hz_label(refresh_mhz).split_once('.')).map_or(0, |(_, digits)| digits.len());
    decimal(f64::from(refresh_mhz) / 1000.0, digits)
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A device's screens as it reported them.
fn screens_of<'a>(snapshot: &'a Snapshot, id: &DeviceId) -> &'a [ScreenInfo] {
    let found = snapshot.peer_screens.iter().find(|p| p.peer == *id);
    found.map_or(&[], |p| p.screens.as_slice())
}

/// A device's primary screen, or its first.
fn primary_screen<'a>(snapshot: &'a Snapshot, id: &DeviceId) -> Option<&'a ScreenInfo> {
    let screens = screens_of(snapshot, id);
    screens.iter().find(|s| s.primary).or(screens.first())
}

/// What a monitor here shows of a device: `virtual display 2560×1440 at 60
/// Hz`, `screen 2`. A HiDPI display by the size it looks like, then its
/// pixels.
fn shown_words(snapshot: &Snapshot, id: &DeviceId, target: &DisplayTarget) -> String {
    match target {
        DisplayTarget::Virtual(m) => {
            let scale = m.scale_milli.max(1);
            let looks = |pixels: u32| (u64::from(pixels) * 1000 / u64::from(scale)) as u32;
            let size = size_label(looks(m.width), looks(m.height));
            let rate = hz_text(m.refresh_mhz);
            match scale > 1000 {
                true => tr!(
                    "virtual display {size} at {rate} Hz, HiDPI ({pixels} pixels)",
                    size,
                    rate,
                    pixels = size_label(m.width, m.height)
                ),
                false => tr!("virtual display {size} at {rate} Hz", size, rate),
            }
        }
        DisplayTarget::Screen(screen) => {
            let mut screens = screens_of(snapshot, id).iter();
            match screens.position(|s| s.same_place(screen)) {
                Some(index) => tr!("screen {n}", n = index + 1),
                None => tr!(
                    "a screen of {size}",
                    size = size_label(screen.width, screen.height)
                ),
            }
        }
        DisplayTarget::Camera => tr!("camera").into(),
    }
}

/// A box on the Arrangement canvas, in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn of(s: &ScreenInfo) -> Rect {
        Rect {
            x: s.x as f32,
            y: s.y as f32,
            w: s.width as f32,
            h: s.height as f32,
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn union(self, other: Rect) -> Rect {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Rect {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }
}

/// A local monitor on the canvas.
pub struct CanvasMonitor {
    pub number: usize,
    pub rect: Rect,
    pub main: bool,
    /// `2560×1440 · 100 %`.
    pub size: String,
    /// What it shows of a device, if anything.
    pub shows: Option<String>,
    /// The same in short, for the drawing: `MacBook Pro · virtual`.
    pub shown: Option<String>,
}

/// A placed device on the canvas.
pub struct CanvasPeer {
    pub id: DeviceId,
    pub name: String,
    pub side: Side,
    pub online: bool,
    pub rect: Rect,
    /// The size of its primary screen, if it reported its screens.
    pub screen: Option<String>,
}

pub struct Canvas {
    pub monitors: Vec<CanvasMonitor>,
    pub peers: Vec<CanvasPeer>,
}

const CANVAS_MARGIN: f32 = 16.0;
/// The size a device that reported no screens is drawn at.
const UNKNOWN_SCREEN: (f32, f32) = (1920.0, 1080.0);

/// The Arrangement canvas of `width` by `height` pixels: the local monitors
/// to scale as the desktop places them, and each placed device beside that
/// edge of their bounding box, at the size of its primary screen.
pub fn canvas(snapshot: &Snapshot, width: f32, height: f32) -> Canvas {
    let Some(bounds) = snapshot
        .local_screens
        .iter()
        .map(Rect::of)
        .reduce(Rect::union)
    else {
        return Canvas {
            monitors: Vec::new(),
            peers: Vec::new(),
        };
    };
    let gap = 0.075 * bounds.w.max(bounds.h);
    let mut peers = Vec::new();
    for side in Side::ALL {
        let placed: Vec<&PeerInfo> = paired_in_order(snapshot)
            .into_iter()
            .filter(|p| p.placement == Some(side))
            .collect();
        let sizes: Vec<(f32, f32)> = placed
            .iter()
            .map(|p| {
                primary_screen(snapshot, &p.peer.id)
                    .map_or(UNKNOWN_SCREEN, |s| (s.width as f32, s.height as f32))
            })
            .collect();
        // Several devices on one side stand in a row along that edge.
        let horizontal = matches!(side, Side::Above | Side::Below);
        let along = |(w, h): (f32, f32)| if horizontal { w } else { h };
        let total = sizes.iter().copied().map(along).sum::<f32>()
            + gap * sizes.len().saturating_sub(1) as f32;
        let mut at = if horizontal {
            bounds.x + (bounds.w - total) / 2.0
        } else {
            bounds.y + (bounds.h - total) / 2.0
        };
        for (p, (w, h)) in placed.into_iter().zip(sizes) {
            let rect = match side {
                Side::Left => Rect {
                    x: bounds.x - gap - w,
                    y: at,
                    w,
                    h,
                },
                Side::Right => Rect {
                    x: bounds.right() + gap,
                    y: at,
                    w,
                    h,
                },
                Side::Above => Rect {
                    x: at,
                    y: bounds.y - gap - h,
                    w,
                    h,
                },
                Side::Below => Rect {
                    x: at,
                    y: bounds.bottom() + gap,
                    w,
                    h,
                },
            };
            at += along((w, h)) + gap;
            peers.push(CanvasPeer {
                id: p.peer.id,
                name: p.peer.name.clone(),
                side,
                online: p.session.is_some(),
                rect,
                screen: primary_screen(snapshot, &p.peer.id).map(|s| size_label(s.width, s.height)),
            });
        }
    }
    let all = peers.iter().map(|p| p.rect).fold(bounds, Rect::union);
    let scale = ((width - 2.0 * CANVAS_MARGIN) / all.w)
        .min((height - 2.0 * CANVAS_MARGIN) / all.h)
        .max(0.0);
    let (x0, y0) = (
        (width - all.w * scale) / 2.0 - all.x * scale,
        (height - all.h * scale) / 2.0 - all.y * scale,
    );
    let fit = |r: Rect| Rect {
        x: x0 + r.x * scale,
        y: y0 + r.y * scale,
        w: r.w * scale,
        h: r.h * scale,
    };
    for p in &mut peers {
        p.rect = fit(p.rect);
    }
    let on = |d: &DisplayInfo, m: &ScreenInfo| d.screen.is_some_and(|s| s.same_place(m));
    let monitors = snapshot
        .local_screens
        .iter()
        .enumerate()
        .map(|(i, m)| CanvasMonitor {
            number: i + 1,
            rect: fit(Rect::of(m)),
            main: m.primary,
            size: format!(
                "{} · {}",
                size_label(m.width, m.height),
                tr!("{n} %", n = m.scale_milli / 10)
            ),
            shows: snapshot
                .displays
                .iter()
                .find(|d| d.role == DisplayRole::Viewer && on(d, m))
                .map(|d| {
                    format!(
                        "{}{}{} · {}",
                        peer_name(snapshot, &d.peer),
                        tr!("list|, "),
                        shown_words(snapshot, &d.peer, &d.target),
                        tr!("move in to control")
                    )
                }),
            shown: (snapshot.displays.iter())
                .find(|d| d.role == DisplayRole::Viewer && on(d, m))
                .map(|d| {
                    let what = match d.target {
                        DisplayTarget::Virtual(_) => tr!("virtual"),
                        DisplayTarget::Screen(_) => tr!("its screen"),
                        DisplayTarget::Camera => tr!("its camera"),
                    };
                    format!("{} · {what}", peer_name(snapshot, &d.peer))
                }),
        })
        .collect();
    Canvas { monitors, peers }
}

pub fn side_title(side: Side) -> &'static str {
    match side {
        Side::Left => tr!("Left"),
        Side::Right => tr!("Right"),
        Side::Above => tr!("Above"),
        Side::Below => tr!("Below"),
    }
}

/// One choice of "Sits beside this PC".
pub struct PlacementOption {
    pub label: &'static str,
    pub side: Option<Side>,
    pub on: bool,
    pub command: Command,
}

/// Left, Right, Above, Below and Nowhere for a paired device.
pub fn placement_options(peer: &PeerInfo) -> Vec<PlacementOption> {
    let id = peer.peer.id;
    let sides = Side::ALL.into_iter().map(Some).chain([None]);
    sides
        .map(|side| PlacementOption {
            label: side.map_or(tr!("Nowhere"), side_title),
            side,
            on: peer.placement == side,
            command: Command::Place { peer: id, side },
        })
        .collect()
}

/// The button on the Arrangement page and the tray's item that pause the outer
/// edges, or resume them.
pub struct EdgesSwitch {
    pub paused: bool,
    pub label: &'static str,
    /// Why it cannot be used now. Resuming always can.
    pub blocked: Option<String>,
}

impl EdgesSwitch {
    pub fn toggle(&self) -> Command {
        Command::PauseEdges(!self.paused)
    }
}

/// `None`: no edge leads anywhere, so there is nothing to pause, or the service
/// is an older one.
pub fn edges_switch(s: &Snapshot, os: &str) -> Option<EdgesSwitch> {
    let kind = device_kind(os);
    if s.edges_paused? {
        return Some(EdgesSwitch {
            paused: true,
            label: tr!("Resume edges"),
            blocked: None,
        });
    }
    let placed = s.peers.iter().any(|p| p.placement.is_some());
    (placed && s.running.capture).then(|| EdgesSwitch {
        paused: false,
        label: tr!("Pause outer edges"),
        blocked: match &s.ownership {
            OwnershipInfo::Local => None,
            OwnershipInfo::Controlling { peer } => Some(tr!(
                "Not while this {kind} controls {name}",
                kind,
                name = peer_name(s, peer)
            )),
            OwnershipInfo::ControlledBy { .. } => Some(tr!(
                "Not while this {kind} is controlled by {name}",
                kind,
                name = controllers_words(s)
            )),
        },
    })
}

pub fn edges_paused(s: &Snapshot) -> bool {
    s.edges_paused == Some(true)
}

/// Whom the pointer does not reach while the edges are paused, and what is left
/// then.
#[derive(Debug, PartialEq)]
pub struct EdgesWarning {
    pub text: String,
    pub detail: &'static str,
}

/// About the connected devices that only an edge leads to. Where control starts
/// nowhere else it comes before the edges are paused, too.
pub fn edges_warning(s: &Snapshot) -> Option<EdgesWarning> {
    let paused = edges_paused(s);
    if !s.running.capture || s.edges_paused.is_none() || !(paused || s.starts_at_edges) {
        return None;
    }
    let cut = paired_in_order(s).into_iter().filter(|p| {
        let there = p.placement.is_some() && p.session.is_some();
        there && monitors_showing(s, &p.peer.id).is_empty()
    });
    let names: Vec<String> = cut.map(|p| peer_label(s, p)).collect();
    if names.is_empty() {
        return None;
    }
    let names = i18n::list(&names);
    let only = tr!("On this desktop, control starts only at an edge or in a picture.");
    Some(match (paused, s.starts_at_edges) {
        (true, false) => EdgesWarning {
            text: tr!(
                "While the edges are paused, the pointer does not reach {names}.",
                names
            ),
            detail: tr!("“Control” under Devices still works."),
        },
        (true, true) => EdgesWarning {
            text: tr!(
                "While the edges are paused, nothing here can control {names}.",
                names
            ),
            detail: only,
        },
        (false, _) => EdgesWarning {
            text: tr!(
                "If you pause the edges, nothing here can control {names}.",
                names
            ),
            detail: only,
        },
    })
}

fn right(s: &ScreenInfo) -> i64 {
    i64::from(s.x) + i64::from(s.width)
}

fn bottom(s: &ScreenInfo) -> i64 {
    i64::from(s.y) + i64::from(s.height)
}

/// The monitors on the edge that a placement stands at: how many, and their
/// numbers as a list.
fn edge_monitors(screens: &[ScreenInfo], side: Side) -> (usize, String) {
    let min_x = screens.iter().map(|s| i64::from(s.x)).min().unwrap_or(0);
    let min_y = screens.iter().map(|s| i64::from(s.y)).min().unwrap_or(0);
    let max_x = screens.iter().map(right).max().unwrap_or(0);
    let max_y = screens.iter().map(bottom).max().unwrap_or(0);
    let on_edge = |s: &ScreenInfo| match side {
        Side::Left => i64::from(s.x) == min_x,
        Side::Right => right(s) == max_x,
        Side::Above => i64::from(s.y) == min_y,
        Side::Below => bottom(s) == max_y,
    };
    let numbers: Vec<String> = (1..=screens.len())
        .filter(|n| on_edge(&screens[n - 1]))
        .map(|n| n.to_string())
        .collect();
    (numbers.len(), i18n::list(&numbers))
}

/// That the outer edges are paused, and which monitors still lead to a device.
fn paused_caption(snapshot: &Snapshot) -> String {
    let mut said = vec![tr!("Outer edges paused.").to_string()];
    let online = paired_in_order(snapshot).into_iter();
    for p in online.filter(|p| p.session.is_some()) {
        let numbers = monitors_showing(snapshot, &p.peer.id);
        let numbers: Vec<String> = numbers.iter().map(ToString::to_string).collect();
        if !numbers.is_empty() {
            said.push(trn!(
                "Monitor {monitors} still leads to {name}.",
                "Monitors {monitors} still lead to {name}.",
                n = numbers.len(),
                monitors = i18n::list(&numbers),
                name = p.peer.name
            ));
        }
    }
    said.join(" ")
}

/// Where the pointer crosses to the placed devices, under the drawing of the
/// monitors.
pub fn crossing_caption(snapshot: &Snapshot, os: &str) -> String {
    if edges_paused(snapshot) {
        return paused_caption(snapshot);
    }
    let screens = &snapshot.local_screens;
    let kind = device_kind(os);
    if screens.is_empty() {
        return tr!("This {kind} reported no monitors.", kind);
    }
    let placed = paired_in_order(snapshot).into_iter();
    let ways: Vec<String> = placed
        .filter_map(|p| {
            let side = p.placement?;
            let (n, monitors) = edge_monitors(screens, side);
            let name = &p.peer.name;
            Some(match side {
                Side::Left => trn!(
                    "Move past the left edge of monitor {monitors} to reach {name}.",
                    "Move past the left edge of monitors {monitors} to reach {name}.",
                    n,
                    monitors,
                    name
                ),
                Side::Right => trn!(
                    "Move past the right edge of monitor {monitors} to reach {name}.",
                    "Move past the right edge of monitors {monitors} to reach {name}.",
                    n,
                    monitors,
                    name
                ),
                Side::Above => trn!(
                    "Move past the top edge of monitor {monitors} to reach {name}.",
                    "Move past the top edge of monitors {monitors} to reach {name}.",
                    n,
                    monitors,
                    name
                ),
                Side::Below => trn!(
                    "Move past the bottom edge of monitor {monitors} to reach {name}.",
                    "Move past the bottom edge of monitors {monitors} to reach {name}.",
                    n,
                    monitors,
                    name
                ),
            })
        })
        .collect();
    let shows = |d: &DisplayInfo| {
        let here = |m| monitor_number(snapshot, m).is_some();
        d.role == DisplayRole::Viewer && d.screen.as_ref().is_some_and(here)
    };
    match (ways.is_empty(), snapshot.displays.iter().any(shows)) {
        (true, false) => tr!(
            "No device sits beside this {kind}: the pointer stays here.",
            kind
        ),
        (true, true) => tr!(
            "No device sits beside this {kind}: the pointer reaches one only in its picture.",
            kind
        ),
        (false, _) => ways.join(" "),
    }
}

/// What a placement did, for the message that offers Undo.
pub fn placed_text(name: &str, side: Option<Side>) -> String {
    match side {
        Some(Side::Left) => tr!("{name} now sits on the left", name),
        Some(Side::Right) => tr!("{name} now sits on the right", name),
        Some(Side::Above) => tr!("{name} now sits above", name),
        Some(Side::Below) => tr!("{name} now sits below", name),
        None => tr!("{name} sits nowhere now", name),
    }
}

/// How the pointer reaches a device from here, in sentences: past an edge
/// for its placement, into its picture for each monitor that shows it. While the
/// edges are paused, that its place is only saved.
pub fn pointer_sentence(snapshot: &Snapshot, peer: &PeerInfo, os: &str) -> String {
    let name = &peer.peer.name;
    let screens = &snapshot.local_screens;
    let mut parts = Vec::new();
    let paused = peer.placement.filter(|_| edges_paused(snapshot));
    if let Some(side) = paused {
        let saved = match side {
            Side::Left => tr!(
                "Left is saved. The pointer crosses there again once you resume the edges or the background service restarts."
            ),
            Side::Right => tr!(
                "Right is saved. The pointer crosses there again once you resume the edges or the background service restarts."
            ),
            Side::Above => tr!(
                "Above is saved. The pointer crosses there again once you resume the edges or the background service restarts."
            ),
            Side::Below => tr!(
                "Below is saved. The pointer crosses there again once you resume the edges or the background service restarts."
            ),
        };
        parts.push(saved.to_string());
        if monitors_showing(snapshot, &peer.peer.id).is_empty() {
            return parts.join(" ");
        }
    } else if let (Some(side), false) = (peer.placement, screens.is_empty()) {
        let (n, monitors) = edge_monitors(screens, side);
        parts.push(match side {
            Side::Left => trn!(
                "From monitor {monitors}, past the left edge, into {name}'s own screen.",
                "From monitors {monitors}, past the left edge, into {name}'s own screen.",
                n,
                monitors,
                name
            ),
            Side::Right => trn!(
                "From monitor {monitors}, past the right edge, into {name}'s own screen.",
                "From monitors {monitors}, past the right edge, into {name}'s own screen.",
                n,
                monitors,
                name
            ),
            Side::Above => trn!(
                "From monitor {monitors}, past the top edge, into {name}'s own screen.",
                "From monitors {monitors}, past the top edge, into {name}'s own screen.",
                n,
                monitors,
                name
            ),
            Side::Below => trn!(
                "From monitor {monitors}, past the bottom edge, into {name}'s own screen.",
                "From monitors {monitors}, past the bottom edge, into {name}'s own screen.",
                n,
                monitors,
                name
            ),
        });
    }
    for m in monitors_showing(snapshot, &peer.peer.id) {
        let me = &screens[m - 1];
        let overlap_y = |n: &ScreenInfo| i64::from(n.y) < bottom(me) && i64::from(me.y) < bottom(n);
        let overlap_x = |n: &ScreenInfo| i64::from(n.x) < right(me) && i64::from(me.x) < right(n);
        let neighbour = (1..=screens.len()).filter(|n| *n != m).find_map(|n| {
            let other = &screens[n - 1];
            if right(other) == i64::from(me.x) && overlap_y(other) {
                Some(tr!(
                    "From monitor {n} to the right, into {name}'s picture on monitor {m}.",
                    n,
                    name,
                    m
                ))
            } else if right(me) == i64::from(other.x) && overlap_y(other) {
                Some(tr!(
                    "From monitor {n} to the left, into {name}'s picture on monitor {m}.",
                    n,
                    name,
                    m
                ))
            } else if bottom(other) == i64::from(me.y) && overlap_x(other) {
                Some(tr!(
                    "From monitor {n} downwards, into {name}'s picture on monitor {m}.",
                    n,
                    name,
                    m
                ))
            } else if bottom(me) == i64::from(other.y) && overlap_x(other) {
                Some(tr!(
                    "From monitor {n} upwards, into {name}'s picture on monitor {m}.",
                    n,
                    name,
                    m
                ))
            } else {
                None
            }
        });
        parts.push(
            neighbour.unwrap_or_else(|| {
                tr!("Anywhere on monitor {n}, in {name}'s picture.", n = m, name)
            }),
        );
    }
    if parts.is_empty() {
        let kind = device_kind(os);
        return tr!(
            "{name} sits nowhere and no monitor here shows it: the pointer stays on this {kind}.",
            name,
            kind
        );
    }
    parts.push(tr!("Out again the same way.").into());
    parts.join(" ")
}

/// A display of the Displays page.
pub struct DisplayRow {
    pub title: String,
    pub target: String,
    pub state: String,
    pub config: Option<String>,
    /// The counters as the console prints them.
    pub stats: Vec<String>,
    /// Viewers: the line that stops showing it.
    pub stop: Option<Command>,
    /// Sources: the line that takes the permission behind it back.
    pub revoke: Option<Command>,
    pub running: bool,
}

/// The snapshot lists cameras among the displays; the Displays page does not.
fn is_display(d: &&DisplayInfo) -> bool {
    d.target != DisplayTarget::Camera
}

/// The displays this device shows, by monitor.
pub fn shown_here(snapshot: &Snapshot) -> Vec<DisplayRow> {
    let mut rows: Vec<(usize, DisplayRow)> = snapshot
        .displays
        .iter()
        .filter(is_display)
        .filter(|d| d.role == DisplayRole::Viewer)
        .map(|d| {
            let name = peer_name(snapshot, &d.peer);
            let monitor = d.screen.as_ref().and_then(|s| monitor_number(snapshot, s));
            let title = match monitor {
                Some(n) => tr!("{name} on monitor {n}", name, n),
                None => tr!("{name}, waiting for a monitor", name),
            };
            let target = capitalized(&shown_words(snapshot, &d.peer, &d.target));
            let mut row = display_row(d, title, target);
            row.stop = monitor.map(Command::Unview);
            (monitor.unwrap_or(usize::MAX), row)
        })
        .collect();
    rows.sort_by_key(|(monitor, _)| *monitor);
    rows.into_iter().map(|(_, row)| row).collect()
}

fn display_row(d: &DisplayInfo, title: String, target: String) -> DisplayRow {
    DisplayRow {
        title,
        target,
        state: capitalized(&i18n::service(&d.state)),
        config: d.config.clone(),
        stats: d.stats.clone(),
        stop: None,
        revoke: None,
        running: d.state == "running",
    }
}

/// The displays of this device that peers view.
pub fn viewed_by_peers(snapshot: &Snapshot, os: &str) -> Vec<DisplayRow> {
    let kind = device_kind(os);
    snapshot
        .displays
        .iter()
        .filter(is_display)
        .filter(|d| d.role == DisplayRole::Source)
        .map(|d| {
            let name = peer_name(snapshot, &d.peer);
            let (title, target) = match &d.target {
                DisplayTarget::Virtual(m) => (
                    tr!("{name} sees a virtual display of this {kind}", name, kind),
                    tr!(
                        "{size} at {rate} Hz",
                        size = size_label(m.width, m.height),
                        rate = hz_text(m.refresh_mhz)
                    ),
                ),
                DisplayTarget::Screen(s) => (
                    match monitor_number(snapshot, s) {
                        Some(n) => tr!("{name} sees monitor {n}", name, n),
                        None => tr!("{name} sees a screen of this {kind}", name, kind),
                    },
                    size_label(s.width, s.height),
                ),
                DisplayTarget::Camera => (
                    tr!("{name} sees the camera of this {kind}", name, kind),
                    String::new(),
                ),
            };
            let permission = match &d.target {
                DisplayTarget::Virtual(_) => Capability::Extend,
                DisplayTarget::Screen(_) => Capability::View,
                DisplayTarget::Camera => Capability::Camera,
            };
            let mut row = display_row(d, title, target);
            row.revoke = Some(Command::Allow {
                peer: d.peer,
                what: permission,
                on: false,
            });
            row
        })
        .collect()
}

/// What "This PC's screens, viewed by peers" says when no peer views one.
pub fn viewed_by_peers_none(snapshot: &Snapshot, os: &str) -> String {
    let kind = device_kind(os);
    let peers = &snapshot.peers;
    if peers
        .iter()
        .any(|p| p.peer.allow_view || p.peer.allow_extend)
    {
        return tr!("None.").into();
    }
    match peers.as_slice() {
        [] => tr!("None. Nothing is paired.").into(),
        [one] => tr!(
            "None. {name} may not view this {kind}'s screens (Devices).",
            name = one.peer.name,
            kind
        ),
        _ => tr!(
            "None. No paired device may view this {kind}'s screens (Devices).",
            kind
        ),
    }
}

/// Whether any display runs, so its counters change.
pub fn displays_running(snapshot: &Snapshot) -> bool {
    let mut displays = snapshot.displays.iter().filter(is_display);
    displays.any(|d| d.state == "running")
}

/// What "Show a display…" shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowWhat {
    /// A new virtual display; `size: None` is the monitor's own.
    Virtual {
        size: Option<(u32, u32)>,
        hz: u32,
        hidpi: bool,
    },
    /// The device's screen, counted from 1.
    Screen(usize),
}

impl ShowWhat {
    pub const DEFAULT: ShowWhat = ShowWhat::Virtual {
        size: None,
        hz: 60,
        hidpi: false,
    };
}

/// The rates a new virtual display can have.
pub const RATES: [u32; 3] = [60, 120, 165];
const COMMON_SIZES: [(u32, u32); 3] = [(1920, 1080), (2560, 1440), (3840, 2160)];

/// The devices a display can come from: online paired devices.
pub fn chooser_devices(snapshot: &Snapshot) -> Vec<&PeerInfo> {
    let peers = paired_in_order(snapshot).into_iter();
    peers.filter(|p| p.session.is_some()).collect()
}

/// The size in pixels of local monitor `monitor`, counted from 1: what a
/// virtual display needs to be shown one to one there. Its size in pointer
/// units from a service that does not say.
fn native_size(snapshot: &Snapshot, monitor: usize) -> Option<(u32, u32)> {
    let index = monitor.checked_sub(1)?;
    let screen = snapshot.local_screens.get(index)?;
    let native = snapshot
        .native_modes
        .get(index)
        .map(|m| (m.width, m.height));
    Some(native.unwrap_or((screen.width, screen.height)))
}

/// Sizes for a new virtual display on `monitor`: its own first, then a few
/// common ones.
pub fn size_choices(snapshot: &Snapshot, monitor: usize) -> Vec<(u32, u32)> {
    let own = native_size(snapshot, monitor);
    let common = COMMON_SIZES.into_iter().filter(|c| Some(*c) != own);
    own.into_iter().chain(common).collect()
}

/// "Its screen k" for each screen the device reported.
pub fn peer_screen_labels(snapshot: &Snapshot, id: &DeviceId) -> Vec<String> {
    let screens = screens_of(snapshot, id).iter().enumerate();
    screens
        .map(|(i, s)| {
            tr!(
                "Its screen {n}, {size}",
                n = i + 1,
                size = size_label(s.width, s.height)
            )
        })
        .collect()
}

/// The `view` line for the chooser's choice; `None` if it names a monitor
/// or screen that does not exist.
pub fn show_command(
    snapshot: &Snapshot,
    peer: DeviceId,
    monitor: usize,
    what: ShowWhat,
) -> Option<Command> {
    let own = native_size(snapshot, monitor)?;
    Some(match what {
        // The size is the one it looks like: HiDPI doubles the pixels in each
        // direction. The console's `x2` alone only doubles the scale.
        ShowWhat::Virtual { size, hz, hidpi } => {
            let (width, height) = size.unwrap_or(own);
            let factor = if hidpi { 2 } else { 1 };
            Command::ViewMode {
                peer,
                monitor,
                mode: DisplayMode {
                    width: width * factor,
                    height: height * factor,
                    refresh_mhz: hz * 1000,
                    scale_milli: factor * 1000,
                },
            }
        }
        ShowWhat::Screen(k) => {
            (1..=screens_of(snapshot, &peer).len())
                .contains(&k)
                .then_some(())?;
            Command::ViewScreen {
                peer,
                monitor,
                screen: k,
            }
        }
    })
}

/// What "Sharp text (HiDPI)" costs.
pub const HIDPI_NOTE: &str = msg!(
    "Twice the pixels in each direction at the same apparent size: needs more network and \
     encoder time; the source may refuse a size its encoder cannot make."
);

/// The muted text under the chooser: the permission it needs, and what
/// HiDPI does.
pub fn show_note(snapshot: &Snapshot, peer: &DeviceId, command: &Command, os: &str) -> String {
    let name = peer_name(snapshot, peer);
    let kind = device_kind(os);
    match command {
        Command::ViewMode { mode, .. } => {
            let mut note = tr!(
                "{name} must allow this {kind} to add virtual displays.",
                name,
                kind
            );
            if mode.scale_milli >= 2000 {
                note.push(' ');
                note.push_str(i18n::text(HIDPI_NOTE));
            }
            note
        }
        _ => tr!(
            "{name} must allow this {kind} to view its screens.",
            name,
            kind
        ),
    }
}

fn preset_title(name: &'static str) -> &'static str {
    match name {
        "swap-ctrl-command" => tr!("Swap Ctrl and Command"),
        "ctrl-is-command" => tr!("Ctrl is Command"),
        "mac-positions" => tr!("Mac positions"),
        "mac-functions" => tr!("Mac functions"),
        "media-keys" => tr!("Media keys"),
        other => other,
    }
}

/// The key map for keys sent to a device, if it has one.
pub fn keymap_of<'a>(snapshot: &'a Snapshot, id: &DeviceId) -> Option<&'a KeyMapInfo> {
    snapshot.keymaps.iter().find(|k| k.peer == *id)
}

/// A preset of the Key maps page.
pub struct PresetRow {
    pub title: &'static str,
    pub detail: &'static str,
    pub on: bool,
    /// The line that ticks or unticks it: the ticked presets in their
    /// order, or `clear` when none is left.
    pub toggle: Command,
}

pub fn preset_rows(snapshot: &Snapshot, peer: DeviceId) -> Vec<PresetRow> {
    let ticked: Vec<&str> = keymap_of(snapshot, &peer)
        .map(|k| k.presets.iter().map(String::as_str).collect())
        .unwrap_or_default();
    PRESETS
        .iter()
        .map(|&(name, detail)| {
            let on = ticked.contains(&name);
            let next: Vec<&'static str> = PRESETS
                .iter()
                .map(|p| p.0)
                .filter(|n| if *n == name { !on } else { ticked.contains(n) })
                .collect();
            let toggle = if next.is_empty() {
                Command::KeymapClear(peer)
            } else {
                Command::KeymapUse {
                    peer,
                    presets: next,
                }
            };
            PresetRow {
                title: preset_title(name),
                detail: i18n::text(detail),
                on,
                toggle,
            }
        })
        .collect()
}

/// Whether F1 to F12 send the Mac's functions.
pub fn fkeys_mac(snapshot: &Snapshot, peer: &DeviceId) -> bool {
    keymap_of(snapshot, peer).is_some_and(|k| k.fkeys == "mac")
}

/// What F1 to F12 send with Mac functions, in order.
pub fn mac_fkey_legend() -> [&'static str; 12] {
    [
        tr!("key|Brightness Down"),
        tr!("key|Brightness Up"),
        "Mission Control",
        "Spotlight",
        tr!("key|Dictation"),
        tr!("key|Do Not Disturb"),
        tr!("key|Previous Track"),
        tr!("key|Play/Pause"),
        tr!("key|Next Track"),
        tr!("key|Mute"),
        tr!("key|Volume Down"),
        tr!("key|Volume Up"),
    ]
}

/// A single key of a map: key pressed, key sent and the line that removes it.
pub struct KeyRow {
    pub from: String,
    pub to: String,
    pub remove: Command,
}

pub fn key_rows(snapshot: &Snapshot, peer: DeviceId) -> Vec<KeyRow> {
    let entries = keymap_of(snapshot, &peer).map_or(&[][..], |k| k.entries.as_slice());
    entries
        .iter()
        .map(|(from, to)| KeyRow {
            from: from.clone(),
            to: to.clone(),
            remove: Command::KeymapUnset {
                peer,
                key: from.clone(),
            },
        })
        .collect()
}

/// "This PC, version 0.1.0, listening on port 47800."
pub fn diagnostics_header(snapshot: &Snapshot, os: &str) -> String {
    tr!(
        "This {kind}, version {version}, listening on port {port}.",
        kind = device_kind(os),
        version = snapshot.device.app_version,
        port = snapshot.device.listen.port()
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Missing,
    Off,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Status::Ok => tr!("Ready"),
            Status::Missing => tr!("Not ready"),
            Status::Off => tr!("Off"),
        }
    }
}

/// An ability of this device, or an OS permission, with why it is so.
pub struct AbilityRow {
    pub title: String,
    pub status: Status,
    pub reason: String,
    /// The reason says no more than the status: "Running".
    pub repeats: bool,
}

pub fn ability_rows(snapshot: &Snapshot, os: &str) -> Vec<AbilityRow> {
    let kind = device_kind(os);
    let (r, set) = (snapshot.running, snapshot.settings);
    let row = |title: &str, status, reason: &str| AbilityRow {
        title: title.into(),
        status,
        reason: reason.into(),
        repeats: false,
    };
    let runs_or = |runs: bool, title: &str, status, reason: &str| match runs {
        true => AbilityRow {
            repeats: true,
            ..row(title, Status::Ok, tr!("Running"))
        },
        false => row(title, status, reason),
    };
    let not_running = tr!("On in Settings, but not running");
    let not_available = tr!("Not available on this device");
    let mut rows = vec![
        match set.kvm {
            true => runs_or(
                r.capture,
                tr!("Capture keyboard and mouse"),
                Status::Missing,
                not_running,
            ),
            false => runs_or(
                r.capture,
                tr!("Capture keyboard and mouse"),
                Status::Off,
                tr!(
                    "Off: turn on \u{201c}Control other devices from this keyboard and \
                     mouse\u{201d} in Settings"
                ),
            ),
        },
        {
            let title = tr!("Let peers control this {kind}", kind);
            match (r.inject, set.inject) {
                (true, _) => row(
                    &title,
                    Status::Ok,
                    tr!("Running, for peers allowed to control"),
                ),
                (false, true) => row(&title, Status::Missing, not_running),
                (false, false) => row(
                    &title,
                    Status::Off,
                    &tr!(
                        "Off: \u{201c}Never let peers control this {kind}\u{201d} is on",
                        kind
                    ),
                ),
            }
        },
        runs_or(
            r.display_viewer,
            tr!("Show displays of peers"),
            Status::Missing,
            not_available,
        ),
        runs_or(
            r.display_host,
            &tr!("Stream this {kind}'s screens", kind),
            Status::Missing,
            not_available,
        ),
        runs_or(
            r.clipboard,
            tr!("Share the clipboard"),
            Status::Missing,
            tr!("No clipboard access on this device"),
        ),
        runs_or(
            r.audio,
            tr!("Play and send sound"),
            Status::Missing,
            not_available,
        ),
        match (r.discovery, set.discovery) {
            (true, _) => row(
                tr!("Find devices"),
                Status::Ok,
                tr!("mDNS on the local network"),
            ),
            (false, true) => row(tr!("Find devices"), Status::Missing, not_running),
            (false, false) => row(tr!("Find devices"), Status::Off, tr!("Off in Settings")),
        },
    ];
    // Empty from a service that predates it.
    let key = snapshot.key_storage.as_str();
    if !key.is_empty() {
        let file = key.starts_with("a file");
        let status = if file && !key.contains("moving to") {
            Status::Missing
        } else {
            Status::Ok
        };
        let reason = i18n::service(key);
        let reason = if file { capitalized(&reason) } else { reason };
        rows.push(row(tr!("Identity key"), status, &reason));
    }
    for p in &snapshot.permissions {
        let (status, word) = if p.granted {
            (Status::Ok, tr!("Granted"))
        } else {
            (Status::Missing, tr!("Not granted"))
        };
        let needed = tr!("needed for {why}", why = i18n::service(&p.needed_for));
        rows.push(row(
            &i18n::service(&p.name),
            status,
            &format!("{word} · {needed}"),
        ));
    }
    rows
}

/// The filter of the event list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineFilter {
    All,
    Control,
    Displays,
    /// Network and pairing.
    Network,
}

impl LineFilter {
    pub const ALL: [LineFilter; 4] = [
        LineFilter::All,
        LineFilter::Control,
        LineFilter::Displays,
        LineFilter::Network,
    ];

    pub fn title(self) -> &'static str {
        match self {
            LineFilter::All => tr!("events|All"),
            LineFilter::Control => tr!("events|Control"),
            LineFilter::Displays => tr!("events|Displays"),
            LineFilter::Network => tr!("events|Network"),
        }
    }

    /// Clipboard and other lines only under All.
    pub fn keeps(self, kind: LineKind) -> bool {
        match self {
            LineFilter::All => true,
            LineFilter::Control => kind == LineKind::Control,
            LineFilter::Displays => kind == LineKind::Displays,
            LineFilter::Network => matches!(kind, LineKind::Network | LineKind::Pairing),
        }
    }
}

/// The event lines a filter keeps, oldest first.
pub fn filtered_lines(lines: &[EventLine], filter: LineFilter) -> Vec<&EventLine> {
    lines.iter().filter(|l| filter.keeps(l.kind)).collect()
}

/// `HH:MM:SS` of an event line in a time zone (the system's in the app).
pub fn clock(time_ms: u64, tz: &TimeZone) -> String {
    let time = i64::try_from(time_ms).ok();
    match time.and_then(|ms| Timestamp::from_millisecond(ms).ok()) {
        Some(t) => t.to_zoned(tz.clone()).strftime("%H:%M:%S").to_string(),
        None => "--:--:--".into(),
    }
}

/// The button of the device card and the tray item that send files.
pub const SEND_FILE: &str = msg!("Send a file…");

/// The free space a received file must leave, in whole GB as the settings
/// name sizes: "2 GB".
pub fn keep_free_text() -> String {
    tr!("{n} GB", n = KEEP_FREE / 1_000_000_000)
}

/// `1.2 of 3.4 GB`: the unit once when both have it.
pub fn progress_text(done: u64, size: u64) -> String {
    let (number, unit) = size_parts(done);
    let done = match unit == size_parts(size).1 {
        true => number,
        false => size_text(done),
    };
    tr!("{done} of {size}", done, size = size_text(size))
}

/// The last component of a folder: `Downloads`.
fn folder_name(folder: &Path) -> String {
    let name = folder.file_name().map(|n| n.to_string_lossy().into_owned());
    name.unwrap_or_else(|| folder.display().to_string())
}

/// "Send files here" of the Devices page.
fn files_permission(snapshot: &Snapshot, peer: &PeerInfo) -> PermissionRow {
    let p = &peer.peer;
    let detail = match &snapshot.files_folder {
        _ if !snapshot.files => tr!("The background service cannot receive files").to_string(),
        Some(folder) => tr!(
            "Saved in {folder} without asking, never opened. Up to {n} GB each",
            folder = folder_name(folder),
            n = snapshot.files_limit_gb
        ),
        None => tr!("No receiving folder: choose one in Settings").to_string(),
    };
    PermissionRow {
        what: Capability::Files,
        title: tr!("Send files here").into(),
        detail,
        on: p.allow_files,
        locked: !snapshot.files,
    }
}

/// The permission `awake`.
const STAY_AWAKE: &str = msg!("Stay awake together");

/// Why "Wake" is off for `peer`, or `None` when it is on: also for one that is not connected,
/// if its computer can be started over the network.
pub fn wake_block(peer: &PeerInfo) -> Option<&'static str> {
    match &peer.session {
        None if peer.peer.wol_mac.is_some() => None,
        None => Some(tr!("The device is offline")),
        Some(s) if !wsf_core::protocol::awake_supported(s.protocol_minor) => {
            Some(tr!("Its version cannot be woken"))
        }
        Some(_) => None,
    }
}

/// Why "Send a file…" is off for `peer`, or `None` when it is on.
pub fn send_file_block(snapshot: &Snapshot, peer: &PeerInfo) -> Option<String> {
    let session = peer.session.as_ref();
    Some(match session {
        _ if !snapshot.files => tr!("The background service cannot send files").into(),
        None => tr!("The device is offline").into(),
        Some(s) if !wsf_core::protocol::files_supported(s.protocol_minor) => {
            tr!("Its version cannot receive files").into()
        }
        Some(_) => return None,
    })
}

/// The line that sends a chosen file, or why its path cannot go in a
/// console line.
pub fn send_file_command(peer: DeviceId, path: &Path) -> Result<Command, &'static str> {
    Ok(Command::SendFile {
        peer,
        path: console_path(path)?,
    })
}

/// The line that makes a chosen folder the receiving folder.
pub fn folder_command(folder: &Path) -> Result<Command, &'static str> {
    Ok(Command::FilesFolder(console_path(folder)?))
}

/// The moment a page is drawn at, and the time zone its times are in (the
/// system's in the app).
pub struct Now {
    pub ms: u64,
    pub tz: TimeZone,
}

impl Now {
    pub fn read() -> Now {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        Now {
            ms: since.map_or(0, |d| d.as_millis() as u64),
            tz: TimeZone::system(),
        }
    }

    /// `14:32` for a time of the same day, else `21 Dec 2026`. Empty for 0:
    /// an older service gives no time.
    fn label(&self, at_ms: u64) -> String {
        let local = |ms: u64| {
            let ms = i64::try_from(ms).ok()?;
            let time = Timestamp::from_millisecond(ms).ok()?;
            Some(time.to_zoned(self.tz.clone()))
        };
        let (Some(at), Some(now)) = (local(at_ms).filter(|_| at_ms > 0), local(self.ms)) else {
            return String::new();
        };
        match at.date() == now.date() {
            true => at.strftime("%H:%M").to_string(),
            false => date_text(at.day().into(), at.month() as usize, at.year().into()),
        }
    }
}

/// A transfer, or a copy on its way, on the Clipboard page.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    /// Different for every row.
    pub key: String,
    /// "Receiving holiday.mov from MacBook", "budget.xlsx was not sent to
    /// MacBook".
    pub title: String,
    pub detail: String,
    /// When it ended: `14:32` today, else the date. Empty while it runs.
    pub when: String,
    /// The detail says what went wrong.
    pub warn: bool,
    /// While it runs: how far, 0 to 1.
    pub progress: Option<f32>,
    /// Running and waiting ones.
    pub cancel: Option<Command>,
    /// A received file: shown in the file manager, never opened.
    pub reveal: Option<std::path::PathBuf>,
    pub incoming: bool,
}

/// The transfers with all devices: running, then waiting, then finished ones,
/// newest first, as the service lists them. The first two can be cancelled.
pub fn file_rows(snapshot: &Snapshot, now: &Now, os: &str) -> Vec<FileRow> {
    let list = snapshot.transfers.iter();
    list.map(|t| file_row(snapshot, t, now, os)).collect()
}

/// Whether a file or a copy is on its way, so that its speed changes with time.
pub fn files_running(snapshot: &Snapshot) -> bool {
    let mut list = snapshot.transfers.iter();
    let mut ways = snapshot.clips.iter().flat_map(|c| &c.peers);
    list.any(|t| t.state == TransferState::Running) || ways.any(|way| way.state.is_running())
}

/// Copied images from this size on are listed under "In progress".
const LARGE_IMAGE: u64 = 1_000_000;

/// The copies with files or a large image that are on their way now, one row
/// for each device. "Cancel" stops a copy for all of them.
pub fn clips_in_progress(snapshot: &Snapshot, now: &Now) -> Vec<FileRow> {
    let long = |c: &&ClipInfo| match c.kind {
        ClipKind::Files => true,
        ClipKind::Image => c.size >= LARGE_IMAGE,
        ClipKind::Text | ClipKind::FormattedText => false,
    };
    let ways =
        (snapshot.clips.iter().filter(long)).flat_map(|c| c.peers.iter().map(move |p| (c, p)));
    let row = |(c, way): (&ClipInfo, &ClipPeer)| {
        let name = peer_name(snapshot, &way.peer);
        let incoming = way.state == ClipState::Receiving;
        FileRow {
            key: format!("clip-{}-{}", c.id, way.peer),
            title: match (c.kind, incoming) {
                (ClipKind::Files, _) => on_its_way(&files_title(c), &name, incoming),
                (_, true) => tr!("Receiving a copied image from {name}", name),
                (_, false) => tr!("Sending a copied image to {name}", name),
            },
            detail: running_text(way.done, c.size, c.at_ms, now),
            when: String::new(),
            warn: false,
            progress: Some((way.done as f64 / c.size.max(1) as f64) as f32),
            cancel: Some(Command::CancelClip(c.id)),
            reveal: None,
            incoming,
        }
    };
    ways.filter(|(_, way)| way.state.is_running())
        .map(row)
        .collect()
}

/// "Receiving holiday.mov from MacBook".
fn on_its_way(file: &str, name: &str, incoming: bool) -> String {
    match incoming {
        true => tr!("Receiving {file} from {name}", file, name),
        false => tr!("Sending {file} to {name}", file, name),
    }
}

/// `a.pdf, b.txt and 3 more`.
fn files_title(clip: &ClipInfo) -> String {
    let names: Vec<String> = (clip.names.iter())
        .map(|name| short_name(name, SHORT_NAME))
        .collect();
    let more = (clip.count as usize).saturating_sub(names.len());
    match (names.is_empty(), more) {
        (true, _) => trn!("1 file", "{n} files", n = clip.count),
        (false, 1..) => trn!(
            "{names} and 1 more",
            "{names} and {n} more",
            n = more,
            names = names.join(tr!("list|, "))
        ),
        (false, 0) => i18n::list(&names),
    }
}

/// An entry of "Copied" on the Clipboard page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipRow {
    pub id: u32,
    pub kind: ClipKind,
    /// The start of the text, the names of the files, or what image it is.
    pub title: String,
    /// Where it came from and went.
    pub detail: String,
    /// Why it did not get somewhere, a line each.
    pub problems: Vec<String>,
    pub when: String,
    /// "Copy here", or "Copy" where the service sends it on as well.
    pub copy: Option<Command>,
    /// It can also go to the devices that share the clipboard now.
    pub share: bool,
    pub thumbnail: bool,
}

/// The clipboard history, newest first.
pub fn clip_rows(snapshot: &Snapshot, now: &Now, os: &str) -> Vec<ClipRow> {
    let clips = snapshot.clips.iter();
    clips.map(|c| clip_row(snapshot, c, now, os)).collect()
}

fn clip_row(s: &Snapshot, c: &ClipInfo, now: &Now, os: &str) -> ClipRow {
    let mut parts = Vec::new();
    let mut problems: Vec<String> = (c.problem.iter())
        .map(|why| tr!("Not shared: {why}", why = problem_text(c.kind, *why, os)))
        .collect();
    if c.kind == ClipKind::FormattedText {
        parts.push(tr!("Formatted text").to_string());
    }
    if c.kind == ClipKind::Files {
        parts.push(size_text(c.size));
    }
    if c.from.is_none() {
        parts.push(tr!("Copied here").into());
    }
    let mut sent = Vec::new();
    for way in &c.peers {
        let name = peer_name(s, &way.peer);
        let n = percent(way.done, c.size);
        match (c.from, way.state) {
            (Some(_), ClipState::Pasted) => parts.push(tr!("From {name}", name)),
            (Some(_), ClipState::Kept) => parts.push(tr!(
                "From {name}, not on the clipboard: a newer copy was there",
                name
            )),
            (Some(_), ClipState::Failed(why)) => {
                parts.push(tr!("From {name}", name));
                let why = problem_text(c.kind, why, os);
                problems.push(tr!("Did not arrive: {why}", why));
            }
            (Some(_), ClipState::Cancelled { .. }) => {
                parts.push(tr!("From {name}, cancelled", name));
            }
            (Some(_), _) => parts.push(tr!("Arriving from {name}: {n}%", name, n)),
            (None, ClipState::Pasted) => sent.push(name),
            (None, ClipState::Sent) => parts.push(tr!("Sent to {name} as plain text", name)),
            (None, ClipState::Kept) => parts.push(tr!(
                "Sent to {name}, not on its clipboard: a newer copy was there",
                name
            )),
            (None, ClipState::Replaced) => {
                parts.push(tr!("Not sent to {name}: a newer copy came", name));
            }
            (None, ClipState::Cancelled { .. }) => {
                parts.push(tr!("Not sent to {name}: cancelled", name));
            }
            (None, ClipState::Failed(ClipProblem::FilesNotAllowed)) => problems.push(tr!(
                "Not sent to {name}: on {name}, turn on \u{201c}Send files here\u{201d} for {me}",
                name,
                me = s.device.name
            )),
            (None, ClipState::Failed(why)) => {
                let why = problem_text(c.kind, why, os);
                problems.push(tr!("Not sent to {name}: {why}", name, why));
            }
            (None, _) => parts.push(tr!("Sending to {name}: {n}%", name, n)),
        }
    }
    if !sent.is_empty() {
        let names = sent.join(tr!("list|, "));
        parts.push(tr!("Sent to {names}", names));
    }
    if c.from.is_none() && c.peers.is_empty() && c.problem.is_none() {
        parts.push(tr!("Sent to no device").into());
    }
    ClipRow {
        id: c.id,
        kind: c.kind,
        title: match c.kind {
            ClipKind::Files => files_title(c),
            ClipKind::Image if c.width > 0 => tr!(
                "Image, {width} \u{d7} {height}, {size}",
                width = c.width,
                height = c.height,
                size = size_text(c.size)
            ),
            ClipKind::Image => tr!("Image").into(),
            _ if c.preview.is_empty() => tr!("Text").into(),
            _ => c.preview.clone(),
        },
        detail: parts.join(" · "),
        problems,
        when: now.label(c.at_ms),
        copy: c.can_copy.then_some(match s.clips_copy_here {
            true => Command::CopyClipHere(c.id),
            false => Command::CopyClip(c.id),
        }),
        share: ClipPanel::of(s, c.id).is_some(),
        thumbnail: c.thumbnail,
    }
}

/// The devices the clipboard is shared with now.
fn sharing_now(s: &Snapshot) -> Vec<DeviceId> {
    let shared = paired_in_order(s).into_iter();
    let shared = shared.filter(|p| p.clipboard_shared);
    shared.map(|p| p.peer.id).collect()
}

/// "Copy and share" of an entry, open under it: who would get the copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipPanel {
    pub id: u32,
    pub to: Vec<DeviceId>,
    /// Other devices share now than when it was last looked at.
    pub changed: bool,
}

impl ClipPanel {
    /// `None` for an entry that can go to nobody: its content is gone, it holds
    /// files that another device sent, or no device shares the clipboard.
    pub fn of(s: &Snapshot, id: u32) -> Option<ClipPanel> {
        let clip = s.clips.iter().find(|c| c.id == id)?;
        let received = clip.kind == ClipKind::Files && clip.from.is_some();
        let to = sharing_now(s);
        (s.clips_copy_here && clip.can_copy && !received && !to.is_empty()).then_some(ClipPanel {
            id,
            to,
            changed: false,
        })
    }

    /// The panel with the devices of a newer snapshot.
    pub fn follow(&self, s: &Snapshot) -> Option<ClipPanel> {
        let now = ClipPanel::of(s, self.id)?;
        let same = now.to.len() == self.to.len() && now.to.iter().all(|id| self.to.contains(id));
        match same {
            true => Some(self.clone()),
            false => Some(ClipPanel {
                changed: true,
                ..now
            }),
        }
    }

    pub fn share(&self) -> Command {
        Command::CopyClipTo {
            id: self.id,
            devices: self.to.clone(),
        }
    }

    pub fn title(&self) -> String {
        trn!(
            "Copy here and share with 1 device",
            "Copy here and share with {n} devices",
            n = self.to.len()
        )
    }

    pub fn names(&self, s: &Snapshot) -> String {
        let names: Vec<String> = self.to.iter().map(|id| label_of(s, id)).collect();
        names.join(tr!("list|, "))
    }
}

/// A device's name, told from another one with the same.
fn label_of(s: &Snapshot, id: &DeviceId) -> String {
    let peer = s.peers.iter().find(|p| p.peer.id == *id);
    peer.map_or_else(|| id.short(), |p| peer_label(s, p))
}

/// Whether `line` is one of the two that say who gets a copy of the history.
/// What it became stands under the entry, not in a message.
pub fn is_clip_line(line: &str) -> bool {
    line.starts_with("clipboard copy ") && line.split(' ').count() > 3
}

/// What the service did with a copy of the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopiedClip {
    pub id: u32,
    /// The devices it was asked to go to, and those it went to.
    pub asked: Vec<DeviceId>,
    pub went: Vec<DeviceId>,
}

impl CopiedClip {
    /// From the service's answer to the line for `asked`.
    pub fn from_answer(id: u32, asked: Vec<DeviceId>, answer: &str) -> CopiedClip {
        let went = asked.iter().copied().filter(|d| is_going(answer, d));
        CopiedClip {
            id,
            went: went.collect(),
            asked,
        }
    }

    pub fn text(&self, s: &Snapshot, os: &str) -> String {
        let kind = device_kind(os);
        let names: Vec<String> = self.went.iter().map(|id| label_of(s, id)).collect();
        match (self.asked.is_empty(), names.is_empty()) {
            (true, _) => tr!(
                "Copied on this {kind} only. Other clipboards are unchanged.",
                kind
            ),
            (false, false) => tr!(
                "Copied here and on its way to {names}.",
                names = i18n::list(&names)
            ),
            (false, true) => tr!(
                "Copied on this {kind} only: none of them shares the clipboard any more.",
                kind
            ),
        }
    }
}

/// That "Copy here" changes nothing for what is copied in other apps.
pub fn apps_text(s: &Snapshot) -> Option<String> {
    let shared = sharing_now(s);
    let names: Vec<String> = shared.iter().map(|id| label_of(s, id)).collect();
    match names.len() {
        _ if !s.clips_copy_here => None,
        0 => None,
        1..=3 => Some(tr!(
            "What you copy in your apps still goes to {names}.",
            names = i18n::list(&names)
        )),
        n => Some(trn!(
            "What you copy in your apps still goes to 1 device.",
            "What you copy in your apps still goes to {n} devices.",
            n
        )),
    }
}

fn problem_text(kind: ClipKind, why: ClipProblem, os: &str) -> String {
    match why {
        ClipProblem::TooLarge => match kind {
            ClipKind::Text | ClipKind::FormattedText => tr!("longer than 1 MB of text").into(),
            ClipKind::Image => tr!("larger than 64 MB or 64 megapixels").into(),
            ClipKind::Files => tr!(
                "more than {size} together. \u{201c}Send a file…\u{201d} sends larger ones",
                size = size_text(MAX_CLIP_BYTES)
            ),
        },
        ClipProblem::TooMany => trn!(
            "more than 1 file",
            "more than {n} files",
            n = MAX_CLIP_FILES
        ),
        ClipProblem::Folder => tr!("folders are not shared").into(),
        ClipProblem::Unreadable if os == "macos" => tr!(
            "a file could not be read. macOS may keep the background service out of Desktop, \
             Documents and Downloads"
        )
        .into(),
        ClipProblem::Unreadable => tr!("a file could not be read").into(),
        ClipProblem::NotAllowed => tr!("the clipboard is not shared with it any more").into(),
        ClipProblem::FilesNotAllowed => tr!("files are not allowed").into(),
        ClipProblem::OlderVersion => tr!("its version shares only text").into(),
        ClipProblem::DiskFull => {
            tr!("less than {size} would stay free", size = keep_free_text())
        }
        ClipProblem::Stalled => tr!("nothing moved for 30 seconds").into(),
        ClipProblem::Invalid | ClipProblem::WrongSize => tr!("the content was damaged").into(),
        ClipProblem::WriteFailed => tr!("it could not be put on the clipboard").into(),
        ClipProblem::Disconnected => tr!("the connection ended").into(),
        ClipProblem::Shutdown => tr!("the background service stopped").into(),
        ClipProblem::Failed => tr!("it failed").into(),
    }
}

/// Which devices share the clipboard now, and how to change that if none does.
pub fn sharing_text(snapshot: &Snapshot, os: &str) -> String {
    let shared = snapshot.peers.iter().filter(|p| p.clipboard_shared);
    let names: Vec<&str> = shared.map(|p| p.peer.name.as_str()).collect();
    if !names.is_empty() {
        let names = names.join(tr!("list|, "));
        return tr!("Shared now with {names}.", names);
    }
    if !snapshot.running.clipboard {
        return tr!(
            "This {kind} cannot share its clipboard.",
            kind = device_kind(os)
        );
    }
    tr!(
        "No device shares the clipboard now. On the Devices page, turn on \u{201c}Share the \
         clipboard\u{201d} on both devices."
    )
    .into()
}

fn percent(done: u64, size: u64) -> u64 {
    let percent = u128::from(done.min(size)) * 100 / u128::from(size.max(1));
    percent as u64
}

/// How long a transfer runs before its speed says anything.
const SPEED_AFTER_MS: u64 = 2_000;

/// `1.2 of 10 GB · 45 MB/s · 3 min left`; the page writes the percent apart. The
/// speed is the average since `since_ms`, shown once that is more than a moment
/// ago.
fn running_text(done: u64, size: u64, since_ms: u64, now: &Now) -> String {
    let text = progress_text(done, size);
    let ran = now.ms.saturating_sub(since_ms);
    if since_ms == 0 || ran < SPEED_AFTER_MS || done == 0 {
        return text;
    }
    let speed = u128::from(done) * 1000 / u128::from(ran);
    if speed == 0 {
        return text;
    }
    let left = u128::from(size.saturating_sub(done)) / speed;
    let speed = size_text(u64::try_from(speed).unwrap_or(u64::MAX));
    format!(
        "{text} · {} · {}",
        tr!("{size}/s", size = speed),
        tr!("{time} left", time = duration_text(left))
    )
}

/// `40 s`, `3 min`, `1 h 20 min`.
fn duration_text(secs: u128) -> String {
    let minutes = secs.div_ceil(60);
    match secs {
        0..60 => tr!("{n} s", n = secs),
        60..3600 => tr!("{n} min", n = minutes),
        _ => tr!("{hours} h {n} min", hours = minutes / 60, n = minutes % 60),
    }
}

fn file_row(s: &Snapshot, t: &TransferInfo, now: &Now, os: &str) -> FileRow {
    let name = &peer_name(s, &t.peer);
    let (file, outgoing) = (&t.name, t.direction == Direction::Outgoing);
    let saved = t.file.as_deref();
    let saved_name = saved.map(folder_name).unwrap_or_else(|| file.clone());
    let folder = saved.and_then(Path::parent).map(folder_name);
    let mut row = FileRow {
        key: format!("file-{}", t.id),
        title: String::new(),
        detail: String::new(),
        when: match t.state.is_finished() {
            true => now.label(t.at_ms),
            false => String::new(),
        },
        warn: false,
        progress: None,
        cancel: None,
        reveal: None,
        incoming: !outgoing,
    };
    let gone = || match outgoing {
        true => tr!("{file} was not sent to {name}", file, name),
        false => tr!("{file} was not received from {name}", file, name),
    };
    match t.state {
        TransferState::Running => {
            row.title = on_its_way(file, name, !outgoing);
            row.detail = running_text(t.done, t.size, t.at_ms, now);
            if !outgoing {
                row.detail.push_str(" · ");
                row.detail.push_str(&match folder {
                    Some(folder) => tr!(
                        "saved as {file} in {folder} when complete",
                        file = saved_name,
                        folder
                    ),
                    None => tr!(
                        "saved as {file} in the receiving folder when complete",
                        file = saved_name
                    ),
                });
            }
            row.progress = Some(match t.size {
                0 => 0.0,
                size => (t.done.min(size) as f64 / size as f64) as f32,
            });
            row.cancel = Some(Command::CancelTransfer(t.id));
        }
        TransferState::Waiting => {
            row.title = on_its_way(file, name, false);
            row.detail = tr!("Waiting: one file at a time to each device").into();
            row.cancel = Some(Command::CancelTransfer(t.id));
        }
        TransferState::Saved => {
            row.title = tr!("Received {file} from {name}", file, name);
            let leaf = wsf_core::files::leaf_name(file);
            row.detail = match folder {
                _ if saved_name != *file && saved_name != leaf => tr!(
                    "Saved as {file}: a file named {taken} was already there",
                    file = saved_name,
                    taken = leaf
                ),
                Some(folder) if saved_name == *file => tr!("Saved in {folder}", folder),
                Some(folder) => tr!("Saved in {folder} as {file}", folder, file = saved_name),
                None if saved_name == *file => tr!("Saved in the receiving folder").into(),
                None => tr!("Saved in the receiving folder as {file}", file = saved_name),
            };
            row.reveal = saved.map(Path::to_path_buf);
        }
        TransferState::Sent => {
            row.title = tr!("Sent {file} to {name}", file, name);
            row.detail = tr!("Saved on {name}, in its receiving folder", name);
        }
        TransferState::Cancelled { by_peer } => {
            row.title = tr!("{file} was cancelled", file);
            row.detail = match (by_peer, outgoing) {
                (true, true) => tr!("Cancelled on {name}", name),
                (true, false) => {
                    tr!("Cancelled on {name}; the partial file was deleted", name)
                }
                (false, true) => tr!("Cancelled here").into(),
                (false, false) => tr!("Cancelled here; the partial file was deleted").into(),
            };
        }
        TransferState::Refused(why) => {
            row.title = gone();
            row.detail = refusal_text(s, why, outgoing, name, os, t.detail.as_deref());
            row.warn = true;
        }
        TransferState::Failed(why) => {
            row.title = gone();
            let why = failure_text(why, outgoing, name, t.detail.as_deref());
            row.detail = match outgoing {
                true => why,
                false => tr!("{why}; the partial file was deleted", why),
            };
            row.warn = true;
        }
    }
    row
}

/// Why the receiver refused a file, as the sender (`outgoing`) or the
/// receiver says it. Only the receiver has `detail`, its own error text.
fn refusal_text(
    s: &Snapshot,
    why: Problem,
    outgoing: bool,
    name: &str,
    os: &str,
    detail: Option<&str>,
) -> String {
    let kind = device_kind(os);
    let size = keep_free_text();
    if outgoing {
        return match why {
            Problem::NotAllowed => tr!(
                "Not allowed: on {name}, allow {me} to send files",
                name,
                me = s.device.name
            ),
            Problem::TooLarge => tr!("Larger than {name} takes", name),
            Problem::DiskFull => tr!("{name} would have less than {size} free", name, size),
            Problem::Busy => tr!("{name} is receiving other files; send it again later", name),
            Problem::NoFolder => tr!("{name} has no receiving folder", name),
            Problem::NameTaken => tr!("Every name like it is taken on {name}", name),
            Problem::Invalid => tr!("Its name is too long").into(),
            Problem::OlderVersion => tr!("{name}'s version cannot receive files", name),
            _ => tr!("{name} could not take it", name),
        };
    }
    let text = match why {
        Problem::NotAllowed => {
            tr!("Not allowed: \u{201c}Send files here\u{201d} is off").to_string()
        }
        Problem::TooLarge => tr!(
            "Larger than the {n} GB this {kind} takes (Settings)",
            n = s.files_limit_gb,
            kind
        ),
        Problem::DiskFull => tr!("It would leave less than {size} free here", size),
        Problem::Busy => tr!("Another file was arriving").into(),
        Problem::NoFolder => tr!("No receiving folder (Settings)").into(),
        Problem::NameTaken => tr!("Every name like it is taken in the receiving folder").into(),
        Problem::Invalid => tr!("Its name was too long").into(),
        _ => tr!("It could not be saved").into(),
    };
    with_detail(text, detail)
}

/// What went wrong and, after a colon, what the service adds to it.
fn with_detail(text: String, detail: Option<&str>) -> String {
    match detail {
        Some(detail) => i18n::labeled(&text, &i18n::service(detail)),
        None => text,
    }
}

/// Why a running transfer failed, on either end.
fn failure_text(why: Problem, outgoing: bool, name: &str, detail: Option<&str>) -> String {
    let text = match why {
        Problem::NotAllowed if outgoing => tr!("{name} withdrew the permission", name),
        Problem::NotAllowed => tr!("\u{201c}Send files here\u{201d} was turned off").into(),
        Problem::Stalled => tr!("Nothing moved for 30 seconds").into(),
        Problem::WrongSize if outgoing => {
            tr!("{name} got more or fewer bytes than announced", name)
        }
        Problem::WrongSize => tr!("{name} sent more or fewer bytes than it announced", name),
        Problem::WriteFailed if outgoing => tr!("{name} could not save it", name),
        Problem::WriteFailed => tr!("It could not be written").into(),
        Problem::ReadFailed if outgoing => tr!("The file changed or could not be read").into(),
        Problem::ReadFailed => tr!("{name} stopped sending it", name),
        Problem::OlderVersion => tr!("{name}'s version cannot receive files", name),
        Problem::NotConnected => tr!("{name} was not connected", name),
        Problem::Disconnected => tr!("The connection ended").into(),
        Problem::Unpaired => tr!("Unpaired").into(),
        Problem::Shutdown => tr!("The background service stopped").into(),
        _ => tr!("It failed").into(),
    };
    with_detail(text, detail)
}

/// Which devices "Send a file…" of the Clipboard page can send to: the label
/// of each one's button. `Err`: why there is none.
pub fn send_targets(snapshot: &Snapshot) -> Result<Vec<(DeviceId, String)>, String> {
    let paired = paired_in_order(snapshot);
    let can: Vec<&&PeerInfo> = (paired.iter())
        .filter(|p| send_file_block(snapshot, p).is_none())
        .collect();
    match (can.as_slice(), paired.as_slice()) {
        ([], []) => Err(tr!("To send files, pair a device on the Devices page.").into()),
        ([], [only]) => {
            let why = send_file_block(snapshot, only).unwrap_or_default();
            Err(format!(
                "{} {}",
                tr!("Cannot send to {name} now.", name = only.peer.name),
                tr!("{why}.", why)
            ))
        }
        ([], _) => Err(tr!("No paired device can receive a file now.").into()),
        ([only], _) => Ok(vec![(only.peer.id, i18n::text(SEND_FILE).into())]),
        (many, _) => {
            let label = |p: &&&PeerInfo| {
                let name = short_name(&p.peer.name, SHORT_NAME);
                (p.peer.id, tr!("Send a file to {name}…", name))
            };
            Ok(many.iter().map(label).collect())
        }
    }
}

/// How long a message stays that says that something went well.
pub const NOTICE_TIME: Duration = Duration::from_secs(8);
/// Files a message names with why they were not sent; the page has them all.
const NOTICE_FILES: usize = 5;

/// The files of one choice sent to a device, followed from their `file send`
/// lines to their end (D74).
pub struct SentFiles {
    pub peer: DeviceId,
    files: Vec<SentFile>,
    ended: Option<Instant>,
}

struct SentFile {
    /// Its `file send` line, which the reply names.
    line: String,
    /// The transfer, once the service answered.
    id: Option<u32>,
    /// The transfer in the last snapshot; kept when it ended, since the list
    /// can be cleared.
    last: Option<TransferInfo>,
}

/// What a followed send says now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendNotice {
    pub text: String,
    /// Why files were not sent.
    pub detail: Option<String>,
    pub error: bool,
    pub running: bool,
}

impl SentFiles {
    pub fn new(peer: DeviceId) -> SentFiles {
        SentFiles {
            peer,
            files: Vec::new(),
            ended: None,
        }
    }

    pub fn add(&mut self, send: &Command) {
        self.files.push(SentFile {
            line: send.line(),
            id: None,
            last: None,
        });
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn is_running(&self) -> bool {
        let ended = |f: &SentFile| f.last.as_ref().is_some_and(|t| t.state.is_finished());
        !self.files.iter().all(ended)
    }

    /// The reply to a `file send` line: the number of its transfer, `None` if
    /// there is none. `false`: the line is not one of these files.
    pub fn answered(&mut self, line: &str, id: Option<u32>) -> bool {
        let open = |f: &SentFile| f.id.is_none() && f.line == line;
        let Some(at) = self.files.iter().position(open) else {
            return false;
        };
        match id {
            Some(id) => self.files[at].id = Some(id),
            None => drop(self.files.remove(at)),
        }
        true
    }

    /// The connection is gone, and with it the replies still due.
    pub fn forget_unanswered(&mut self) {
        self.files.retain(|f| f.id.is_some());
    }

    /// Takes in the transfers of a snapshot that arrived at `now`.
    pub fn update(&mut self, snapshot: &Snapshot, now: Instant) {
        let mine = |t: &&TransferInfo| t.peer == self.peer && t.direction == Direction::Outgoing;
        self.files.retain_mut(|f| {
            let Some(id) = f.id else { return true };
            let found = (snapshot.transfers.iter().filter(mine)).find(|t| t.id == id);
            match (&mut f.last, found) {
                (Some(last), _) if last.state.is_finished() => {}
                (last, Some(t)) => *last = Some(t.clone()),
                // The service ended without saving it.
                (Some(last), None) => last.state = TransferState::Failed(Problem::Shutdown),
                (None, None) => return false,
            }
            true
        });
        if self.ended.is_none() && !self.is_running() {
            self.ended = Some(now);
        }
    }

    /// Its result went well and was there long enough.
    pub fn expired(&self, now: Instant) -> bool {
        self.goes_away() && self.ended.is_some_and(|at| now >= at + NOTICE_TIME)
    }

    /// Its result is on screen and goes away by itself.
    pub fn fades(&self, now: Instant) -> bool {
        self.ended.is_some() && self.goes_away() && !self.expired(now)
    }

    fn goes_away(&self) -> bool {
        !self.files.iter().any(SentFile::failed)
    }

    /// The message about them, or `None` before the first snapshot that has
    /// them.
    pub fn notice(&self, s: &Snapshot, os: &str) -> Option<SendNotice> {
        let name = peer_name(s, &self.peer);
        let count = self.files.len();
        let known = || self.files.iter().filter_map(|f| f.last.as_ref());
        let sent = known().filter(|t| t.state == TransferState::Sent).count();
        let running = self.is_running();
        // As its row on the page says it.
        let why = |t: &TransferInfo| {
            let now = Now {
                ms: 0,
                tz: TimeZone::UTC,
            };
            file_row(s, t, &now, os).detail
        };
        let first = known().next()?;
        let file = short_name(&first.name, SHORT_NAME);
        let (text, detail) = match first.state {
            _ if count > 1 && running => {
                let text = trn!(
                    "Sending {n} file to {name}: {sent} of {n} sent",
                    "Sending {n} files to {name}: {sent} of {n} sent",
                    n = count,
                    name,
                    sent
                );
                (text, None)
            }
            _ if count > 1 && sent == count => {
                let text = trn!(
                    "Sent {n} file to {name}",
                    "Sent {n} files to {name}",
                    n = count,
                    name
                );
                (text, None)
            }
            _ if count > 1 => {
                let mut lines: Vec<String> = known()
                    .filter(|t| t.state != TransferState::Sent)
                    .map(|t| i18n::labeled(&short_name(&t.name, SHORT_NAME), &why(t)))
                    .collect();
                let more = lines.len().saturating_sub(NOTICE_FILES);
                if more > 0 {
                    lines.truncate(NOTICE_FILES);
                    lines.push(trn!("and 1 more", "and {n} more", n = more));
                }
                let text = trn!(
                    "{sent} of {n} file was sent to {name}",
                    "{sent} of {n} files were sent to {name}",
                    n = count,
                    sent,
                    name
                );
                (text, Some(lines.join("\n")))
            }
            TransferState::Running => {
                let n = percent(first.done, first.size);
                (tr!("Sending {file} to {name}: {n}%", file, name, n), None)
            }
            TransferState::Waiting => (
                tr!("{file} waits: one file at a time to each device", file),
                None,
            ),
            TransferState::Sent | TransferState::Saved => {
                (tr!("Sent {file} to {name}", file, name), None)
            }
            TransferState::Cancelled { .. } => {
                (tr!("{file} was cancelled", file), Some(why(first)))
            }
            TransferState::Refused(_) | TransferState::Failed(_) => {
                (tr!("{file} was not sent", file), Some(why(first)))
            }
        };
        Some(SendNotice {
            text,
            detail,
            error: !running && self.files.iter().any(SentFile::failed),
            running,
        })
    }
}

impl SentFile {
    /// It ended without arriving, and not because it was cancelled here.
    fn failed(&self) -> bool {
        self.last.as_ref().is_some_and(|t| {
            matches!(
                t.state,
                TransferState::Refused(_)
                    | TransferState::Failed(_)
                    | TransferState::Cancelled { by_peer: true }
            )
        })
    }
}

/// The most characters of a file name in the tray's lines and tooltip and in
/// messages.
const SHORT_NAME: usize = 40;

/// `name` in at most `max` characters (`max` at least 3): cut in the middle
/// with an ellipsis, so its end, the extensions, stays. A name padded to push
/// `.exe` out of view keeps it.
pub fn short_name(name: &str, max: usize) -> String {
    fit(name, max, |_| 1)
}

/// `name` in at most `max` units, each character counting `width` units,
/// cut in the middle with an ellipsis (one unit) so the end stays.
fn fit(name: &str, max: usize, width: impl Fn(char) -> usize) -> String {
    let total: usize = name.chars().map(&width).sum();
    if total <= max {
        return name.to_string();
    }
    if max == 0 {
        return String::new();
    }
    // The end gets half of what is left after the ellipsis, the start the
    // rest; a character that does not fit whole is left out.
    let room = max - 1;
    let mut tail_room = room / 2;
    let mut end = Vec::new();
    for c in name.chars().rev() {
        let w = width(c);
        if w > tail_room {
            break;
        }
        tail_room -= w;
        end.push(c);
    }
    let mut head_room = room - (room / 2 - tail_room);
    let mut start = String::new();
    for c in name.chars() {
        let w = width(c);
        if w > head_room {
            break;
        }
        head_room -= w;
        start.push(c);
    }
    start.push('…');
    start.extend(end.into_iter().rev());
    start
}

/// The tray's line of each running or waiting transfer, with Cancel. The
/// labels change only when a transfer starts, ends or changes state, never
/// with its byte count: the native menu is rebuilt when they change.
fn transfer_submenus(s: &Snapshot) -> Vec<MenuEntry> {
    let live = s.transfers.iter().filter(|t| !t.state.is_finished());
    live.map(|t| {
        let name = peer_name(s, &t.peer);
        let file = short_name(&t.name, SHORT_NAME);
        let label = match (t.direction, t.state) {
            (Direction::Outgoing, TransferState::Waiting) => {
                tr!("Waiting: {file} to {name}", file, name)
            }
            (direction, _) => on_its_way(&file, &name, direction == Direction::Incoming),
        };
        MenuEntry::Submenu {
            label,
            entries: vec![item(tr!("Cancel"), run(Command::CancelTransfer(t.id)))],
        }
    })
    .collect()
}

/// The tray icon's tooltip and whether it carries the dot of a running
/// transfer. The tooltip holds the live numbers; Windows shows at most 127
/// characters of it.
pub fn tray_status(service: ServiceView<'_>) -> (String, bool) {
    const TITLE: &str = "Workstation Fabric";
    let ServiceView::Connected(s) = service else {
        return (TITLE.into(), false);
    };
    let running: Vec<&TransferInfo> = (s.transfers.iter())
        .filter(|t| t.state == TransferState::Running)
        .collect();
    let text = match running.as_slice() {
        [] => return (TITLE.into(), false),
        [t] => {
            let n = (t.done.min(t.size) * 100).checked_div(t.size).unwrap_or(0);
            let with = |file: &str| {
                let sending = match t.direction {
                    Direction::Outgoing => tr!("sending {file}", file),
                    Direction::Incoming => tr!("receiving {file}", file),
                };
                format!("{TITLE} · {sending} · {}", tr!("{n}%", n))
            };
            // The name gets what the rest leaves of Windows' limit, counted
            // as Windows counts it: in UTF-16 units.
            let room = TOOLTIP_UNITS.saturating_sub(with("").encode_utf16().count());
            with(&fit(&t.name, room.min(SHORT_NAME), char::len_utf16))
        }
        many => {
            let (done, size) = many
                .iter()
                .fold((0, 0), |(d, s), t| (d + t.done.min(t.size), s + t.size));
            let percent = (done * 100).checked_div(size).unwrap_or(0);
            let files = trn!("1 file", "{n} files", n = many.len());
            format!("{TITLE} · {files} · {}", tr!("{n}%", n = percent))
        }
    };
    (text, true)
}

/// The most UTF-16 units of a tray tooltip Windows shows.
const TOOLTIP_UNITS: usize = 127;

/// "Save received files in" of the Settings page.
pub fn folder_detail(snapshot: &Snapshot) -> String {
    match &snapshot.files_folder {
        Some(folder) => folder.display().to_string(),
        None => tr!("No folder: every file is refused").into(),
    }
}

/// "Largest file a device may send": each choice in GB and whether it is the one
/// in effect.
pub fn limit_choices(snapshot: &Snapshot) -> Vec<(u32, bool, Command)> {
    let choice = |gb: u32| {
        let on = snapshot.files_limit_gb == gb;
        (gb, on, Command::FilesLimit(gb))
    };
    LIMITS_GB.into_iter().map(choice).collect()
}

/// The text under "Largest file a device may send".
pub fn limit_detail() -> String {
    tr!(
        "Files are also refused when they would leave less than {size} free",
        size = keep_free_text()
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::SocketAddr;
    use wsf_core::PairedPeer;
    use wsf_core::control::{
        AudioInfo, DeviceInfo, DisplayInfo, KeyMapInfo, OsPermission, PairingInfo, PeerScreens,
        Running, SessionView,
    };
    use wsf_core::keymap;
    use wsf_core::protocol::ScreenInfo;
    use wsf_core::video::{DisplayMode, DisplayTarget};

    fn newer(version: &str, notes: &str) -> wsf_update::Latest {
        wsf_update::Latest::Newer(wsf_update::Feed {
            version: version.into(),
            day: Some("2026-12-20".into()),
            notes: notes.into(),
            signatures: Default::default(),
        })
    }

    /// The new app starts in its install folder, and an app that macOS's `open` starts does not
    /// inherit `WSF_HOME`: it gets the old app's home as an absolute `--home`.
    #[test]
    fn the_new_app_gets_the_same_home_and_options() {
        let os = |a: &[&str]| -> Vec<std::ffi::OsString> { a.iter().map(Into::into).collect() };
        let home = std::path::Path::new("/abs/nodeB");
        assert_eq!(
            relaunch_args(
                &os(&["--home", "nodeB", "--display", "2", "--no-focus"]),
                home,
                false
            ),
            os(&["--display", "2", "--no-focus", "--home", "/abs/nodeB"])
        );
        assert_eq!(
            relaunch_args(&os(&["--no-focus"]), home, true),
            os(&["--no-focus", "--home", "/abs/nodeB"])
        );
        // The default home: nothing to add, so the Windows setup can start the app itself.
        assert!(relaunch_args(&[], home, false).is_empty());
        // The same after a start at sign-in; the window the update ran from comes back.
        assert!(relaunch_args(&os(&["--tray"]), home, false).is_empty());
    }

    #[test]
    fn the_updates_card_says_what_a_check_found_and_offers_only_what_can_be_installed() {
        use wsf_update::{Asset, Kind, Latest, Report};
        let setup = Some(Ok(Kind::Nsis));
        let before = update_card(&Updates {
            kind: setup.clone(),
            ..Updates::default()
        });
        assert_eq!(
            before,
            UpdateCard {
                title: format!("Workstation Fabric {}", wsf_update::INSTALLED),
                detail: "Installed as Windows setup".into(),
                check: true,
                lines: Vec::new(),
                notes: Vec::new(),
                install: None,
            }
        );
        let dev = update_card(&Updates {
            kind: Some(Err(wsf_update::NOT_FROM_A_RELEASE.into())),
            ..Updates::default()
        });
        assert_eq!(
            dev.detail,
            "Not installed from a release; updates are unavailable"
        );

        let checking = update_card(&Updates {
            checking: true,
            ..Updates::default()
        });
        assert!(!checking.check);
        assert_eq!(checking.lines, ["Checking for updates."]);

        let report = |latest, asset, unavailable: Option<&str>| Report {
            installed: wsf_update::INSTALLED,
            kind: Some(Kind::Nsis),
            latest,
            asset,
            unavailable: unavailable.map(String::from),
        };
        let checked = |r: Report| Updates {
            kind: setup.clone(),
            report: Some(r),
            ..Updates::default()
        };
        let none = update_card(&checked(report(Latest::NoInformation, None, None)));
        assert_eq!(
            none.lines,
            ["No update information yet: the latest release does not publish it."]
        );
        assert_eq!(none.install, None);
        let same = update_card(&checked(report(
            Latest::UpToDate {
                version: "0.1.0".into(),
            },
            None,
            None,
        )));
        assert_eq!(same.lines, ["Up to date: this is the latest release."]);

        let file = Some(Asset::Download {
            name: "workstation-fabric_99.0.0_x64-setup.exe".into(),
        });
        let mut installable = checked(report(
            newer("99.0.0", "Added\n- Faster pairing."),
            file.clone(),
            None,
        ));
        let card = update_card(&installable);
        assert_eq!(
            card.lines,
            ["Workstation Fabric 99.0.0 is available, published 2026-12-20."]
        );
        assert_eq!(card.notes, ["Added", "- Faster pairing."]);
        assert_eq!(
            card.install,
            Some(("Install Workstation Fabric 99.0.0".into(), true))
        );
        // While installing nothing else can start.
        installable.installing = true;
        let card = update_card(&installable);
        assert!(!card.check);
        assert_eq!(
            card.install,
            Some(("Install Workstation Fabric 99.0.0".into(), false))
        );
        assert!(
            card.lines.contains(
                &"Installing Workstation Fabric 99.0.0. The app quits and starts again when it is \
              done."
                    .to_string()
            )
        );
        installable.installing = false;
        installable.error = Some("The update failed: the background service did not stop.".into());
        let card = update_card(&installable);
        assert_eq!(
            card.lines.last().map(String::as_str),
            Some("The update failed: the background service did not stop.")
        );
        assert_eq!(
            card.install.map(|i| i.1),
            Some(true),
            "it can be tried again"
        );

        // Without the key, nothing to install, and why.
        let no_key = update_card(&checked(report(
            newer("99.0.0", ""),
            file,
            Some(wsf_update::NO_KEY),
        )));
        assert_eq!(no_key.install, None);
        assert_eq!(
            no_key.lines[1],
            "It cannot be installed here: no signing key is built into this copy."
        );

        // apt owns the `.deb`: the address, the command, and the app's restart.
        let deb = Report {
            kind: Some(Kind::Deb),
            ..report(
                newer("99.0.0", ""),
                Some(Asset::Notice {
                    manager: "apt",
                    name: "workstation-fabric_99.0.0_amd64.deb".into(),
                    url: "https://github.com/gabaeba/workstation-fabric/releases/download/v99.0.0/workstation-fabric_99.0.0_amd64.deb".into(),
                    command: "sudo apt install ./workstation-fabric_99.0.0_amd64.deb".into(),
                }),
                None,
            )
        };
        let card = update_card(&checked(deb));
        assert_eq!(card.install, None);
        assert_eq!(
            card.lines[1],
            "apt manages this copy: download workstation-fabric_99.0.0_amd64.deb from \
             https://github.com/gabaeba/workstation-fabric/releases/download/v99.0.0/workstation-fabric_99.0.0_amd64.deb, \
             install it with `sudo apt install ./workstation-fabric_99.0.0_amd64.deb`, then quit \
             Workstation Fabric at the end of Settings and open it again."
        );

        let failed = update_card(&checked(report(
            Latest::Failed {
                why: "HTTP 503".into(),
            },
            None,
            None,
        )));
        assert_eq!(failed.lines, ["The check failed: HTTP 503."]);
    }
    #[test]
    fn start_at_sign_in_shows_the_os_entry_and_why_it_failed() {
        let row = |on, error: Option<&str>| {
            start_row(&StartAtSignIn {
                on,
                error: error.map(String::from),
            })
        };
        // Off until the user turns it on; the subtitle of the mockup.
        assert_eq!(StartAtSignIn::default().on, None);
        assert_eq!(
            row(Some(false), None),
            StartRow {
                title: "Start when I sign in",
                detail: "Runs in the tray.".into(),
                on: false,
                usable: true,
            }
        );
        assert!(row(Some(true), None).on);
        // A change that failed: the switch shows what the OS has, and why.
        let failed = row(Some(false), Some("Cannot turn it on: access denied."));
        assert_eq!(
            failed.detail,
            "Runs in the tray. Cannot turn it on: access denied."
        );
        assert!(!failed.on && failed.usable);
        // Unreadable: off, and a click cannot change what is unknown.
        let unknown = row(None, Some("Cannot read it: no HOME."));
        assert!(!unknown.on && !unknown.usable);
        assert!(!row(None, None).usable);
    }

    fn screen(x: i32) -> ScreenInfo {
        ScreenInfo {
            x,
            y: 0,
            width: 2560,
            height: 1440,
            scale_milli: 1000,
            primary: x == 0,
        }
    }

    fn peer(byte: u8, name: &str, online: bool) -> PeerInfo {
        let addr: SocketAddr = "192.168.1.5:47800".parse().unwrap();
        PeerInfo {
            peer: PairedPeer {
                addrs: vec![addr],
                ..PairedPeer::new(DeviceId([byte; 32]), name, Vec::new())
            },
            clipboard_shared: false,
            placement: None,
            session: online.then(|| SessionView {
                addr,
                rtt_ms: 2.73,
                since: 0,
                dialed_by_self: true,
                platform: "macos/aarch64".into(),
                os: "macos".into(),
                protocol_minor: 3,
            }),
        }
    }

    pub(crate) fn online_mac() -> PeerInfo {
        peer(MAC, "Mac", true)
    }

    pub(crate) fn snapshot(peers: Vec<PeerInfo>) -> Snapshot {
        Snapshot {
            device: DeviceInfo {
                id: DeviceId([1; 32]),
                short: DeviceId([1; 32]).short(),
                name: "Desktop PC".into(),
                platform: "windows/x86_64".into(),
                listen: "0.0.0.0:47800".parse().unwrap(),
                app_version: "0.1.0".into(),
                protocol: "wsf/1 minor 0".into(),
            },
            settings: ServiceSettings::default(),
            saved: ServiceSettings::default(),
            running: Running {
                display_viewer: true,
                capture: true,
                display_host: true,
                ..Running::default()
            },
            permissions: Vec::new(),
            peers,
            discovered: Vec::new(),
            ownership: OwnershipInfo::Local,
            also_controlling: Vec::new(),
            displays: Vec::new(),
            local_screens: vec![screen(0), screen(2560)],
            native_modes: Vec::new(),
            peer_screens: Vec::new(),
            keymaps: Vec::new(),
            audio: Vec::new(),
            audio_capture: Vec::new(),
            virtual_microphone: VirtualMicrophone::default(),
            virtual_camera: Default::default(),
            audio_outputs: Vec::new(),
            pairing: PairingInfo {
                window_open: false,
                window_secs_left: 0,
                prompt: None,
            },
            lines: Vec::new(),
            contexts: Vec::new(),
            context_report: None,
            context_busy: false,
            context_save_with: true,
            edges_paused: Some(false),
            starts_at_edges: false,
            desktop: Default::default(),
            monitors: Vec::new(),
            monitors_at: None,
            key_storage: "Windows data protection (DPAPI)".into(),
            transfers: Vec::new(),
            files_folder: Some("/home/user/Downloads".into()),
            files_limit_gb: 4,
            files: true,
            clips: Vec::new(),
            clips_copy_here: true,
        }
    }

    fn submenu<'a>(menu: &'a [MenuEntry], prefix: &str) -> &'a [MenuEntry] {
        menu.iter()
            .find_map(|e| match e {
                MenuEntry::Submenu { label, entries } if label.starts_with(prefix) => {
                    Some(entries.as_slice())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no submenu {prefix} in {menu:?}"))
    }

    fn find<'a>(entries: &'a [MenuEntry], wanted: &str) -> Option<&'a MenuEntry> {
        entries.iter().find(|e| match e {
            MenuEntry::Item { label, .. } | MenuEntry::Check { label, .. } => label == wanted,
            _ => false,
        })
    }

    fn line_of(entry: Option<&MenuEntry>) -> Option<String> {
        match entry? {
            MenuEntry::Item { action, .. } | MenuEntry::Check { action, .. } => match action {
                Some(TrayAction::Run(c)) => Some(c.line()),
                _ => None,
            },
            _ => None,
        }
    }

    const MAC: u8 = 0xaa;
    const LINUX: u8 = 0xbb;

    #[test]
    fn console_lines_carry_full_ids_and_the_right_verb() {
        let id = DeviceId([MAC; 32]);
        let full = id.to_string();
        assert!(full.len() > id.short().len());
        let cases = [
            (Command::Control(id), format!("control {full}")),
            (
                Command::View {
                    peer: id,
                    monitor: 2,
                },
                format!("view {full} on 2"),
            ),
            (Command::Unview(2), "unview 2".into()),
            (
                Command::Allow {
                    peer: id,
                    what: Capability::Clipboard,
                    on: true,
                },
                format!("allow {full} clipboard"),
            ),
            (
                Command::Allow {
                    peer: id,
                    what: Capability::Extend,
                    on: false,
                },
                format!("deny {full} extend"),
            ),
            (
                Command::Listen {
                    peer: id,
                    source: AudioSource::Microphone,
                    on: false,
                },
                format!("unlisten {full} microphone"),
            ),
            (
                Command::Volume {
                    peer: id,
                    source: AudioSource::System,
                    volume: 40,
                },
                format!("volume {full} audio 40"),
            ),
            (
                Command::Mute {
                    peer: id,
                    source: AudioSource::Microphone,
                    muted: false,
                },
                format!("unmute {full} microphone"),
            ),
            (
                Command::PlayOn {
                    peer: id,
                    source: AudioSource::Microphone,
                    to: Destination::VirtualMicrophone,
                },
                format!("listen {full} microphone virtual-mic"),
            ),
            (
                Command::Camera { peer: id, on: true },
                format!("camera {full}"),
            ),
            (
                Command::Camera {
                    peer: id,
                    on: false,
                },
                "camera off".into(),
            ),
            (Command::Pair(id), format!("pair {full}")),
            (Command::Unpair(id), format!("unpair {full}")),
            (Command::Ping(id), format!("ping {full}")),
            (Command::Wake(id), format!("wake {full}")),
            (Command::Accept(120), "accept 120".into()),
            (
                Command::Setting {
                    what: Setting::Kvm,
                    on: true,
                },
                "settings kvm on".into(),
            ),
            (
                Command::Place {
                    peer: id,
                    side: Some(Side::Above),
                },
                format!("place {full} above"),
            ),
            (
                Command::Place {
                    peer: id,
                    side: None,
                },
                format!("unplace {full}"),
            ),
            (Command::PauseEdges(true), "edges pause".into()),
            (Command::PauseEdges(false), "edges resume".into()),
            (
                Command::Allow {
                    peer: id,
                    what: Capability::Contexts,
                    on: false,
                },
                format!("deny {full} contexts"),
            ),
            (
                Command::ContextSave {
                    name: "Work".into(),
                    with: None,
                },
                "context save Work".into(),
            ),
            (
                Command::ContextUpdate(CTX.into()),
                format!("context update {CTX}"),
            ),
            (
                Command::ContextSwitch(CTX.into()),
                format!("context switch {CTX}"),
            ),
            (
                Command::ContextRename {
                    id: CTX.into(),
                    name: "Late calls".into(),
                },
                format!("context rename {CTX} Late calls"),
            ),
            (
                Command::ContextDelete(CTX.into()),
                format!("context delete {CTX}"),
            ),
            (
                Command::ContextClipboard {
                    id: CTX.into(),
                    peer: id,
                    share: false,
                },
                format!("context {CTX} clipboard {full} off"),
            ),
            (
                Command::ContextForget {
                    id: CTX.into(),
                    peer: id,
                },
                format!("context {CTX} forget {full}"),
            ),
        ];
        for (command, line) in cases {
            assert_eq!(command.line(), line);
        }
    }

    const CTX: &str = "0123456789abcdef0123456789abcdef";
    const CTX2: &str = "fedcba9876543210fedcba9876543210";

    fn context(id: &str, name: &str, devices: &[u8]) -> ContextInfo {
        ContextInfo {
            id: id.into(),
            name: name.into(),
            devices: devices.iter().map(|b| DeviceId([*b; 32])).collect(),
            active: false,
            matches: false,
            items: Vec::new(),
            clipboard_off: Vec::new(),
            saved_at: 0,
            actions: Vec::new(),
            quiet: false,
            plan: None,
        }
    }

    /// The same with a plan that changes nothing.
    pub(crate) fn previewed(name: &str) -> ContextInfo {
        ContextInfo {
            plan: Some(ContextPlan {
                placements: Vec::new(),
                views: Vec::new(),
                differences: Vec::new(),
            }),
            ..context(CTX, name, &[])
        }
    }

    /// Two contexts: "Work" active and changed since, with a placement, a
    /// view the Mac refuses, its sound playing and a view of the offline
    /// Linux box; "Gaming" names only the Mac.
    fn with_contexts() -> Snapshot {
        let mut mac = peer(MAC, "MacBook Pro", true);
        mac.peer.allow_clipboard = true;
        let mut s = snapshot(vec![mac, peer(LINUX, "Linux workstation", false)]);
        let item = |kind, text: &str, state: Option<&str>| ContextItem {
            text: text.into(),
            state: state.map(String::from),
            kind,
        };
        let mut work = context(CTX, "Work", &[MAC, LINUX]);
        (work.active, work.matches) = (true, false);
        work.clipboard_off = vec![DeviceId([MAC; 32])];
        work.items = vec![
            item(ItemKind::Placement, "MacBook Pro placed on the left", None),
            item(
                ItemKind::Display,
                "screen 2560x1440 at 2560,0 shows a new 2560x1440 display of MacBook Pro",
                Some("waiting (refused: not allowed)"),
            ),
            item(
                ItemKind::Sound,
                "MacBook Pro's sound plays on the speakers",
                Some("running"),
            ),
            item(
                ItemKind::Display,
                "screen 2560x1440 at 0,0 shows screen 2560x1440 at 0,0 of Linux workstation",
                Some("waiting (not connected)"),
            ),
        ];
        s.contexts = vec![context(CTX2, "Gaming", &[MAC]), work];
        s
    }

    /// The Contexts page: the contexts as saved, the active one shown until
    /// another is chosen, its devices connected or offline, each item with the
    /// live state of its stream, a clipboard switch per paired device that the
    /// permission can lock, and the lines behind them.
    #[test]
    fn a_context_card_has_live_states_and_clipboard_switches() {
        let mut s = with_contexts();
        let labels: Vec<String> = (context_choices(&s).into_iter())
            .map(|(_, label)| label)
            .collect();
        assert_eq!(labels, ["Gaming", "Work · Active"]);
        let shown = |s: &Snapshot, chosen| chosen_context(s, chosen).map(|c| c.name.clone());
        assert_eq!(shown(&s, None).as_deref(), Some("Work"));
        assert_eq!(shown(&s, Some(CTX2)).as_deref(), Some("Gaming"));
        assert_eq!(shown(&s, Some("gone")).as_deref(), Some("Work"));
        s.contexts[1].active = false;
        assert_eq!(shown(&s, None).as_deref(), Some("Gaming"));
        let gaming = context_card(&s, &s.contexts[0], "windows");
        assert_eq!(gaming.state, "Preview only · no context is active");

        let s = with_contexts();
        let gaming = context_card(&s, &s.contexts[0], "windows");
        assert_eq!(gaming.state, "Preview only · Work is still active");
        assert_eq!(gaming.switch_label, "Switch to Gaming");
        let work = &context_card(&s, &s.contexts[1], "windows");
        // From a service that does not say what differs.
        assert_eq!(work.state, "Active, changed since");
        assert_eq!(work.switch_label, "Reapply Work");
        assert_eq!(
            work.update_note,
            "Replaces this PC's part of Work with the setup it has now, and asks MacBook Pro to do \
             the same. Linux workstation is offline and keeps its part. Actions, the clipboard and \
             notifications stay as they are."
        );
        let devices: Vec<(&str, bool)> = (work.devices.iter())
            .map(|d| (d.name.as_str(), d.connected))
            .collect();
        assert_eq!(
            devices,
            [("MacBook Pro", true), ("Linux workstation", false)]
        );
        let linux = DeviceId([LINUX; 32]);
        assert_eq!(
            work.devices[1].forget.line(),
            format!("context {CTX} forget {linux}")
        );
        let states: Vec<(Option<&str>, bool)> = (work.items.iter())
            .map(|i| (i.state.as_deref(), i.running))
            .collect();
        assert_eq!(
            states,
            [
                (None, false),
                (Some("Refused: not allowed"), false),
                (Some("Playing"), true),
                (Some("Waiting: not connected"), false),
            ]
        );
        assert_eq!(work.items[0].text, "MacBook Pro placed on the left");
        assert!(work.items[1].text.starts_with("Screen 2560x1440"));
        assert_eq!(work.switch().line(), format!("context switch {CTX}"));

        // Paused for the Mac, which the permission allows: turning it on
        // resumes. The Linux box may not share: locked, whatever the pause.
        let mac = DeviceId([MAC; 32]);
        let clip = &work.clipboard;
        assert_eq!(clip[0].title, "Share with MacBook Pro");
        assert!(!clip[0].on && !clip[0].locked);
        assert_eq!(clip[0].detail, "Paused while Work is active");
        assert_eq!(
            clip[0].command.line(),
            format!("context {CTX} clipboard {mac} on")
        );
        assert!(!clip[1].on && clip[1].locked);
        assert_eq!(clip[1].detail, "Not allowed on this PC");

        // A sound that plays shows as playing, a display as showing, by its
        // kind: a device's name may hold any words.
        let mut showing = s.clone();
        let display = &mut showing.contexts[1].items[1];
        display.state = Some("running".into());
        display.text =
            "screen 2560x1440 at 2560,0 shows a new 2560x1440 display of Who plays on".into();
        let row = &context_card(&showing, &showing.contexts[1], "windows").items[1];
        assert_eq!((row.state.as_deref(), row.running), (Some("Showing"), true));

        // The permission row of the Devices page.
        let rows = permission_rows(&s, &s.peers[0], "windows");
        let contexts = rows
            .iter()
            .find(|r| r.what == Capability::Contexts)
            .unwrap();
        assert_eq!(contexts.title, "May switch contexts here");
        assert_eq!(
            contexts.detail,
            "Saves, switches, renames and deletes this PC's part of contexts that name \
             MacBook Pro, and runs the actions this PC saved in them"
        );
        assert_eq!(contexts.toggle(mac).line(), format!("allow {mac} contexts"));
    }

    /// Before a switch the page says what it changes, from what to what, with
    /// monitors by number, and draws the desk as it would be. Only a volume of
    /// the active context, played at the same place, can be kept.
    #[test]
    fn a_preview_says_what_a_switch_changes_and_keeps_only_a_volume() {
        use wsf_core::kvm::{Placement, ViewAssignment};
        let mac = DeviceId([MAC; 32]);
        let mut s = with_contexts();
        assert!(context_preview(&s, &s.contexts[1], "windows").is_none());
        let playing = |volume, to| {
            Some(Playing {
                to,
                volume,
                muted: false,
            })
        };
        let louder = |to| Difference::Sound {
            peer: mac,
            source: AudioSource::System,
            from: playing(35, Destination::Speakers),
            to: playing(60, to),
        };
        let away = ScreenInfo {
            x: -1920,
            width: 1920,
            height: 1080,
            ..screen(0)
        };
        let target = virtual_display(mac, screen(0)).target;
        let view = |monitor| ViewAssignment {
            slot: 0,
            peer: mac,
            monitor,
            target,
        };
        let shown = Some(Shown { peer: mac, target });
        let plan = ContextPlan {
            placements: vec![Placement {
                id: mac,
                side: Side::Right,
            }],
            // The first at another scale than now.
            views: vec![
                view(ScreenInfo {
                    scale_milli: 1500,
                    ..screen(2560)
                }),
                view(away),
            ],
            differences: vec![
                Difference::Place {
                    peer: mac,
                    from: None,
                    to: Some(Side::Right),
                },
                Difference::View {
                    monitor: screen(0),
                    from: shown,
                    to: None,
                },
                Difference::View {
                    monitor: away,
                    from: None,
                    to: shown,
                },
                louder(Destination::Speakers),
                Difference::Clipboard {
                    peer: mac,
                    paused: true,
                },
            ],
        };
        s.contexts[1].plan = Some(plan.clone());
        // Paused edges are not part of what a switch does.
        s.edges_paused = Some(true);
        let work = &s.contexts[1];
        let card = context_card(&s, work, "windows");
        assert_eq!(card.state, "5 settings differ on this PC");
        let preview = context_preview(&s, work, "windows").unwrap();
        let rows: Vec<(&str, &str)> = (preview.changes.iter())
            .map(|r| (r.title.as_str(), r.detail.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("Place MacBook Pro on the right", "Now: Nowhere"),
                (
                    "Stop showing MacBook Pro on monitor 1",
                    "This PC uses it again"
                ),
                ("MacBook Pro's sound", "Now: 35% volume · Work: 60% volume"),
                (
                    "Pause the clipboard with MacBook Pro",
                    "Paused while Work is active"
                ),
            ]
        );
        let (label, keep) = preview.changes[2].keep.as_ref().unwrap();
        assert_eq!(label, "Keep 35% in Work");
        assert_eq!(
            keep.line(),
            format!("context {CTX} keep {mac} audio speakers 60 35")
        );
        assert!(preview.changes.iter().filter(|r| r.keep.is_some()).count() == 1);
        // What was asked for and refused, and what cannot show here now.
        let missing: Vec<(&str, &str)> = (preview.missing.iter())
            .map(|r| (r.title.as_str(), r.why.as_str()))
            .collect();
        assert_eq!(
            missing,
            [
                ("MacBook Pro on monitor 2", "Refused: not allowed"),
                (
                    "MacBook Pro on a monitor that is not connected",
                    "A monitor of 1920×1080. MacBook Pro shows there once it is connected again."
                ),
            ]
        );
        let drawn = canvas(&preview.desk, 800., 200.);
        assert_eq!(drawn.peers[0].side, Side::Right);
        let shows: Vec<bool> = drawn.monitors.iter().map(|m| m.shows.is_some()).collect();
        assert_eq!(shows, [false, true]);
        assert_eq!(
            crossing_caption(&preview.desk, "windows"),
            "Move past the right edge of monitor 2 to reach MacBook Pro."
        );

        // The same difference in a context that is not active, and at another place.
        let mut gaming = s.contexts[0].clone();
        gaming.plan = Some(plan.clone());
        let preview = context_preview(&s, &gaming, "windows").unwrap();
        assert!(preview.changes.iter().all(|r| r.keep.is_none()));
        let mut moved = work.clone();
        moved.plan.as_mut().unwrap().differences = vec![louder(Destination::VirtualMicrophone)];
        let row = &context_preview(&s, &moved, "windows").unwrap().changes[0];
        assert!(row.keep.is_none());
        assert_eq!(
            row.detail,
            "Now: Speakers, 35% volume · Work: Virtual microphone, 60% volume"
        );

        // Only a picture: the pointer still gets there.
        moved.plan.as_mut().unwrap().placements.clear();
        let preview = context_preview(&s, &moved, "windows").unwrap();
        assert_eq!(
            crossing_caption(&preview.desk, "windows"),
            "No device sits beside this PC: the pointer reaches one only in its picture."
        );
    }

    /// The last operation: a row per device, this one first, with what
    /// failed in it and how to allow a device that refused.
    #[test]
    fn the_context_report_says_per_device_what_changed_failed_or_was_refused() {
        use wsf_core::context::{ContextId, DeviceReport};
        let mut s = with_contexts();
        assert_eq!(context_report(&s, "windows"), None);
        let done = |item: &str, error: Option<&str>| ItemReport {
            item: item.into(),
            error: error.map(String::from),
        };
        let device = |byte: u8, name: &str, outcome| DeviceReport {
            device: DeviceId([byte; 32]),
            name: name.into(),
            outcome,
        };
        let mut report = ContextReport {
            id: ContextId([0x01; 16]),
            name: "Work".into(),
            op: ContextAction::Switch,
            devices: vec![
                device(
                    1,
                    "Desktop PC",
                    DeviceOutcome::Done {
                        items: vec![done("a", None), done("b", None), done("c", None)],
                    },
                ),
                device(
                    MAC,
                    "MacBook Pro",
                    DeviceOutcome::Done {
                        items: vec![
                            done("a", None),
                            done("b", None),
                            done(
                                "its sound plays on the speakers",
                                Some("not paired with this device"),
                            ),
                        ],
                    },
                ),
                device(LINUX, "Linux workstation", DeviceOutcome::NotAllowed),
            ],
        };
        s.context_report = Some(report.clone());
        let last = context_report(&s, "windows").unwrap();
        assert_eq!(last.title, "Last switch: Work");
        assert_eq!(
            last.headline,
            "Applied on this PC · Not all of it on MacBook Pro · Not on Linux workstation"
        );
        assert!(last.warn);
        let rows = last.rows;
        let lines: Vec<String> = (rows.iter())
            .map(|r| format!("{}: {}", r.who, r.summary))
            .collect();
        assert_eq!(
            lines,
            [
                "This PC: 3 changes",
                "MacBook Pro: 2 changes, 1 failed",
                "Linux workstation: Not allowed: on Linux workstation, allow Desktop PC to switch contexts",
            ]
        );
        assert_eq!(
            rows[1].failures,
            ["Its sound plays on the speakers: not paired with this device"]
        );
        assert!(!rows[1].warn && rows[2].warn);
        assert!(rows.iter().all(|r| r.hint.is_none()));

        // A device without a part of it is told how to get one.
        report.devices[2].outcome = DeviceOutcome::Unknown;
        s.context_report = Some(report.clone());
        let rows = context_report(&s, "windows").unwrap().rows;
        assert_eq!(rows[2].summary, "Does not have this context");
        let hint = rows[2].hint.as_deref().unwrap();
        assert!(hint.contains("Update from current setup"), "{hint}");

        // One that refused to save says how to get its part later.
        report.op = ContextAction::Save;
        report.devices[2].outcome = DeviceOutcome::NotAllowed;
        s.context_report = Some(report.clone());
        let last = context_report(&s, "windows").unwrap();
        assert!(last.headline.starts_with("Saved on this PC · "));
        assert!(last.headline.ends_with("Not on Linux workstation"));
        assert!(last.rows[2].summary.contains("on Linux workstation, allow"));
        let hint = last.rows[2].hint.as_deref();
        assert_eq!(
            hint,
            Some("It stays in the context: a later update saves its part.")
        );

        // A delete that a device keeps says so as a failure.
        report.op = ContextAction::Delete;
        report.devices.truncate(2);
        report.devices[0].outcome = DeviceOutcome::Done {
            items: vec![done("deleted", None)],
        };
        report.devices[1].outcome = DeviceOutcome::Done {
            items: vec![done(
                "kept on this device",
                Some("it holds this device's own settings; delete it there"),
            )],
        };
        s.context_report = Some(report);
        let LastResult { title, rows, .. } = context_report(&s, "macos").unwrap();
        assert_eq!(title, "Last delete: Work");
        assert_eq!(
            (rows[0].who.as_str(), rows[0].summary.as_str()),
            ("This Mac", "Deleted")
        );
        assert_eq!(rows[1].summary, "Not done");
        assert_eq!(rows[1].failures.len(), 1);
    }

    /// While an operation waits for devices the page names the one the app
    /// sent until its report arrives; one started elsewhere gets a general
    /// line.
    #[test]
    fn the_busy_line_names_the_operation_the_app_sent() {
        let mut s = with_contexts();
        let switch = Command::ContextSwitch(CTX2.into());
        let label = context_busy_label(&switch, &s).unwrap();
        assert_eq!(label, "Switching to Gaming…");
        let sent = (label, s.context_report.clone());
        assert_eq!(context_busy(&s, Some(&sent)), None);
        s.context_busy = true;
        assert_eq!(
            context_busy(&s, Some(&sent)).as_deref(),
            Some("Switching to Gaming…")
        );
        assert_eq!(
            context_busy(&s, None).as_deref(),
            Some("Waiting for devices…")
        );
        // Its report arrived: a later operation is someone else's.
        s.context_report = Some(ContextReport {
            id: wsf_core::context::ContextId([2; 16]),
            name: "Gaming".into(),
            op: ContextAction::Switch,
            devices: Vec::new(),
        });
        assert_eq!(
            context_busy(&s, Some(&sent)).as_deref(),
            Some("Waiting for devices…")
        );
        let rename = Command::ContextRename {
            id: CTX.into(),
            name: "Office".into(),
        };
        assert_eq!(
            context_busy_label(&rename, &s).as_deref(),
            Some("Renaming Work to Office…")
        );
        assert_eq!(context_busy_label(&Command::Stop, &s), None);
    }

    /// A context's actions: numbered as `remove` takes them, the programs of
    /// its launches offered for placing, what this OS cannot run said per
    /// action, and the quiet switch locked with the reason.
    #[test]
    fn actions_are_numbered_and_say_what_this_device_cannot_run() {
        let mut s = with_contexts();
        let app = r"C:\Program Files\App\app.exe";
        s.contexts[1].actions = vec![
            Action::Launch {
                program: app.into(),
                args: Vec::new(),
            },
            Action::Place {
                program: app.into(),
                monitor: screen(0),
                area: Area::Left,
            },
            Action::Launch {
                program: app.into(),
                args: vec!["--new".into()],
            },
        ];
        // Linux: no placing; quiet works on GNOME and KDE.
        s.desktop = DesktopAbilities {
            launch: None,
            place: Some("Linux desktops give no app a way".into()),
            monitors: None,
            quiet: None,
        };
        let work = &context_card(&s, &s.contexts[1], "linux");
        let texts: Vec<&str> = work.actions.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts[0], format!("1. Open \"{app}\""));
        assert!(texts[1].starts_with("2. Place \"C:"), "{}", texts[1]);
        let cannot: Vec<Option<&str>> = work.actions.iter().map(|a| a.cannot.as_deref()).collect();
        assert_eq!(
            cannot,
            [None, Some("Linux desktops give no app a way."), None]
        );
        assert_eq!(
            work.actions[2].remove.line(),
            format!("context {CTX} remove 3")
        );
        assert_eq!(work.programs, [app]);

        // The preview has them also when no setting differs, without paths.
        let mut same = s.contexts[1].clone();
        same.matches = true;
        same.plan = Some(ContextPlan {
            placements: Vec::new(),
            views: Vec::new(),
            differences: Vec::new(),
        });
        same.actions[0] = Action::Launch {
            program: "/opt/Editor".into(),
            args: Vec::new(),
        };
        same.actions[1] = Action::Place {
            program: "/opt/Editor".into(),
            monitor: screen(2560),
            area: Area::Left,
        };
        same.actions.truncate(2);
        let card = context_card(&s, &same, "linux");
        assert_eq!(card.state, "The saved setup matches this PC");
        assert!(
            context_preview(&s, &same, "linux")
                .unwrap()
                .changes
                .is_empty()
        );
        assert_eq!(
            actions_in_words(&s, &same),
            (
                "Open Editor unless it runs already. Move the windows of Editor to the left half \
                 of monitor 2."
                    .to_string(),
                vec!["Linux desktops give no app a way.".to_string()]
            )
        );
        assert!(!work.quiet.locked && !work.quiet.on);
        assert_eq!(
            work.quiet.title,
            "Quiet while another device controls this PC"
        );
        assert_eq!(work.quiet.command.line(), format!("context {CTX} quiet on"));

        // Windows cannot hold notifications: locked, with why.
        s.desktop.quiet = Some("Windows has no public interface".into());
        s.contexts[1].quiet = true;
        let quiet = &context_card(&s, &s.contexts[1], "windows").quiet;
        assert!(quiet.on && quiet.locked);
        assert_eq!(quiet.detail, "Windows has no public interface.");
        assert_eq!(quiet.command.line(), format!("context {CTX} quiet off"));
    }

    /// Paths and monitor keys go in double quotes; one with a double quote
    /// cannot, as the console has no escapes.
    #[test]
    fn chosen_programs_and_monitors_become_quoted_lines() {
        let path = Path::new(r"C:\Program Files\App\app.exe");
        // "Open an app…", then its Arguments field: empty, or split as the
        // console splits them.
        let field = launch_field(CTX, path).unwrap();
        assert_eq!(field.field().0, "Arguments");
        assert_eq!(
            name_command(&field, "  ").map(|c| c.line()),
            Ok(format!(
                "context {CTX} launch \"C:\\Program Files\\App\\app.exe\""
            ))
        );
        let shortcuts = launch_field(CTX, Path::new("/usr/bin/shortcuts")).unwrap();
        assert_eq!(
            name_command(&shortcuts, "run \"Do Not Disturb\" ").map(|c| c.line()),
            Ok(format!(
                "context {CTX} launch \"/usr/bin/shortcuts\" run \"Do Not Disturb\""
            ))
        );
        assert_eq!(
            name_command(&shortcuts, "run \"Do Not Disturb"),
            Err("A double quote in the arguments is not closed.")
        );
        assert_eq!(
            name_command(&shortcuts, "a\tb"),
            Err("Arguments cannot contain control characters.")
        );
        let many = vec!["a"; MAX_ARGS + 1].join(" ");
        assert!(name_command(&shortcuts, &many).is_err());
        assert!(name_command(&shortcuts, &vec!["a"; MAX_ARGS].join(" ")).is_ok());
        let long = "x".repeat(MAX_ACTION_TEXT + 1);
        assert!(name_command(&shortcuts, &long).is_err());
        // A name keeps its 40 characters; arguments may be longer.
        assert_eq!(NameFor::Save.field().2, MAX_CONTEXT_NAME);
        assert!(shortcuts.field().2 > MAX_ACTION_TEXT);
        assert!(shortcuts.hint("macos").unwrap().contains("shortcuts"));
        assert!(!shortcuts.hint("windows").unwrap().contains("shortcuts"));
        assert_eq!(
            place_command(CTX, path, 2, Area::Right).map(|c| c.line()),
            Ok(format!(
                "context {CTX} place \"C:\\Program Files\\App\\app.exe\" on 2 right"
            ))
        );
        assert_eq!(
            input_command(CTX, "DEL-a0b1-12345", 0x11).map(|c| c.line()),
            Ok(format!("context {CTX} input \"DEL-a0b1-12345\" 17"))
        );
        assert!(launch_field(CTX, Path::new("/opt/odd\"name")).is_err());
        assert!(input_command(CTX, "a\"b", 1).is_err());
        assert_eq!(Command::FindMonitors.line(), "monitors");

        // The monitors found, with their inputs named, and what the chooser
        // says before, while and after finding.
        let mut s = with_contexts();
        assert_eq!(
            monitors_note(&s, false, None).as_deref(),
            Some("Find monitors asks each monitor over DDC/CI which inputs it has.")
        );
        assert_eq!(
            monitors_note(&s, true, None).as_deref(),
            Some("Finding monitors takes a few seconds…")
        );
        assert_eq!(
            monitors_note(&s, false, Some("load the i2c-dev module")).as_deref(),
            Some("No monitors found: load the i2c-dev module.")
        );
        s.monitors_at = Some(1);
        assert_eq!(
            monitors_note(&s, false, None).as_deref(),
            Some("No monitor answered over DDC/CI.")
        );
        s.monitors = vec![Monitor {
            key: "DEL-a0b1-12345".into(),
            name: "DELL U2723QE".into(),
            inputs: vec![0x0F, 0x11],
            current: Some(0x0F),
        }];
        assert_eq!(monitors_note(&s, false, None), None);
        let rows = monitor_rows(&s);
        assert_eq!(rows[0].current, "Input now: DisplayPort 1");
        assert_eq!(
            rows[0].inputs,
            [
                (0x0F, "DisplayPort 1".to_string()),
                (0x11, "HDMI 1".to_string())
            ]
        );
        // The standard inputs it does not list, in the order offered.
        let others: Vec<u16> = rows[0].other_inputs.iter().map(|(v, _)| *v).collect();
        assert_eq!(others, [0x10, 0x12, 0x03, 0x04, 0x01, 0x02, 0x1B]);
        assert_eq!(
            rows[0].other_inputs.last().map(|(_, n)| n.as_str()),
            Some("USB-C (input 0x1b, not standard)")
        );
        // A monitor that lists none is offered every standard input; one
        // that repeats a value in the high byte still lists it.
        s.monitors[0].inputs = vec![0x0111];
        let others = monitor_rows(&s)[0].other_inputs.len();
        assert_eq!(others, 8, "HDMI 1 is listed as 0x0111");
        s.monitors[0].inputs.clear();
        assert_eq!(monitor_rows(&s)[0].other_inputs.len(), 9);
        assert_eq!(
            place_screens(&s),
            ["Monitor 1, 2560×1440", "Monitor 2, 2560×1440"]
        );
    }

    /// Typed names become one console line, or are refused with a reason.
    #[test]
    fn typed_names_collapse_spaces_and_refuse_quotes_and_empty_names() {
        assert_eq!(
            name_command(&NameFor::Save, "  Late   calls ").map(|c| c.line()),
            Ok("context save Late calls".into())
        );
        assert_eq!(
            name_command(&NameFor::Rename(CTX.into()), "Office").map(|c| c.line()),
            Ok(format!("context rename {CTX} Office"))
        );
        assert_eq!(name_command(&NameFor::Save, "   "), Err("Type a name."));
        assert_eq!(
            name_command(&NameFor::Save, "My \"work\""),
            Err("A name cannot contain a double quote.")
        );
        assert!(name_command(&NameFor::Save, &"x".repeat(41)).is_err());
        assert!(name_command(&NameFor::Save, &"é".repeat(40)).is_ok());
    }

    /// Who saves is chosen by device: nobody at first, a chosen one that went away
    /// stays, and the line names each in full. Another name than one that is here,
    /// because the service's refusal comes only after the form is gone.
    #[test]
    fn the_save_form_lists_who_can_save_and_what_this_device_saves() {
        let mut s = with_contexts();
        let (mac, linux) = (DeviceId([MAC; 32]), DeviceId([LINUX; 32]));
        s.peers[0].placement = Some(Side::Left);
        s.peers.push(peer(0xcc, "Attic PC", true));
        s.displays = vec![
            virtual_display(mac, screen(2560)),
            DisplayInfo {
                target: DisplayTarget::Camera,
                screen: None,
                ..virtual_display(mac, screen(0))
            },
        ];
        s.audio = vec![playing(mac)];
        let names = |form: &SaveForm| -> Vec<(String, bool)> {
            let rows = form.members.iter();
            rows.map(|r| (r.name.clone(), r.on)).collect()
        };
        let form = save_form(&s, &[], "windows").unwrap();
        assert_eq!(
            names(&form),
            [("Attic PC".into(), false), ("MacBook Pro".into(), false)]
        );
        assert_eq!(form.count, "Only this PC");
        assert_eq!(
            form.here,
            "MacBook Pro: Left · MacBook Pro on monitor 2 · \
             MacBook Pro's sound: Speakers, 70% volume"
        );
        assert!(form.note.unwrap().starts_with("MacBook Pro need not"));

        let form = save_form(&s, &[linux, mac], "windows").unwrap();
        assert_eq!(
            names(&form),
            [
                ("Attic PC".into(), false),
                ("Linux workstation".into(), true),
                ("MacBook Pro".into(), true)
            ]
        );
        assert!(form.members[1].detail.starts_with("Offline"));
        assert_eq!(form.count, "3 computers selected");
        assert_eq!(form.note, None);

        let line = |s: &Snapshot, name, chosen: &[DeviceId]| {
            typed_command(s, &NameFor::Save, name, chosen).map(|c| c.line())
        };
        assert_eq!(
            line(&s, " Late  calls ", &[]),
            Ok("context save-here Late calls".into())
        );
        // One that was unpaired meanwhile is not asked for.
        assert_eq!(
            line(&s, "Late calls", &[linux, DeviceId([9; 32]), mac]),
            Ok(format!("context save-with {linux},{mac} Late calls"))
        );
        assert_eq!(
            line(&s, "work", &[]),
            Err("Another context here has this name.")
        );
        assert_eq!(line(&s, " ", &[]), Err("Type a name."));
        // Nor may a new name be one that is here; its own in capitals is fine.
        let rename = |name| {
            let command = typed_command(&s, &NameFor::Rename(CTX2.into()), name, &[]);
            command.map(|c| c.line())
        };
        assert_eq!(rename("WORK"), Err("Another context here has this name."));
        assert_eq!(
            rename("GAMING"),
            Ok(format!("context rename {CTX2} GAMING"))
        );

        // The most that a context can name, this device included, is 16.
        let mut many = s.clone();
        many.peers = (20..36).map(|b| peer(b, "Node", true)).collect();
        let chosen: Vec<DeviceId> = (20..35).map(|b| DeviceId([b; 32])).collect();
        let form = save_form(&many, &chosen, "windows").unwrap();
        let full = form.members.iter().filter(|r| r.full.is_some());
        let full: Vec<DeviceId> = full.map(|r| r.id).collect();
        assert_eq!(full, [DeviceId([35; 32])]);
        assert_eq!(form.count, "16 computers selected");

        // An older service asks every connected device: no choice is offered.
        s.context_save_with = false;
        assert!(save_form(&s, &[mac], "windows").is_none());
        assert_eq!(
            line(&s, "Late calls", &[mac]),
            Ok("context save Late calls".into())
        );

        s.displays.clear();
        s.audio.clear();
        s.peers[0].placement = None;
        s.context_save_with = true;
        let form = save_form(&s, &[], "windows").unwrap();
        assert_eq!((form.here.as_str(), form.note), ("Nothing set", None));
    }

    /// The tray's Contexts submenu: a check per context, the active one
    /// ticked, that switches to it; then the save item. Nothing switches
    /// while an operation waits.
    #[test]
    fn the_tray_switches_contexts_and_opens_the_save_field() {
        let mut s = with_contexts();
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let entries = submenu(&menu, "Contexts");
        assert_eq!(
            entries[0],
            MenuEntry::Check {
                label: "Work".into(),
                checked: true,
                action: run(Command::ContextSwitch(CTX.into())),
            }
        );
        assert_eq!(
            line_of(find(entries, "Gaming")),
            Some(format!("context switch {CTX2}"))
        );
        assert_eq!(
            entries.last(),
            Some(&MenuEntry::Item {
                label: SAVE_CONTEXT.into(),
                action: Some(TrayAction::SaveContext),
            })
        );
        s.context_busy = true;
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        assert!(matches!(
            find(submenu(&menu, "Contexts"), "Gaming"),
            Some(MenuEntry::Check { action: None, .. })
        ));
        s.contexts.clear();
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let entries = submenu(&menu, "Contexts");
        assert_eq!(entries[0], item("No contexts yet", None));
        assert!(find(entries, SAVE_CONTEXT).is_some());
    }

    fn listener(peer: u8, source: AudioSource, state: &str) -> AudioInfo {
        AudioInfo {
            role: AudioRole::Listener,
            peer: DeviceId([peer; 32]),
            source,
            state: state.into(),
            config: None,
            volume: 100,
            muted: false,
            to: Destination::Speakers,
            stats: vec!["received 10".into()],
        }
    }

    /// The sound of a device that plays here at 70%.
    pub(crate) fn playing(peer: DeviceId) -> AudioInfo {
        AudioInfo {
            peer,
            volume: 70,
            ..listener(0, AudioSource::System, "running")
        }
    }

    /// The "Sound and camera" page: a row for the sound and the microphone of each paired
    /// device, online first, with its state in plain words, volume steps of
    /// 10, mute and the destination, each the console line it sends.
    #[test]
    fn sound_rows_show_each_listen_and_send_its_lines() {
        let mut s = snapshot(vec![
            peer(LINUX, "Linux workstation", false),
            peer(MAC, "MacBook Pro", true),
        ]);
        s.running.audio = true;
        let mut playing = listener(MAC, AudioSource::System, "running");
        playing.volume = 45;
        let looped = "waiting (would make a loop: MacBook Pro hears this device's microphone)";
        s.audio = vec![
            playing,
            listener(MAC, AudioSource::Microphone, looped),
            listener(LINUX, AudioSource::System, "waiting (not connected)"),
        ];
        let rows = sound_rows(&s);
        let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "MacBook Pro's sound",
                "MacBook Pro's microphone",
                "Linux workstation's sound",
                "Linux workstation's microphone"
            ]
        );
        let states: Vec<Option<&str>> = rows.iter().map(|r| r.state.as_deref()).collect();
        assert_eq!(
            states,
            [
                Some("Playing"),
                Some("Would make a loop: MacBook Pro hears this device's microphone"),
                Some("Waiting: not connected"),
                None
            ]
        );
        // Counters only while it plays.
        assert_eq!(rows[0].stats, ["received 10"]);
        assert!(rows[1].stats.is_empty());
        let full = DeviceId([MAC; 32]).to_string();
        let sound = &rows[0];
        let lines = [
            (sound.toggle(), format!("unlisten {full} audio")),
            (
                Command::Volume {
                    peer: sound.peer,
                    source: sound.source,
                    volume: 40,
                },
                format!("volume {full} audio 40"),
            ),
            (sound.mute(), format!("mute {full} audio")),
            (
                sound.play_on(Destination::VirtualMicrophone),
                format!("listen {full} audio virtual-mic"),
            ),
            (
                rows[3].toggle(),
                format!("listen {} microphone", DeviceId([LINUX; 32])),
            ),
        ];
        for (command, line) in lines {
            assert_eq!(command.line(), line);
        }
        assert_eq!((volume_step(100, true), volume_step(0, false)), (100, 0));
        assert_eq!((volume_step(50, false), volume_step(50, true)), (40, 60));
        assert_eq!(
            rows.iter().map(|r| r.echo).collect::<Vec<_>>(),
            [false, true, false, false]
        );

        // "Play on" only where a virtual microphone can exist; locked with
        // the reason while it is not ready.
        assert!(rows.iter().all(|r| r.play_on.is_none()));
        s.virtual_microphone = VirtualMicrophone::NotInstalled;
        let reason = sound_rows(&s)[0].play_on.clone();
        assert_eq!(
            reason,
            Some(Some("The virtual microphone is not installed".into()))
        );
        s.virtual_microphone = VirtualMicrophone::Ready;
        assert_eq!(sound_rows(&s)[0].play_on, Some(None));
        // Without an audio host nothing can be switched.
        s.running.audio = false;
        assert!(sound_rows(&s).iter().all(|r| r.locked));
    }

    /// The lock screen service's row (D85): on Windows only, and nothing to
    /// click while Windows asks for an administrator.
    #[test]
    fn the_lock_screen_row_offers_install_update_and_remove_on_windows() {
        use Change::*;
        let mut service = LockScreenService::default();
        let row = |s: &LockScreenService| lock_screen_row(s, "windows").unwrap();
        assert_eq!(row(&service).actions, [(Install, true)]);
        service.installed = Some(lock_screen::VERSION.into());
        assert_eq!(row(&service).actions, [(Remove, true)]);
        service.installed = Some("0".into());
        service.busy = true;
        assert_eq!(row(&service).actions, [(Update, false), (Remove, false)]);
        assert!(lock_screen_row(&service, "macos").is_none());
        assert!(lock_screen_row(&service, "linux").is_none());
    }

    /// The macOS plug-in's row: Install, Update when the versions differ,
    /// Remove when installed (D56); a failed or cancelled prompt says why.
    #[test]
    fn the_virtual_microphone_row_offers_install_update_and_remove_on_macos() {
        use Change::*;
        let version = |v: &str| Some(v.to_string());
        let ready = VirtualMicrophone::Ready;
        let missing = VirtualMicrophone::NotInstalled;
        let row =
            |plugin: &MicrophonePlugIn, status| microphone_row(plugin, status, "macos").unwrap();
        let mut plugin = MicrophonePlugIn {
            bundled: version("1.2.3"),
            ..MicrophonePlugIn::default()
        };
        assert_eq!(row(&plugin, &missing).actions, [(Install, true)]);
        assert!(
            row(&plugin, &missing)
                .detail
                .contains("macOS asks for an administrator")
        );

        plugin.installed = version("1.2.3");
        let same = row(&plugin, &ready);
        assert_eq!(same.actions, [(Remove, true)]);
        assert_eq!(same.detail, "Installed, version 1.2.3.");
        // On disk but without a device in the HAL: macOS did not load it.
        assert_eq!(
            row(&plugin, &missing).detail,
            "Installed, version 1.2.3, but macOS has not loaded it."
        );

        plugin.installed = version("1.2.2");
        let older = row(&plugin, &ready);
        assert_eq!(older.actions, [(Update, true), (Remove, true)]);
        assert_eq!(
            older.detail,
            "Installed, version 1.2.2. This app carries version 1.2.3."
        );

        // A development build carries none: it can only remove one.
        plugin.bundled = None;
        assert_eq!(row(&plugin, &ready).actions, [(Remove, true)]);
        plugin.installed = None;
        let none = row(&plugin, &missing);
        assert!(none.actions.is_empty());
        assert_eq!(
            none.detail,
            "This copy of the app carries no plug-in to install."
        );

        // While the prompt is open nothing can be clicked; its answer shows.
        plugin.bundled = version("1.2.3");
        plugin.busy = true;
        let busy = row(&plugin, &missing);
        assert_eq!(busy.actions, [(Install, false)]);
        assert!(
            busy.detail
                .ends_with("Waiting for the administrator prompt.")
        );
        plugin.busy = false;
        plugin.error = Some("Cancelled.".into());
        assert!(row(&plugin, &missing).detail.ends_with(" Cancelled."));

        // Only on macOS.
        assert!(microphone_row(&plugin, &missing, "windows").is_none());
        assert!(microphone_row(&plugin, &missing, "linux").is_none());

        // The page asks for the service's state for a while after a change.
        let now = std::time::Instant::now();
        assert!(!microphone_settling(&plugin, now));
        plugin.settle_until = Some(now + std::time::Duration::from_secs(10));
        assert!(microphone_settling(&plugin, now));
        assert!(!microphone_settling(
            &plugin,
            now + std::time::Duration::from_secs(10)
        ));
    }

    /// The states the node gives, in the words of the "Sound and camera" page.
    #[test]
    fn sound_states_are_plain_words() {
        let cases = [
            ("running", "Playing"),
            ("waiting (refused: not allowed)", "Refused: not allowed"),
            (
                "waiting (refused: it would make a loop)",
                "Refused: it would make a loop",
            ),
            (
                "waiting (the peer's version cannot stream audio)",
                "The peer's version cannot stream audio",
            ),
            (
                "waiting (no more data from the peer)",
                "Waiting: no more data from the peer",
            ),
        ];
        for (state, words) in cases {
            assert_eq!(sound_state(state), words);
        }
    }

    /// "Heard by peers" and "This device".
    #[test]
    fn the_sound_page_says_who_hears_this_device_and_what_it_can_do() {
        let mut mac = peer(MAC, "MacBook Pro", true);
        mac.peer.allow_audio = true;
        let mut s = snapshot(vec![mac]);
        s.running.audio = true;
        s.audio_capture = vec![AudioSource::Microphone];
        s.audio.push(AudioInfo {
            role: AudioRole::Source,
            ..listener(MAC, AudioSource::Microphone, "running")
        });
        s.audio_outputs = vec![wsf_core::control::AudioOutputInfo {
            to: Destination::Speakers,
            gaps: 3,
        }];
        let heard = heard_rows(&s, &s.peers[0], "windows");
        let titles: Vec<(&str, bool, bool)> = heard
            .iter()
            .map(|r| (r.title.as_str(), r.permission.on, r.permission.locked))
            .collect();
        assert_eq!(
            titles,
            [
                ("Allow this PC's sound", true, true),
                ("Allow this PC's microphone", false, false),
                ("Allow this PC's camera", false, true)
            ]
        );
        assert_eq!(heard[0].detail, "This device cannot capture its sound");
        assert!(!heard[0].live);
        assert_eq!(
            (heard[1].detail.as_str(), heard[1].live),
            ("Live · MacBook Pro hears this PC's microphone", true)
        );
        let counters = sound_counters(&s);
        assert_eq!(counters.len(), 1);
        assert_eq!(counters[0].0, "To MacBook Pro: microphone");
        assert!(counters[0].1.ends_with("received 10"));
        let abilities = sound_abilities(&s, "windows");
        let value = |title: &str| {
            let found = abilities.iter().find(|(t, _)| t == title);
            found.map(|(_, v)| v.as_str())
        };
        assert_eq!(value("Plays sound of peers"), Some("Yes"));
        assert_eq!(
            value("Offers its sound"),
            Some("No: this PC cannot leave out what Workstation Fabric plays")
        );
        assert_eq!(value("Offers its microphone"), Some("Yes"));
        assert_eq!(
            value("Virtual microphone"),
            Some("Not available: not available on this device")
        );
        assert_eq!(value("Speakers"), Some("Open, 3 gaps"));
        assert!(sound_running(&s));
    }

    /// The camera of a device used here, and this device's camera used there.
    #[test]
    fn the_camera_rows_say_what_is_on_and_why_not() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "Mac", true), peer(LINUX, "Linux", true)]);
        let camera = |role, state: &str| DisplayInfo {
            role,
            target: DisplayTarget::Camera,
            screen: None,
            state: state.into(),
            ..virtual_display(id, screen(0))
        };
        let row = |s: &Snapshot, os| {
            let row = camera_row(s, &s.peers[0], os);
            let tray = tray_menu(ServiceView::Connected(s), os);
            let tray = line_of(find(submenu(&tray, "Mac ·"), "Use its camera here"));
            // The tray offers what the switch does.
            assert_eq!(tray, (!row.locked).then(|| row.toggle().line()));
            (row.on, row.locked, row.detail, row.note.is_some())
        };
        // Nothing here takes a camera, as on Linux; then OBS is missing.
        let missing = "This PC cannot use cameras of peers";
        assert_eq!(row(&s, "linux"), (false, true, missing.into(), false));
        assert_eq!(camera_setup(&s, "linux"), None);
        s.virtual_camera = VirtualCameraState::NotInstalled;
        let needs = "Needs OBS Studio, see below";
        assert_eq!(row(&s, "windows"), (false, true, needs.into(), false));
        let extension = "camera extension";
        assert!(!camera_setup(&s, "windows").unwrap().contains(extension));
        assert!(camera_setup(&s, "macos").unwrap().contains(extension));

        s.virtual_camera = VirtualCameraState::Ready;
        assert_eq!(camera_setup(&s, "macos"), None);
        assert_eq!(row(&s, "windows"), (false, false, "Off".into(), true));
        assert_eq!(row(&s, "macos"), (false, false, "Off".into(), false));
        for (state, words) in [
            ("running", "On. Choose OBS Virtual Camera in your call app"),
            ("opening", "Starting"),
            (
                "waiting (refused: its privacy settings block the camera, or its screen asks about it)",
                "Refused: its privacy settings block the camera, or its screen asks about it",
            ),
            (
                "waiting (the peer's version cannot share its camera)",
                "The peer's version cannot share its camera",
            ),
        ] {
            s.displays = vec![camera(DisplayRole::Viewer, state)];
            assert_eq!(row(&s, "macos"), (true, false, words.into(), false));
        }
        // It can be turned off after OBS is gone. The other device's is off.
        s.virtual_camera = VirtualCameraState::NotInstalled;
        assert!(!camera_row(&s, &s.peers[0], "windows").locked);
        assert!(!camera_row(&s, &s.peers[1], "windows").on);

        let there = |s: &Snapshot| {
            let rows = heard_rows(s, &s.peers[0], "windows").into_iter();
            let mut rows = rows.filter(|r| r.permission.what == Capability::Camera);
            let row = rows.next().unwrap();
            (row.detail, row.live)
        };
        let cannot = "This device cannot share a camera";
        assert_eq!(there(&s), (cannot.into(), false));
        s.running.camera = true;
        assert_eq!(there(&s), ("Off for this device".into(), false));
        s.peers[0].peer.allow_camera = true;
        assert_eq!(there(&s), ("Allowed".into(), false));
        s.displays = vec![camera(DisplayRole::Source, "running")];
        assert_eq!(there(&s), ("In use now".into(), true));
        let activity = activity_rows(&s, &s.peers[0], "windows");
        assert_eq!(
            (activity[0].title.as_str(), activity[0].warn),
            ("Uses this PC's camera", true)
        );
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let entry = find(submenu(&menu, "Mac ·"), "May use this PC's camera");
        assert_eq!(line_of(entry), Some(format!("deny {id} camera")));
    }

    /// The top of the tray says who sees and hears this computer now, and only
    /// that: a permission, a stream that waits and what comes from there do not
    /// count. Its commands only take access away, from the device they name.
    #[test]
    fn the_tray_names_who_gets_the_camera_and_microphone() {
        let mac = DeviceId([MAC; 32]);
        let twin = DeviceId([0xab; 32]);
        let mut s = snapshot(vec![
            peer(MAC, "Mac", true),
            peer(0xab, "Mac", true),
            peer(LINUX, "Box", true),
        ]);
        for p in &mut s.peers {
            (p.peer.allow_camera, p.peer.allow_microphone) = (true, true);
        }
        let camera = |peer, role, state: &str| DisplayInfo {
            role,
            target: DisplayTarget::Camera,
            screen: None,
            state: state.into(),
            ..virtual_display(peer, screen(0))
        };
        let sound = |byte, source, role, state: &str| AudioInfo {
            role,
            ..listener(byte, source, state)
        };
        use AudioSource::{Microphone, System};
        use DisplayRole::{Source, Viewer};
        // What stands between the header and the first device, with its lines.
        let live = |s: &Snapshot| -> Vec<(String, Vec<String>)> {
            let menu = tray_menu(ServiceView::Connected(s), "windows");
            let first = ["Mac", "Box"].map(|n| format!("{n} "));
            let device = |e: &MenuEntry| {
                matches!(e, MenuEntry::Submenu { label, .. }
                    if first.iter().any(|n| label.starts_with(n)))
            };
            let entries = menu.into_iter().skip(1).take_while(|e| !device(e));
            let submenu = entries.filter_map(|e| match e {
                MenuEntry::Submenu { label, entries } => Some((label, entries)),
                _ => None,
            });
            let lines = |entries: Vec<MenuEntry>| {
                assert_eq!(
                    entries[0],
                    item("Access stays off until you allow it again.", None)
                );
                let lines = entries.iter().skip(1);
                lines.map(|e| line_of(Some(e)).unwrap()).collect()
            };
            submenu.map(|(label, e)| (label, lines(e))).collect()
        };

        for state in ["opening", "waiting (refused: not allowed)", "ending"] {
            s.displays = vec![camera(mac, Source, state)];
            s.audio = vec![sound(MAC, Microphone, AudioRole::Source, state)];
            assert!(live(&s).is_empty(), "{state}");
        }
        s.displays = vec![camera(mac, Viewer, "running")];
        s.audio = vec![
            sound(MAC, Microphone, AudioRole::Listener, "running"),
            sound(MAC, System, AudioRole::Source, "running"),
        ];
        assert!(live(&s).is_empty(), "what comes from there, and the sound");

        s.displays.push(camera(twin, Source, "running"));
        s.audio
            .push(sound(0xab, Microphone, AudioRole::Source, "running"));
        s.audio
            .push(sound(LINUX, Microphone, AudioRole::Source, "running"));
        s.transfers = vec![transfer(
            1,
            Direction::Outgoing,
            "a.mov",
            TransferState::Running,
        )];
        let (dot, tip) = (true, tray_status(ServiceView::Connected(&s)));
        assert_eq!(tip.1, dot, "the dot stays that of a transfer");
        let label = peer_label(&s, &s.peers[1]);
        assert_ne!(label, "Mac", "told from the other one");
        let linux = DeviceId([LINUX; 32]);
        assert_eq!(
            live(&s),
            [
                (
                    "Microphone live to Box".to_string(),
                    vec![format!("deny {linux} microphone")]
                ),
                (
                    format!("Camera and microphone live to {label}"),
                    vec![
                        format!("deny {twin} camera"),
                        format!("deny {twin} microphone")
                    ]
                ),
            ]
        );
        // One ended: the other one stays.
        s.audio.clear();
        let camera_only = format!("Camera live to {label}");
        assert_eq!(
            live(&s),
            [(camera_only, vec![format!("deny {twin} camera")])]
        );

        // Nothing is said that is not known.
        for view in [ServiceView::Stopped, ServiceView::Connecting] {
            let menu = tray_menu(view, "windows");
            assert!(!menu.iter().any(|e| matches!(e, MenuEntry::Submenu { .. })));
        }
    }

    #[test]
    fn tray_checks_show_and_flip_each_permission() {
        let mut mac = peer(MAC, "MacBook Pro", true);
        mac.peer.allow_control = true;
        mac.peer.allow_clipboard = true;
        let s = snapshot(vec![mac]);
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let entries = submenu(&menu, "MacBook Pro · 2.7 ms");
        let full = DeviceId([MAC; 32]).to_string();
        let checked = |label| match find(entries, label) {
            Some(MenuEntry::Check { checked, .. }) => *checked,
            other => panic!("{label}: {other:?}"),
        };
        assert!(checked("May control this PC"));
        assert!(!checked("May view its screens"));
        assert!(!checked("May add virtual displays"));
        assert!(checked("Share the clipboard"));
        assert_eq!(
            line_of(find(entries, "May control this PC")),
            Some(format!("deny {full} control"))
        );
        assert_eq!(
            line_of(find(entries, "May view its screens")),
            Some(format!("allow {full} view"))
        );
        assert_eq!(
            line_of(find(entries, "Share the clipboard")),
            Some(format!("deny {full} clipboard"))
        );
        assert_eq!(
            line_of(find(entries, "Stay awake together")),
            Some(format!("allow {full} awake"))
        );
        // The clipboard permission appears once, in the main group.
        assert!(find(entries, "May share the clipboard").is_none());
        let mac_menu = tray_menu(ServiceView::Connected(&s), "macos");
        assert!(find(submenu(&mac_menu, "MacBook"), "May control this Mac").is_some());

        // Its sound plays here; it may hear this microphone, not this sound.
        let mut heard = s.clone();
        heard.running.audio = true;
        heard.audio_capture = vec![AudioSource::System, AudioSource::Microphone];
        heard.peers[0].peer.allow_microphone = true;
        heard.audio.push(AudioInfo {
            role: AudioRole::Listener,
            peer: DeviceId([MAC; 32]),
            source: AudioSource::System,
            state: "running".into(),
            config: None,
            volume: 100,
            muted: false,
            to: Destination::Speakers,
            stats: Vec::new(),
        });
        let menu = tray_menu(ServiceView::Connected(&heard), "windows");
        let entries = submenu(&menu, "MacBook Pro");
        let lines = [
            ("May hear this PC's sound", format!("allow {full} audio")),
            (
                "May hear this PC's microphone",
                format!("deny {full} microphone"),
            ),
            ("Play its sound here", format!("unlisten {full} audio")),
            (
                "Play its microphone here",
                format!("listen {full} microphone"),
            ),
        ];
        for (label, line) in lines {
            assert_eq!(line_of(find(entries, label)), Some(line), "{label}");
        }
        // A sound that plays has its volume submenu; one that does not, none.
        let volume = submenu(entries, "Its sound: volume 100");
        let muted = line_of(find(volume, "Muted"));
        assert_eq!(muted, Some(format!("mute {full} audio")));
        let half = line_of(find(volume, "Volume 50"));
        assert_eq!(half, Some(format!("volume {full} audio 50")));
        let full_volume = find(volume, "Volume 100");
        assert!(matches!(
            full_volume,
            Some(MenuEntry::Check { checked: true, .. })
        ));
        let microphone = |e: &MenuEntry| matches!(e, MenuEntry::Submenu { label, .. } if label.starts_with("Its microphone"));
        assert!(!entries.iter().any(microphone));
        let rows = permission_rows(&heard, &heard.peers[0], "windows");
        let hear = |what| rows.iter().find(|r| r.what == what).unwrap();
        assert!(!hear(Capability::Audio).on && hear(Capability::Microphone).on);
        assert_eq!(hear(Capability::Audio).title, "Hear this PC's sound");
        assert_eq!(
            hear(Capability::Microphone)
                .toggle(DeviceId([MAC; 32]))
                .line(),
            format!("deny {full} microphone")
        );
        let (on, locked, command) = sound_switch(&heard, &heard.peers[0], AudioSource::System);
        assert!(on && !locked);
        assert_eq!(command.line(), format!("unlisten {full} audio"));
        heard.audio.clear();
        let (on, _, command) = sound_switch(&heard, &heard.peers[0], AudioSource::System);
        assert!(!on);
        assert_eq!(command.line(), format!("listen {full} audio"));

        // Control needs local capture; Stop does not.
        assert_eq!(
            line_of(find(entries, "Control")),
            Some(format!("control {full}"))
        );
        let mut s = s.clone();
        s.running.capture = false;
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let entries = submenu(&menu, "MacBook Pro");
        assert!(find(entries, "Control").is_none());
        assert_eq!(
            find(entries, CONTROL_NEEDS_CAPTURE),
            Some(&MenuEntry::Item {
                label: CONTROL_NEEDS_CAPTURE.into(),
                action: None
            })
        );
        s.ownership = OwnershipInfo::Controlling {
            peer: DeviceId([MAC; 32]),
        };
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        assert_eq!(
            line_of(find(submenu(&menu, "MacBook Pro"), "Stop controlling")),
            Some("stop".into())
        );
    }

    #[test]
    fn show_on_monitor_needs_a_viewer_and_an_online_device() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "Mac", true), peer(0xbb, "Linux box", false)]);
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let mac = submenu(&menu, "Mac ·");
        assert_eq!(
            line_of(find(mac, "Show on monitor 2")),
            Some(format!("view {id} on 2"))
        );
        assert!(find(mac, "Show on monitor 1").is_some());
        let linux = submenu(&menu, "Linux box · offline");
        assert!(find(linux, "Show on monitor 1").is_none());
        // Offline: Control is shown but does nothing.
        assert_eq!(
            find(linux, "Control"),
            Some(&MenuEntry::Item {
                label: "Control".into(),
                action: None
            })
        );

        s.running.display_viewer = false;
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        assert!(find(submenu(&menu, "Mac ·"), "Show on monitor 1").is_none());
    }

    #[test]
    fn a_monitor_showing_the_device_offers_stop_instead() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        s.displays.push(DisplayInfo {
            role: DisplayRole::Viewer,
            peer: id,
            target: DisplayTarget::Virtual(DisplayMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 60_000,
                scale_milli: 1000,
            }),
            screen: Some(screen(2560)),
            state: "running".into(),
            config: None,
            stats: Vec::new(),
        });
        s.ownership = OwnershipInfo::Controlling { peer: id };
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let mac = submenu(&menu, "Mac ·");
        assert_eq!(
            line_of(find(mac, "Stop showing on monitor 2")),
            Some("unview 2".into())
        );
        assert!(find(mac, "Show on monitor 2").is_none());
        assert!(find(mac, "Show on monitor 1").is_some());
        assert_eq!(line_of(find(mac, "Stop controlling")), Some("stop".into()));
        assert!(find(mac, "Control").is_none());
    }

    #[test]
    fn header_counts_online_devices_and_release_names_the_controller() {
        let mut s = snapshot(vec![
            peer(MAC, "Mac", true),
            peer(0xbb, "Linux box", false),
            peer(0xcc, "Laptop", true),
        ]);
        assert_eq!(online_count(&s), 2);
        s.ownership = OwnershipInfo::ControlledBy {
            peer: DeviceId([0xcc; 32]),
        };
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        assert_eq!(
            menu[0],
            MenuEntry::Item {
                label: "Workstation Fabric · 2 devices online".into(),
                action: None
            }
        );
        assert_eq!(
            line_of(find(&menu, "Release control by Laptop")),
            Some("release".into())
        );
        // Everyone who controls this PC is named, not only the first.
        s.also_controlling = vec![DeviceId([MAC; 32])];
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        assert!(find(&menu, "Release control by Laptop and Mac").is_some());
        s.also_controlling.push(DeviceId([0xbb; 32]));
        assert_eq!(controllers_words(&s), "Laptop, Mac and Linux box");
        s.also_controlling.clear();
        s.peers.truncate(1);
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        assert_eq!(
            menu[0],
            MenuEntry::Item {
                label: "Workstation Fabric · 1 device online".into(),
                action: None
            }
        );
        let stopped = tray_menu(ServiceView::Stopped, "macos");
        assert_eq!(
            stopped[0],
            MenuEntry::Item {
                label: "Workstation Fabric · service stopped".into(),
                action: None
            }
        );
        assert!(find(&stopped, "Take input back: Control+Option+Shift+F12").is_some());
        let connecting = tray_menu(ServiceView::Connecting, "windows");
        assert_eq!(
            connecting[0],
            MenuEntry::Item {
                label: "Workstation Fabric · connecting…".into(),
                action: None
            }
        );
        assert_eq!(
            find(&stopped, "Quit"),
            Some(&MenuEntry::Item {
                label: "Quit".into(),
                action: Some(TrayAction::Quit)
            })
        );
    }

    #[test]
    fn labels_order_and_codes() {
        let online = peer(MAC, "MacBook Pro", true);
        let mut offline = peer(0xbb, "Linux box", false);
        assert_eq!(peer_status(&online), "Connected · 2.7 ms");
        assert_eq!(peer_status(&offline), "Offline · last 192.168.1.5:47800");
        offline.peer.addrs.clear();
        assert_eq!(peer_status(&offline), "Offline");
        let twins = snapshot(vec![online.clone(), peer(0xbb, "MacBook Pro", true)]);
        let labels = twins.peers.iter().map(|p| peer_label(&twins, p));
        let labels: Vec<String> = labels.collect();
        assert_ne!(labels[0], labels[1], "two devices with one name");
        assert_eq!(
            peer_label(&snapshot(vec![online.clone()]), &online),
            "MacBook Pro"
        );

        let s = snapshot(vec![
            peer(0xbb, "zeta", false),
            peer(0xcc, "Alpha", false),
            peer(0xdd, "omega", true),
        ]);
        let names: Vec<&str> = paired_in_order(&s)
            .iter()
            .map(|p| p.peer.name.as_str())
            .collect();
        assert_eq!(names, ["omega", "Alpha", "zeta"]);

        assert_eq!(
            code_groups("042 917"),
            [vec!['0', '4', '2'], vec!['9', '1', '7']]
        );
        assert_eq!(
            code_groups("418207"),
            [vec!['4', '1', '8'], vec!['2', '0', '7']]
        );
        assert_eq!(countdown(102), "1:42");
        assert_eq!(countdown(9), "0:09");
        assert_eq!(date_label(1_797_379_200), "16 Dec 2026");
        assert_eq!(date_label(0), "1 Jan 1970");
        assert_eq!(platform_label("macos/aarch64 wayland"), "macOS");
    }

    #[test]
    fn discovered_list_leaves_out_paired_devices_and_this_one() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        let found = |id: u8, name: &str, paired: bool| DiscoveredPeer {
            id: DeviceId([id; 32]),
            name: name.into(),
            addrs: Vec::new(),
            pairing_open: false,
            paired,
        };
        s.discovered = vec![
            found(MAC, "Mac", false),
            found(1, "Desktop PC", false),
            found(0xee, "Living-room PC", false),
            found(0xef, "Old laptop", true),
        ];
        let names: Vec<&str> = unpaired_discovered(&s)
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(names, ["Living-room PC"]);
    }

    #[test]
    fn settings_show_the_saved_value_and_flag_a_pending_restart() {
        let mut s = snapshot(Vec::new());
        s.saved = ServiceSettings {
            kvm: true,
            inject: false,
            discovery: true,
            notices: true,
            shared_control: false,
        };
        s.settings = ServiceSettings {
            kvm: false,
            inject: false,
            discovery: true,
            notices: true,
            shared_control: false,
        };
        let rows = settings_rows(&s, "windows");
        let (kvm, inject, discovery) = (&rows[0], &rows[1], &rows[2]);
        assert!(kvm.on && kvm.restart);
        assert_eq!(kvm.toggle().line(), "settings kvm off");
        // "Never let peers control" is on when injection is off.
        assert!(inject.on && !inject.restart);
        assert_eq!(inject.toggle().line(), "settings inject on");
        assert!(discovery.on && !discovery.restart);
        assert_eq!(discovery.toggle().line(), "settings discovery off");
        assert!(rows[3].on && !rows[3].restart);
        assert_eq!(rows[3].toggle().line(), "settings notices off");
        // Off at first.
        assert!(!rows[4].on && !rows[4].restart);
        assert_eq!(rows[4].toggle().line(), "settings shared-control on");
    }

    #[test]
    fn virtual_displays_are_locked_without_a_display_host() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        s.running.display_host = false;
        let rows = permission_rows(&s, &s.peers[0], "windows");
        let extend = rows.iter().find(|r| r.what == Capability::Extend).unwrap();
        assert!(extend.locked);
        assert_eq!(extend.detail, "This device cannot create virtual displays");
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let entry = find(submenu(&menu, "Mac ·"), "May add virtual displays");
        assert!(matches!(entry, Some(MenuEntry::Check { action: None, .. })));
        // So is hearing a sound this device cannot capture, and playing one
        // without an audio host.
        let microphone = rows.iter().find(|r| r.what == Capability::Microphone);
        let microphone = microphone.unwrap();
        assert!(microphone.locked);
        assert_eq!(
            microphone.detail,
            "This device cannot capture its microphone"
        );
        for label in [
            "May hear this PC's sound",
            "May hear this PC's microphone",
            "Play its sound here",
        ] {
            let entry = find(submenu(&menu, "Mac ·"), label);
            assert!(
                matches!(entry, Some(MenuEntry::Check { action: None, .. })),
                "{label}"
            );
        }
    }

    #[test]
    fn last_ping_is_the_newest_line_for_that_device() {
        let id = DeviceId([MAC; 32]);
        let other = DeviceId([0xbb; 32]);
        let line = |text: String| EventLine {
            time_ms: 0,
            kind: wsf_core::control::LineKind::Network,
            text,
        };
        let lines = vec![
            line(format!("ping {} min/avg/max 1.00/2.00/3.00 ms", id.short())),
            line(format!("pong {} seq 1 2.10 ms", id.short())),
            line(format!("ping {} min/avg/max 2.00/2.50/3.00 ms", id.short())),
            line(format!(
                "ping {} min/avg/max 9.00/9.00/9.00 ms",
                other.short()
            )),
        ];
        assert_eq!(
            last_ping(&lines, &id),
            Some(format!("ping {} min/avg/max 2.00/2.50/3.00 ms", id.short()).as_str())
        );
        assert_eq!(last_ping(&lines[..2], &other), None);
        assert_eq!(
            ping_summary(&lines[2].text),
            "Last ping: 2.00 / 2.50 / 3.00 ms (min / avg / max)"
        );
        assert_eq!(
            ping_summary("ping failed: timed out"),
            "ping failed: timed out"
        );
    }

    fn mac_screen() -> ScreenInfo {
        ScreenInfo {
            x: 0,
            y: 0,
            width: 1512,
            height: 982,
            scale_milli: 1000,
            primary: true,
        }
    }

    fn virtual_display(peer: DeviceId, on: ScreenInfo) -> DisplayInfo {
        DisplayInfo {
            role: DisplayRole::Viewer,
            peer,
            target: DisplayTarget::Virtual(DisplayMode {
                width: 2560,
                height: 1440,
                refresh_mhz: 60_000,
                scale_milli: 1000,
            }),
            screen: Some(on),
            state: "running".into(),
            config: None,
            stats: Vec::new(),
        }
    }

    #[test]
    fn canvas_draws_monitors_to_scale_and_a_placed_device_beside_its_edge() {
        let id = DeviceId([MAC; 32]);
        let mut mac = peer(MAC, "Mac", true);
        mac.placement = Some(Side::Right);
        let mut s = snapshot(vec![mac, peer(0xbb, "Unplaced", true)]);
        s.peer_screens = vec![PeerScreens {
            peer: id,
            screens: vec![mac_screen()],
        }];
        s.displays.push(virtual_display(id, screen(2560)));
        let c = canvas(&s, 800.0, 240.0);
        let [one, two] = &c.monitors[..] else {
            panic!("two monitors");
        };
        let close = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert_eq!((one.number, one.main, two.main), (1, true, false));
        assert_eq!(one.size, "2560×1440 · 100 %");
        assert!(close(one.rect.w, two.rect.w) && close(one.rect.right(), two.rect.x));
        assert!(close(one.rect.w / one.rect.h, 2560.0 / 1440.0));
        assert_eq!(one.shows, None);
        assert_eq!(
            two.shows.as_deref(),
            Some("Mac, virtual display 2560×1440 at 60 Hz · move in to control")
        );
        // Only the placed device, right of monitor 2, centred on the
        // monitors and at the scale of its own screen.
        let [p] = &c.peers[..] else {
            panic!("one placed device");
        };
        assert_eq!(
            (p.side, p.screen.as_deref()),
            (Side::Right, Some("1512×982"))
        );
        assert!(p.rect.x > two.rect.right());
        assert!(close(
            p.rect.y + p.rect.h / 2.0,
            one.rect.y + one.rect.h / 2.0
        ));
        assert!(close(p.rect.w / one.rect.w, 1512.0 / 2560.0));
        for r in c.monitors.iter().map(|m| m.rect).chain([p.rect]) {
            assert!(r.x >= 0.0 && r.y >= 0.0 && r.right() <= 800.0 && r.bottom() <= 240.0);
        }
        assert_eq!(
            placement_options(&s.peers[0])
                .iter()
                .map(|o| (o.label, o.on, o.command.line()))
                .collect::<Vec<_>>()[1..],
            [
                ("Right", true, format!("place {id} right")),
                ("Above", false, format!("place {id} above")),
                ("Below", false, format!("place {id} below")),
                ("Nowhere", false, format!("unplace {id}")),
            ]
        );
    }

    #[test]
    fn pointer_sentence_names_the_edge_and_the_picture() {
        let id = DeviceId([MAC; 32]);
        let mut mac = peer(MAC, "MacBook Pro", true);
        mac.placement = Some(Side::Left);
        let mut s = snapshot(vec![mac]);
        s.displays.push(virtual_display(id, screen(2560)));
        assert_eq!(
            pointer_sentence(&s, &s.peers[0], "windows"),
            "From monitor 1, past the left edge, into MacBook Pro's own screen. \
             From monitor 1 to the right, into MacBook Pro's picture on monitor 2. \
             Out again the same way."
        );
        s.peers[0].placement = Some(Side::Above);
        s.displays.clear();
        assert_eq!(
            pointer_sentence(&s, &s.peers[0], "windows"),
            "From monitors 1 and 2, past the top edge, into MacBook Pro's own screen. \
             Out again the same way."
        );
        s.peers[0].placement = None;
        assert_eq!(
            pointer_sentence(&s, &s.peers[0], "macos"),
            "MacBook Pro sits nowhere and no monitor here shows it: the pointer stays on this Mac."
        );
    }

    /// The service finds the monitor of a display by its place. So does the
    /// app, or the display could not be stopped here after its monitor became
    /// the main one or got another scale.
    #[test]
    fn a_display_stays_on_its_monitor_when_the_scale_or_the_main_one_changes() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "MacBook Pro", true)]);
        s.displays.push(virtual_display(id, screen(2560)));
        let told = |s: &Snapshot| {
            let row = shown_here(s).remove(0);
            (row.title, row.stop, crossing_caption(s, "windows"))
        };
        let before = told(&s);
        assert_eq!(before.1, Some(Command::Unview(2)));
        let shows = |s: &Snapshot| {
            let monitors = canvas(s, 800., 240.).monitors;
            monitors.into_iter().map(|m| (m.shows, m.shown)).collect()
        };
        let drawn: Vec<_> = shows(&s);
        assert!(drawn[0].0.is_none() && drawn[1].0.is_some());
        s.local_screens[0].primary = false;
        s.local_screens[1].primary = true;
        s.local_screens[1].scale_milli = 1250;
        assert_eq!(told(&s), before);
        assert_eq!(shows(&s), drawn);
    }

    #[test]
    fn a_device_without_monitors_has_no_edges_to_cross() {
        let mut s = placed_two();
        s.local_screens.clear();
        assert_eq!(
            crossing_caption(&s, "windows"),
            "This PC reported no monitors."
        );
    }

    /// Two devices beside this one, the first also on monitor 2.
    fn placed_two() -> Snapshot {
        let mut mac = peer(MAC, "MacBook Pro", true);
        mac.placement = Some(Side::Left);
        let mut linux = peer(LINUX, "Workstation", true);
        linux.placement = Some(Side::Above);
        let mut s = snapshot(vec![mac, linux]);
        s.displays
            .push(virtual_display(DeviceId([MAC; 32]), screen(2560)));
        s
    }

    #[test]
    fn edges_can_be_paused_where_they_lead_somewhere_and_always_resumed() {
        let of = |s: &Snapshot| {
            let edges = edges_switch(s, "windows")?;
            Some((edges.toggle().line(), edges.blocked))
        };
        // The tray offers the same, near the way to take input back.
        let tray = |s: &Snapshot, label| {
            let menu = tray_menu(ServiceView::Connected(s), "windows");
            find(&menu, label)?;
            Some(line_of(find(&menu, label)))
        };
        let (pause, resume) = ("Pause outer edges", "Resume edges");
        let mut s = placed_two();
        assert_eq!(of(&s), Some(("edges pause".into(), None)));
        assert_eq!(tray(&s, pause), Some(Some("edges pause".into())));
        assert_eq!(tray(&s, resume), None);

        let mac = DeviceId([MAC; 32]);
        let elsewhere = [
            (
                OwnershipInfo::Controlling { peer: mac },
                "Not while this PC controls MacBook Pro",
            ),
            (
                OwnershipInfo::ControlledBy { peer: mac },
                "Not while this PC is controlled by MacBook Pro",
            ),
        ];
        for (ownership, why) in elsewhere {
            s.ownership = ownership;
            s.edges_paused = Some(false);
            assert_eq!(of(&s), Some(("edges pause".into(), Some(why.into()))));
            assert_eq!(tray(&s, pause), Some(None), "there, but off");
            s.edges_paused = Some(true);
            assert_eq!(of(&s), Some(("edges resume".into(), None)));
            assert_eq!(tray(&s, resume), Some(Some("edges resume".into())));
        }
        // No input is captured, or no device is placed: nothing to pause, but a
        // pause can still be ended.
        let without: [fn(&mut Snapshot); 2] = [
            |s| s.running.capture = false,
            |s| s.peers.iter_mut().for_each(|p| p.placement = None),
        ];
        for change in without {
            let mut s = placed_two();
            change(&mut s);
            assert_eq!(of(&s), None);
            assert_eq!(tray(&s, pause), None);
            s.edges_paused = Some(true);
            assert_eq!(of(&s), Some(("edges resume".into(), None)));
        }
        // An older service has no such command.
        let mut s = placed_two();
        s.edges_paused = None;
        s.starts_at_edges = true;
        assert_eq!((of(&s), tray(&s, pause)), (None, None));
        assert_eq!(edges_warning(&s), None);
    }

    #[test]
    fn paused_edges_are_told_with_the_ways_that_are_left() {
        let mut s = placed_two();
        assert_eq!(edges_warning(&s), None, "nothing is cut off");
        s.edges_paused = Some(true);
        assert_eq!(
            crossing_caption(&s, "windows"),
            "Outer edges paused. Monitor 2 still leads to MacBook Pro."
        );
        assert_eq!(
            pointer_sentence(&s, &s.peers[0], "windows"),
            "Left is saved. The pointer crosses there again once you resume the edges or the \
             background service restarts. From monitor 1 to the right, into MacBook Pro's picture \
             on monitor 2. Out again the same way."
        );
        assert_eq!(
            pointer_sentence(&s, &s.peers[1], "windows"),
            "Above is saved. The pointer crosses there again once you resume the edges or the \
             background service restarts."
        );
        // Only the one that no monitor shows, and only while it is connected.
        let warned = |s: &Snapshot| edges_warning(s).map(|w| (w.text, w.detail));
        assert_eq!(
            warned(&s),
            Some((
                "While the edges are paused, the pointer does not reach Workstation.".into(),
                "“Control” under Devices still works."
            ))
        );
        let nowhere_else = "On this desktop, control starts only at an edge or in a picture.";
        s.starts_at_edges = true;
        assert_eq!(
            warned(&s),
            Some((
                "While the edges are paused, nothing here can control Workstation.".into(),
                nowhere_else
            ))
        );
        s.edges_paused = Some(false);
        assert_eq!(
            warned(&s),
            Some((
                "If you pause the edges, nothing here can control Workstation.".into(),
                nowhere_else
            ))
        );
        s.peers[1].session = None;
        assert_eq!(warned(&s), None);
        s.edges_paused = Some(true);
        s.displays.clear();
        assert_eq!(crossing_caption(&s, "windows"), "Outer edges paused.");
    }

    #[test]
    fn chooser_lines_take_the_monitor_size_rate_hidpi_and_screen() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "Mac", true), peer(0xbb, "Off", false)]);
        s.local_screens[1].width = 3440;
        s.peer_screens = vec![PeerScreens {
            peer: id,
            screens: vec![mac_screen(), screen(1512)],
        }];
        let names: Vec<&str> = chooser_devices(&s)
            .iter()
            .map(|p| p.peer.name.as_str())
            .collect();
        assert_eq!(names, ["Mac"]);
        let line = |monitor, what| show_command(&s, id, monitor, what).map(|c| c.line());
        assert_eq!(
            line(2, ShowWhat::DEFAULT),
            Some(format!("view {id} on 2 3440x1440@60"))
        );
        let hidpi = ShowWhat::Virtual {
            size: Some((3840, 2160)),
            hz: 120,
            hidpi: true,
        };
        // HiDPI looks like the chosen size: twice the pixels each way.
        assert_eq!(
            line(1, hidpi),
            Some(format!("view {id} on 1 7680x4320@120x2"))
        );
        let own_hidpi = ShowWhat::Virtual {
            size: None,
            hz: 60,
            hidpi: true,
        };
        assert_eq!(
            line(1, own_hidpi),
            Some(format!("view {id} on 1 5120x2880@60x2"))
        );
        assert_eq!(
            line(1, ShowWhat::Screen(2)),
            Some(format!("view {id} on 1 screen 2"))
        );
        assert_eq!(line(1, ShowWhat::Screen(3)), None);
        assert_eq!(line(3, ShowWhat::DEFAULT), None);
        assert_eq!(line(0, ShowWhat::DEFAULT), None);
        assert_eq!(
            size_choices(&s, 2),
            [(3440, 1440), (1920, 1080), (2560, 1440), (3840, 2160)]
        );
        assert_eq!(size_choices(&s, 1)[..2], [(2560, 1440), (1920, 1080)]);
        assert_eq!(
            peer_screen_labels(&s, &id),
            ["Its screen 1, 1512×982", "Its screen 2, 2560×1440"]
        );
        let command = show_command(&s, id, 1, own_hidpi).unwrap();
        assert_eq!(
            show_note(&s, &id, &command, "windows"),
            "Mac must allow this PC to add virtual displays. Twice the pixels in each \
             direction at the same apparent size: needs more network and encoder time; \
             the source may refuse a size its encoder cannot make."
        );
        // Shown here by the size it looks like.
        s.displays.push(DisplayInfo {
            target: match command {
                Command::ViewMode { mode, .. } => DisplayTarget::Virtual(mode),
                other => panic!("{other:?}"),
            },
            ..virtual_display(id, screen(0))
        });
        assert_eq!(
            shown_here(&s)[0].target,
            "Virtual display 2560×1440 at 60 Hz, HiDPI (5120×2880 pixels)"
        );

        // A monitor at 150 % on Wayland: 3440x1440 logical units, 5160x2160
        // pixels. Its own size is the one in pixels, so nothing is scaled.
        let pixels = |width, height| DisplayMode {
            width,
            height,
            refresh_mhz: 60_000,
            scale_milli: 1000,
        };
        s.native_modes = vec![pixels(2560, 1440), pixels(5160, 2160)];
        let command = show_command(&s, id, 2, ShowWhat::DEFAULT).map(|c| c.line());
        assert_eq!(command, Some(format!("view {id} on 2 5160x2160@60")));
        assert_eq!(size_choices(&s, 2)[..2], [(5160, 2160), (1920, 1080)]);
    }

    #[test]
    fn displays_page_rows_and_why_none_is_viewed() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        // The Displays page shows no camera.
        for role in [DisplayRole::Viewer, DisplayRole::Source] {
            s.displays.push(DisplayInfo {
                role,
                target: DisplayTarget::Camera,
                screen: None,
                ..virtual_display(id, screen(0))
            });
        }
        assert!(shown_here(&s).is_empty() && viewed_by_peers(&s, "windows").is_empty());
        assert!(!displays_running(&s));
        assert_eq!(
            viewed_by_peers_none(&s, "windows"),
            "None. Mac may not view this PC's screens (Devices)."
        );
        s.peers[0].peer.allow_view = true;
        assert_eq!(viewed_by_peers_none(&s, "windows"), "None.");
        let mut shown = virtual_display(id, screen(2560));
        shown.stats = vec!["measured:  60 fps".into(), "estimated: 12 ms".into()];
        s.displays.push(shown);
        s.displays.push(DisplayInfo {
            role: DisplayRole::Source,
            target: DisplayTarget::Screen(screen(0)),
            screen: Some(screen(0)),
            state: "waiting (no session)".into(),
            ..virtual_display(id, screen(0))
        });
        assert!(displays_running(&s));
        let [row] = &shown_here(&s)[..] else {
            panic!("one shown display");
        };
        assert_eq!(row.title, "Mac on monitor 2");
        assert_eq!(row.target, "Virtual display 2560×1440 at 60 Hz");
        assert_eq!(row.state, "Running");
        assert_eq!(row.stats, ["measured:  60 fps", "estimated: 12 ms"]);
        assert_eq!(row.stop, Some(Command::Unview(2)));
        let [source] = &viewed_by_peers(&s, "windows")[..] else {
            panic!("one viewed display");
        };
        assert_eq!(source.title, "Mac sees monitor 1");
        assert_eq!(source.state, "Waiting (no session)");
        assert_eq!(source.stop, None);
        let revoke = source.revoke.as_ref().map(Command::line);
        assert_eq!(revoke, Some(format!("deny {id} view")));
    }

    /// "Live activity" must never say that somebody sees, hears or shares
    /// something because it is only allowed, or because it waits.
    #[test]
    fn only_running_sessions_are_live_activity() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        let p = &mut s.peers[0].peer;
        (p.allow_view, p.allow_microphone, p.allow_clipboard) = (true, true, true);
        let titles = |s: &Snapshot| {
            let rows = activity_rows(s, &s.peers[0], "windows");
            let rows = rows.into_iter().map(|r| (r.title, r.warn));
            rows.collect::<Vec<_>>()
        };
        assert!(titles(&s).is_empty());

        let microphone = |state: &str| AudioInfo {
            role: AudioRole::Source,
            ..listener(MAC, AudioSource::Microphone, state)
        };
        s.displays.push(virtual_display(id, screen(2560)));
        s.audio = vec![microphone("waiting (not connected)")];
        assert_eq!(titles(&s), [("Mac on monitor 2".to_string(), false)]);
        s.audio = vec![microphone("running")];
        s.peers[0].clipboard_shared = true;
        assert_eq!(
            titles(&s)[1..],
            [
                ("Microphone live".to_string(), true),
                ("Shared clipboard".to_string(), false)
            ]
        );
        s.peers[0].session = None;
        assert!(titles(&s).is_empty(), "nothing runs with an offline device");
    }

    #[test]
    fn presets_tick_untick_and_clear() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        let lines = |s: &Snapshot| {
            preset_rows(s, id)
                .iter()
                .map(|r| (r.title, r.on, r.toggle.line()))
                .collect::<Vec<_>>()
        };
        // No key map: ticking one uses it alone.
        assert_eq!(
            lines(&s)[1],
            (
                "Ctrl is Command",
                false,
                format!("keymap {id} use ctrl-is-command")
            )
        );
        s.keymaps = vec![KeyMapInfo {
            peer: id,
            entries: Vec::new(),
            fkeys: "mac".into(),
            presets: vec!["mac-functions".into(), "ctrl-is-command".into()],
        }];
        assert_eq!(
            lines(&s),
            [
                (
                    "Swap Ctrl and Command",
                    false,
                    format!("keymap {id} use swap-ctrl-command ctrl-is-command mac-functions")
                ),
                (
                    "Ctrl is Command",
                    true,
                    format!("keymap {id} use mac-functions")
                ),
                (
                    "Mac positions",
                    false,
                    format!("keymap {id} use ctrl-is-command mac-positions mac-functions")
                ),
                (
                    "Mac functions",
                    true,
                    format!("keymap {id} use ctrl-is-command")
                ),
                (
                    "Media keys",
                    false,
                    format!("keymap {id} use ctrl-is-command mac-functions media-keys")
                ),
            ]
        );
        s.keymaps[0].presets = vec!["mac-functions".into()];
        assert_eq!(lines(&s)[3].2, format!("keymap {id} clear"));
        assert!(fkeys_mac(&s, &id));
        assert_eq!(
            Command::KeymapFkeys {
                peer: id,
                mac: false
            }
            .line(),
            format!("keymap {id} fkeys plain")
        );
        assert_eq!(mac_fkey_legend()[2], "Mission Control");
        assert_eq!(mac_fkey_legend().len(), 12);
    }

    #[test]
    fn remove_lines_parse_as_the_console_splits_them() {
        let id = DeviceId([MAC; 32]);
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        s.keymaps = vec![KeyMapInfo {
            peer: id,
            // Named as the service names them: local OS names for the key
            // pressed, the peer's for the key sent.
            entries: vec![
                ("Left Ctrl".into(), "Left Command".into()),
                ("CapsLock".into(), "Escape".into()),
                ("Right Windows".into(), "Mission Control".into()),
            ],
            fkeys: "plain".into(),
            presets: Vec::new(),
        }];
        let rows = key_rows(&s, id);
        assert_eq!(rows[0].from, "Left Ctrl");
        assert_eq!(rows[0].to, "Left Command");
        for row in rows {
            let line = row.remove.line();
            let words: Vec<&str> = line.split_whitespace().collect();
            let ["keymap", who, "unset", key] = words[..] else {
                panic!("{line}");
            };
            assert_eq!(who, id.to_string());
            assert_eq!(
                keymap::parse_key(key).ok(),
                keymap::parse_key(&row.from).ok(),
                "{line}"
            );
            assert!(keymap::parse_key(key).is_ok(), "{line}");
        }
    }

    #[test]
    fn event_filter_groups_kinds() {
        let line = |kind| EventLine {
            time_ms: 0,
            kind,
            text: format!("{kind:?}"),
        };
        let lines: Vec<EventLine> = [
            LineKind::Network,
            LineKind::Pairing,
            LineKind::Control,
            LineKind::Displays,
            LineKind::Clipboard,
            LineKind::Other,
        ]
        .into_iter()
        .map(line)
        .collect();
        let texts = |filter| {
            filtered_lines(&lines, filter)
                .iter()
                .map(|l| l.text.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(LineFilter::All).len(), 6);
        assert_eq!(texts(LineFilter::Control), ["Control"]);
        assert_eq!(texts(LineFilter::Displays), ["Displays"]);
        assert_eq!(texts(LineFilter::Network), ["Network", "Pairing"]);
        let utc_plus_one = TimeZone::fixed(jiff::tz::offset(1));
        assert_eq!(
            clock(1_797_379_200_000 + 3_723_000, &utc_plus_one),
            "02:02:03"
        );
    }

    #[test]
    fn report_leaves_out_the_pairing_code() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        s.pairing.prompt = Some(PairingPrompt {
            id: 7,
            code: "418 207".into(),
            peer: DeviceId([MAC; 32]),
            name: "Mac".into(),
            platform: "macos/aarch64".into(),
            initiated: false,
        });
        s.permissions = vec![OsPermission {
            name: "Input Monitoring".into(),
            granted: false,
            needed_for: "capture".into(),
        }];
        s.lines = vec![EventLine {
            time_ms: 0,
            kind: LineKind::Control,
            text: "control started aaaa (controller)".into(),
        }];
        s.saved.kvm = false;
        s.clips = vec![ClipInfo {
            preview: "copied words".into(),
            names: vec!["copied.txt".into()],
            ..clip(1, ClipKind::Text, None, &[])
        }];
        let report = s.report(|ms| clock(ms, &TimeZone::UTC));
        assert!(!report.contains("copied"), "{report}");
        assert!(!report.contains("418"), "{report}");
        assert!(!report.contains("207"), "{report}");
        assert!(report.contains("app version 0.1.0"), "{report}");
        assert!(report.contains("settings saved: kvm off, inject on, discovery on"));
        assert!(report.contains("Input Monitoring: not granted, needed for capture"));
        assert!(report.contains("  00:00:00 control control started aaaa (controller)"));

        let rows = ability_rows(&s, "windows");
        assert_eq!(rows[0].status, Status::Ok);
        assert_eq!(rows.last().map(|r| r.status), Some(Status::Missing));
        assert_eq!(
            diagnostics_header(&s, "windows"),
            "This PC, version 0.1.0, listening on port 47800."
        );
    }

    #[test]
    fn diagnostics_say_where_the_identity_key_is() {
        let mut s = snapshot(Vec::new());
        let key_row = |s: &Snapshot| {
            ability_rows(s, "windows")
                .into_iter()
                .find(|r| r.title == "Identity key")
                .map(|r| (r.status, r.reason))
        };
        assert_eq!(
            key_row(&s),
            Some((Status::Ok, "Windows data protection (DPAPI)".into()))
        );
        s.key_storage = "a file in the home, moving to Secret Service".into();
        assert_eq!(
            key_row(&s),
            Some((
                Status::Ok,
                "A file in the home, moving to Secret Service".into()
            ))
        );
        s.key_storage = "a file in the home (no Secret Service provider runs)".into();
        assert_eq!(key_row(&s).map(|r| r.0), Some(Status::Missing));
        // A service from before the field.
        s.key_storage = String::new();
        assert_eq!(key_row(&s), None);
    }

    #[test]
    fn the_key_card_takes_the_last_line_of_the_service_log() {
        let log = "2026-12-21 WARN something earlier\n\
                   the identity key of this device is missing from the macOS keychain; \
                   `wsf identity reset --yes` makes a new identity\n\n";
        let line = last_line(log).unwrap();
        assert!(line.starts_with("the identity key of this device is missing"));
        assert_eq!(
            key_problem_title(line),
            "This device's identity key is missing"
        );
        assert_eq!(
            key_problem_title("cannot read the identity key from the Secret Service: locked"),
            "This device's identity key cannot be read"
        );
        assert_eq!(last_line(" \n"), None);
    }

    /// 22 Dec 2026, 12:00 UTC.
    const NOON: u64 = 1_797_940_800_000;

    fn noon() -> Now {
        Now {
            ms: NOON,
            tz: TimeZone::UTC,
        }
    }

    pub(crate) fn transfer(
        id: u32,
        direction: Direction,
        name: &str,
        state: TransferState,
    ) -> TransferInfo {
        TransferInfo {
            id,
            peer: DeviceId([MAC; 32]),
            direction,
            name: name.into(),
            size: 3_400_000_000,
            done: 1_200_000_000,
            state,
            at_ms: NOON - 3_600_000,
            file: None,
            detail: None,
        }
    }

    /// A copy of 2.1 MB an hour ago, here or `from` a device, with its ways to
    /// the Mac.
    pub(crate) fn clip(
        id: u32,
        kind: ClipKind,
        from: Option<u8>,
        states: &[ClipState],
    ) -> ClipInfo {
        let way = |state: &ClipState| ClipPeer {
            peer: DeviceId([MAC; 32]),
            state: *state,
            done: 1_050_000,
        };
        ClipInfo {
            id,
            at_ms: NOON - 3_600_000,
            from: from.map(|byte| DeviceId([byte; 32])),
            kind,
            preview: String::new(),
            names: Vec::new(),
            count: 0,
            size: 2_100_000,
            width: 0,
            height: 0,
            peers: states.iter().map(way).collect(),
            problem: None,
            can_copy: true,
            thumbnail: false,
        }
    }

    #[test]
    fn copied_rows_say_what_it_was_and_where_it_went() {
        use ClipKind::*;
        use ClipState::*;
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        let row = |c: ClipInfo, os: &str| {
            let row = clip_row(&s, &c, &noon(), os);
            assert_eq!(row.when, "11:00");
            (row.title, row.detail, row.problems.join("|"))
        };
        let is = |title: &str, detail: &str, problems: &str| {
            (title.to_string(), detail.to_string(), problems.to_string())
        };
        let text = ClipInfo {
            preview: "Dear all".into(),
            ..clip(1, FormattedText, None, &[Pasted])
        };
        assert_eq!(
            row(text, "windows"),
            is("Dear all", "Formatted text · Copied here · Sent to Mac", "")
        );
        let image = ClipInfo {
            width: 1920,
            height: 1080,
            ..clip(2, Image, Some(MAC), &[Kept])
        };
        assert_eq!(
            row(image, "windows"),
            is(
                "Image, 1920 × 1080, 2.1 MB",
                "From Mac, not on the clipboard: a newer copy was there",
                ""
            )
        );
        let named = |names: &[&str], count, states: &[ClipState]| ClipInfo {
            names: names.iter().map(|n| n.to_string()).collect(),
            count,
            ..clip(3, Files, None, states)
        };
        assert_eq!(
            row(
                named(&["a", "b"], 2, &[Failed(ClipProblem::FilesNotAllowed)]),
                "windows"
            ),
            is(
                "a and b",
                "2.1 MB · Copied here",
                "Not sent to Mac: on Mac, turn on “Send files here” for Desktop PC"
            )
        );
        let folder = ClipInfo {
            problem: Some(ClipProblem::Folder),
            ..named(&["a", "b", "c", "d", "e"], 17, &[])
        };
        assert_eq!(
            row(folder, "windows"),
            is(
                "a, b, c, d, e and 12 more",
                "2.1 MB · Copied here",
                "Not shared: folders are not shared"
            )
        );
        let unread = ClipInfo {
            problem: Some(ClipProblem::Unreadable),
            ..named(&["a"], 1, &[])
        };
        assert!(row(unread, "macos").2.contains("Documents"));
        assert_eq!(
            row(clip(4, Text, None, &[]), "windows").1,
            "Copied here · Sent to no device"
        );

        // Files and large images on their way are in progress; text is not.
        s.clips = vec![
            clip(5, Text, None, &[Sending]),
            clip(6, Image, Some(MAC), &[Receiving]),
            named(&["a"], 1, &[Sending]),
            clip(7, Files, None, &[Pasted]),
        ];
        let rows = clips_in_progress(&s, &noon());
        let titles: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Receiving a copied image from Mac", "Sending a to Mac"]
        );
        assert_eq!(rows[0].progress, Some(0.5));
        let cancel = rows[0].cancel.as_ref().map(Command::line);
        assert_eq!(cancel.as_deref(), Some("clipboard cancel 6"));
        assert_eq!(Command::CopyClip(6).line(), "clipboard copy 6");
        assert_eq!(Command::ClearClips.line(), "clipboard clear");
    }

    /// Who gets an old copy is what is on the screen: only what can go is offered,
    /// and other devices than before have to be looked at first.
    #[test]
    fn an_old_copy_names_the_devices_it_goes_to() {
        let (mac, linux) = (DeviceId([MAC; 32]), DeviceId([LINUX; 32]));
        let mut s = snapshot(vec![peer(MAC, "Mac", true), peer(LINUX, "Box", true)]);
        s.clips = vec![
            clip(4, ClipKind::Text, Some(MAC), &[ClipState::Pasted]),
            clip(3, ClipKind::Files, Some(MAC), &[ClipState::Pasted]),
            clip(2, ClipKind::Files, None, &[ClipState::Pasted]),
            ClipInfo {
                can_copy: false,
                ..clip(1, ClipKind::Text, None, &[ClipState::Pasted])
            },
        ];
        let rows = |s: &Snapshot| -> Vec<(Option<String>, bool)> {
            let rows = clip_rows(s, &noon(), "windows").into_iter();
            rows.map(|r| (r.copy.map(|c| c.line()), r.share)).collect()
        };
        let here = |id| Some(format!("clipboard copy {id} here"));
        let nobody = [
            (here(4), false),
            (here(3), false),
            (here(2), false),
            (None, false),
        ];
        assert_eq!(rows(&s), nobody);
        assert_eq!(apps_text(&s), None);

        s.peers[0].clipboard_shared = true;
        let offered = [
            (here(4), true),
            (here(3), false),
            (here(2), true),
            (None, false),
        ];
        assert_eq!(rows(&s), offered, "files of another device stay here");
        assert_eq!(
            apps_text(&s).as_deref(),
            Some("What you copy in your apps still goes to Mac.")
        );
        let panel = ClipPanel::of(&s, 4).unwrap();
        assert_eq!(panel.share().line(), format!("clipboard copy 4 to {mac}"));
        assert_eq!(panel.follow(&s), Some(panel.clone()));

        // One joins: it is named, and has to be looked at.
        s.peers[1].clipboard_shared = true;
        let both = panel.follow(&s).unwrap();
        assert!(both.changed);
        assert_eq!(both.names(&s), "Box, Mac");
        assert_eq!(
            both.share().line(),
            format!("clipboard copy 4 to {linux},{mac}")
        );
        // Back to the first: still not what was looked at last.
        s.peers[1].clipboard_shared = false;
        assert!(both.follow(&s).unwrap().changed);
        s.peers[0].clipboard_shared = false;
        assert_eq!(both.follow(&s), None);

        // What it says comes from the answer, not from what was asked for.
        use wsf_core::clip::going_line;
        let text = |asked: &[DeviceId], answer: &str| {
            CopiedClip::from_answer(4, asked.to_vec(), answer).text(&s, "windows")
        };
        assert_eq!(
            text(&[], "copied on this device only"),
            "Copied on this PC only. Other clipboards are unchanged."
        );
        let answer = format!("copied on this device\n{}\n", going_line(&linux, "Box"));
        assert_eq!(
            text(&[mac, linux], &answer),
            "Copied here and on its way to Box."
        );
        // A device can have any name.
        let tricky = going_line(&linux, &format!("on its way to {} Mac", mac.short()));
        assert_eq!(
            text(&[mac, linux], &tricky),
            "Copied here and on its way to Box."
        );
        assert!(text(&[mac], "copied on this device").contains("none of them"));

        // An older service copies as it always did.
        s.peers[0].clipboard_shared = true;
        s.clips_copy_here = false;
        assert_eq!(rows(&s)[0], (Some("clipboard copy 4".into()), false));
        assert_eq!(apps_text(&s), None);
    }

    #[test]
    fn the_page_says_who_shares_the_clipboard() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        assert_eq!(
            sharing_text(&s, "linux"),
            "This PC cannot share its clipboard."
        );
        s.running.clipboard = true;
        assert!(sharing_text(&s, "windows").contains("turn on “Share the clipboard”"));
        s.peers[0].clipboard_shared = true;
        assert_eq!(sharing_text(&s, "windows"), "Shared now with Mac.");
    }

    /// The files of the Clipboard page, each row from its state.
    #[test]
    fn file_rows_say_what_happened_on_each_end() {
        use Direction::{Incoming, Outgoing};
        use TransferState::*;
        let mut s = snapshot(vec![peer(MAC, "MacBook Pro", true)]);
        let downloads = std::path::PathBuf::from("/home/user/Downloads");
        let mut receiving = transfer(7, Incoming, "holiday.mov", Running);
        receiving.file = Some(downloads.join("holiday.mov"));
        receiving.at_ms = NOON - 1_000;
        let mut received = transfer(5, Incoming, "report.pdf", Saved);
        received.file = Some(downloads.join("report (1).pdf"));
        let mut wrote = transfer(4, Incoming, "data.bin", Failed(Problem::WriteFailed));
        wrote.detail = Some("disk full".into());
        s.transfers = vec![
            receiving,
            transfer(8, Outgoing, "slides.key", Waiting),
            received,
            transfer(3, Outgoing, "notes.txt", Sent),
            transfer(2, Outgoing, "budget.xlsx", Refused(Problem::NotAllowed)),
            transfer(1, Incoming, "backup.zip", Refused(Problem::TooLarge)),
            transfer(0, Incoming, "movie.mkv", Cancelled { by_peer: true }),
            wrote,
            transfer(9, Outgoing, "old.txt", Failed(Problem::OlderVersion)),
        ];
        let rows = file_rows(&s, &noon(), "windows");
        let text: Vec<(&str, &str, bool)> = rows
            .iter()
            .map(|r| (r.title.as_str(), r.detail.as_str(), r.warn))
            .collect();
        assert_eq!(
            text,
            [
                (
                    "Receiving holiday.mov from MacBook Pro",
                    "1.2 of 3.4 GB · saved as holiday.mov in Downloads when complete",
                    false
                ),
                (
                    "Sending slides.key to MacBook Pro",
                    "Waiting: one file at a time to each device",
                    false
                ),
                (
                    "Received report.pdf from MacBook Pro",
                    "Saved as report (1).pdf: a file named report.pdf was already there",
                    false
                ),
                (
                    "Sent notes.txt to MacBook Pro",
                    "Saved on MacBook Pro, in its receiving folder",
                    false
                ),
                (
                    "budget.xlsx was not sent to MacBook Pro",
                    "Not allowed: on MacBook Pro, allow Desktop PC to send files",
                    true
                ),
                (
                    "backup.zip was not received from MacBook Pro",
                    "Larger than the 4 GB this PC takes (Settings)",
                    true
                ),
                (
                    "movie.mkv was cancelled",
                    "Cancelled on MacBook Pro; the partial file was deleted",
                    false
                ),
                (
                    "data.bin was not received from MacBook Pro",
                    "It could not be written: disk full; the partial file was deleted",
                    true
                ),
                (
                    "old.txt was not sent to MacBook Pro",
                    "MacBook Pro's version cannot receive files",
                    true
                ),
            ]
        );
        let progress = rows[0].progress.unwrap();
        assert!((progress - 0.3529).abs() < 0.001, "{progress}");
        assert_eq!(
            rows[0].cancel.as_ref().map(Command::line),
            Some("file cancel 7".into())
        );
        assert_eq!(rows[1].cancel, Some(Command::CancelTransfer(8)));
        assert!(rows[1].progress.is_none());
        assert_eq!(rows[2].reveal, Some(downloads.join("report (1).pdf")));
        assert!(rows[2..].iter().all(|r| r.cancel.is_none()));
        assert!(rows.iter().filter(|r| r.reveal.is_some()).count() == 1);
        assert!(rows[..2].iter().all(|r| r.when.is_empty()));
        assert!(rows[2..].iter().all(|r| r.when == "11:00"));
        // A name the receiver had to change is saved under its own leaf.
        let mut renamed = transfer(1, Incoming, "CON", Saved);
        renamed.file = Some(downloads.join("_CON"));
        s.transfers = vec![renamed];
        let row = &file_rows(&s, &noon(), "macos")[0];
        assert_eq!(row.detail, "Saved in Downloads as _CON");
    }

    #[test]
    fn a_long_send_says_its_speed_and_the_time_left() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        let mut detail = |done, size, ran_ms| {
            let mut t = transfer(1, Direction::Outgoing, "a", TransferState::Running);
            (t.done, t.size, t.at_ms) = (done, size, NOON - ran_ms);
            s.transfers = vec![t];
            file_rows(&s, &noon(), "windows")[0].detail.clone()
        };
        let gb = 1_000_000_000;
        assert_eq!(
            detail(1_200_000_000, 10 * gb, 26_667),
            "1.2 of 10 GB · 45 MB/s · 4 min left"
        );
        assert_eq!(
            detail(9 * gb, 10 * gb, 90_000),
            "9.0 of 10 GB · 100 MB/s · 10 s left"
        );
        assert_eq!(
            detail(gb, 61 * gb, 100_000),
            "1.0 of 61 GB · 10 MB/s · 1 h 40 min left"
        );
        // Too soon to say, nothing moved yet, and an older service.
        assert_eq!(detail(gb, 10 * gb, 1_999), "1.0 of 10 GB");
        assert_eq!(detail(0, 10 * gb, 9_000), "0 B of 10 GB");
        assert_eq!(detail(gb, 10 * gb, NOON), "1.0 of 10 GB");
    }

    #[test]
    fn times_of_today_are_clock_times_in_the_zone_of_the_reader() {
        let at = |ms: u64, hours| {
            let tz = TimeZone::fixed(jiff::tz::offset(hours));
            Now { ms: NOON, tz }.label(ms)
        };
        assert_eq!(at(NOON - 3_600_000, 0), "11:00");
        assert_eq!(at(NOON - 13 * 3_600_000, 0), "21 Dec 2026");
        assert_eq!(at(NOON - 13 * 3_600_000, 2), "01:00");
        assert_eq!(at(0, 0), "");
    }

    /// The numbers of a followed send and what its message says.
    #[test]
    fn a_followed_send_ends_with_its_result() {
        use Direction::Outgoing;
        use TransferState::*;
        let mut s = snapshot(vec![peer(MAC, "MacBook", true)]);
        let mac = DeviceId([MAC; 32]);
        let begun = Instant::now();
        let send = |names: &[&str]| {
            let mut sent = SentFiles::new(mac);
            for (i, name) in names.iter().enumerate() {
                let path = format!("/tmp/{name}");
                let command = send_file_command(mac, Path::new(&path)).unwrap();
                sent.add(&command);
                assert!(sent.answered(&command.line(), Some(i as u32 + 1)));
            }
            sent
        };
        let mut say = |sent: &mut SentFiles, states: &[(&str, TransferState)]| {
            let list = states.iter().enumerate();
            s.transfers = list
                .map(|(i, (name, state))| transfer(i as u32 + 1, Outgoing, name, *state))
                .collect();
            sent.update(&s, begun);
            let n = sent.notice(&s, "windows").unwrap();
            assert_eq!(n.running, sent.is_running());
            (n.text, n.detail.unwrap_or_default(), n.error)
        };
        let ok = |text: &str| (text.to_string(), String::new(), false);
        let later = begun + Duration::from_secs(8);

        let mut one = send(&["holiday.mov"]);
        assert!(one.notice(&snapshot(Vec::new()), "windows").is_none());
        assert_eq!(
            say(&mut one, &[("holiday.mov", Waiting)]),
            ok("holiday.mov waits: one file at a time to each device")
        );
        assert_eq!(
            say(&mut one, &[("holiday.mov", Running)]),
            ok("Sending holiday.mov to MacBook: 35%")
        );
        assert!(!one.expired(later));
        assert_eq!(
            say(&mut one, &[("holiday.mov", Sent)]),
            ok("Sent holiday.mov to MacBook")
        );
        // "Clear finished" takes the row, not the message; its time does.
        assert_eq!(say(&mut one, &[]), ok("Sent holiday.mov to MacBook"));
        assert!(!one.expired(later - Duration::from_millis(1)));
        assert!(one.expired(later));

        for (state, why) in [
            (
                Refused(Problem::NotAllowed),
                "Not allowed: on MacBook, allow Desktop PC to send files",
            ),
            (Failed(Problem::Disconnected), "The connection ended"),
        ] {
            let mut failed = send(&["holiday.mov"]);
            assert_eq!(
                say(&mut failed, &[("holiday.mov", state)]),
                ("holiday.mov was not sent".into(), why.into(), true)
            );
            assert!(!failed.expired(later), "it stays");
        }
        let mut cancelled = send(&["holiday.mov"]);
        let here = Cancelled { by_peer: false };
        assert_eq!(
            say(&mut cancelled, &[("holiday.mov", here)]),
            (
                "holiday.mov was cancelled".into(),
                "Cancelled here".into(),
                false
            )
        );
        assert!(cancelled.expired(later));

        let mut three = send(&["a", "b", "c"]);
        assert_eq!(
            say(&mut three, &[("a", Sent), ("b", Running), ("c", Waiting)]),
            ok("Sending 3 files to MacBook: 1 of 3 sent")
        );
        assert_eq!(
            say(
                &mut three,
                &[("a", Sent), ("b", Failed(Problem::ReadFailed)), ("c", Sent)]
            ),
            (
                "2 of 3 files were sent to MacBook".into(),
                "b: The file changed or could not be read".into(),
                true
            )
        );
        let mut three = send(&["a", "b", "c"]);
        assert_eq!(
            say(&mut three, &[("a", Sent), ("b", Sent), ("c", Sent)]),
            ok("Sent 3 files to MacBook")
        );

        // A service that was killed knows nothing of a running file.
        let mut lost = send(&["holiday.mov"]);
        say(&mut lost, &[("holiday.mov", Running)]);
        assert_eq!(
            say(&mut lost, &[]),
            (
                "holiday.mov was not sent".into(),
                "The background service stopped".into(),
                true
            )
        );
    }

    #[test]
    fn the_page_offers_each_device_that_can_receive_or_says_why_none() {
        let labels = |s: &Snapshot| {
            send_targets(s).map(|list| list.into_iter().map(|(_, l)| l).collect::<Vec<_>>())
        };
        let mac = |online| peer(MAC, "Mac", online);
        assert_eq!(
            labels(&snapshot(vec![mac(true), peer(LINUX, "Linux", false)])),
            Ok(vec!["Send a file…".to_string()])
        );
        assert_eq!(
            labels(&snapshot(vec![mac(true), peer(LINUX, "Linux", true)])),
            Ok(vec![
                "Send a file to Linux…".to_string(),
                "Send a file to Mac…".to_string()
            ])
        );
        assert_eq!(
            labels(&snapshot(vec![mac(false)])),
            Err("Cannot send to Mac now. The device is offline.".to_string())
        );
        assert!(labels(&snapshot(Vec::new())).unwrap_err().contains("pair"));
    }

    #[test]
    fn sizes_and_progress_read_in_units_of_1000() {
        assert_eq!(size_text(999), "999 B");
        assert_eq!(size_text(1_000), "1.0 KB");
        assert_eq!(size_text(12_345_678), "12 MB");
        assert_eq!(size_text(4_000_000_000), "4.0 GB");
        assert_eq!(keep_free_text(), "2 GB");
        assert_eq!(progress_text(1_200_000_000, 3_400_000_000), "1.2 of 3.4 GB");
        assert_eq!(progress_text(500, 3_400_000), "500 B of 3.4 MB");
    }

    #[test]
    fn send_a_file_needs_an_online_device_that_can_receive() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true), peer(LINUX, "Linux", false)]);
        let id = DeviceId([MAC; 32]);
        assert_eq!(send_file_block(&s, &s.peers[0]), None);
        assert_eq!(
            send_file_block(&s, &s.peers[1]).as_deref(),
            Some("The device is offline")
        );
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let send = find(submenu(&menu, "Mac ·"), SEND_FILE);
        assert!(matches!(
            send,
            Some(MenuEntry::Item { action: Some(TrayAction::SendFile(p)), .. }) if *p == id
        ));
        let offline = find(submenu(&menu, "Linux ·"), SEND_FILE);
        assert!(matches!(
            offline,
            Some(MenuEntry::Item { action: None, .. })
        ));
        if let Some(session) = s.peers[0].session.as_mut() {
            session.protocol_minor = 2;
        }
        assert_eq!(
            send_file_block(&s, &s.peers[0]).as_deref(),
            Some("Its version cannot receive files")
        );
        // Chosen paths go in double quotes; one with a quote cannot.
        let path = Path::new("/home/user/My Files/a b.txt");
        assert_eq!(
            send_file_command(id, path).unwrap().line(),
            format!("file send {id} \"/home/user/My Files/a b.txt\"")
        );
        assert!(send_file_command(id, Path::new("/tmp/say \"hi\".txt")).is_err());
        assert_eq!(
            folder_command(Path::new("/data/in")).unwrap().line(),
            "file folder \"/data/in\""
        );
        assert_eq!(Command::ClearTransfers.line(), "file clear");
        assert_eq!(Command::FilesLimit(16).line(), "file limit 16");
    }

    #[test]
    fn wake_needs_an_online_device_that_knows_it() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true), peer(LINUX, "Linux", false)]);
        let wake = |s: &Snapshot, label| {
            let menu = tray_menu(ServiceView::Connected(s), "windows");
            line_of(find(submenu(&menu, label), "Wake"))
        };
        s.peers[0].session.as_mut().unwrap().protocol_minor = 4;
        assert_eq!(wake_block(&s.peers[0]), Some("Its version cannot be woken"));
        assert_eq!(wake(&s, "Mac ·"), None);
        s.peers[0].session.as_mut().unwrap().protocol_minor = 5;
        assert_eq!(wake_block(&s.peers[0]), None);
        let id = DeviceId([MAC; 32]);
        assert_eq!(wake(&s, "Mac ·"), Some(format!("wake {id}")));
        assert_eq!(wake_block(&s.peers[1]), Some("The device is offline"));
        assert_eq!(wake(&s, "Linux ·"), None);
        // Its computer can be started.
        s.peers[1].peer.wol_mac = Some([0x30, 0xde, 0x4b, 0, 0, 1]);
        assert_eq!(wake_block(&s.peers[1]), None);
        let id = DeviceId([LINUX; 32]);
        assert_eq!(wake(&s, "Linux ·"), Some(format!("wake {id}")));
    }

    #[test]
    fn the_files_permission_names_the_folder_and_the_limit() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        let row = |s: &Snapshot| {
            let rows = permission_rows(s, &s.peers[0], "windows");
            let row = rows.into_iter().find(|r| r.what == Capability::Files);
            row.unwrap()
        };
        let files = row(&s);
        assert_eq!(files.title, "Send files here");
        assert_eq!(
            files.detail,
            "Saved in Downloads without asking, never opened. Up to 4 GB each"
        );
        assert!(!files.on && !files.locked);
        let id = DeviceId([MAC; 32]);
        assert_eq!(files.toggle(id).line(), format!("allow {id} files"));
        s.files_folder = None;
        assert_eq!(
            row(&s).detail,
            "No receiving folder: choose one in Settings"
        );
        s.files = false;
        assert!(row(&s).locked);
        // Settings.
        let s = snapshot(Vec::new());
        assert_eq!(folder_detail(&s), "/home/user/Downloads");
        let choices = limit_choices(&s);
        let labels: Vec<(u32, bool)> = choices.iter().map(|(gb, on, _)| (*gb, *on)).collect();
        assert_eq!(labels, [(1, false), (4, true), (16, false), (64, false)]);
        assert_eq!(
            limit_detail(),
            "Files are also refused when they would leave less than 2 GB free"
        );
    }

    /// The menu changes only when a transfer starts, ends or changes state;
    /// the tooltip carries the numbers.
    #[test]
    fn the_tray_lists_transfers_without_their_numbers() {
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        let (tip, dot) = tray_status(ServiceView::Connected(&s));
        assert_eq!((tip.as_str(), dot), ("Workstation Fabric", false));
        s.transfers = vec![
            transfer(
                2,
                Direction::Incoming,
                "holiday.mov",
                TransferState::Running,
            ),
            transfer(3, Direction::Outgoing, "slides.key", TransferState::Waiting),
            transfer(1, Direction::Outgoing, "old.txt", TransferState::Sent),
        ];
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let receiving = submenu(&menu, "Receiving holiday.mov from Mac");
        assert_eq!(
            line_of(find(receiving, "Cancel")),
            Some("file cancel 2".into())
        );
        let waiting = submenu(&menu, "Waiting: slides.key to Mac");
        assert_eq!(
            line_of(find(waiting, "Cancel")),
            Some("file cancel 3".into())
        );
        assert!(
            !menu.iter().any(
                |e| matches!(e, MenuEntry::Submenu { label, .. } if label.contains("old.txt"))
            )
        );
        let (tip, dot) = tray_status(ServiceView::Connected(&s));
        assert_eq!(tip, "Workstation Fabric · receiving holiday.mov · 35%");
        assert!(dot);
        // More bytes: the same menu, another tooltip.
        s.transfers[0].done = 3_000_000_000;
        assert_eq!(tray_menu(ServiceView::Connected(&s), "windows"), menu);
        let (tip, _) = tray_status(ServiceView::Connected(&s));
        assert_eq!(tip, "Workstation Fabric · receiving holiday.mov · 88%");
        // Two running.
        s.transfers[1].state = TransferState::Running;
        let (tip, _) = tray_status(ServiceView::Connected(&s));
        assert_eq!(tip, "Workstation Fabric · 2 files · 61%");
        // A long name stays within Windows' tooltip.
        s.transfers.truncate(1);
        s.transfers[0].name = "ü".repeat(200);
        let (tip, _) = tray_status(ServiceView::Connected(&s));
        assert!(tip.encode_utf16().count() <= 127, "{tip}");
        assert!(!tray_status(ServiceView::Stopped).1);
    }
    /// The review's cases: a name made to hide its real extension keeps it
    /// wherever the app shortens it, and the Clipboard page shows it whole.
    #[test]
    fn shortened_names_keep_their_extension() {
        let padded = format!("{}.pdf.exe", "a".repeat(60));
        let short = short_name(&padded, 40);
        assert_eq!(short.chars().count(), 40);
        assert!(short.ends_with(".pdf.exe"), "{short}");
        let spaces = format!("invoice{}.exe", " ".repeat(50));
        assert!(short_name(&spaces, 40).ends_with(".exe"));
        assert_eq!(short_name("notes.txt", 40), "notes.txt");
        // Tiny budgets do not panic.
        assert_eq!(short_name(&padded, 0), "");
        assert_eq!(short_name(&padded, 1), "…");
        assert_eq!(short_name(&padded, 2), "a…");
        // The tooltip counts UTF-16 units against Windows' 127 and keeps the
        // extension of a name in characters outside ASCII.
        let cjk = format!("{}.pdf.exe", "報告書📄".repeat(30));
        let mut wide = snapshot(vec![peer(MAC, "Mac", true)]);
        wide.transfers = vec![transfer(
            1,
            Direction::Incoming,
            &cjk,
            TransferState::Running,
        )];
        let (tip, _) = tray_status(ServiceView::Connected(&wide));
        assert!(tip.encode_utf16().count() <= 127, "{tip}");
        assert!(tip.ends_with(".pdf.exe · 35%"), "{tip}");
        let mut s = snapshot(vec![peer(MAC, "Mac", true)]);
        s.transfers = vec![transfer(
            1,
            Direction::Incoming,
            &padded,
            TransferState::Running,
        )];
        let (tip, _) = tray_status(ServiceView::Connected(&s));
        assert!(tip.ends_with(".pdf.exe · 35%"), "{tip}");
        let menu = tray_menu(ServiceView::Connected(&s), "windows");
        let line = menu.iter().find_map(|e| match e {
            MenuEntry::Submenu { label, .. } if label.starts_with("Receiving") => Some(label),
            _ => None,
        });
        assert!(
            line.is_some_and(|l| l.contains(".pdf.exe from Mac")),
            "{line:?}"
        );
        let row = &file_rows(&s, &noon(), "windows")[0];
        assert_eq!(row.title, format!("Receiving {padded} from Mac"));
    }

    /// A device with something in every part of the app, in as many states as fit.
    fn everything() -> Snapshot {
        use TransferState::*;
        use wsf_core::context::{ContextId, DeviceReport};
        let mac = DeviceId([MAC; 32]);
        let mut s = with_contexts();
        let screens = [screen(0), screen(2560)];
        s.running.audio = true;
        s.running.clipboard = true;
        s.settings.kvm = true;
        s.ownership = OwnershipInfo::ControlledBy { peer: mac };
        s.peers[0].placement = Some(Side::Left);
        s.edges_paused = Some(true);
        s.peers[0].clipboard_shared = true;
        s.audio_capture = vec![AudioSource::Microphone];
        s.audio = vec![
            listener(MAC, AudioSource::System, "running"),
            listener(
                MAC,
                AudioSource::Microphone,
                "waiting (would make a loop: MacBook Pro hears this device's microphone)",
            ),
            AudioInfo {
                role: AudioRole::Source,
                ..listener(MAC, AudioSource::Microphone, "running")
            },
        ];
        s.virtual_camera = VirtualCameraState::Ready;
        s.displays = vec![
            virtual_display(mac, screens[1]),
            DisplayInfo {
                target: DisplayTarget::Camera,
                screen: None,
                ..virtual_display(mac, screens[1])
            },
            DisplayInfo {
                role: DisplayRole::Source,
                target: DisplayTarget::Screen(screens[0]),
                state: "waiting (not connected)".into(),
                ..virtual_display(mac, screens[0])
            },
        ];
        s.permissions = [true, false]
            .map(|granted| OsPermission {
                name: "Input Monitoring".into(),
                granted,
                needed_for: "being controlled by a peer".into(),
            })
            .into();
        s.key_storage = "a file in the home (the default keyring is not saved to disk)".into();
        s.desktop.place = Some("this device cannot place windows".into());
        let volume = |volume| {
            Some(Playing {
                to: Destination::Speakers,
                volume,
                muted: false,
            })
        };
        s.contexts[1].plan = Some(ContextPlan {
            placements: Vec::new(),
            views: vec![wsf_core::kvm::ViewAssignment {
                slot: 0,
                peer: mac,
                monitor: screens[1],
                target: DisplayTarget::Screen(screens[0]),
            }],
            differences: vec![Difference::Sound {
                peer: mac,
                source: AudioSource::System,
                from: volume(35),
                to: volume(60),
            }],
        });
        s.contexts[1].actions = vec![
            Action::Launch {
                program: "/bin/a".into(),
                args: Vec::new(),
            },
            Action::Place {
                program: "/bin/a".into(),
                monitor: screens[0],
                area: Area::Full,
            },
        ];
        let item = |error: Option<&str>| ItemReport {
            item: "key map for MacBook Pro".into(),
            error: error.map(String::from),
        };
        s.context_report = Some(ContextReport {
            id: ContextId([1; 16]),
            name: "Work".into(),
            op: ContextAction::Switch,
            devices: [
                DeviceOutcome::Done {
                    items: vec![item(None), item(Some("not paired with this device"))],
                },
                DeviceOutcome::NotAllowed,
            ]
            .map(|outcome| DeviceReport {
                device: mac,
                name: "MacBook Pro".into(),
                outcome,
            })
            .into(),
        });
        let failed = Failed(Problem::WriteFailed);
        let states = [Running, Waiting, Saved, Sent, failed];
        let ways = [Direction::Incoming, Direction::Outgoing];
        s.transfers = (states.into_iter().enumerate())
            .flat_map(|(i, state)| ways.map(|way| (i as u32, way, state)))
            .map(|(id, way, state)| transfer(id, way, "holiday.mov", state))
            .collect();
        s.clips = vec![
            clip(1, ClipKind::Image, Some(MAC), &[ClipState::Receiving]),
            clip(2, ClipKind::Files, None, &[ClipState::Sending]),
            clip(
                3,
                ClipKind::Text,
                None,
                &[ClipState::Failed(ClipProblem::Stalled)],
            ),
        ];
        s
    }

    /// What the app does with a snapshot, without a word of what it says.
    fn decisions(s: &Snapshot, os: &str) -> Vec<String> {
        fn menu(entries: &[MenuEntry]) -> Vec<String> {
            let entry = |e: &MenuEntry| match e {
                MenuEntry::Item { action, .. } => format!("{action:?}"),
                MenuEntry::Check {
                    checked, action, ..
                } => format!("{checked} {action:?}"),
                MenuEntry::Submenu { entries, .. } => menu(entries).join(", "),
                MenuEntry::Separator => "-".into(),
            };
            entries.iter().map(entry).collect()
        }
        macro_rules! of {
            ($rows:expr, $row:ident => $($part:expr),+) => {
                $rows.into_iter().map(|$row| format!("{:?}", ($($part,)+))).collect::<Vec<_>>()
            };
        }
        let service = ServiceView::Connected(s);
        let mut all = menu(&tray_menu(service, os));
        all.push(tray_status(service).1.to_string());
        for p in &s.peers {
            let id = p.peer.id;
            all.extend(of!(permission_rows(s, p, os), r => r.what, r.on, r.locked, r.toggle(id)));
            all.extend(of!(activity_rows(s, p, os), r => r.kind, r.warn));
            all.extend(of!([camera_row(s, p, os)], r => r.on, r.locked, r.running, r.toggle()));
            all.extend(of!(heard_rows(s, p, os), r => r.permission.what, r.live));
            all.extend(of!(monitor_actions(s, p), r => r.1));
            all.extend(of!(placement_options(p), o => o.side, o.on, o.command));
            all.extend(of!([p], p => send_file_block(s, p).is_some(), wake_block(p).is_some()));
            all.extend(of!(preset_rows(s, id), r => r.on, r.toggle));
        }
        all.extend(
            of!(sound_rows(s), r => r.on, r.locked, r.running, r.echo, &r.stats, r.toggle()),
        );
        for info in &s.contexts {
            let c = context_card(s, info, os);
            let preview = context_preview(s, info, os).into_iter();
            for p in preview {
                all.extend(of!(p.changes, r => r.of, r.keep.map(|(_, line)| line)));
                all.push(p.missing.len().to_string());
            }
            all.extend(of!(&c.items, i => i.running, i.state.is_some()));
            all.extend(of!(&c.clipboard, r => r.on, r.locked, &r.command));
            all.extend(of!(&c.actions, a => a.cannot.is_some(), &a.remove));
            all.extend(of!([&c], c => &c.id, c.active, c.quiet.locked));
        }
        let report = context_report(s, os).map(|last| last.rows);
        all.extend(of!(report.unwrap(), r => r.warn, r.failures.len()));
        let displays = shown_here(s).into_iter().chain(viewed_by_peers(s, os));
        all.extend(of!(displays, d => d.running, d.stop, d.revoke));
        all.extend(of!(ability_rows(s, os), r => r.status, r.repeats));
        all.extend(of!(settings_rows(s, os), r => r.on, r.restart, r.toggle()));
        let ways = file_rows(s, &noon(), os).into_iter();
        let ways = ways.chain(clips_in_progress(s, &noon()));
        all.extend(of!(ways, r => r.key, r.warn, r.progress, r.cancel, r.incoming));
        all.extend(of!(clip_rows(s, &noon(), os), r => r.kind, r.problems.len(), r.copy, r.share));
        all
    }

    /// In another language the app says something else and does the same: a
    /// decision that looks at a shown text goes another way there.
    #[test]
    fn the_language_changes_words_and_no_decision() {
        let s = everything();
        for os in ["windows", "macos"] {
            i18n::set(Some(i18n::Language::English));
            let (words, english) = (sharing_text(&s, os), decisions(&s, os));
            i18n::show_marked();
            assert_ne!(sharing_text(&s, os), words);
            assert_eq!(decisions(&s, os), english);
        }
        // For the next test, which can run on this thread.
        i18n::set(None);
    }
}
