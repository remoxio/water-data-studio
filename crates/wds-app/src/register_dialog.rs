//! The Register Server dialog, also used for Register Server Clone and
//! Server Properties: a modal
//! dialog centred on the main window. Laid out like Aqua Data Studio's: a tab
//! per settings page, the server type list on the left of the General tab and
//! the connection form on its right.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme, Disableable, IndexPath, Sizable, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Ok};
use gpui_look::dialogs::{Role, footer, line_over, ordered};
use wds_jdbc::{JvmOptions, drivers, jvm};

use crate::data_masking::Masking;
use crate::grid::{self, Cell, EditGrid, GridState};
use crate::icons::AppIcon;
use crate::message::Message;
use crate::pick_dialog::{self, Pick};
use crate::servers::{
    self, DriverSetting, ENVIRONMENTS, Location, Registration, SERVER_TYPES, ServerId, ServerType,
};
use crate::session::Session;
use wds_catalog::tree::Layout;
use wds_servers::registry::ServerRegistry;
use wds_servers::ssh::{self, SshTunnel};
use wds_servers::ssl::{self, Ssl};
use wds_servers::{NameFilter, Show, TreeFilter};

const TABS: [&str; 10] = [
    "General",
    "Filter",
    "Advanced",
    "Driver",
    "SSH",
    "SSL",
    "Permissions",
    "Script",
    "Shell",
    "Connection Monitor",
];
const GENERAL_TAB: usize = 0;
const FILTER_TAB: usize = 1;
const DRIVER_TAB: usize = 3;
const SSH_TAB: usize = 4;
const SSL_TAB: usize = 5;
/// How a filter's names are taken, as [`Show`] is in order.
const SHOWS: [&str; 3] = ["All", "Only those listed", "All but those listed"];

const LABEL_WIDTH: f32 = 140.;

type Choice = Entity<SelectState<SearchableVec<&'static str>>>;

const DIALOG_WIDTH: f32 = 1000.;
/// Height of the dialog's content; a smaller window scrolls it.
const BODY_HEIGHT: f32 = 720.;
/// What the dialog frame adds around the content: title, gaps and padding.
const FRAME_HEIGHT: f32 = 76.;

pub enum Opening {
    /// Into the server group with this path ("" for none).
    Register(String),
    /// A new registration with the settings of this one.
    Clone(ServerId),
    /// Server Properties.
    Edit(ServerId),
}

/// Opens the dialog as a modal child of `window`, centred on it.
pub fn open(registry: Entity<ServerRegistry>, opening: Opening, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) || dialog_window::any_open(cx) {
        return;
    }
    // Its own window, the title (following the server type) heading the page.
    if dialog_window::separate() {
        let size = size(px(DIALOG_WIDTH), px(BODY_HEIGHT + 60.));
        return dialog_window::open_headed(
            "Register Server".into(),
            size,
            window,
            cx,
            |_, window, cx| {
                let view = cx.new(|cx| RegisterDialog::new(registry, opening, window, cx));
                let save = view.clone();
                // Enter saves, like the Save button; an invalid form stays open.
                let ok = Ok::enter(move |window, cx| {
                    save.update(cx, |this, cx| this.try_save(window, cx))
                });
                (view, Some(ok))
            },
        );
    }
    let view = cx.new(|cx| RegisterDialog::new(registry, opening, window, cx));
    // Rebuilt on every frame, so the dialog stays centred while the window
    // is resized and the title follows the selected server type.
    window.open_dialog(cx, move |dialog, window, cx| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + FRAME_HEIGHT);
        let confirm = view.clone();
        dialog
            .title(view.read(cx).title())
            .width(px(DIALOG_WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .child(view.clone())
            // Enter saves, like the Save button; an invalid form stays open.
            .on_ok(move |_, window, cx| confirm.update(cx, |this, cx| this.try_save(window, cx)))
    });
}

pub struct RegisterDialog {
    registry: Entity<ServerRegistry>,
    /// Name of the registration being edited; `None` when registering.
    editing: Option<String>,
    /// The edited registration's ID; a new one gets its own when saved.
    id: ServerId,
    /// The masking rules of the server edited or cloned, kept as they are.
    masking: Masking,
    type_ix: usize,
    tab: usize,
    name: Entity<InputState>,
    environment: Choice,
    tab_color: Choice,
    title_format: Entity<InputState>,
    auth: Choice,
    /// Oracle's: what to connect as, and how the database is named.
    role: Choice,
    naming: Choice,
    domain: Entity<InputState>,
    tns_folder: Entity<InputState>,
    login: Entity<InputState>,
    password: Entity<InputState>,
    remember_password: bool,
    host: Entity<InputState>,
    port: Entity<InputState>,
    database: Entity<InputState>,
    scripts_folder: Entity<InputState>,
    /// Replaces the URL made from the General tab.
    url: Entity<InputState>,
    /// The driver properties' names and values, in order.
    properties: Vec<(Entity<InputState>, Entity<InputState>)>,
    properties_grid: Entity<GridState>,
    /// The Filter tab: how databases and schemas are listed, and the names.
    database_show: Choice,
    database_names: Entity<TextareaState>,
    schema_show: Choice,
    schema_names: Entity<TextareaState>,
    /// A Generic JDBC server's driver: its class, and its jars a line each.
    driver_class: Entity<InputState>,
    driver_jars: Entity<TextareaState>,
    /// The SSH tab: the tunnel the connection goes through.
    ssh_enabled: bool,
    ssh_host: Entity<InputState>,
    ssh_port: Entity<InputState>,
    ssh_user: Entity<InputState>,
    ssh_auth: Choice,
    /// The password, or the key file's passphrase.
    ssh_secret: Entity<InputState>,
    ssh_key_file: Entity<InputState>,
    /// The SSL tab: the modes are the type's.
    ssl_mode: Choice,
    ssl_ca: Entity<InputState>,
    ssl_cert: Entity<InputState>,
    ssl_key: Entity<InputState>,
    ssl_password: Entity<InputState>,
    /// Where the server is kept.
    group: String,
    testing: bool,
}

impl RegisterDialog {
    fn new(
        registry: Entity<ServerRegistry>,
        opening: Opening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (source, edit, group) = match opening {
            Opening::Register(group) => (None, false, group),
            Opening::Clone(server) => (Some(server), false, String::new()),
            Opening::Edit(server) => (Some(server), true, String::new()),
        };
        let existing = source.and_then(|server| registry.read(cx).get(&server).cloned());
        // By the name it is saved under.
        let editing = existing
            .as_ref()
            .filter(|_| edit)
            .map(|reg| reg.name.clone());
        let password = existing
            .as_ref()
            .and_then(ServerRegistry::password)
            .unwrap_or_default();
        let existing = existing.map(|reg| match editing {
            Some(_) => reg,
            None => Registration {
                name: format!("Copy of {}", reg.name),
                ..reg
            },
        });
        let reg = existing.unwrap_or_else(|| Registration {
            group,
            remember_password: true,
            ..Registration::of_type("PostgreSQL")
        });
        let type_ix = SERVER_TYPES
            .iter()
            .position(|t| t.name == reg.server_type)
            .unwrap_or(0);
        let ty = &SERVER_TYPES[type_ix];
        let port = reg
            .port
            .or(default_port(ty))
            .map(|p| p.to_string())
            .unwrap_or_default();

        Self {
            name: text_input(reg.name, window, cx),
            environment: choice(&ENVIRONMENTS, &reg.environment, window, cx),
            tab_color: choice(
                &servers::TAB_COLORS.map(|(color, _)| color),
                &reg.tab_color,
                window,
                cx,
            ),
            title_format: text_input(reg.tab_title_format, window, cx),
            auth: auth_choice(ty, &reg.auth, window, cx),
            role: watched(&role_choices(ty), &reg.role, window, cx),
            naming: watched(&NAMINGS, &reg.naming, window, cx),
            domain: text_input(reg.domain, window, cx),
            tns_folder: text_input(reg.tns_folder, window, cx),
            login: text_input(reg.login, window, cx),
            password: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .default_value(password)
            }),
            remember_password: reg.remember_password,
            host: text_input(reg.host, window, cx),
            port: text_input(port, window, cx),
            database: text_input(reg.database, window, cx),
            scripts_folder: text_input(reg.scripts_folder, window, cx),
            url: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Made from the General tab")
                    .default_value(reg.url)
            }),
            properties: reg
                .properties
                .iter()
                .map(|p| property_inputs(&p.name, &p.value, window, cx))
                .collect(),
            properties_grid: cx.new(GridState::new),
            database_show: show_choice(&reg.filter.databases, window, cx),
            database_names: names_input(&reg.filter.databases, window, cx),
            schema_show: show_choice(&reg.filter.schemas, window, cx),
            schema_names: names_input(&reg.filter.schemas, window, cx),
            driver_class: text_input(reg.driver_class.clone(), window, cx),
            driver_jars: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 3)
                    .placeholder("A jar a line: its path, or its name in the drivers folder")
                    .default_value(reg.driver_jars.join("\n"))
            }),
            ssh_enabled: reg.ssh.enabled,
            ssh_host: text_input(reg.ssh.host.clone(), window, cx),
            ssh_port: text_input(
                reg.ssh.port.map_or("22".to_owned(), |p| p.to_string()),
                window,
                cx,
            ),
            ssh_user: text_input(reg.ssh.user.clone(), window, cx),
            ssh_auth: watched(&ssh::AUTHS, &reg.ssh.auth, window, cx),
            ssh_secret: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .default_value(reg.ssh.secret.clone())
            }),
            ssh_key_file: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("~/.ssh/id_ed25519, id_ecdsa or id_rsa")
                    .default_value(reg.ssh.key_file.clone())
            }),
            ssl_mode: watched(&ssl_modes(ty), &reg.ssl.mode, window, cx),
            ssl_ca: text_input(reg.ssl.ca_file.clone(), window, cx),
            ssl_cert: text_input(reg.ssl.cert_file.clone(), window, cx),
            ssl_key: text_input(reg.ssl.key_file.clone(), window, cx),
            ssl_password: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .default_value(reg.ssl.password.clone())
            }),
            group: reg.group,
            masking: reg.masking,
            id: match editing {
                Some(_) => reg.id,
                None => ServerId::default(),
            },
            registry,
            editing,
            type_ix,
            tab: GENERAL_TAB,
            testing: false,
        }
    }

    fn server_type(&self) -> &'static ServerType {
        &SERVER_TYPES[self.type_ix]
    }

    fn title(&self) -> String {
        let types = self.server_type().title;
        match &self.editing {
            Some(name) => format!("Server Properties - [{types}] - [{name}]"),
            None => format!("Register Server - [{types}]"),
        }
    }

    fn select_type(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let old_ix = self.type_ix;
        let old_default = default_port(self.server_type()).map(|p| p.to_string());
        // Properties that were just the type's follow it too.
        if self.driver_settings(cx) == servers::default_properties(self.server_type().name) {
            self.properties = servers::default_properties(SERVER_TYPES[ix].name)
                .iter()
                .map(|p| property_inputs(&p.name, &p.value, window, cx))
                .collect();
        }
        self.type_ix = ix;
        let new_default = default_port(self.server_type()).map(|p| p.to_string());

        // A port the user typed stays; one that was just the default follows the type.
        let port = self.port.read(cx).value();
        if port.trim().is_empty() || Some(port.trim()) == old_default.as_deref() {
            self.port.update(cx, |input, cx| {
                input.set_value(new_default.unwrap_or_default(), window, cx)
            });
        }
        // So does a tab colour that was the type's suggestion.
        let color = self.tab_color.read(cx).selected_value().copied();
        if color
            .is_none_or(|color| color == servers::suggested_tab_color(SERVER_TYPES[old_ix].name))
        {
            let suggested = servers::suggested_tab_color(self.server_type().name);
            self.tab_color.update(cx, |select, cx| {
                select.set_selected_value(&suggested, window, cx)
            });
        }
        self.auth = auth_choice(self.server_type(), "", window, cx);
        self.role = watched(&role_choices(self.server_type()), "", window, cx);
        let mode = self
            .ssl_mode
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or_default();
        self.ssl_mode = watched(&ssl_modes(self.server_type()), mode, window, cx);
        cx.notify();
    }

    fn registration(&self, cx: &App) -> Result<Registration, String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let choice = |select: &Choice| {
            select
                .read(cx)
                .selected_value()
                .map(|v| v.to_string())
                .unwrap_or_default()
        };
        let port = text(&self.port);
        let port = match port.as_str() {
            "" => None,
            p => Some(
                p.parse::<u16>()
                    .map_err(|_| format!("\"{p}\" is not a valid port number."))?,
            ),
        };
        Ok(Registration {
            id: self.id.clone(),
            name: text(&self.name),
            server_type: self.server_type().name.into(),
            environment: choice(&self.environment),
            tab_color: choice(&self.tab_color),
            tab_title_format: text(&self.title_format),
            login: text(&self.login),
            password: self.password.read(cx).value().to_string(),
            remember_password: self.remember_password,
            auth: choice(&self.auth),
            domain: text(&self.domain),
            role: match self.server_type().naming {
                Some(_) => choice(&self.role).replace(servers::NORMAL, ""),
                None => String::new(),
            },
            naming: match self.server_type().naming {
                Some(_) => choice(&self.naming).replace(servers::SERVICE, ""),
                None => String::new(),
            },
            tns_folder: text(&self.tns_folder),
            host: text(&self.host),
            port,
            database: text(&self.database),
            scripts_folder: text(&self.scripts_folder),
            properties: self.driver_settings(cx),
            url: text(&self.url),
            group: self.group.clone(),
            masking: self.masking.clone(),
            filter: TreeFilter {
                databases: name_filter(&self.database_show, &self.database_names, cx),
                schemas: name_filter(&self.schema_show, &self.schema_names, cx),
            },
            driver_class: match self.server_type().location {
                Location::Url => text(&self.driver_class),
                _ => String::new(),
            },
            driver_jars: match self.server_type().location {
                Location::Url => self
                    .driver_jars
                    .read(cx)
                    .value()
                    .lines()
                    .map(str::trim)
                    .filter(|jar| !jar.is_empty())
                    .map(str::to_owned)
                    .collect(),
                _ => Vec::new(),
            },
            ssh: self.ssh_tunnel(cx)?,
            ssl: Ssl {
                mode: match choice(&self.ssl_mode).as_str() {
                    ssl::DEFAULT => String::new(),
                    mode => mode.to_owned(),
                },
                ca_file: text(&self.ssl_ca),
                cert_file: text(&self.ssl_cert),
                key_file: text(&self.ssl_key),
                password: self.ssl_password.read(cx).value().to_string(),
            },
            ..Default::default()
        })
    }

    /// A Generic JDBC server: its URL, and the driver's class and jars.
    fn generic_location(&self, form: Div, cx: &mut Context<Self>) -> Div {
        form.child(field("URL:", Input::new(&self.url)))
            .child(field("Driver Class:", Input::new(&self.driver_class)))
            .child(
                field(
                    "Driver Jars:",
                    h_flex()
                        .gap_2()
                        .items_start()
                        .child(div().flex_1().child(Textarea::new(&self.driver_jars)))
                        .child(
                            Button::new("add-jar")
                                .outline()
                                .label("Add Jar")
                                .tooltip("Adds jars, and the driver class the first declares")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.add_jar(window, cx)),
                                ),
                        ),
                )
                .items_start(),
            )
    }

    /// Adds a jar picked to the list, and its driver class when none is set.
    fn add_jar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                for path in paths {
                    this.add_jar_path(&path, window, cx);
                }
            });
        })
        .detach();
    }

    fn add_jar_path(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut jars = self.driver_jars.read(cx).value().trim_end().to_owned();
        if !jars.is_empty() {
            jars.push('\n');
        }
        jars.push_str(&path.display().to_string());
        self.driver_jars
            .update(cx, |input, cx| input.set_value(jars, window, cx));
        if self.driver_class.read(cx).value().trim().is_empty()
            && let Some(class) = declared_driver(path)
        {
            self.driver_class
                .update(cx, |input, cx| input.set_value(class, window, cx));
        }
        cx.notify();
    }

    /// The SSL tab: the connection's TLS, as the driver's properties.
    fn render_ssl(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = move |text: String| div().text_sm().text_color(muted).child(text);
        let ty = self.server_type();
        let Some(tls) = ssl::tls(ty.name) else {
            return v_flex().flex_1().child(note(format!(
                "Set {}'s SSL on the Driver tab, with its driver's properties.",
                ty.name
            )));
        };
        let file =
            |id: &'static str,
             label: &'static str,
             input: &Entity<InputState>,
             what: &str,
             cx: &mut Context<Self>| {
                let input_for_browse = input.clone();
                v_flex()
                    .gap_1()
                    .child(field(
                        label,
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(input)))
                            .child(Button::new(id).outline().label("Browse").on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.browse_file(input_for_browse.clone(), window, cx)
                                }),
                            )),
                    ))
                    .child(field("", note(what.to_owned())))
            };
        let oracle = ty.name == "Oracle";
        v_flex()
            .flex_1()
            .gap_2()
            .child(note(
                "TLS for the connection, set as the driver's properties: they win over the \
                 Driver tab's. Driver default leaves it to them."
                    .into(),
            ))
            .child(field("Mode:", Select::new(&self.ssl_mode)))
            .when(oracle, |form| {
                form.child(field(
                    "",
                    note(
                        "A mode turns the connection to TCPS: the General tab's port is then \
                         the listener's TCPS port, often 2484."
                            .into(),
                    ),
                ))
            })
            .when_some(tls.ca, |form, what| {
                form.child(file(
                    "ssl-ca-browse",
                    "CA Certificate:",
                    &self.ssl_ca,
                    what,
                    cx,
                ))
            })
            .when_some(tls.cert, |form, what| {
                form.child(file(
                    "ssl-cert-browse",
                    "Client Certificate:",
                    &self.ssl_cert,
                    what,
                    cx,
                ))
            })
            .when_some(tls.key, |form, what| {
                form.child(file(
                    "ssl-key-browse",
                    "Client Key:",
                    &self.ssl_key,
                    what,
                    cx,
                ))
            })
            .when_some(tls.password, |form, what| {
                form.child(field(
                    "Password:",
                    Input::new(&self.ssl_password).mask_toggle(),
                ))
                .child(field(
                    "",
                    note(format!("{what}; kept sealed in the server's file.")),
                ))
            })
    }

    fn ssh_tunnel(&self, cx: &App) -> Result<SshTunnel, String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        if !self.ssh_enabled && text(&self.ssh_host).is_empty() {
            return Ok(SshTunnel::default());
        }
        let port = text(&self.ssh_port);
        let port = match port.as_str() {
            "" | "22" => None,
            p => Some(
                p.parse::<u16>()
                    .map_err(|_| format!("\"{p}\" is not a valid SSH port number."))?,
            ),
        };
        let auth = self
            .ssh_auth
            .read(cx)
            .selected_value()
            .map(|v| v.to_string())
            .unwrap_or_default();
        Ok(SshTunnel {
            enabled: self.ssh_enabled,
            host: text(&self.ssh_host),
            port,
            user: text(&self.ssh_user),
            secret: match auth.as_str() {
                ssh::AGENT => String::new(),
                _ => self.ssh_secret.read(cx).value().to_string(),
            },
            key_file: text(&self.ssh_key_file),
            auth,
        })
    }

    /// The SSH tab: the SSH server the connection goes through.
    fn render_ssh(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let network = matches!(self.server_type().location, Location::Network { .. });
        let auth = self
            .ssh_auth
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or_default();
        let note = |text: &'static str| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        v_flex()
            .flex_1()
            .gap_2()
            .child(note(
                "The connection goes through an SSH server, from a port of this computer. \
                 The General tab's host and port are then the database server's as the SSH \
                 server reaches it: often localhost.",
            ))
            .child(field(
                "",
                Checkbox::new("ssh-enabled")
                    .label("Connect through an SSH server")
                    .checked(self.ssh_enabled && network)
                    .disabled(!network)
                    .on_change(cx.listener(|this, checked: &bool, _, cx| {
                        this.ssh_enabled = *checked;
                        cx.notify();
                    })),
            ))
            .child(section("SSH Server", cx))
            .child(field("Host:", Input::new(&self.ssh_host)))
            .child(field(
                "Port:",
                div().w(px(120.)).child(Input::new(&self.ssh_port)),
            ))
            .child(field("User:", Input::new(&self.ssh_user)))
            .child(field("Authentication:", Select::new(&self.ssh_auth)))
            .when(auth == ssh::PASSWORD || auth.is_empty(), |form| {
                form.child(field(
                    "Password:",
                    Input::new(&self.ssh_secret).mask_toggle(),
                ))
            })
            .when(auth == ssh::KEY_FILE, |form| {
                form.child(field(
                    "Key File:",
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().child(Input::new(&self.ssh_key_file)))
                        .child(
                            Button::new("ssh-key-browse")
                                .outline()
                                .label("Browse")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.browse_file(this.ssh_key_file.clone(), window, cx)
                                })),
                        ),
                ))
                .child(field(
                    "Passphrase:",
                    Input::new(&self.ssh_secret).mask_toggle(),
                ))
            })
            .when(auth == ssh::AGENT, |form| {
                form.child(field(
                    "",
                    note(
                        "The keys the SSH agent holds (SSH_AUTH_SOCK; on Windows, the OpenSSH \
                         Authentication Agent service).",
                    ),
                ))
            })
            .child(note(
                "The SSH server's key must be known: in ~/.ssh/known_hosts, or trusted when \
                 WDS first meets it. The password or passphrase is kept sealed in the \
                 server's file.",
            ))
    }

    /// The Filter tab: the sections of what the server's tree lists.
    fn render_filter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = servers::dialect(self.server_type().name).map(|d| d.catalog().layout());
        let (databases, schemas) = match layout {
            Some(Layout::Schemas) => (true, true),
            Some(Layout::Folders | Layout::DatabaseIsSchema) => (true, false),
            Some(Layout::Service) => (false, true),
            None => (false, false),
        };
        let part = |title, show: &Choice, names: &Entity<TextareaState>, form: Div| {
            form.child(section(title, cx))
                .child(field("Show:", Select::new(show)))
                .child(field("Names:", Textarea::new(names)))
        };
        v_flex()
            .flex_1()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(match databases || schemas {
                        true => "What the Servers panel and the Query Analyzer's Database list show. \
                                 One name a line: * stands for any characters, ? for any one, in any case.",
                        false => "WDS does not list this server's databases and schemas yet.",
                    }),
            )
            .when(databases, |form| {
                part("Databases", &self.database_show, &self.database_names, form)
            })
            .when(schemas, |form| {
                part("Schemas", &self.schema_show, &self.schema_names, form)
            })
    }

    /// The properties with a name.
    fn driver_settings(&self, cx: &App) -> Vec<DriverSetting> {
        self.properties
            .iter()
            .map(|(name, value)| DriverSetting {
                name: name.read(cx).value().trim().to_owned(),
                value: value.read(cx).value().to_string(),
            })
            .filter(|p| !p.name.is_empty())
            .collect()
    }

    /// What the driver says of its properties, read in the background.
    fn driver_properties(
        &self,
        cx: &App,
    ) -> impl Future<Output = Result<Vec<wds_jdbc::DriverProperty>, String>> + use<> {
        let options = self
            .registration(cx)
            .ok()
            .and_then(|reg| reg.connect_options(drivers::default_drivers_dir()));
        let session = Session::new();
        let read = session.run(move |_| {
            let options = options.ok_or("The server type has no driver.")?;
            jvm::start(&JvmOptions::default()).map_err(|e| e.to_string())?;
            wds_jdbc::driver_properties(&options).map_err(|e| e.to_string())
        });
        async move {
            let properties = read
                .await
                .unwrap_or_else(|_| Err("The driver thread stopped unexpectedly.".into()));
            drop(session);
            properties
        }
    }

    /// Picks the row's property from the driver's, each with what it is for.
    fn pick_property(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, value)) = self.properties.get(ix).cloned() else {
            return;
        };
        let read = self.driver_properties(cx);
        let described = async move {
            let mut properties = read.await?;
            properties.sort_by_key(|p| p.name.to_lowercase());
            Ok(properties
                .into_iter()
                .map(|p| (SharedString::from(p.name.clone()), describe(&p).into()))
                .collect())
        };
        let pick = Pick {
            title: "Driver Property",
            none: None,
            current: name.read(cx).value().to_string(),
        };
        let this = cx.entity().downgrade();
        pick_dialog::open_described(pick, described, window, cx, move |picked, window, cx| {
            name.update(cx, |input, cx| input.set_value(picked.clone(), window, cx));
            // A new property starts at the driver's default.
            if value.read(cx).value().is_empty() {
                let _ = this.update(cx, |this, cx| {
                    this.fill_default(&picked, &value, window, cx)
                });
            }
        });
    }

    fn fill_default(
        &self,
        property: &str,
        value: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read = self.driver_properties(cx);
        let (property, value) = (property.to_owned(), value.clone());
        cx.spawn_in(window, async move |_, cx| {
            let Ok(properties) = read.await else {
                return;
            };
            let default = properties
                .into_iter()
                .find(|p| p.name == property)
                .map(|p| p.value)
                .unwrap_or_default();
            if !default.is_empty() {
                let _ = cx.update(|window, cx| {
                    value.update(cx, |input, cx| input.set_value(default, window, cx))
                });
            }
        })
        .detach();
    }

    /// Picks the row's value from those the driver lists for the property.
    fn pick_value(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, value)) = self.properties.get(ix).cloned() else {
            return;
        };
        let property = name.read(cx).value().trim().to_owned();
        if property.is_empty() {
            return Message::warning("Driver Property", "Pick the property first.")
                .show(window, cx);
        }
        let read = self.driver_properties(cx);
        let wanted = property.clone();
        let choices = async move {
            let properties = read.await?;
            let found = properties
                .into_iter()
                .find(|p| p.name == wanted)
                .ok_or_else(|| format!("The driver does not list {wanted}."))?;
            if found.choices.is_empty() {
                return Err(format!("{wanted} takes any value; type it in."));
            }
            Ok(found.choices.into_iter().map(SharedString::from).collect())
        };
        let pick = Pick {
            title: "Driver Property Value",
            none: None,
            current: value.read(cx).value().to_string(),
        };
        pick_dialog::open(pick, choices, window, cx, move |picked, window, cx| {
            value.update(cx, |input, cx| input.set_value(picked, window, cx));
        });
    }

    /// Saves the registration; false (with a notification) when it is invalid.
    fn try_save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let reg = match self.registration(cx).and_then(checked_driver) {
            Ok(reg) => reg,
            Err(err) => {
                window.push_notification(Notification::error(err), cx);
                return false;
            }
        };
        let previous = self.editing.clone();
        let saved = self.registry.update(cx, |registry, cx| {
            let saved = registry.save(previous.as_deref(), reg);
            if saved.is_ok() {
                cx.notify();
            }
            saved
        });
        match saved {
            Ok(()) => true,
            Err(err) => {
                window.push_notification(Notification::error(err).autohide(false), cx);
                false
            }
        }
    }

    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reg = match self.registration(cx).and_then(checked_driver) {
            Ok(reg) => reg,
            Err(err) => return window.push_notification(Notification::error(err), cx),
        };
        if matches!(self.server_type().location, Location::Network { .. }) && reg.host.is_empty() {
            return window
                .push_notification(Notification::error("Enter the server's host name."), cx);
        }
        let tunnel = reg.ssh.clone();
        self.testing = true;
        cx.notify();
        // A session of its own: the connection closes when the session is dropped.
        let session = Session::new();
        let result = session.run(move |_| -> Result<String, String> {
            jvm::start(&JvmOptions::default()).map_err(|e| e.to_string())?;
            let options = reg.open_options(drivers::default_drivers_dir())?;
            let conn = wds_jdbc::connect(&options).map_err(|e| e.to_string())?;
            let info = conn.server_info().map_err(|e| e.to_string())?;
            Ok(format!("{} {}", info.product_name, info.product_version))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = result
                .await
                .unwrap_or_else(|_| Err("The connection thread stopped unexpectedly.".into()));
            drop(session);
            let _ = this.update_in(cx, |this, window, cx| {
                this.testing = false;
                let unknown = tunnel.enabled.then(|| ssh::unknown_key(&tunnel)).flatten();
                if let (Err(_), Some(key)) = (&result, unknown) {
                    return this.ask_trust(key, window, cx);
                }
                let note = match result {
                    Ok(server) => Notification::success(format!("Connected to {server}."))
                        .title("Test Connection"),
                    Err(err) => Notification::error(err)
                        .title("Test Connection")
                        .autohide(false),
                };
                window.push_notification(note, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Asks whether to trust the SSH server's key, and tests again if so.
    fn ask_trust(&mut self, key: ssh::HostKey, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let text = format!(
            "The key of the SSH server {} is not known yet:\n\n{}\n\n\
             Trust it only if it is the key the server's owner gave you.",
            key.host,
            key.fingerprint()
        );
        Message::warning("SSH Server Key", text)
            .buttons(&["Trust and Connect", "Cancel"], 1)
            .ask(window, cx, move |answer, window, cx| {
                if answer != Some(0) {
                    return;
                }
                if let Err(err) = ssh::trust(&key) {
                    return Message::error("SSH Server Key", err).show(window, cx);
                }
                let _ = this.update(cx, |this, cx| this.test_connection(window, cx));
            });
        cx.notify();
    }

    /// Fills `input` with a folder picked.
    fn browse_folder(
        &mut self,
        input: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |_, window, cx| {
                    input.update(cx, |input, cx| {
                        input.set_value(path.display().to_string(), window, cx)
                    });
                });
            }
        })
        .detach();
    }

    fn browse_file(
        &mut self,
        input: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |_, window, cx| {
                    input.update(cx, |input, cx| {
                        input.set_value(path.display().to_string(), window, cx)
                    });
                });
            }
        })
        .detach();
    }

    fn render_general(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let ty = self.server_type();
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_4()
                    .items_start()
                    .child(
                        v_flex()
                            .id("server-types")
                            .w(px(280.))
                            .h_full()
                            .py_1()
                            .border_1()
                            .border_color(theme.border)
                            .rounded(theme.radius)
                            .overflow_y_scrollbar()
                            // A registration keeps its type.
                            .children(SERVER_TYPES.iter().enumerate().map(|(ix, t)| {
                                let selected = ix == self.type_ix;
                                let fixed = self.editing.is_some();
                                div()
                                    .id(("server-type", ix))
                                    .px_2()
                                    .py(px(1.))
                                    .text_sm()
                                    .when(selected, |el| el.bg(theme.list_active))
                                    .when(fixed, |el| el.text_color(theme.muted_foreground))
                                    .when(!fixed, |el| {
                                        el.cursor_pointer()
                                            .when(!selected, |el| el.hover(|el| el.bg(theme.muted)))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.select_type(ix, window, cx)
                                            }))
                                    })
                                    .child(t.name)
                            })),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_2()
                            .child(field("Name:", Input::new(&self.name)))
                            .when(!self.id.is_empty(), |form| form.child(self.id_field(cx)))
                            .child(field("Type:", Select::new(&self.environment)))
                            .child(field("Tab Color:", Select::new(&self.tab_color)))
                            .child(field(
                                "Tab Title Format:",
                                h_flex()
                                    .gap_2()
                                    .child(div().flex_1().child(Input::new(&self.title_format)))
                                    .child(Button::new("explain").outline().label("Explain").on_click(
                                        |_, window, cx| {
                                            window.push_notification(
                                                Notification::info(
                                                    "Tab titles use this format: {0} is the login name, {1} the server name.",
                                                )
                                                .title("Tab Title Format"),
                                                cx,
                                            )
                                        },
                                    )),
                            ))
                            // A database file takes no login.
                            .when(ty.auths.iter().any(|auth| auth.login), |form| {
                                form.child(section("Authentication", cx))
                                    .child(field("Type:", Select::new(&self.auth)))
                                    .when(ty.naming.is_some(), |form| {
                                        form.child(field("Connect As:", Select::new(&self.role)))
                                    })
                                    .child(field("Login Name:", Input::new(&self.login)))
                                    .child(field(
                                        "Password:",
                                        Input::new(&self.password).mask_toggle(),
                                    ))
                                    .child(field(
                                        "",
                                        Checkbox::new("remember-password")
                                            .label("Remember Password")
                                            .checked(self.remember_password)
                                            .on_change(cx.listener(
                                                |this, checked: &bool, _, cx| {
                                                    this.remember_password = *checked;
                                                    cx.notify();
                                                },
                                            )),
                                    ))
                                    .when(self.needs_domain(cx), |form| {
                                        form.child(field("Domain:", Input::new(&self.domain)))
                                    })
                            })
                            .child(section("Location", cx))
                            .map(|form| match (ty.location, ty.naming) {
                                (Location::Network { .. }, Some(_)) => self.oracle_location(form, cx),
                                (Location::Network { default_port }, None) => form
                                    .child(field("Host:", Input::new(&self.host)))
                                    .child(field(format!("Port: <{default_port}>"), Input::new(&self.port)))
                                    .child(field("Database:", Input::new(&self.database))),
                                (Location::Url, _) => self.generic_location(form, cx),
                                (Location::File, _) => form.child(field(
                                    "Database File:",
                                    h_flex()
                                        .gap_2()
                                        .child(div().flex_1().child(Input::new(&self.database)))
                                        .child(
                                            Button::new("browse-database")
                                                .outline()
                                                .label("Browse")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.browse_file(this.database.clone(), window, cx)
                                                })),
                                        ),
                                )),
                            }),
                    ),
            )
            .child(section("Mounted Scripts", cx))
            .child(field(
                "Folder:",
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.scripts_folder)))
                    .child(
                        Button::new("browse")
                            .outline()
                            .label("Browse")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_folder(this.scripts_folder.clone(), window, cx)
                            })),
                    ),
            ))
    }

    fn needs_domain(&self, cx: &App) -> bool {
        let label = self
            .auth
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or_default();
        self.server_type().auth(label).domain
    }

    fn naming_choice(&self, cx: &App) -> &'static str {
        self.naming
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(servers::SERVICE)
    }

    /// The host and port with a service name or SID, or a TNS alias or
    /// descriptor with the folder of tnsnames.ora.
    fn oracle_location(&self, form: Div, cx: &mut Context<Self>) -> Div {
        let naming = self.naming_choice(cx);
        let form = form.child(field("Connect By:", Select::new(&self.naming)));
        if naming == servers::TNS {
            return form
                .child(field(
                    "Alias or Descriptor:",
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(Input::new(&self.database)))
                        .child(
                            Button::new("pick-alias")
                                .outline()
                                .label("Pick")
                                .tooltip("Pick from the aliases of tnsnames.ora in the folder")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.pick_alias(window, cx)),
                                ),
                        ),
                ))
                .child(field(
                    "TNS Folder:",
                    h_flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(Input::new(&self.tns_folder)))
                        .child(
                            Button::new("browse-tns")
                                .outline()
                                .label("Browse")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.browse_folder(this.tns_folder.clone(), window, cx)
                                })),
                        ),
                ))
                .child(field(
                    "",
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "The folder of tnsnames.ora, and of the wallet for cloud databases.",
                        ),
                ));
        }
        let default_port = default_port(self.server_type()).unwrap_or_default();
        let name = if naming == servers::SID {
            "SID:"
        } else {
            "Service Name:"
        };
        form.child(field("Host:", Input::new(&self.host)))
            .child(field(
                format!("Port: <{default_port}>"),
                Input::new(&self.port),
            ))
            .child(field(name, Input::new(&self.database)))
    }

    /// Picks an alias of the tnsnames.ora in the TNS folder.
    fn pick_alias(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.tns_folder.read(cx).value().trim().to_owned();
        let names = async move {
            if folder.is_empty() {
                return Err("Choose the TNS folder first.".to_owned());
            }
            let path = std::path::Path::new(&folder).join("tnsnames.ora");
            let text = std::fs::read_to_string(&path)
                .map_err(|err| format!("{}: {err}", path.display()))?;
            Ok(servers::tns_aliases(&text)
                .into_iter()
                .map(SharedString::from)
                .collect())
        };
        let pick = Pick {
            title: "TNS Alias",
            none: None,
            current: self.database.read(cx).value().to_string(),
        };
        let database = self.database.clone();
        pick_dialog::open(pick, names, window, cx, move |picked, window, cx| {
            database.update(cx, |input, cx| input.set_value(picked, window, cx));
        });
    }

    /// What `wds conn` finds the server by.
    fn id_field(&self, cx: &App) -> Div {
        let id = self.id.as_str().to_owned();
        field(
            "ID:",
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .font_family(cx.theme().mono_font_family.clone())
                        .child(id.clone()),
                )
                .child(
                    Button::new("copy-id")
                        .outline()
                        .small()
                        .icon(AppIcon::Copy)
                        .label("Copy")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(id.clone()))
                        }),
                ),
        )
    }

    fn render_driver(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let generic = self.server_type().location == Location::Url;
        let reg = self.registration(cx).ok();
        let made = reg.as_ref().and_then(Registration::made_url);
        let url = reg.as_ref().and_then(Registration::jdbc_url);
        let spec = url.as_deref().and_then(drivers::for_url);
        let rows = self
            .properties
            .iter()
            .enumerate()
            .map(|(ix, (name, value))| {
                let pick = |id: &'static str, tooltip: &'static str, open: PropertyDialog| {
                    Button::new((id, ix))
                        .icon(AppIcon::Dots)
                        .xsmall()
                        .outline()
                        .tooltip(tooltip)
                        .on_click(
                            cx.listener(move |this, _, window, cx| open(this, ix, window, cx)),
                        )
                };
                let picked = |input: &Entity<InputState>, button: Button| {
                    let text = input.read(cx).value();
                    Cell::new(
                        h_flex()
                            .w_full()
                            .gap_1()
                            .pr_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(grid::input(input, false, cx)),
                            )
                            .child(button),
                        text,
                    )
                };
                vec![
                    picked(
                        name,
                        pick(
                            "pick-property",
                            "Pick from the driver's properties",
                            Self::pick_property,
                        ),
                    ),
                    picked(
                        value,
                        pick(
                            "pick-value",
                            "Pick from the values the driver lists",
                            Self::pick_value,
                        ),
                    ),
                ]
            });
        let selected = self
            .properties_grid
            .read(cx)
            .selected_row()
            .and_then(|row| self.properties.get(row));
        let question = match selected {
            Some((name, _)) => format!("Remove the property \"{}\"?", name.read(cx).value()),
            None => String::new(),
        };
        let grid = EditGrid::new("driver-properties", &self.properties_grid)
            .column("Name", 320.)
            .column("Value", 480.)
            .rows(rows)
            .on_add(
                "Add property",
                cx.listener(|this, _, window, cx| {
                    this.properties.push(property_inputs("", "", window, cx));
                    cx.notify();
                }),
            )
            .on_remove(
                "Remove property",
                cx.listener(|this, row: &usize, _, cx| {
                    if *row < this.properties.len() {
                        this.properties.remove(*row);
                    }
                    cx.notify();
                }),
            )
            .remove_question(question);
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_2()
            .text_sm()
            .map(|form| match generic {
                true => form.child(field(
                    "",
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child("The driver, its class and jars are on the General tab."),
                )),
                false => form
                    .child(field("Driver Class:", spec.map(|s| s.class).unwrap_or("—")))
                    .child(field(
                        "Driver Jars:",
                        spec.map(|s| s.jars.join(", ")).unwrap_or_default(),
                    )),
            })
            .child(field(
                "Drivers Folder:",
                drivers::default_drivers_dir().display().to_string(),
            ))
            .when(!generic, |form| {
                form.child(field("Connection URL:", Input::new(&self.url)))
                    .child(field(
                        "",
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("When empty: {}", made.unwrap_or_default())),
                    ))
            })
            .child(section("Driver Properties", cx))
            .child(grid.flex_1().min_h_0())
    }
}

type PropertyDialog = fn(&mut RegisterDialog, usize, &mut Window, &mut Context<RegisterDialog>);

fn property_inputs(
    name: &str,
    value: &str,
    window: &mut Window,
    cx: &mut Context<RegisterDialog>,
) -> (Entity<InputState>, Entity<InputState>) {
    (
        text_input(name.to_owned(), window, cx),
        text_input(value.to_owned(), window, cx),
    )
}

/// What the pick dialog tells of a property: the driver's description, its
/// default and the values it takes.
fn describe(property: &wds_jdbc::DriverProperty) -> String {
    let mut lines = vec![property.description.trim().to_owned()];
    if !property.value.is_empty() {
        lines.push(format!("Default: {}", property.value));
    }
    if !property.choices.is_empty() {
        lines.push(format!("Values: {}", property.choices.join(", ")));
    }
    if property.required {
        lines.push("Required.".into());
    }
    lines.retain(|line| !line.is_empty());
    lines.join("\n")
}

fn show_choice(
    filter: &NameFilter,
    window: &mut Window,
    cx: &mut Context<RegisterDialog>,
) -> Choice {
    let ix = match filter.show {
        Show::All => 0,
        Show::Only => 1,
        Show::AllBut => 2,
    };
    choice(&SHOWS, SHOWS[ix], window, cx)
}

fn names_input(
    filter: &NameFilter,
    window: &mut Window,
    cx: &mut Context<RegisterDialog>,
) -> Entity<TextareaState> {
    let names = filter.names.join("\n");
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(4, 8)
            .default_value(names)
    })
}

fn name_filter(show: &Choice, names: &Entity<TextareaState>, cx: &App) -> NameFilter {
    let show = match show.read(cx).selected_value().copied() {
        Some(choice) if choice == SHOWS[1] => Show::Only,
        Some(choice) if choice == SHOWS[2] => Show::AllBut,
        _ => Show::All,
    };
    let names = names
        .read(cx)
        .value()
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    NameFilter { show, names }
}

/// The SSL modes of the type, Driver default alone where it has none.
fn ssl_modes(ty: &ServerType) -> Vec<&'static str> {
    ssl::tls(ty.name).map_or(vec![ssl::DEFAULT], |tls| tls.modes.to_vec())
}

fn text_input(
    value: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut Context<RegisterDialog>,
) -> Entity<InputState> {
    let value = value.into();
    cx.new(|cx| InputState::new(window, cx).default_value(value))
}

fn choice(
    items: &[&'static str],
    current: &str,
    window: &mut Window,
    cx: &mut Context<RegisterDialog>,
) -> Choice {
    let selected = items.iter().position(|item| *item == current).unwrap_or(0);
    cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(items.to_vec()),
            Some(IndexPath::new(selected)),
            window,
            cx,
        )
    })
}

const NAMINGS: [&str; 3] = [servers::SERVICE, servers::SID, servers::TNS];

/// A choice whose change shows or hides fields.
fn watched(
    items: &[&'static str],
    current: &str,
    window: &mut Window,
    cx: &mut Context<RegisterDialog>,
) -> Choice {
    let select = choice(items, current, window, cx);
    cx.subscribe(&select, |_, _, _: &SelectEvent<_>, cx| cx.notify())
        .detach();
    select
}

fn auth_choice(
    ty: &ServerType,
    current: &str,
    window: &mut Window,
    cx: &mut Context<RegisterDialog>,
) -> Choice {
    let labels: Vec<&'static str> = ty.auths.iter().map(|auth| auth.label).collect();
    watched(&labels, current, window, cx)
}

/// Normal, then the type's administrator roles.
fn role_choices(ty: &ServerType) -> Vec<&'static str> {
    let roles = ty.naming.map(|naming| naming.roles).unwrap_or_default();
    std::iter::once(servers::NORMAL)
        .chain(roles.iter().copied())
        .collect()
}

fn default_port(ty: &ServerType) -> Option<u16> {
    match ty.location {
        Location::Network { default_port } => Some(default_port),
        Location::File | Location::Url => None,
    }
}

/// A Generic JDBC registration has its URL, and a driver for it.
fn checked_driver(reg: Registration) -> Result<Registration, String> {
    if servers::by_name(&reg.server_type).is_none_or(|ty| ty.location != Location::Url) {
        return Ok(reg);
    }
    if reg.url.trim().is_empty() {
        return Err("Enter the driver's JDBC URL.".into());
    }
    let known = drivers::for_url(reg.url.trim()).is_some();
    if !known && (reg.driver_class.is_empty() || reg.driver_jars.is_empty()) {
        return Err(
            "Add the driver's jar and its class: no built-in driver takes this URL.".into(),
        );
    }
    Ok(reg)
}

/// The JDBC driver a jar declares in `META-INF/services/java.sql.Driver`.
fn declared_driver(jar: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(jar).ok()?;
    let mut archive = zip::ZipArchive::new(file).ok()?;
    let mut entry = archive.by_name("META-INF/services/java.sql.Driver").ok()?;
    let mut text = String::new();
    entry.read_to_string(&mut text).ok()?;
    text.lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// A form row: label column on the left, the control filling the rest.
pub(crate) fn field(label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    h_flex()
        .gap_3()
        .child(
            div()
                .w(px(LABEL_WIDTH))
                .flex_none()
                .text_sm()
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
}

/// A section title followed by a rule, like Aqua Data Studio's titled separators.
pub(crate) fn section(title: &'static str, cx: &App) -> Div {
    h_flex()
        .pt_2()
        .gap_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(title)
        .child(div().flex_1().h(px(1.)).bg(cx.theme().border))
}

impl Render for RegisterDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.tab {
            GENERAL_TAB => self.render_general(cx).into_any_element(),
            FILTER_TAB => self.render_filter(cx).into_any_element(),
            DRIVER_TAB => self.render_driver(cx).into_any_element(),
            SSH_TAB => self.render_ssh(cx).into_any_element(),
            SSL_TAB => self.render_ssl(cx).into_any_element(),
            other => div()
                .flex_1()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "The {} settings are not available yet.",
                    TABS[other]
                ))
                .into_any_element(),
        };
        // In a window of its own the title heads the page (`open`).
        let heading = dialog_window::separate().then(|| {
            div()
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.title())
        });
        v_flex()
            .w_full()
            .h(px(BODY_HEIGHT))
            .gap_3()
            .children(heading)
            .child(
                TabBar::new("register-tabs")
                    .underline()
                    .selected_index(self.tab)
                    .children(TABS.map(|label| Tab::new().label(label)))
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.tab = *ix;
                        cx.notify();
                    })),
            )
            .child(page)
            .child(
                line_over(footer(cx), px(12.), cx).children(ordered([
                    (
                        Role::Main,
                        Button::new("save")
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.try_save(window, cx) {
                                    dialog_window::close(window, cx);
                                }
                            })),
                    ),
                    (
                        Role::Dismiss,
                        Button::new("cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    ),
                    (
                        Role::Other,
                        Button::new("test-connection")
                            .outline()
                            .label("Test Connection")
                            .loading(self.testing)
                            .disabled(self.testing)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.test_connection(window, cx)),
                            ),
                    ),
                ])),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::declared_driver;
    use std::io::Write;

    #[test]
    fn reads_the_driver_a_jar_declares() {
        let path = std::env::temp_dir().join("wds_declared_driver.jar");
        let mut jar = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        jar.start_file::<_, ()>(
            "META-INF/services/java.sql.Driver",
            zip::write::FileOptions::default(),
        )
        .unwrap();
        jar.write_all(b"# the driver\norg.example.Driver # main\n")
            .unwrap();
        jar.finish().unwrap();
        assert_eq!(
            declared_driver(&path).as_deref(),
            Some("org.example.Driver")
        );
        std::fs::remove_file(&path).unwrap();
    }
}
