//! VS Code's minimap beside an SQL editor: the whole script in miniature,
//! each line two pixels high, with the part in view marked. A click or a
//! drag scrolls the editor.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{EditorState, InputEvent, RopeExt};
use gpui_kit::component::{ActiveTheme, Theme};
use gpui_kit::*;
use wds_catalog::Dialect;

use crate::{editor_colors, sql_highlighter};

const WIDTH: f32 = 110.;
const ROW: f32 = 2.;
/// Coloured up to this size; plain beyond it.
const COLOURED_MAX: usize = 2 * 1024 * 1024;
const QUIET: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
struct Block {
    column: u16,
    len: u16,
    color: Hsla,
}

pub struct Minimap {
    editor: Entity<EditorState>,
    dialect: Option<Dialect>,
    lines: Rc<Vec<Vec<Block>>>,
    /// Lines with a match of Find.
    found: Rc<Vec<usize>>,
    refresh: Task<()>,
    /// Where in the marked part the pointer holds it, while dragging.
    grab: Option<f32>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _subscriptions: [Subscription; 2],
}

/// Where the editor is, in minimap pixels.
struct Geometry {
    line_height: f32,
    max_first: f32,
    /// How far the minimap itself is scrolled.
    offset: f32,
    slider_top: f32,
    slider_height: f32,
    height: f32,
    fits: bool,
}

impl Minimap {
    pub fn new(
        editor: Entity<EditorState>,
        dialect: Option<Dialect>,
        cx: &mut Context<Self>,
    ) -> Self {
        let changes = cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.schedule(cx);
            }
        });
        let theme = cx.observe_global::<Theme>(|this, cx| this.schedule(cx));
        let mut this = Self {
            editor,
            dialect,
            lines: Rc::default(),
            found: Rc::default(),
            refresh: Task::ready(()),
            grab: None,
            bounds: Rc::default(),
            _subscriptions: [changes, theme],
        };
        this.schedule(cx);
        this
    }

    pub fn set_dialect(&mut self, dialect: Option<Dialect>, cx: &mut Context<Self>) {
        self.dialect = dialect;
        self.schedule(cx);
    }

    /// Draws the script again once typing pauses.
    fn schedule(&mut self, cx: &mut Context<Self>) {
        self.refresh = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(QUIET).await;
            let Ok((text, theme, plain, dialect)) = this.update(cx, |this, cx| {
                let theme = cx.theme();
                let highlight = theme.highlight_theme.clone();
                let plain = highlight
                    .style
                    .editor_foreground
                    .unwrap_or(theme.foreground);
                (
                    this.editor.read(cx).text().to_string(),
                    highlight,
                    plain,
                    this.dialect,
                )
            }) else {
                return;
            };
            let lines = cx
                .background_spawn(async move { picture(&text, dialect, &theme, plain) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.lines = Rc::new(lines);
                cx.notify();
            });
        });
    }

    pub fn set_found(&mut self, rows: Rc<Vec<usize>>, cx: &mut Context<Self>) {
        if rows != self.found {
            self.found = rows;
            cx.notify();
        }
    }

    fn geometry(&self, cx: &App) -> Option<Geometry> {
        let editor = self.editor.read(cx);
        let line_height = f32::from(editor.line_height()?);
        let rows = editor.text().lines_len().max(1) as f32;
        // The editor is as high as the minimap, and scrolls past its last
        // line by half its height, at least three lines.
        let height = f32::from(self.bounds.get().size.height);
        let visible = height / line_height;
        let beyond = (visible / 2.).max(3.);
        let first = -f32::from(editor.scroll_offset().y) / line_height;
        let max_first = (rows + beyond - visible).max(0.);
        let slider_height = visible * ROW;
        // All the editor scrolls through, the room past the end included.
        let fits = (max_first + visible) * ROW <= height;
        // Else the marked part moves as far through the minimap as the
        // editor through the script, and the minimap scrolls under it.
        let slider_top = match fits {
            true => first * ROW,
            false => (first / max_first.max(1.)).clamp(0., 1.) * (height - slider_height),
        };
        Some(Geometry {
            line_height,
            max_first,
            offset: (first * ROW - slider_top).max(0.),
            slider_top,
            slider_height,
            height,
            fits,
        })
    }

    /// Scrolls the editor so the marked part starts at `top`.
    fn scroll_to(&mut self, top: f32, cx: &mut Context<Self>) {
        let Some(g) = self.geometry(cx) else {
            return;
        };
        let first = match g.fits {
            true => top / ROW,
            false => top / (g.height - g.slider_height).max(1.) * g.max_first,
        }
        .clamp(0., g.max_first);
        self.editor.update(cx, |editor, cx| {
            let x = editor.scroll_offset().x;
            editor.set_scroll_offset(point(x, px(-first * g.line_height)), cx);
        });
    }

    fn local_y(&self, position: Point<Pixels>) -> f32 {
        f32::from(position.y - self.bounds.get().origin.y)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.geometry(cx) else {
            return;
        };
        let y = self.local_y(event.position);
        let grab = match y >= g.slider_top && y <= g.slider_top + g.slider_height {
            true => y - g.slider_top,
            false => g.slider_height / 2.,
        };
        self.grab = Some(grab);
        self.scroll_to(y - grab, cx);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        match (self.grab, event.pressed_button) {
            (Some(grab), Some(MouseButton::Left)) => {
                let y = self.local_y(event.position);
                self.scroll_to(y - grab, cx);
            }
            _ => self.grab = None,
        }
    }

    fn wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let line_height = editor.line_height().unwrap_or(px(16.));
            let offset = editor.scroll_offset();
            let delta = event.delta.pixel_delta(line_height);
            editor.set_scroll_offset(point(offset.x, offset.y + delta.y), cx);
        });
    }
}

/// Each line's runs of characters, coloured as the editor colours them.
fn picture(
    text: &str,
    dialect: Option<Dialect>,
    theme: &gpui_kit::component::highlighter::HighlightTheme,
    plain: Hsla,
) -> Vec<Vec<Block>> {
    let runs = match text.len() <= COLOURED_MAX {
        true => sql_highlighter::runs(text, dialect, theme),
        false => Vec::new(),
    };
    let mut lines = Vec::new();
    let (mut run, mut offset) = (0, 0);
    for line in text.split('\n') {
        let mut blocks: Vec<Block> = Vec::new();
        let mut column: u16 = 0;
        for (ix, c) in line.char_indices() {
            if f32::from(column) >= WIDTH {
                break;
            }
            let at = offset + ix;
            while runs.get(run).is_some_and(|(r, _)| r.end <= at) {
                run += 1;
            }
            let color = runs
                .get(run)
                .filter(|(r, _)| r.start <= at)
                .and_then(|(_, style)| style.color)
                .unwrap_or(plain);
            let width = if c == '\t' { 4 } else { 1 };
            if !c.is_whitespace() {
                match blocks.last_mut() {
                    Some(last) if last.color == color && last.column + last.len == column => {
                        last.len += 1
                    }
                    _ => blocks.push(Block {
                        column,
                        len: 1,
                        color,
                    }),
                }
            }
            column = column.saturating_add(width);
        }
        lines.push(blocks);
        offset += line.len() + 1;
    }
    lines
}

impl Render for Minimap {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme
            .highlight_theme
            .style
            .editor_background
            .unwrap_or(theme.background);
        let slider = theme
            .foreground
            .opacity(if self.grab.is_some() { 0.28 } else { 0.16 });
        let lines = self.lines.clone();
        let found = self.found.clone();
        let found_color = editor_colors::find_colors(theme.mode.is_dark()).minimap;
        let bounds = self.bounds.clone();
        let view = cx.entity().downgrade();
        div()
            .id("minimap")
            .w(px(WIDTH))
            .h_full()
            .flex_none()
            .bg(background)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.grab = None),
            )
            .on_scroll_wheel(cx.listener(Self::wheel))
            .child(
                canvas(
                    move |area, _, _| bounds.set(area),
                    move |area, _, window, cx| {
                        let Some(g) = view.upgrade().and_then(|v| v.read(cx).geometry(cx)) else {
                            return;
                        };
                        let mask = ContentMask { bounds: area };
                        window.with_content_mask(Some(mask), |window| {
                            let first = (g.offset / ROW) as usize;
                            let last =
                                ((g.offset + f32::from(area.size.height)) / ROW) as usize + 1;
                            for (row, blocks) in lines.iter().enumerate().take(last).skip(first) {
                                let y = area.origin.y + px(row as f32 * ROW - g.offset);
                                for block in blocks {
                                    let origin =
                                        point(area.origin.x + px(f32::from(block.column)), y);
                                    let size = size(px(f32::from(block.len)), px(ROW));
                                    window.paint_quad(fill(
                                        Bounds { origin, size },
                                        block.color.opacity(0.75),
                                    ));
                                }
                            }
                            let from = found.partition_point(|row| *row < first);
                            for row in found[from..].iter().take_while(|row| **row < last) {
                                let y = area.origin.y + px(*row as f32 * ROW - g.offset);
                                window.paint_quad(fill(
                                    Bounds {
                                        origin: point(area.origin.x, y),
                                        size: size(area.size.width, px(ROW)),
                                    },
                                    found_color.opacity(0.8),
                                ));
                            }
                            let top = area.origin.y + px(g.slider_top);
                            window.paint_quad(fill(
                                Bounds {
                                    origin: point(area.origin.x, top),
                                    size: size(area.size.width, px(g.slider_height)),
                                },
                                slider,
                            ));
                        });
                    },
                )
                .size_full(),
            )
    }
}
