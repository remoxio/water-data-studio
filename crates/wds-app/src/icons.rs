//! The app's icons: Tabler (MIT), and Material Design Icons (Apache-2.0)
//! where Tabler has none. SVGs are under assets/icons, with their licenses.

use gpui_kit::SharedString;
use gpui_kit::assets::IconNamed;

macro_rules! icons {
    ($($name:ident => $file:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum AppIcon {
            $($name,)*
        }

        impl IconNamed for AppIcon {
            fn path(self) -> SharedString {
                match self {
                    $(AppIcon::$name => concat!("wds/", $file),)*
                }
                .into()
            }
        }

        const FILES: &[(&str, &[u8])] = &[
            $((concat!("wds/", $file), include_bytes!(concat!("../assets/icons/", $file))),)*
        ];
    };
}

icons! {
    Activity => "tabler/activity.svg",
    AppWindow => "tabler/app-window.svg",
    ArrowDownAZ => "tabler/sort-ascending-letters.svg",
    ArrowRightLeft => "tabler/arrows-exchange.svg",
    Asterisk => "tabler/asterisk.svg",
    Box => "tabler/box.svg",
    CalendarTime => "tabler/calendar-time.svg",
    CaseLower => "tabler/letter-case-lower.svg",
    CaseUpper => "tabler/letter-case-upper.svg",
    Check => "tabler/check.svg",
    ChevronDown => "tabler/chevron-down.svg",
    ChevronRight => "tabler/chevron-right.svg",
    ChevronsDown => "tabler/chevrons-down.svg",
    ChevronsUp => "tabler/chevrons-up.svg",
    CircleMinus => "tabler/circle-x.svg",
    CircleQuestionMark => "tabler/help-circle.svg",
    ClipboardPaste => "tabler/clipboard.svg",
    Columns3 => "tabler/table-column.svg",
    Container => "tabler/container.svg",
    Copy => "tabler/copy.svg",
    CopyPlus => "tabler/copy-plus.svg",
    Cpu => "tabler/cpu.svg",
    Database => "tabler/database.svg",
    Dices => "tabler/dice-5.svg",
    Diff => "tabler/math-symbols.svg",
    Dot => "tabler/point.svg",
    Dots => "tabler/dots.svg",
    Eye => "tabler/eye.svg",
    EyeOff => "tabler/eye-off.svg",
    FileCheck => "tabler/file-check.svg",
    FileCode => "tabler/file-code.svg",
    FileCog => "tabler/file-settings.svg",
    FileDown => "tabler/file-download.svg",
    FileInput => "tabler/file-import.svg",
    FileOutput => "tabler/file-export.svg",
    FilePen => "tabler/file-pencil.svg",
    FilePlus => "tabler/file-plus.svg",
    FileSearch => "tabler/file-search.svg",
    Files => "tabler/files.svg",
    FlaskConical => "tabler/flask.svg",
    FolderClosed => "tabler/folder.svg",
    FolderKanban => "tabler/briefcase.svg",
    FolderOpen => "tabler/folder-open.svg",
    GitCompareArrows => "tabler/git-compare.svg",
    HardDrive => "mdi/harddisk.svg",
    Info => "tabler/info-square.svg",
    KeyRound => "tabler/key.svg",
    Languages => "tabler/language.svg",
    Layers => "tabler/stack-2.svg",
    Layers2 => "tabler/stack-3.svg",
    ListOrdered => "tabler/list-numbers.svg",
    ListPlus => "tabler/row-insert-bottom.svg",
    ListSearch => "tabler/list-search.svg",
    ListTree => "tabler/list-tree.svg",
    ListX => "tabler/row-remove.svg",
    Loader => "tabler/loader-2.svg",
    MonitorCog => "tabler/device-desktop-cog.svg",
    Network => "tabler/sitemap.svg",
    Package => "tabler/package.svg",
    PenLine => "tabler/pencil-minus.svg",
    Pencil => "tabler/pencil.svg",
    Play => "tabler/player-play.svg",
    PlugZap => "tabler/plug-connected.svg",
    Plus => "tabler/plus.svg",
    Printer => "tabler/printer.svg",
    Redo2 => "tabler/arrow-forward-up.svg",
    RefreshCcw => "tabler/refresh-dot.svg",
    RefreshCw => "tabler/refresh.svg",
    Replace => "tabler/replace.svg",
    RotateCcw => "tabler/restore.svg",
    Rows3 => "tabler/list-details.svg",
    Save => "tabler/device-floppy.svg",
    SaveAll => "tabler/file-arrow-right.svg",
    ScanSearch => "tabler/zoom-scan.svg",
    Scissors => "tabler/scissors.svg",
    ScrollText => "tabler/script.svg",
    Search => "tabler/search.svg",
    Server => "tabler/server.svg",
    ServerCog => "tabler/server-cog.svg",
    Shield => "tabler/shield.svg",
    ShieldCheck => "tabler/shield-check.svg",
    ShieldOff => "tabler/shield-off.svg",
    ShieldPlus => "tabler/shield-plus.svg",
    ShieldStar => "tabler/shield-star.svg",
    ShieldUp => "tabler/shield-up.svg",
    ShieldX => "tabler/shield-x.svg",
    Sigma => "tabler/sum.svg",
    SlidersHorizontal => "tabler/adjustments-horizontal.svg",
    Sparkles => "tabler/sparkles.svg",
    Square => "tabler/player-stop.svg",
    SquareDashed => "tabler/marquee-2.svg",
    SquareFunction => "tabler/math-function.svg",
    SquarePen => "tabler/edit.svg",
    SquarePlay => "tabler/player-track-next.svg",
    SquareTerminal => "tabler/code.svg",
    Table => "tabler/table.svg",
    Table2 => "tabler/table-down.svg",
    TableProperties => "tabler/table-options.svg",
    Terminal => "tabler/terminal-2.svg",
    ToggleRight => "tabler/toggle-right.svg",
    Trash => "tabler/trash.svg",
    TriangleAlert => "tabler/alert-triangle.svg",
    Type => "tabler/typography.svg",
    Undo2 => "tabler/arrow-back-up.svg",
    Unplug => "tabler/plug-connected-x.svg",
    User => "tabler/user.svg",
    UserCog => "tabler/user-cog.svg",
    Users => "tabler/users.svg",
    Variable => "tabler/variable.svg",
    Workflow => "tabler/schema.svg",
    Wrench => "tabler/tool.svg",
    X => "tabler/x.svg",
    Zap => "tabler/bolt.svg",
}

pub fn load(path: &str) -> Option<&'static [u8]> {
    FILES.iter().find(|(p, _)| *p == path).map(|(_, svg)| *svg)
}

pub fn list(prefix: &str) -> Vec<SharedString> {
    FILES
        .iter()
        .filter(|(path, _)| path.starts_with(prefix))
        .map(|(path, _)| (*path).into())
        .collect()
}
