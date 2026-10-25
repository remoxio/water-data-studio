//! Keyboard shortcut profiles. The menus give each command Water Data
//! Studio's keys; a profile gives other keys to the commands it knows, as
//! SSMS, DataGrip, Aqua Data Studio or VS Code have them, and the others keep
//! Water Data Studio's unless the profile uses them. The user's changes are
//! kept per profile, on top of it.
//!
//! Keys are written as GPUI binds them, `secondary` being Cmd on macOS and
//! Ctrl elsewhere. ` | ` separates a command's keys; `pc:`, `mac:`, `linux:`
//! and `win:` limit one to those systems.

use std::collections::BTreeMap;

use gpui_kit::{Action, App, Global, KeyBinding, Keystroke, SharedString};
use serde_json::{Map, Value};

use crate::menus::{QUERY_WINDOW, SERVER_TREE};
use crate::options::{self, Options};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Os {
    Linux,
    Windows,
    Mac,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Linux
        }
    }

    fn has(self, prefix: &str) -> Option<bool> {
        Some(match prefix {
            "pc" => self != Os::Mac,
            "mac" => self == Os::Mac,
            "linux" => self == Os::Linux,
            "win" => self == Os::Windows,
            _ => return None,
        })
    }
}

/// Where a command's keys work.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    Anywhere,
    QueryWindow,
    /// A Query Analyzer or a text editor tab.
    Documents,
    ServerTree,
    FileTree,
    /// Any text field, the Query Analyzer's editor too.
    Editor,
    Grid,
    Diagram,
}

impl Place {
    /// A Query Analyzer's keys also go before its editor's own.
    fn contexts(self) -> &'static [Option<&'static str>] {
        match self {
            Place::Anywhere => &[None],
            Place::QueryWindow => &[Some(QUERY_WINDOW), Some("QueryWindow > Input")],
            Place::Documents => &[
                Some(QUERY_WINDOW),
                Some("QueryWindow > Input"),
                Some(crate::text_editor::CONTEXT),
                Some("TextEditor > Input"),
            ],
            Place::ServerTree => &[Some(SERVER_TREE)],
            Place::FileTree => &[Some(crate::files_panel::CONTEXT)],
            Place::Editor => &[Some("Input")],
            Place::Grid => &[Some("DataTable")],
            Place::Diagram => &[Some(crate::er_view::CONTEXT)],
        }
    }

    /// Whether the same keys would reach both.
    pub fn overlaps(self, other: Self) -> bool {
        use Place::*;
        match (self, other) {
            (Anywhere, _) | (_, Anywhere) => true,
            (QueryWindow | Documents, Editor | Grid | QueryWindow | Documents)
            | (Editor | Grid, QueryWindow | Documents) => true,
            _ => self == other,
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Place::Anywhere => "Anywhere in Water Data Studio.",
            Place::QueryWindow => "In a Query Analyzer.",
            Place::Documents => "In a Query Analyzer or a text editor.",
            Place::ServerTree => "In the Servers panel.",
            Place::FileTree => "In the Files panel.",
            Place::Editor => "While typing in an editor or a field.",
            Place::Grid => "In a grid of rows.",
            Place::Diagram => "In an ER diagram.",
        }
    }
}

pub struct Command {
    /// The action's name, or for one of no action of its own its menu and
    /// label: "File › Save".
    pub id: SharedString,
    /// The menus it is in and its label there.
    pub entries: Vec<(SharedString, SharedString)>,
    pub place: Place,
    pub action: Box<dyn Action>,
    /// Water Data Studio's keys.
    pub spec: String,
    /// Not built yet: bound, to say so, but not listed.
    pub pending: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    Wds,
    Ssms,
    DataGrip,
    Ads,
    VsCode,
}

/// The profiles' names, as Settings offers them.
pub const PROFILES: &[&str] = &[
    "Water Data Studio",
    "SQL Server Management Studio",
    "JetBrains DataGrip",
    "Aqua Data Studio",
    "Visual Studio Code",
];

impl Profile {
    pub const ALL: [Profile; 5] = [
        Profile::Wds,
        Profile::Ssms,
        Profile::DataGrip,
        Profile::Ads,
        Profile::VsCode,
    ];

    pub fn name(self) -> &'static str {
        PROFILES[self as usize]
    }

    pub fn named(name: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|profile| profile.name() == name)
            .unwrap_or(Profile::Wds)
    }

    /// Kept under this in options.json.
    fn key(self) -> &'static str {
        match self {
            Profile::Wds => "wds",
            Profile::Ssms => "ssms",
            Profile::DataGrip => "datagrip",
            Profile::Ads => "ads",
            Profile::VsCode => "vscode",
        }
    }

    fn table(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Profile::Wds => &[],
            Profile::Ssms => SSMS,
            Profile::DataGrip => DATAGRIP,
            Profile::Ads => ADS,
            Profile::VsCode => VS_CODE,
        }
    }
}

/// SQL Server Management Studio. It has no macOS version: there Ctrl is ⌘.
const SSMS: &[(&str, &str)] = &[
    ("wds::QueryBuilder", "pc:secondary-shift-q"),
    ("wds::Execute", "f5 | secondary-e"),
    ("Query › Parse", "pc:secondary-f5"),
    ("Query › Stop", "pc:alt-pause | mac:cmd-."),
    ("wds::ExecuteExplain", "secondary-l"),
    ("wds::ResultsToggle", "secondary-r"),
    ("wds::ResultsGrid", "secondary-d"),
    ("wds::ResultsText", "secondary-t"),
    ("wds::Describe", "alt-f1"),
    ("wds::ToLowerCase", "secondary-shift-l"),
    ("wds::ToUpperCase", "secondary-shift-u"),
    (
        "wds::ToggleLineComment",
        "secondary-k secondary-c | secondary-k secondary-u | secondary-/",
    ),
    ("wds::RefreshAutoSchema", "secondary-shift-r"),
    (
        "Editor › Show Completions",
        "ctrl-space | secondary-j | mac:alt-escape",
    ),
    ("wds::ToggleServerPanel", "f8"),
];

/// DataGrip's default keymaps, for Windows and Linux and for macOS.
const DATAGRIP: &[(&str, &str)] = &[
    (
        "wds::QueryAnalyzer",
        "pc:secondary-shift-f10 | mac:cmd-shift-l",
    ),
    ("wds::Execute", "secondary-enter"),
    ("Query › Stop", "secondary-f2"),
    ("Servers Panel › Refresh", "pc:secondary-f5 | mac:cmd-r"),
    ("Files Panel › Refresh", "pc:secondary-f5 | mac:cmd-r"),
    ("input::Replace", "pc:secondary-r | mac:cmd-r"),
    ("Edit › Go to Line...", "pc:secondary-g | mac:cmd-l"),
    (
        "wds::ToggleBlockComment",
        "pc:secondary-shift-/ | mac:cmd-alt-/",
    ),
    ("Code › Format Script", "pc:secondary-alt-l | mac:cmd-alt-l"),
    ("wds::ShowSettings", "pc:secondary-alt-s | mac:cmd-,"),
    ("wds::CloseTab", "pc:secondary-f4 | mac:cmd-w"),
    ("wds::Describe", "pc:secondary-q | mac:f1"),
    ("Edit › Toggle Bookmark", "pc:f11 | mac:f3"),
    ("Edit › Next Highlighted Error", "f2"),
    ("Edit › Previous Highlighted Error", "shift-f2"),
    ("wds::Fold", "secondary--"),
    ("wds::Unfold", "secondary-="),
    ("wds::FoldAll", "secondary-shift--"),
    ("wds::UnfoldAll", "secondary-shift-="),
    ("wds::FoldSelection", "secondary-."),
];

/// Aqua Data Studio's keys, as its menus show them on Windows and Linux;
/// on macOS with ⌘ for Ctrl.
const ADS: &[(&str, &str)] = &[
    ("wds::QueryAnalyzer", "secondary-q"),
    ("wds::QueryBuilder", "secondary-alt-q"),
    ("File › New in Current Window", "secondary-n"),
    ("wds::NewWindow", "secondary-alt-n"),
    ("wds::CloseWindow", "pc:alt-f4"),
    ("wds::FindNext", "f3"),
    ("wds::FindPrevious", "shift-f3"),
    ("input::Replace", "secondary-h"),
    ("wds::FindWordAtCaret", "secondary-f3"),
    ("Edit › Go to Line...", "secondary-g"),
    ("Edit › Toggle Bookmark", "secondary-shift-m"),
    ("Edit › Previous Bookmark", "secondary-shift-up"),
    ("Edit › Next Bookmark", "secondary-shift-down"),
    ("wds::Fold", "secondary-alt--"),
    ("wds::Unfold", "secondary-alt-="),
    ("wds::FoldAll", "secondary-shift--"),
    ("wds::UnfoldAll", "secondary-shift-="),
    ("Edit › Next Highlighted Error", "f2"),
    ("Edit › Previous Highlighted Error", "shift-f2"),
    ("Edit › Next Change", "secondary-alt-shift-down"),
    ("Edit › Previous Change", "secondary-alt-shift-up"),
    ("Server › Delete Server Group", "pc:delete"),
    ("wds::RegisterServerClone", "pc:shift-insert"),
    ("wds::RegisterServer", "pc:insert"),
    ("wds::UnregisterServer", "pc:delete"),
    ("wds::Connect", "pc:secondary-insert"),
    ("File › New › Query Analyzer Clone", "secondary-shift-q"),
    ("wds::Execute", "f5 | secondary-e"),
    ("Query › Parse", "secondary-alt-a"),
    ("wds::ResultsGrid", "secondary-g"),
    ("wds::ResultsText", "secondary-t"),
    ("Query › Execute Current", "secondary-enter"),
    ("Query › Stop", "secondary-alt-backspace"),
    ("wds::ToggleAutoComplete", "secondary-shift-u"),
    ("Query › SQL History", "secondary-alt-h"),
    ("Query › Show Text", "alt-f7"),
    ("Query › Show Text History", "alt-f8"),
    ("Query › Show Grid", "alt-f10"),
    ("wds::NewSelect", "secondary-alt-s"),
    ("wds::NewInsert", "secondary-alt-i"),
    ("wds::NewUpdate", "secondary-alt-u"),
    ("wds::NewDelete", "secondary-alt-d"),
    ("wds::FillInColumns", "secondary-alt-c"),
    ("wds::FillInAliasedColumns", "secondary-alt-x"),
    ("wds::FillInValues", "secondary-alt-v"),
    ("wds::ToggleBlockComment", "secondary-shift-/"),
    ("wds::SqlToUpperCase", "secondary-alt-p"),
    ("wds::SqlToLowerCase", "secondary-alt-l"),
    ("wds::ConvertToValueList", "secondary-alt-o"),
    ("wds::DataMasking", "secondary-alt-k"),
    ("wds::RandomDataGenerator", "secondary-shift-n"),
    ("Tools › Manage Unit Tests", "secondary-alt-m"),
    ("Window › Show/Hide Editor Window", "secondary-alt-f6"),
    ("Window › Show/Hide Query Results", "secondary-alt-f11"),
    ("wds::ToggleAllPanels", "secondary-alt-f12"),
    ("wds::ToggleServerPanel", "f1"),
    ("wds::ToggleFilePanel", "f2"),
    ("wds::ToggleProjectPanel", "f3"),
    ("wds::ToggleAiPanel", "f4"),
    ("Window › Show/Hide Detail Panel", "secondary-alt-f5"),
    ("Window › Last Tab", "alt-9"),
    ("Window › Next Inner Tab", "secondary-1"),
    ("Window › Rename Current Tab", "secondary-alt-t"),
    ("wds::CloseTab", "secondary-w | secondary-f4"),
    ("Window › Close All Tabs", "secondary-alt-f4"),
    ("Window › Focus Top/Bottom inside Tab", "secondary-2"),
    ("Window › Focus Tree/Document", "secondary-3"),
];

/// Visual Studio Code's, with its SQL Server extension's Execute.
const VS_CODE: &[(&str, &str)] = &[
    ("wds::Execute", "secondary-shift-e | f5"),
    ("wds::ToggleBlockComment", "shift-alt-a"),
    ("wds::Fold", "pc:secondary-shift-[ | mac:cmd-alt-["),
    ("wds::Unfold", "pc:secondary-shift-] | mac:cmd-alt-]"),
    ("wds::ToggleServerPanel", "secondary-b"),
    ("wds::ResultsToggle", "secondary-j"),
    ("wds::KeyboardShortcuts", "secondary-k secondary-s"),
    ("Code › Format Statement", "secondary-k secondary-f"),
    ("Code › Format Script", "shift-alt-f"),
    (
        "wds::NextTab",
        "ctrl-tab | pc:secondary-pagedown | mac:cmd-alt-right",
    ),
    (
        "wds::PreviousTab",
        "ctrl-shift-tab | pc:secondary-pageup | mac:cmd-alt-left",
    ),
];

/// One keystroke with `secondary` resolved and its modifiers in GPUI's
/// order, so equal keys compare equal.
fn stroke(text: &str, os: Os) -> String {
    // fn, ctrl, alt, cmd, shift
    let mut on = [false; 5];
    let mut rest = text;
    // `ctrl--` is the minus key.
    while let Some((modifier, after)) = rest.split_once('-')
        && !after.is_empty()
    {
        let ix = match modifier {
            "fn" => 0,
            "ctrl" => 1,
            "alt" => 2,
            "cmd" | "super" | "win" => 3,
            "shift" => 4,
            "secondary" if os == Os::Mac => 3,
            "secondary" => 1,
            _ => break,
        };
        on[ix] = true;
        rest = after;
    }
    ["fn", "ctrl", "alt", "cmd", "shift"]
        .into_iter()
        .zip(on)
        .filter_map(|(name, on)| on.then_some(name))
        .chain([rest])
        .collect::<Vec<_>>()
        .join("-")
}

/// Keys as compared and kept: `secondary-k secondary-0` is `ctrl-k ctrl-0`.
pub fn normal(keys: &str, os: Os) -> String {
    keys.split_whitespace()
        .map(|text| stroke(text, os))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The keys `spec` gives on `os`.
pub fn spec_keys(spec: &str, os: Os) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for alternative in spec.split(" | ").map(str::trim) {
        let keys_here = match alternative.split_once(':') {
            Some((prefix, rest)) => match os.has(prefix) {
                Some(true) => rest,
                Some(false) => continue,
                None => alternative,
            },
            None => alternative,
        };
        let key = normal(keys_here, os);
        if !key.is_empty() && !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

/// Shift with a key that has a character above it arrives as that
/// character, without the Shift: Ctrl+Shift+/ as Ctrl+?.
fn shifted(keys: &str) -> Option<String> {
    const ABOVE: &[(&str, &str)] = &[
        ("`", "~"),
        ("1", "!"),
        ("2", "@"),
        ("3", "#"),
        ("4", "$"),
        ("5", "%"),
        ("6", "^"),
        ("7", "&"),
        ("8", "*"),
        ("9", "("),
        ("0", ")"),
        ("-", "_"),
        ("=", "+"),
        ("[", "{"),
        ("]", "}"),
        ("\\", "|"),
        (";", ":"),
        ("'", "\""),
        (",", "<"),
        (".", ">"),
        ("/", "?"),
    ];
    let mut changed = false;
    let strokes: Vec<String> = keys
        .split_whitespace()
        .map(|stroke| {
            let Some((modifiers, key)) = stroke
                .strip_suffix("--")
                .map(|modifiers| (modifiers, "-"))
                .or_else(|| stroke.rsplit_once('-'))
            else {
                return stroke.to_owned();
            };
            let Some(without) = modifiers
                .strip_suffix("-shift")
                .or_else(|| (modifiers == "shift").then_some(""))
            else {
                return stroke.to_owned();
            };
            match ABOVE.iter().find(|(plain, _)| *plain == key) {
                Some((_, above)) => {
                    changed = true;
                    match without {
                        "" => (*above).to_owned(),
                        without => format!("{without}-{above}"),
                    }
                }
                None => stroke.to_owned(),
            }
        })
        .collect();
    changed.then(|| strokes.join(" "))
}

/// What the system does with `keys`, if anything: whether it keeps them
/// from the app altogether, why, and the command they are for.
pub struct Taken {
    pub always: bool,
    pub why: &'static str,
    pub owner: Option<&'static str>,
}

pub fn taken(keys: &str, os: Os) -> Option<Taken> {
    let hard = |why| {
        Some(Taken {
            always: true,
            why,
            owner: None,
        })
    };
    let soft = |why| {
        Some(Taken {
            always: false,
            why,
            owner: None,
        })
    };
    let owned = |owner, why| {
        Some(Taken {
            always: true,
            why,
            owner: Some(owner),
        })
    };
    match (os, keys) {
        (Os::Mac, "cmd-q") => owned("wds::Quit", "macOS quits apps with it."),
        (Os::Mac, "cmd-h") => owned("wds::Hide", "macOS hides the app with it."),
        (Os::Mac, "alt-cmd-h") => owned("wds::HideOthers", "macOS hides the other apps with it."),
        (Os::Mac, "cmd-shift-q" | "ctrl-cmd-q") => {
            hard("macOS logs out or locks the screen with it.")
        }
        (Os::Mac, "alt-cmd-d") => hard("macOS shows or hides the Dock with it."),
        (Os::Mac, "cmd-shift-/" | "cmd-?") => hard("macOS opens the Help menu's search with it."),
        (Os::Mac, "cmd-f3" | "f11") => hard("macOS shows the desktop with it."),
        (Os::Mac, "cmd-f5" | "alt-cmd-f5") => {
            hard("macOS turns on VoiceOver or Accessibility with it.")
        }
        (Os::Mac, "cmd-space" | "cmd-tab" | "cmd-shift-tab" | "alt-cmd-escape") => {
            hard("macOS opens Spotlight or switches apps with it.")
        }
        (Os::Mac, "ctrl-up" | "ctrl-down" | "ctrl-left" | "ctrl-right") => {
            hard("macOS opens Mission Control or switches spaces with it.")
        }
        (Os::Mac, "cmd-shift-3" | "cmd-shift-4" | "cmd-shift-5") => {
            hard("macOS takes screenshots with it.")
        }
        (Os::Mac, "alt-cmd-m") => soft("macOS apps minimize all their windows with it."),
        (Os::Mac, "cmd-m") => soft("macOS apps minimize the window with it."),
        (Os::Mac, "ctrl-space") => soft("macOS switches the input source with it."),
        (Os::Linux, "ctrl-alt-backspace" | "ctrl-alt-delete") => {
            hard("Linux desktops end the session with it.")
        }
        (Os::Linux, keys)
            if keys
                .strip_prefix("ctrl-alt-f")
                .is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))) =>
        {
            hard("Linux switches to a text console with it.")
        }
        (Os::Linux, "ctrl-f1" | "ctrl-f2" | "ctrl-f3" | "ctrl-f4") => {
            soft("KDE Plasma switches desktops with it.")
        }
        (Os::Linux, "ctrl-alt-l") => soft("KDE Plasma locks the screen with it."),
        (Os::Linux, "ctrl-alt-t") => soft("KDE Plasma and Ubuntu open a terminal with it."),
        (Os::Linux, "alt-f1" | "alt-f2" | "alt-space") => {
            soft("Linux desktops open their launcher with it.")
        }
        (Os::Linux, "alt-f7" | "alt-f8" | "alt-f10") => {
            soft("GNOME moves, resizes or maximizes the window with it.")
        }
        (Os::Linux, "ctrl-shift-u") => soft("IBus starts typing a Unicode character with it."),
        (Os::Linux, "ctrl-alt-up" | "ctrl-alt-down" | "ctrl-alt-left" | "ctrl-alt-right") => {
            soft("Linux desktops switch workspaces with it.")
        }
        (Os::Windows, "ctrl-alt-delete" | "ctrl-shift-escape" | "alt-tab" | "ctrl-escape") => {
            hard("Windows keeps it for itself.")
        }
        (Os::Linux | Os::Windows, "alt-f4") => {
            owned("wds::CloseWindow", "The desktop closes the window with it.")
        }
        (Os::Windows, keys)
            if keys
                .strip_prefix("ctrl-alt-")
                .is_some_and(|key| key.chars().count() == 1) =>
        {
            soft("Many keyboard layouts type a character with it: AltGr is Ctrl+Alt.")
        }
        _ => None,
    }
}

/// `keys` without those the system keeps, but for the command they are for.
fn usable(id: &str, keys: Vec<String>, os: Os) -> Vec<String> {
    keys.into_iter()
        .filter(|key| match taken(key, os) {
            Some(taken) if taken.always => taken.owner == Some(id),
            _ => true,
        })
        .collect()
}

/// Each command's keys in `profile` on `os`. A profile's keys for a command
/// replace Water Data Studio's; the commands it has no keys for keep Water
/// Data Studio's, but for those it gives another command where both reach.
pub fn profile_keys(commands: &[Command], profile: Profile, os: Os) -> Vec<Vec<String>> {
    let wds: Vec<Vec<String>> = commands
        .iter()
        .map(|command| usable(&command.id, spec_keys(&command.spec, os), os))
        .collect();
    let own: Vec<Option<Vec<String>>> = commands
        .iter()
        .map(|command| {
            let (_, spec) = profile
                .table()
                .iter()
                .find(|(id, _)| *id == command.id.as_ref())?;
            let keys = usable(&command.id, spec_keys(spec, os), os);
            // A command of none on this system keeps Water Data Studio's.
            (spec.trim().is_empty() || !keys.is_empty()).then_some(keys)
        })
        .collect();
    commands
        .iter()
        .enumerate()
        .map(|(ix, command)| match &own[ix] {
            Some(keys) => keys.clone(),
            None => wds[ix]
                .iter()
                .filter(|key| {
                    !commands.iter().enumerate().any(|(other, them)| {
                        own[other].as_ref().is_some_and(|keys| keys.contains(key))
                            && !wds[other].contains(key)
                            && them.place.overlaps(command.place)
                    })
                })
                .cloned()
                .collect(),
        })
        .collect()
}

/// The commands with their keys in effect.
pub struct Keymap {
    pub commands: Vec<Command>,
    /// The menus, in their order.
    pub groups: Vec<SharedString>,
    pub profile: Profile,
    /// The user's keys, per profile, then command.
    custom: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// The profile's keys, per command.
    pub defaults: Vec<Vec<String>>,
    pub keys: Vec<Vec<String>>,
    /// GPUI Kit's own, which stay.
    pub base: Vec<KeyBinding>,
}

impl Global for Keymap {}

impl Keymap {
    fn changes(&self) -> Option<&BTreeMap<String, Vec<String>>> {
        self.custom.get(self.profile.key())
    }

    /// Whether the user changed keys of the profile.
    pub fn custom(&self) -> bool {
        self.changes().is_some_and(|changes| !changes.is_empty())
    }

    pub fn changed(&self, ix: usize) -> bool {
        self.changes()
            .is_some_and(|changes| changes.contains_key(self.commands[ix].id.as_ref()))
    }

    fn resolve(&mut self) {
        let os = Os::current();
        self.defaults = profile_keys(&self.commands, self.profile, os);
        let changes = self.changes();
        self.keys = self
            .commands
            .iter()
            .zip(&self.defaults)
            .map(|(command, keys)| {
                changes
                    .and_then(|changes| changes.get(command.id.as_ref()))
                    .unwrap_or(keys)
                    .clone()
            })
            .collect();
    }

    pub fn index_of(&self, action: &dyn Action) -> Option<usize> {
        self.commands
            .iter()
            .position(|command| command.action.partial_eq(action))
    }

    /// The keys of `action`'s command.
    pub fn keys_of(&self, action: &dyn Action) -> &[String] {
        self.index_of(action)
            .map_or(&[], |ix| self.keys[ix].as_slice())
    }

    fn save(cx: &mut App) {
        let keymap = cx.global::<Keymap>();
        let custom: Map<String, Value> = keymap
            .custom
            .iter()
            .filter(|(_, changes)| !changes.is_empty())
            .map(|(profile, changes)| {
                let changes = changes
                    .iter()
                    .map(|(id, keys)| (id.clone(), Value::from(keys.clone())))
                    .collect();
                (profile.clone(), Value::Object(changes))
            })
            .collect();
        let name = keymap.profile.name();
        let options = cx.global_mut::<Options>();
        options.set(options::KEYMAP_PROFILE, Value::String(name.to_owned()));
        options.keep(options::KEYMAP_CUSTOM, Value::Object(custom));
        let _ = options.save();
    }
}

fn load_custom(options: &Options) -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
    let os = Os::current();
    let Some(Value::Object(profiles)) = options.kept(options::KEYMAP_CUSTOM) else {
        return BTreeMap::new();
    };
    profiles
        .iter()
        .filter_map(|(profile, changes)| {
            let changes = changes
                .as_object()?
                .iter()
                .filter_map(|(id, keys)| {
                    let keys = keys
                        .as_array()?
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|keys| normal(keys, os))
                        .filter(|keys| valid(keys))
                        .collect();
                    Some((id.clone(), keys))
                })
                .collect();
            Some((profile.clone(), changes))
        })
        .collect()
}

fn valid(keys: &str) -> bool {
    !keys.is_empty()
        && keys
            .split_whitespace()
            .all(|key| Keystroke::parse(key).is_ok())
}

/// Takes the menus' commands and binds their keys. GPUI Kit's own bindings
/// must be all there are so far.
pub fn init(commands: Vec<Command>, groups: Vec<SharedString>, cx: &mut App) {
    let base = cx.key_bindings().borrow().bindings().cloned().collect();
    let options = cx.global::<Options>();
    let mut keymap = Keymap {
        commands,
        groups,
        profile: Profile::named(&options.text(options::KEYMAP_PROFILE)),
        custom: load_custom(options),
        defaults: Vec::new(),
        keys: Vec::new(),
        base,
    };
    keymap.resolve();
    cx.set_global(keymap);
    bind(cx);
    // Settings may pick another profile.
    cx.observe_global::<Options>(|cx| {
        let profile = Profile::named(&cx.global::<Options>().text(options::KEYMAP_PROFILE));
        if profile != cx.global::<Keymap>().profile {
            cx.global_mut::<Keymap>().profile = profile;
            changed(cx);
        }
    })
    .detach();
}

fn bind(cx: &mut App) {
    let keymap = cx.global::<Keymap>();
    let mut bindings = keymap.base.clone();
    for (command, keys) in keymap.commands.iter().zip(&keymap.keys) {
        // The last bound shows in the menus: the first of the keys.
        for keys in keys.iter().rev().filter(|keys| valid(keys)) {
            for context in command.place.contexts() {
                for keys in shifted(keys).iter().chain([keys]) {
                    bindings.push(
                        KeyBinding::load(
                            keys,
                            command.action.boxed_clone(),
                            context.map(|context| {
                                gpui_kit::KeyBindingContextPredicate::parse(context)
                                    .expect("the places' contexts parse")
                                    .into()
                            }),
                            false,
                            None,
                            &gpui_kit::DummyKeyboardMapper,
                        )
                        .expect("checked by valid()"),
                    );
                }
            }
        }
    }
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    crate::find_bar::bind_keys(cx);
    crate::debugger_window::bind_keys(cx);
}

/// Binds the keys again and shows them in the menus.
fn changed(cx: &mut App) {
    cx.global_mut::<Keymap>().resolve();
    bind(cx);
    crate::menus::refresh(cx);
}

pub fn set_profile(profile: Profile, cx: &mut App) {
    let keymap = cx.global_mut::<Keymap>();
    if keymap.profile == profile {
        return;
    }
    keymap.profile = profile;
    Keymap::save(cx);
    changed(cx);
}

/// Drops the user's changes to the profile.
pub fn reset(cx: &mut App) {
    let keymap = cx.global_mut::<Keymap>();
    let profile = keymap.profile.key();
    keymap.custom.remove(profile);
    Keymap::save(cx);
    changed(cx);
}

/// Gives command `ix` these keys. Commands in the same place lose them.
pub fn set_keys(ix: usize, keys: Vec<String>, cx: &mut App) {
    let keymap = cx.global_mut::<Keymap>();
    let place = keymap.commands[ix].place;
    let mut changes = vec![(ix, keys.clone())];
    for (other, theirs) in keymap.keys.iter().enumerate() {
        if other != ix
            && keymap.commands[other].place == place
            && theirs.iter().any(|key| keys.contains(key))
        {
            let kept = theirs
                .iter()
                .filter(|key| !keys.contains(key))
                .cloned()
                .collect();
            changes.push((other, kept));
        }
    }
    let profile = keymap.profile.key().to_owned();
    for (ix, keys) in changes {
        let id = keymap.commands[ix].id.to_string();
        let custom = keymap.custom.entry(profile.clone()).or_default();
        if keys == keymap.defaults[ix] {
            custom.remove(&id);
        } else {
            custom.insert(id, keys);
        }
    }
    Keymap::save(cx);
    changed(cx);
}

/// The keys GPUI Kit gives `action`, as an editor's Copy.
pub fn built_in(action: &dyn Action, cx: &App) -> Vec<String> {
    let os = Os::current();
    let mut keys: Vec<String> = Vec::new();
    for binding in cx
        .global::<Keymap>()
        .base
        .iter()
        .filter(|binding| binding.action().partial_eq(action))
    {
        let text = binding
            .keystrokes()
            .iter()
            .map(|stroke| stroke.inner().unparse())
            .collect::<Vec<_>>()
            .join(" ");
        let text = normal(&text, os);
        if !keys.contains(&text) {
            keys.push(text);
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menus;

    #[test]
    fn specs_per_system() {
        let spec = "mac:cmd-enter | f5 | pc:secondary-e";
        assert_eq!(spec_keys(spec, Os::Linux), ["f5", "ctrl-e"]);
        assert_eq!(spec_keys(spec, Os::Mac), ["cmd-enter", "f5"]);
        assert_eq!(spec_keys("linux:ctrl-q", Os::Windows), Vec::<String>::new());
        assert_eq!(
            spec_keys("secondary-k secondary-0", Os::Mac),
            ["cmd-k cmd-0"]
        );
        assert_eq!(spec_keys("shift-alt-a", Os::Linux), ["alt-shift-a"]);
        assert_eq!(spec_keys("secondary--", Os::Linux), ["ctrl--"]);
    }

    #[test]
    fn shifted_characters() {
        assert_eq!(shifted("ctrl-shift-/").as_deref(), Some("ctrl-?"));
        assert_eq!(shifted("ctrl-shift--").as_deref(), Some("ctrl-_"));
        assert_eq!(shifted("ctrl-shift-a"), None);
        assert_eq!(
            shifted("ctrl-k ctrl-shift-[").as_deref(),
            Some("ctrl-k ctrl-{")
        );
    }

    const SYSTEMS: [Os; 3] = [Os::Linux, Os::Windows, Os::Mac];

    fn commands(os: Os) -> Vec<Command> {
        menus::all_commands(os == Os::Mac)
    }

    #[test]
    fn profiles_name_commands_that_exist() {
        for os in SYSTEMS {
            let commands = commands(os);
            for profile in Profile::ALL {
                for (id, spec) in profile.table() {
                    assert!(
                        commands.iter().any(|command| command.id.as_ref() == *id),
                        "{} names {id}",
                        profile.name()
                    );
                    for keys in spec_keys(spec, os) {
                        assert!(valid(&keys), "{id}: {keys}");
                    }
                }
            }
        }
    }

    #[test]
    fn no_profile_gives_keys_twice_or_the_systems() {
        for os in SYSTEMS {
            let commands = commands(os);
            for profile in Profile::ALL {
                let keys = profile_keys(&commands, profile, os);
                for (ix, command) in commands.iter().enumerate() {
                    for key in &keys[ix] {
                        assert!(valid(key), "{}: {key}", command.id);
                        if let Some(taken) = taken(key, os)
                            && taken.always
                        {
                            assert_eq!(taken.owner, Some(command.id.as_ref()), "{key}");
                        }
                        if command.pending {
                            continue;
                        }
                        for (other, them) in commands.iter().enumerate().skip(ix + 1) {
                            assert!(
                                them.pending
                                    || them.place != command.place
                                    || !keys[other].contains(key),
                                "{} on {os:?}: {key} is {} and {}",
                                profile.name(),
                                command.id,
                                them.id
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn profiles_fall_back_to_water_data_studio() {
        let keys_of = |profile, os, id: &str| {
            let commands = commands(os);
            let keys = profile_keys(&commands, profile, os);
            let ix = commands
                .iter()
                .position(|command| command.id.as_ref() == id)
                .unwrap();
            keys[ix].clone()
        };
        assert_eq!(
            keys_of(Profile::Wds, Os::Linux, "wds::Execute"),
            ["f5", "ctrl-e"]
        );
        assert_eq!(
            keys_of(Profile::Wds, Os::Mac, "wds::Execute"),
            ["cmd-enter", "f5"]
        );
        // SSMS's Ctrl+D is Results to Grid, so Describe has Alt+F1.
        assert_eq!(
            keys_of(Profile::Ssms, Os::Linux, "wds::Describe"),
            ["alt-f1"]
        );
        // F5 still refreshes the tree, as in Water Data Studio.
        assert_eq!(
            keys_of(Profile::Ssms, Os::Linux, "Servers Panel › Refresh"),
            ["f5"]
        );
        // DataGrip's Ctrl+R is Replace, which takes it from Save Results.
        assert!(keys_of(Profile::DataGrip, Os::Linux, "wds::SaveResults").is_empty());
        // Aqua Data Studio's Ctrl+Alt+F12 never reaches the app on Linux.
        assert_eq!(
            keys_of(Profile::Ads, Os::Linux, "wds::ToggleAllPanels"),
            ["ctrl-shift-f12"]
        );
        // On macOS ⌘H hides the app, so Replace keeps ⌘⌥F.
        assert_eq!(
            keys_of(Profile::Ads, Os::Mac, "input::Replace"),
            ["alt-cmd-f"]
        );
        assert_eq!(keys_of(Profile::Ads, Os::Mac, "wds::Quit"), ["cmd-q"]);
        assert!(keys_of(Profile::Ads, Os::Linux, "wds::Quit").is_empty());
    }
}
