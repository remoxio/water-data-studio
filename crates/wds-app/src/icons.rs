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
    AlignLeft => "tabler/align-left.svg",
    ArrowDownAZ => "tabler/sort-ascending-letters.svg",
    ArrowUp => "tabler/arrow-up.svg",
    ArrowRightLeft => "tabler/arrows-exchange.svg",
    Asterisk => "tabler/asterisk.svg",
    Binary => "tabler/binary.svg",
    BinaryTree => "tabler/binary-tree.svg",
    Bolt => "tabler/bolt.svg",
    Box => "tabler/box.svg",
    Brackets => "tabler/brackets.svg",
    CalendarTime => "tabler/calendar-time.svg",
    CaseLower => "tabler/letter-case-lower.svg",
    Case => "tabler/letter-case.svg",
    CaseUpper => "tabler/letter-case-upper.svg",
    Certificate => "tabler/certificate.svg",
    ChartArea => "tabler/chart-area.svg",
    ChartBar => "tabler/chart-bar.svg",
    ChartLine => "tabler/chart-line.svg",
    ChartPie => "tabler/chart-pie.svg",
    Check => "tabler/check.svg",
    ChevronDown => "tabler/chevron-down.svg",
    ChevronLeft => "tabler/chevron-left.svg",
    ChevronLeftPipe => "tabler/chevron-left-pipe.svg",
    ChevronUp => "tabler/chevron-up.svg",
    ChevronRight => "tabler/chevron-right.svg",
    ChevronRightPipe => "tabler/chevron-right-pipe.svg",
    ChevronsDown => "tabler/chevrons-down.svg",
    ChevronsUp => "tabler/chevrons-up.svg",
    CircleCheck => "tabler/circle-check.svg",
    CircleMinus => "tabler/circle-x.svg",
    CircleQuestionMark => "tabler/help-circle.svg",
    ClipboardText => "tabler/clipboard-text.svg",
    Columns3 => "tabler/table-column.svg",
    Container => "tabler/container.svg",
    Copy => "tabler/copy.svg",
    CopyPlus => "tabler/copy-plus.svg",
    Cpu => "tabler/cpu.svg",
    Database => "tabler/database.svg",
    DatabaseExport => "tabler/database-export.svg",
    DatabaseImport => "tabler/database-import.svg",
    Dices => "tabler/dice-5.svg",
    Diff => "tabler/math-symbols.svg",
    Dot => "tabler/point.svg",
    Dots => "tabler/dots.svg",
    ExternalLink => "tabler/external-link.svg",
    Eye => "tabler/eye.svg",
    EyeOff => "tabler/eye-off.svg",
    File => "tabler/file.svg",
    FileCode => "tabler/file-code.svg",
    FileCog => "tabler/file-settings.svg",
    FileDown => "tabler/file-download.svg",
    FileExport => "tabler/file-export.svg",
    FileInput => "tabler/file-import.svg",
    FileOutput => "tabler/file-export.svg",
    FilePlus => "tabler/file-plus.svg",
    FileSearch => "tabler/file-search.svg",
    FileText => "tabler/file-text.svg",
    FileTypeSql => "tabler/file-type-sql.svg",
    FileTypeXml => "tabler/file-type-xml.svg",
    Files => "tabler/files.svg",
    Filter => "tabler/filter.svg",
    FlaskConical => "tabler/flask.svg",
    FindInSelection => "tabler/text-scan-2.svg",
    FolderPlus => "tabler/folder-plus.svg",
    Form => "tabler/forms.svg",
    FolderClosed => "tabler/folder.svg",
    FolderKanban => "tabler/briefcase.svg",
    FolderOpen => "tabler/folder-open.svg",
    GitCompareArrows => "tabler/git-compare.svg",
    HardDrive => "mdi/harddisk.svg",
    Hash => "tabler/hash.svg",
    Hierarchy => "tabler/hierarchy-2.svg",
    Info => "tabler/info-square.svg",
    Join => "tabler/arrows-join.svg",
    KeyRound => "tabler/key.svg",
    Languages => "tabler/language.svg",
    Layers => "tabler/stack-2.svg",
    LayersLinked => "tabler/layers-linked.svg",
    Link => "tabler/link.svg",
    ListOrdered => "tabler/list-numbers.svg",
    ListSearch => "tabler/list-search.svg",
    ListPlus => "tabler/row-insert-bottom.svg",
    ListTree => "tabler/list-tree.svg",
    ListX => "tabler/row-remove.svg",
    Loader => "tabler/loader-2.svg",
    Lock => "tabler/lock.svg",
    LockShare => "tabler/lock-share.svg",
    Maximize => "tabler/maximize.svg",
    MonitorCog => "tabler/device-desktop-cog.svg",
    Network => "tabler/sitemap.svg",
    Package => "tabler/package.svg",
    PenLine => "tabler/pencil-minus.svg",
    Pencil => "tabler/pencil.svg",
    Photo => "tabler/photo.svg",
    Play => "tabler/player-play.svg",
    PlayerSkipForward => "tabler/player-skip-forward.svg",
    PlayerStop => "tabler/player-stop.svg",
    PlugOff => "tabler/plug-off.svg",
    PlugZap => "tabler/plug-connected.svg",
    Plus => "tabler/plus.svg",
    Printer => "tabler/printer.svg",
    Redo2 => "tabler/arrow-forward-up.svg",
    RefreshCcw => "tabler/refresh-dot.svg",
    RefreshCw => "tabler/refresh.svg",
    Regex => "tabler/regex.svg",
    Replace => "tabler/replace.svg",
    ReplaceAll => "mdi/file-replace-outline.svg",
    ReportSearch => "tabler/report-search.svg",
    Rotate2 => "tabler/rotate-2.svg",
    Rows3 => "tabler/list-details.svg",
    Save => "tabler/device-floppy.svg",
    ScanSearch => "tabler/zoom-scan.svg",
    Schema => "tabler/schema.svg",
    Scissors => "tabler/scissors.svg",
    ScrollText => "tabler/script.svg",
    Search => "tabler/search.svg",
    SelectAll => "tabler/select-all.svg",
    Send => "tabler/send.svg",
    Server => "tabler/server.svg",
    ServerCog => "tabler/server-cog.svg",
    Settings => "tabler/settings.svg",
    Shield => "tabler/shield.svg",
    ShieldCheck => "tabler/shield-check.svg",
    ShieldLock => "tabler/shield-lock.svg",
    ShieldOff => "tabler/shield-off.svg",
    ShieldPlus => "tabler/shield-plus.svg",
    ShieldStar => "tabler/shield-star.svg",
    ShieldUp => "tabler/shield-up.svg",
    ShieldX => "tabler/shield-x.svg",
    Sigma => "tabler/sum.svg",
    SlidersHorizontal => "tabler/adjustments-horizontal.svg",
    Sparkles => "tabler/sparkles.svg",
    SquareFunction => "tabler/math-function.svg",
    SquarePen => "tabler/edit.svg",
    SquareTerminal => "tabler/code.svg",
    Table => "tabler/table.svg",
    TableMinus => "tabler/table-minus.svg",
    TablePlus => "tabler/table-plus.svg",
    Table2 => "tabler/table-down.svg",
    TableProperties => "tabler/table-options.svg",
    Terminal => "tabler/terminal-2.svg",
    Trash => "tabler/trash.svg",
    TriangleAlert => "tabler/alert-triangle.svg",
    Type => "tabler/typography.svg",
    Undo2 => "tabler/arrow-back-up.svg",
    Unplug => "tabler/plug-connected-x.svg",
    User => "tabler/user.svg",
    UserCog => "tabler/user-cog.svg",
    Users => "tabler/users.svg",
    Variable => "tabler/variable.svg",
    Wand => "tabler/wand.svg",
    Workflow => "tabler/schema.svg",
    Wrench => "tabler/tool.svg",
    WholeWord => "mdi/format-letter-matches.svg",
    X => "tabler/x.svg",
    Zap => "tabler/bolt.svg",
    ZoomIn => "tabler/zoom-in.svg",
    ZoomOut => "tabler/zoom-out.svg",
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
