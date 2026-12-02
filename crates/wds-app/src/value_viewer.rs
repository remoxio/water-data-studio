//! A result cell's value in a window of its own: JSON and XML laid out,
//! coloured and folding; a picture held in a binary value as itself; other
//! binary values in hex; other text as it is. A double click opens JSON,
//! XML and pictures, View Value any value. A value read in part says so,
//! and Save As reads it whole into the file.

use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::oneshot;
use gpui_kit::component::button::Button;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{
    Editor, EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window as dialog_window;
use wds_jdbc::{Value, ValueData};

use crate::message::Message;

const WIDTH: f32 = 900.;
const BODY: f32 = 540.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Json,
    Xml,
}

/// Reads a value again into a file, whole: how many bytes it wrote.
pub type SaveWhole = Rc<dyn Fn(PathBuf) -> oneshot::Receiver<Result<u64, String>>>;

/// What Save As writes.
#[derive(Clone)]
enum Saved {
    /// What the viewer shows.
    Shown,
    Bytes(Arc<Vec<u8>>),
    /// The value read again.
    Whole(SaveWhole),
}

/// Colours and folds `editor`'s text as JSON or XML.
pub(crate) fn highlight(editor: &mut EditorState, format: Format, cx: &mut Context<EditorState>) {
    editor.set_highlighter_factory(
        Rc::new(move |_| Some(Box::new(Colors::new(format)) as Box<dyn InputHighlighter>)),
        cx,
    );
}

/// Opens a picture file's `bytes`; false when they are not a picture.
pub fn open_picture(title: String, bytes: Vec<u8>, window: &mut Window, cx: &mut App) -> bool {
    let Some(format) = picture(&bytes) else {
        return false;
    };
    let height = (window.viewport_size().height - px(200.)).min(px(BODY));
    show(title, window, cx, move |_, cx| {
        cx.new(|_| PictureViewer::new(format, bytes, height))
    });
    true
}

/// What a value holds, by its column's type and its text.
enum Held {
    Text(Option<Format>),
    Picture(ImageFormat, Vec<u8>),
}

/// The bytes of a binary value as the Query Analyzer reads it: `0x` and hex.
fn bytes(value: &str, limit: Option<usize>) -> Option<Vec<u8>> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("\\x"))?;
    let hex = match limit {
        Some(limit) => hex.get(..(limit * 2).min(hex.len()))?,
        None => hex,
    };
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect()
}

/// The picture format of `bytes`, by how it starts.
pub(crate) fn picture(bytes: &[u8]) -> Option<ImageFormat> {
    Some(match bytes {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xFF, 0xD8, 0xFF, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => ImageFormat::Gif,
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => ImageFormat::Webp,
        [b'B', b'M', ..] => ImageFormat::Bmp,
        [b'I', b'I', b'*', 0, ..] | [b'M', b'M', 0, b'*', ..] => ImageFormat::Tiff,
        [0, 0, 1, 0, ..] => ImageFormat::Ico,
        _ => return None,
    })
}

fn text_format(type_name: &str, value: &str) -> Option<Format> {
    let kind = type_name.to_lowercase();
    let trimmed = value.trim();
    let json = (trimmed.starts_with('{') || trimmed.starts_with('['))
        && serde_json::from_str::<serde::de::IgnoredAny>(trimmed).is_ok();
    let xml = trimmed.starts_with('<')
        && trimmed.ends_with('>')
        && (trimmed.contains("</") || trimmed.contains("/>"));
    match () {
        _ if kind.contains("json") && json => Some(Format::Json),
        _ if kind.contains("xml") && trimmed.starts_with('<') => Some(Format::Xml),
        _ if json => Some(Format::Json),
        _ if xml => Some(Format::Xml),
        _ => None,
    }
}

/// Whether a double click opens the value: JSON, XML or a picture.
pub fn opens(type_name: &str, value: &str) -> bool {
    text_format(type_name, value).is_some()
        || bytes(value, Some(16)).is_some_and(|start| picture(&start).is_some())
}

fn held(type_name: &str, value: &str) -> Held {
    if let Some(start) = bytes(value, Some(16))
        && let Some(format) = picture(&start)
        && let Some(all) = bytes(value, None)
    {
        return Held::Picture(format, all);
    }
    Held::Text(text_format(type_name, value))
}

/// Opens `value`, of a column of type `type_name`, titled `title`.
pub fn open(title: String, type_name: &str, value: String, window: &mut Window, cx: &mut App) {
    let height = (window.viewport_size().height - px(200.)).min(px(BODY));
    match held(type_name, &value) {
        Held::Picture(format, bytes) => show(title, window, cx, move |_, cx| {
            cx.new(|_| PictureViewer::new(format, bytes, height))
        }),
        Held::Text(format) => {
            let about = format!("{}, {}", kind(format), characters(value.chars().count()));
            show(title, window, cx, move |window, cx| {
                cx.new(|cx| TextViewer::new(value, format, about, Saved::Shown, height, window, cx))
            });
        }
    }
}

/// Opens a value read again, in part when `value` says it is not whole;
/// `save` reads it whole for Save As.
pub fn open_read(
    title: String,
    type_name: &str,
    value: Value,
    save: SaveWhole,
    window: &mut Window,
    cx: &mut App,
) {
    let height = (window.viewport_size().height - px(200.)).min(px(BODY));
    let whole = value.whole();
    let size = value.size.max(0) as usize;
    match value.data {
        ValueData::Bytes(bytes) => match picture(&bytes) {
            Some(format) if whole => show(title, window, cx, move |_, cx| {
                cx.new(|_| PictureViewer::new(format, bytes, height))
            }),
            Some(format) => {
                let unshown = Unshown {
                    about: format!(
                        "The {} image is {}: too large to show here.",
                        extension(format).to_uppercase(),
                        size_text(size)
                    ),
                    name: format!("picture.{}", extension(format)),
                    save,
                    height,
                };
                show(title, window, cx, move |_, cx| cx.new(|_| unshown));
            }
            None => {
                let about = match whole {
                    true => format!("Binary, {}", size_text(size)),
                    false => format!(
                        "Binary, the first {} of {}",
                        size_text(bytes.len()),
                        size_text(size)
                    ),
                };
                let saved = match whole {
                    true => Saved::Bytes(Arc::new(bytes.clone())),
                    false => Saved::Whole(save),
                };
                let dump = hex_dump(&bytes);
                show(title, window, cx, move |window, cx| {
                    cx.new(|cx| {
                        let mut viewer =
                            TextViewer::new(dump, None, about, saved, height, window, cx);
                        viewer.extension = "bin";
                        viewer
                    })
                });
            }
        },
        ValueData::Text(text) => {
            let format = text_format(type_name, &text);
            let about = match whole {
                true => format!("{}, {}", kind(format), characters(size)),
                false => format!(
                    "{}, the first {} of {}",
                    kind(format),
                    characters(text.encode_utf16().count()),
                    characters(size)
                ),
            };
            let saved = match whole {
                true => Saved::Shown,
                false => Saved::Whole(save),
            };
            show(title, window, cx, move |window, cx| {
                cx.new(|cx| TextViewer::new(text, format, about, saved, height, window, cx))
            });
        }
    }
}

fn kind(format: Option<Format>) -> &'static str {
    match format {
        Some(Format::Json) => "JSON",
        Some(Format::Xml) => "XML",
        None => "Text",
    }
}

fn characters(count: usize) -> String {
    match count {
        1 => "1 character".into(),
        n => format!("{n} characters"),
    }
}

/// Sixteen bytes a line: where they are, in hex, and as ASCII.
fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 4 + bytes.len() / 16 * 12);
    for (line, chunk) in bytes.chunks(16).enumerate() {
        if line > 0 {
            out.push('\n');
        }
        out.push_str(&format!("{:08X} ", line * 16));
        for at in 0..16 {
            if at == 8 {
                out.push(' ');
            }
            match chunk.get(at) {
                Some(byte) => out.push_str(&format!(" {byte:02X}")),
                None => out.push_str("   "),
            }
        }
        out.push_str("  ");
        out.extend(chunk.iter().map(|&b| match b {
            0x20..=0x7E => b as char,
            _ => '.',
        }));
    }
    out
}

fn show<V: Render>(
    title: String,
    window: &mut Window,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) {
    let build = move |_, window: &mut Window, cx: &mut App| build(window, cx);
    dialog_window::show(
        title,
        size(px(WIDTH), px(BODY + 80.)),
        window,
        cx,
        build,
        |_, _, _| false,
    );
}

/// Saves `bytes`, or the value read again whole, where the user picks,
/// starting at `name`.
fn save_as(
    name: String,
    bytes: Result<Arc<Vec<u8>>, SaveWhole>,
    window: &mut Window,
    cx: &mut App,
) {
    let folder = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let picked = cx.prompt_for_new_path(&folder, Some(&name));
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let written = match bytes {
                Ok(bytes) => std::fs::write(&path, bytes.as_slice()).map_err(|err| err.to_string()),
                Err(save) => match save(path.clone()).await {
                    Ok(written) => written.map(|_| ()),
                    Err(_) => Err("the connection thread stopped".into()),
                },
            };
            let _ = cx.update(|window, cx| match written {
                Ok(()) => {
                    let text = format!("Saved to {}", path.display());
                    window.push_notification(Notification::info(text), cx);
                }
                Err(err) => {
                    let text = format!("{} could not be saved: {err}", path.display());
                    Message::error("Save", text).show(window, cx);
                }
            });
        })
        .detach();
}

fn footer() -> Div {
    h_flex().gap_2().items_center().pt_1()
}

fn close_button() -> Button {
    Button::new("value-close")
        .outline()
        .label("Close")
        .min_w(px(80.))
        .on_click(|_, window, cx| dialog_window::close(window, cx))
}

struct TextViewer {
    editor: Entity<EditorState>,
    value: String,
    /// The value laid out, where that changes it.
    laid_out: Option<String>,
    formatted: bool,
    about: String,
    saved: Saved,
    /// Save As's file name's.
    extension: &'static str,
    height: Pixels,
}

impl TextViewer {
    fn new(
        value: String,
        format: Option<Format>,
        about: String,
        saved: Saved,
        height: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let laid_out = match format {
            Some(Format::Json) => Some(pretty_json(&value)),
            Some(Format::Xml) => Some(pretty_xml(&value)),
            None => None,
        }
        .filter(|laid_out| *laid_out != value);
        let shown = laid_out.clone().unwrap_or_else(|| value.clone());
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language("text")
                .line_number(true)
                .folding(format.is_some())
                .soft_wrap(format.is_none());
            if let Some(format) = format {
                highlight(&mut editor, format, cx);
            }
            editor.set_value(shown, window, cx);
            editor
        });
        Self {
            editor,
            value,
            laid_out,
            formatted: true,
            about,
            saved,
            extension: match format {
                Some(Format::Json) => "json",
                Some(Format::Xml) => "xml",
                None => "txt",
            },
            height,
        }
    }

    fn shown(&self) -> &str {
        match (&self.laid_out, self.formatted) {
            (Some(laid_out), true) => laid_out,
            _ => &self.value,
        }
    }
}

impl Render for TextViewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let extension = self.extension;
        v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .h(self.height)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .overflow_hidden()
                    .child(Editor::new(&self.editor).readonly(true).size_full()),
            )
            .child(
                footer()
                    .when(self.laid_out.is_some(), |footer| {
                        footer.child(
                            Checkbox::new("value-formatted")
                                .label("Formatted")
                                .checked(self.formatted)
                                .on_change(cx.listener(|this, checked: &bool, window, cx| {
                                    this.formatted = *checked;
                                    let text = this.shown().to_owned();
                                    this.editor.update(cx, |editor, cx| {
                                        editor.set_value(text, window, cx)
                                    });
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(self.about.clone()),
                    )
                    .child(
                        Button::new("value-copy")
                            .outline()
                            .label("Copy")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let text = this.shown().to_owned();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            })),
                    )
                    .child(
                        Button::new("value-save")
                            .outline()
                            .label("Save As…")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let saved = match &this.saved {
                                    Saved::Shown => Ok(Arc::new(this.shown().as_bytes().to_vec())),
                                    Saved::Bytes(bytes) => Ok(bytes.clone()),
                                    Saved::Whole(save) => Err(save.clone()),
                                };
                                save_as(format!("value.{extension}"), saved, window, cx);
                            })),
                    )
                    .child(close_button()),
            )
    }
}

struct PictureViewer {
    format: ImageFormat,
    image: Arc<Image>,
    bytes: Arc<Vec<u8>>,
    size: Option<(u32, u32)>,
    height: Pixels,
}

impl PictureViewer {
    fn new(format: ImageFormat, bytes: Vec<u8>, height: Pixels) -> Self {
        Self {
            format,
            image: Arc::new(Image::from_bytes(format, bytes.clone())),
            size: dimensions(format, &bytes),
            bytes: Arc::new(bytes),
            height,
        }
    }
}

/// Its width and height, from the header of the formats that say them there.
fn dimensions(format: ImageFormat, bytes: &[u8]) -> Option<(u32, u32)> {
    let be32 = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let le32 = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let le16 = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as u32);
    match format {
        ImageFormat::Png => Some((be32(16)?, be32(20)?)),
        ImageFormat::Gif => Some((le16(6)?, le16(8)?)),
        ImageFormat::Bmp => Some((le32(18)?, le32(22)?.cast_signed().unsigned_abs())),
        ImageFormat::Jpeg => {
            // The frame header, after the segments before it.
            let mut at = 2;
            while at + 9 < bytes.len() {
                if bytes[at] != 0xFF {
                    return None;
                }
                let marker = bytes[at + 1];
                let length = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
                if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
                    let height = u16::from_be_bytes([bytes[at + 5], bytes[at + 6]]) as u32;
                    let width = u16::from_be_bytes([bytes[at + 7], bytes[at + 8]]) as u32;
                    return Some((width, height));
                }
                at += 2 + length;
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn extension(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tif",
        ImageFormat::Ico => "ico",
        _ => "bin",
    }
}

/// `1 234 bytes`, `12.3 KB` or `4.5 MB`.
pub(crate) fn size_text(bytes: usize) -> String {
    match bytes {
        b if b < 1024 => format!("{b} bytes"),
        b if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.),
        b => format!("{:.1} MB", b as f64 / 1024. / 1024.),
    }
}

impl Render for PictureViewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let extension = extension(self.format);
        let mut about = vec![extension.to_uppercase()];
        if let Some((width, height)) = self.size {
            about.push(format!("{width} × {height} pixels"));
        }
        about.push(size_text(self.bytes.len()));
        v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .h(self.height)
                    .p_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .child(
                        img(self.image.clone())
                            .max_w_full()
                            .max_h_full()
                            .object_fit(ObjectFit::ScaleDown),
                    ),
            )
            .child(
                footer()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(about.join(", ")),
                    )
                    .child(
                        Button::new("value-save")
                            .outline()
                            .label("Save As…")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let name = format!("picture.{extension}");
                                save_as(name, Ok(this.bytes.clone()), window, cx);
                            })),
                    )
                    .child(close_button()),
            )
    }
}

/// A value too large to show: what it is, and Save As.
struct Unshown {
    about: String,
    name: String,
    save: SaveWhole,
    height: Pixels,
}

impl Render for Unshown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .h(self.height)
                    .p_4()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .text_color(theme.muted_foreground)
                    .child(self.about.clone()),
            )
            .child(
                footer()
                    .child(div().flex_1())
                    .child(
                        Button::new("value-save")
                            .outline()
                            .label("Save As…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                save_as(this.name.clone(), Err(this.save.clone()), window, cx);
                            })),
                    )
                    .child(close_button()),
            )
    }
}

/// JSON laid out two spaces a level, its text and order as they were.
pub fn pretty_json(text: &str) -> String {
    let chars: Vec<char> = text.trim().chars().collect();
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    let (mut in_string, mut escaped) = (false, false);
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        at += 1;
        if in_string {
            out.push(c);
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                let close = if c == '{' { '}' } else { ']' };
                let next = chars[at..].iter().position(|c| !c.is_whitespace());
                if next.is_some_and(|next| chars[at + next] == close) {
                    out.push(c);
                    out.push(close);
                    at += next.unwrap_or(0) + 1;
                    continue;
                }
                out.push(c);
                depth += 1;
                newline(&mut out, depth);
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

/// A piece of XML: markup or the text between.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece<'a> {
    Open(&'a str),
    Close(&'a str),
    /// An empty element, a comment, a declaration, CDATA.
    Whole(&'a str),
    Text(&'a str),
}

fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            pieces.push(Piece::Text(&rest[..end]));
            at += end;
            continue;
        }
        let ends = |closing: &str| rest.find(closing).map(|end| end + closing.len());
        let (end, whole) = if rest.starts_with("<!--") {
            (ends("-->"), true)
        } else if rest.starts_with("<![CDATA[") {
            (ends("]]>"), true)
        } else if rest.starts_with("<?") {
            (ends("?>"), true)
        } else if rest.starts_with("<!") {
            (ends(">"), true)
        } else {
            // A tag ends at the first > outside an attribute's quotes.
            let mut quote = None;
            let end = rest.char_indices().find_map(|(ix, c)| {
                match (quote, c) {
                    (None, '"' | '\'') => quote = Some(c),
                    (Some(q), c) if c == q => quote = None,
                    (None, '>') => return Some(ix + 1),
                    _ => {}
                }
                None
            });
            (end, false)
        };
        let end = end.unwrap_or(rest.len());
        let markup = &rest[..end];
        pieces.push(match (whole, markup) {
            (true, _) => Piece::Whole(markup),
            (false, m) if m.starts_with("</") => Piece::Close(m),
            (false, m) if m.ends_with("/>") => Piece::Whole(m),
            (false, m) => Piece::Open(m),
        });
        at += end;
    }
    pieces
}

/// XML laid out two spaces an element; an element of text alone stays on
/// its line.
pub fn pretty_xml(text: &str) -> String {
    let pieces = pieces(text.trim());
    let mut lines: Vec<String> = Vec::new();
    let mut depth = 0usize;
    let indent = |depth: usize| "  ".repeat(depth);
    let mut at = 0;
    while at < pieces.len() {
        match (&pieces[at], pieces.get(at + 1), pieces.get(at + 2)) {
            (Piece::Open(open), Some(Piece::Text(text)), Some(Piece::Close(close)))
                if !text.contains('\n') || text.trim().is_empty() =>
            {
                lines.push(format!("{}{open}{}{close}", indent(depth), text.trim()));
                at += 3;
            }
            (Piece::Open(open), Some(Piece::Close(close)), _) => {
                lines.push(format!("{}{open}{close}", indent(depth)));
                at += 2;
            }
            (Piece::Open(open), ..) => {
                lines.push(format!("{}{open}", indent(depth)));
                depth += 1;
                at += 1;
            }
            (Piece::Close(close), ..) => {
                depth = depth.saturating_sub(1);
                lines.push(format!("{}{close}", indent(depth)));
                at += 1;
            }
            (Piece::Whole(whole), ..) => {
                lines.push(format!("{}{whole}", indent(depth)));
                at += 1;
            }
            (Piece::Text(text), ..) => {
                if !text.trim().is_empty() {
                    lines.push(format!("{}{}", indent(depth), text.trim()));
                }
                at += 1;
            }
        }
    }
    lines.join("\n")
}

/// The theme's names for what is coloured.
#[derive(Clone, Copy)]
enum Role {
    Key,
    Text,
    Number,
    Literal,
    Tag,
    Attribute,
    Comment,
}

impl Role {
    fn style(self) -> &'static str {
        match self {
            Role::Key | Role::Attribute => "constant",
            Role::Text => "string",
            Role::Number => "number",
            Role::Literal | Role::Tag => "keyword",
            Role::Comment => "comment",
        }
    }
}

/// JSON's or XML's colours and folds, read from the whole text.
struct Colors {
    format: Format,
    runs: Vec<(Range<usize>, Role)>,
}

impl Colors {
    fn new(format: Format) -> Self {
        Self {
            format,
            runs: Vec::new(),
        }
    }
}

fn json_runs(text: &str) -> Vec<(Range<usize>, Role)> {
    let bytes = text.as_bytes();
    let mut runs = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                let start = at;
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at = (at + 1).min(bytes.len());
                let after = text[at..].trim_start();
                let role = if after.starts_with(':') {
                    Role::Key
                } else {
                    Role::Text
                };
                runs.push((start..at, role));
            }
            b'-' | b'0'..=b'9' => {
                let start = at;
                while at < bytes.len()
                    && matches!(bytes[at], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    at += 1;
                }
                runs.push((start..at, Role::Number));
            }
            b't' | b'f' | b'n' => {
                let word = ["true", "false", "null"]
                    .into_iter()
                    .find(|word| text[at..].starts_with(word));
                match word {
                    Some(word) => {
                        runs.push((at..at + word.len(), Role::Literal));
                        at += word.len();
                    }
                    None => at += 1,
                }
            }
            _ => at += 1,
        }
    }
    runs
}

fn xml_runs(text: &str) -> Vec<(Range<usize>, Role)> {
    let mut runs = Vec::new();
    let mut at = 0;
    for piece in pieces(text) {
        let (markup, len) = match piece {
            Piece::Text(text) => {
                at += text.len();
                continue;
            }
            Piece::Open(m) | Piece::Close(m) | Piece::Whole(m) => (m, m.len()),
        };
        if markup.starts_with("<!--") || markup.starts_with("<?") || markup.starts_with("<!D") {
            runs.push((at..at + len, Role::Comment));
        } else if markup.starts_with("<![CDATA[") {
            runs.push((at..at + len, Role::Text));
        } else {
            // The name, then attributes and their quoted values.
            let name_start = markup.find(|c: char| c != '<' && c != '/').unwrap_or(len);
            let name_end = markup[name_start..]
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .map_or(len, |end| name_start + end);
            runs.push((at + name_start..at + name_end, Role::Tag));
            let mut ix = name_end;
            let bytes = markup.as_bytes();
            while ix < len {
                match bytes[ix] {
                    b'"' | b'\'' => {
                        let quote = bytes[ix];
                        let start = ix;
                        ix += 1;
                        while ix < len && bytes[ix] != quote {
                            ix += 1;
                        }
                        ix = (ix + 1).min(len);
                        runs.push((at + start..at + ix, Role::Text));
                    }
                    c if c.is_ascii_alphabetic() || c == b'_' => {
                        let start = ix;
                        while ix < len
                            && (bytes[ix].is_ascii_alphanumeric()
                                || matches!(bytes[ix], b'_' | b'-' | b':' | b'.'))
                        {
                            ix += 1;
                        }
                        runs.push((at + start..at + ix, Role::Attribute));
                    }
                    _ => ix += 1,
                }
            }
        }
        at += len;
    }
    runs
}

/// Each bracket's or element's lines, from its first to its last.
fn folds(format: Format, text: &str) -> Vec<FoldRange> {
    let mut folds = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut line = 0;
    match format {
        Format::Json => {
            let (mut in_string, mut escaped) = (false, false);
            for c in text.chars() {
                match (in_string, escaped, c) {
                    (_, _, '\n') => line += 1,
                    (true, true, _) => escaped = false,
                    (true, false, '\\') => escaped = true,
                    (true, false, '"') | (false, _, '"') => in_string = !in_string,
                    (false, _, '{' | '[') => open.push(line),
                    (false, _, '}' | ']') => {
                        if let Some(start) = open.pop()
                            && line > start + 1
                        {
                            folds.push(FoldRange::new(start, line));
                        }
                    }
                    _ => {}
                }
            }
        }
        Format::Xml => {
            for piece in pieces(text) {
                let (Piece::Open(m) | Piece::Close(m) | Piece::Whole(m) | Piece::Text(m)) = piece;
                match piece {
                    Piece::Open(_) => open.push(line),
                    Piece::Close(_) => {
                        if let Some(start) = open.pop()
                            && line > start + 1
                        {
                            folds.push(FoldRange::new(start, line));
                        }
                    }
                    _ => {}
                }
                line += m.matches('\n').count();
            }
        }
    }
    folds.sort_by_key(|fold| fold.start_line);
    folds
}

impl InputHighlighter for Colors {
    fn language(&self) -> SharedString {
        match self.format {
            Format::Json => "json".into(),
            Format::Xml => "xml".into(),
        }
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        let text = text.to_string();
        self.runs = match self.format {
            Format::Json => json_runs(&text),
            Format::Xml => xml_runs(&text),
        };
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut styles = Vec::new();
        let mut at = range.start;
        let first = self.runs.partition_point(|(run, _)| run.end <= range.start);
        for (run, role) in &self.runs[first..] {
            if run.start >= range.end {
                break;
            }
            let (start, end) = (run.start.max(at), run.end.min(range.end));
            if start >= end {
                continue;
            }
            if at < start {
                styles.push((at..start, HighlightStyle::default()));
            }
            let style = resolver.style(role.style()).unwrap_or_default();
            styles.push((start..end, style));
            at = end;
        }
        if at < range.end {
            styles.push((at..range.end, HighlightStyle::default()));
        }
        styles
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        folds(self.format, &text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::ImageFormat;
    use gpui_kit::component::input::FoldRange;

    use super::{Format, bytes, folds, hex_dump, opens, picture, pretty_json, pretty_xml};

    #[test]
    fn binary_in_hex_and_ascii() {
        let bytes: Vec<u8> = (0x41..0x41 + 18).collect();
        assert_eq!(
            hex_dump(&bytes),
            "00000000  41 42 43 44 45 46 47 48  49 4A 4B 4C 4D 4E 4F 50  ABCDEFGHIJKLMNOP\n\
             00000010  51 52                                             QR"
        );
        assert!(hex_dump(&[0, 0x7F]).ends_with("     .."));
    }

    #[test]
    fn json_keeps_its_order() {
        assert_eq!(
            pretty_json(r#"{"b":1,"a":[1, 2],"e":{},"s":"x,{y}"}"#),
            "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ],\n  \"e\": {},\n  \"s\": \"x,{y}\"\n}"
        );
    }

    #[test]
    fn xml_one_element_a_line() {
        assert_eq!(
            pretty_xml(r#"<?xml version="1.0"?><a x="1>2"><b>text</b><c/><d></d></a>"#),
            "<?xml version=\"1.0\"?>\n<a x=\"1>2\">\n  <b>text</b>\n  <c/>\n  <d></d>\n</a>"
        );
    }

    #[test]
    fn what_a_double_click_opens() {
        assert!(opens("jsonb", r#"{"a": 1}"#));
        assert!(opens("varchar", "[1, 2]"));
        assert!(opens("xml", "<a/>"));
        assert!(opens("varbinary", "0x89504E470D0A1A0A0000000D49484452"));
        assert!(!opens("varchar", "{not json"));
        assert!(!opens("varchar", "<b"));
        assert!(!opens("varbinary", "0x0102"));
        assert_eq!(
            picture(&bytes("0xFFD8FFE0", None).unwrap()),
            Some(ImageFormat::Jpeg)
        );
    }

    #[test]
    fn folds_from_first_to_last_line() {
        let json = pretty_json(r#"{"a":[1,2],"b":3}"#);
        assert_eq!(
            folds(Format::Json, &json),
            [FoldRange::new(0, 6), FoldRange::new(1, 4)]
        );
        let xml = pretty_xml("<a><b><c/></b></a>");
        assert_eq!(
            folds(Format::Xml, &xml),
            [FoldRange::new(0, 4), FoldRange::new(1, 3)]
        );
    }
}
