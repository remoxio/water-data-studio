//! Help › About Water Data Studio: the version, where the project lives and
//! its license, and what it is built with, each under its own license.

use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::link::Link;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex, v_flex};
use gpui_kit::*;
use gpui_look::dialogs::footer;
use gpui_look::dialogs::window as dialog_window;

/// Where the project lives; Help › Online Documentation opens it too.
pub const HOME: &str = "https://github.com/remoxio/water-data-studio";

const WIDTH: f32 = 600.;
const PAGE_HEIGHT: f32 = 340.;

/// A part of the app: what it is, its license and where it comes from.
struct Part {
    name: &'static str,
    about: &'static str,
    license: &'static str,
    url: &'static str,
}

const fn part(
    name: &'static str,
    about: &'static str,
    license: &'static str,
    url: &'static str,
) -> Part {
    Part {
        name,
        about,
        license,
        url,
    }
}

const COMPONENTS: &[Part] = &[
    part(
        "GPUI",
        "Zed's GPU-accelerated user interface framework",
        "Apache-2.0",
        "https://github.com/zed-industries/zed",
    ),
    part(
        "GPUI Kit",
        "Desktop components for GPUI, with Water Data Studio's changes",
        "Apache-2.0",
        "https://github.com/longbridge/gpui-kit",
    ),
    part(
        "Tree-sitter",
        "Parsing for the SQL editor",
        "MIT",
        "https://github.com/tree-sitter/tree-sitter",
    ),
    part(
        "tree-sitter-sql",
        "The SQL grammar",
        "MIT",
        "https://github.com/derekstride/tree-sitter-sql",
    ),
    part(
        "Tabler Icons",
        "The icons",
        "MIT",
        "https://tabler.io/icons",
    ),
    part(
        "Material Design Icons",
        "The icons Tabler has none of",
        "Pictogrammers Free License (Apache-2.0)",
        "https://pictogrammers.com/library/mdi/",
    ),
    part(
        "jni",
        "Calls into Java, for the JDBC drivers",
        "MIT or Apache-2.0",
        "https://github.com/jni-rs/jni-rs",
    ),
    part(
        "resvg",
        "Diagrams and charts as PNG",
        "MIT or Apache-2.0",
        "https://github.com/linebender/resvg",
    ),
    part(
        "rust_xlsxwriter",
        "Excel workbooks",
        "MIT or Apache-2.0",
        "https://github.com/jmcnamara/rust_xlsxwriter",
    ),
    part(
        "serde, regex, chrono, encoding_rs, zip, ureq, notify, keyring, image, similar",
        "And other Rust crates, each under its own license",
        "MIT, Apache-2.0, BSD-3-Clause, CC0-1.0",
        "https://crates.io",
    ),
];

const DRIVERS: &[Part] = &[
    part(
        "OpenJDK",
        "The Java runtime the installers bring along",
        "GPL-2.0 with the Classpath Exception",
        "https://openjdk.org",
    ),
    part(
        "PostgreSQL JDBC Driver",
        "PostgreSQL and Apache Cloudberry",
        "BSD-2-Clause",
        "https://jdbc.postgresql.org",
    ),
    part(
        "Microsoft JDBC Driver for SQL Server",
        "SQL Server",
        "MIT",
        "https://github.com/microsoft/mssql-jdbc",
    ),
    part(
        "MySQL Connector/J",
        "MySQL",
        "GPL-2.0 with the Universal FOSS Exception",
        "https://dev.mysql.com/downloads/connector/j/",
    ),
    part(
        "MySQL Connector/J 5.1",
        "MySQL 4.x",
        "GPL-2.0 with the FOSS License Exception",
        "https://dev.mysql.com/downloads/connector/j/",
    ),
    part(
        "MariaDB Connector/J",
        "MariaDB",
        "LGPL-2.1-or-later",
        "https://mariadb.com/kb/en/about-mariadb-connector-j/",
    ),
    part(
        "Oracle JDBC",
        "Oracle Database",
        "Oracle Free Use Terms and Conditions",
        "https://www.oracle.com/database/technologies/appdev/jdbc.html",
    ),
    part(
        "SQLite JDBC",
        "SQLite",
        "Apache-2.0",
        "https://github.com/xerial/sqlite-jdbc",
    ),
    part(
        "IBM Data Server Driver for JDBC",
        "Db2",
        "IBM's license terms",
        "https://www.ibm.com/support/pages/db2-jdbc-driver-versions-and-downloads",
    ),
    part(
        "IBM Informix JDBC Driver",
        "Informix",
        "IBM's license terms",
        "https://www.ibm.com/products/informix",
    ),
    part(
        "jTDS",
        "SQL Server and Sybase, open source",
        "LGPL-2.1",
        "https://jtds.sourceforge.net",
    ),
    part(
        "Apache Derby",
        "Derby",
        "Apache-2.0",
        "https://db.apache.org/derby/",
    ),
    part(
        "Apache Hive JDBC",
        "Hive",
        "Apache-2.0",
        "https://hive.apache.org",
    ),
    part(
        "MongoDB JDBC Driver",
        "MongoDB Atlas SQL",
        "Apache-2.0",
        "https://github.com/mongodb/mongo-jdbc-driver",
    ),
    part(
        "Cassandra JDBC Wrapper",
        "Apache Cassandra",
        "Apache-2.0",
        "https://github.com/ing-bank/cassandra-jdbc-wrapper",
    ),
    part(
        "SAP jConnect",
        "Sybase ASE; not downloaded, copied from an SAP installation",
        "SAP's license terms",
        "https://www.sap.com",
    ),
];

pub fn open(window: &mut Window, cx: &mut App) {
    let (title, size) = (
        "About Water Data Studio".to_owned(),
        size(px(WIDTH), px(PAGE_HEIGHT + 160.)),
    );
    // Its own window headed by the logo and name, as Spark Commander's.
    if dialog_window::separate() {
        return dialog_window::open_headed(title, size, window, cx, |_, _, cx| {
            (cx.new(|_| AboutDialog { page: 0 }), None)
        });
    }
    let build = |_, _: &mut Window, cx: &mut App| cx.new(|_| AboutDialog { page: 0 });
    dialog_window::show(title, size, window, cx, build, |_, _, _| false);
}

struct AboutDialog {
    page: usize,
}

/// Text that opens `url` in the browser.
fn link(id: impl Into<ElementId>, text: impl Into<SharedString>, url: &'static str) -> Link {
    Link::new(id).href(url).child(text.into())
}

fn parts(id: &'static str, parts: &'static [Part], cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .id(id)
        .size_full()
        .gap_3()
        .p_3()
        .overflow_y_scrollbar()
        .children(parts.iter().enumerate().map(|(ix, part)| {
            v_flex()
                .gap_0p5()
                .text_sm()
                .child(
                    h_flex()
                        .gap_2()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(part.name))
                        .child(div().text_color(muted).child(part.license)),
                )
                .child(div().text_color(muted).child(part.about))
                .child(div().child(link((id, ix), part.url, part.url)))
        }))
}

impl Render for AboutDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let logo = Arc::new(Image::from_bytes(
            ImageFormat::Png,
            crate::desktop_entry::logo().to_vec(),
        ));
        let about = v_flex()
            .gap_3()
            .p_3()
            .text_sm()
            .child("A database manager: browse, query, script and compare the databases of many servers, through their own JDBC drivers.")
            .child("© 2026 The Water Data Studio contributors")
            .child(div().child(link("home", HOME, HOME)))
            .child("Free and open source, under the MIT or the Apache-2.0 license, at your choice. Its components keep their own licenses: see Components and Drivers.");
        let page = match self.page {
            0 => about.into_any_element(),
            1 => parts("components", COMPONENTS, cx).into_any_element(),
            _ => parts("drivers", DRIVERS, cx).into_any_element(),
        };
        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex().gap_3().child(img(logo).size(px(56.))).child(
                    v_flex()
                        .child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Water Data Studio"),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(concat!("Version ", env!("CARGO_PKG_VERSION"))),
                        ),
                ),
            )
            .child(
                v_flex()
                    .child(
                        TabBar::new("about-pages")
                            .underline()
                            .small()
                            .selected_index(self.page)
                            .child(Tab::new().label("About"))
                            .child(Tab::new().label("Components"))
                            .child(Tab::new().label("Drivers"))
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.page = *ix;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .h(px(PAGE_HEIGHT))
                            .border_1()
                            .border_color(theme.border)
                            .rounded(theme.radius)
                            .child(page),
                    ),
            )
            .child(
                footer(cx).child(
                    Button::new("about-close")
                        .outline()
                        .label("Close")
                        .min_w(px(80.))
                        .on_click(|_, window, cx| dialog_window::close(window, cx)),
                ),
            )
    }
}
