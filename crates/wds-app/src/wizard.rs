//! A wizard's steps: cards across the top, each with its picture, title,
//! purpose and state, the current one lit; its page slides in from the side
//! it was moved to, and Back and Next move between them.

use std::cmp::Ordering;
use std::time::Duration;

use gpui_kit::component::animation::ease_in_out_cubic;
use gpui_kit::component::button::Button;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::icons::AppIcon;

pub const WIDTH: f32 = 960.;
pub const BODY_HEIGHT: f32 = 630.;
/// How far a step's card points onwards.
const ARROW: f32 = 18.;

pub struct Card {
    pub title: &'static str,
    pub purpose: &'static str,
    pub picture: AppIcon,
}

/// Where the steps are: the current one, the one left last, and how many
/// moves there were; each move slides the highlight over and the page in.
#[derive(Clone, Copy, Default)]
pub struct Moves {
    pub current: usize,
    pub from: usize,
    pub count: usize,
}

impl Moves {
    pub fn go(&mut self, to: usize) {
        if to != self.current {
            self.from = self.current;
            self.count += 1;
        }
        self.current = to;
    }
}

/// What a step's card, a Back or a Next does: moves to the step.
pub type Go<V> = fn(&mut V, usize, &mut Window, &mut Context<V>);

/// A step's card behind its content: its right side an arrow, its left
/// side `notched` to take the arrow of the card before.
fn arrow_panel(notched: bool, fill: Option<Hsla>, edge: Option<Hsla>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (left, right) = (bounds.left(), bounds.right());
            let (top, bottom, middle) = (bounds.top(), bounds.bottom(), bounds.center().y);
            let arrow = px(ARROW);
            let mut points = vec![
                point(left, top),
                point(right - arrow, top),
                point(right, middle),
                point(right - arrow, bottom),
                point(left, bottom),
            ];
            if notched {
                points.push(point(left + arrow, middle));
            }
            let paths = [
                fill.map(|color| (PathBuilder::fill(), color)),
                edge.map(|color| (PathBuilder::stroke(px(1.)), color)),
            ];
            for (mut path, color) in paths.into_iter().flatten() {
                path.add_polygon(&points, true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

/// The steps across the top: a mark on a line, then a card; the cards of
/// the steps done and the current one point onwards.
pub fn header<V: 'static>(
    cards: &[Card],
    moves: Moves,
    busy: bool,
    go: Go<V>,
    cx: &mut Context<V>,
) -> impl IntoElement + use<V> {
    let current = moves.current;
    let theme = cx.theme();
    let (primary, on_primary) = (theme.primary, theme.primary_foreground);
    let (secondary, border) = (theme.secondary, theme.border);
    let (muted, radius) = (theme.muted_foreground, theme.radius_lg);
    let bar = |color: Hsla| div().flex_1().h(px(3.)).bg(color);
    // The current card's highlight, sliding from the step left.
    let (from, to) = (moves.from as f32, current as f32);
    let share = 1. / cards.len() as f32;
    let highlight = div()
        .absolute()
        .top(px(20.))
        .h(px(100.))
        .w(relative(share))
        .left(relative(to * share))
        .child(arrow_panel(
            current > 0,
            Some(primary.opacity(0.12)),
            Some(primary.opacity(0.7)),
        ))
        .with_animation(
            ("step-highlight", moves.count),
            Animation::new(Duration::from_millis(250)).with_easing(ease_in_out_cubic),
            move |highlight, delta| highlight.left(relative((from + (to - from) * delta) * share)),
        );
    let steps = h_flex()
        .w_full()
        .items_start()
        .children(cards.iter().enumerate().map(|(ix, card)| {
            let state = ix.cmp(&current);
            let dot = div()
                .size_full()
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_sm()
                .font_semibold()
                .map(|dot| match state {
                    Ordering::Less => dot
                        .bg(primary)
                        .text_color(on_primary)
                        .child(Icon::new(AppIcon::Check).small()),
                    Ordering::Equal => dot
                        .bg(primary)
                        .text_color(on_primary)
                        .child((ix + 1).to_string()),
                    Ordering::Greater => dot
                        .bg(secondary)
                        .border_1()
                        .border_color(border)
                        .text_color(muted)
                        .child((ix + 1).to_string()),
                });
            let mark = div()
                .size(px(40.))
                .flex_none()
                .p(px(4.))
                .rounded_full()
                .when(state == Ordering::Equal, |ring| {
                    ring.bg(primary.opacity(0.25))
                })
                .child(dot);
            // Lit as far as the card's top edge goes, over the steps done
            // and the current one; the arrow's part leads on to the next.
            let lit = state != Ordering::Greater;
            let line = h_flex()
                .flex_1()
                .ml_2()
                .child(bar(if lit { primary } else { border }))
                .child(bar(border).flex_none().w(px(ARROW)));
            let tag = match state {
                Ordering::Less => Tag::success().child("Done"),
                Ordering::Equal => Tag::primary().child("Current"),
                Ordering::Greater => Tag::secondary().child("Pending"),
            };
            let tile = div()
                .size(px(48.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius)
                .border_1()
                .border_color(border)
                .bg(match state {
                    Ordering::Equal => primary.opacity(0.15),
                    _ => secondary,
                })
                .child(
                    Icon::new(card.picture)
                        .size(px(24.))
                        .text_color(match state {
                            Ordering::Greater => muted,
                            _ => primary,
                        }),
                );
            let (fill, edge) = match state {
                Ordering::Less => (Some(secondary.opacity(0.7)), None),
                // Drawn by the highlight.
                Ordering::Equal | Ordering::Greater => (None, None),
            };
            let panel = div()
                .relative()
                .h(px(100.))
                .child(arrow_panel(ix > 0, fill, edge))
                .child(
                    h_flex()
                        .size_full()
                        .items_start()
                        .pt(px(18.))
                        .gap_4()
                        .pl(px(if ix == 0 { 16. } else { 16. + ARROW }))
                        .pr(px(ARROW + 8.))
                        .child(tile)
                        .child(
                            v_flex()
                                .min_w_0()
                                .items_start()
                                .child(div().font_semibold().child(format!(
                                    "{}. {}",
                                    ix + 1,
                                    card.title
                                )))
                                .child(div().text_sm().text_color(muted).child(card.purpose))
                                .child(div().pt_1p5().child(tag)),
                        ),
                );
            // The card starts at the line, so the marks sit on its edge.
            div()
                .id(("step", ix))
                .relative()
                .flex_1()
                .min_w_0()
                .pt(px(20.))
                .child(panel)
                .child(
                    h_flex()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .items_center()
                        .child(mark)
                        .child(line),
                )
                .when(!busy && state != Ordering::Equal, |column| {
                    column
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| go(this, ix, window, cx)))
                })
        }));
    div().relative().w_full().child(highlight).child(steps)
}

/// The step's page, coming in from the side it was moved to.
pub fn sliding(page: AnyElement, moves: Moves) -> impl IntoElement {
    let side = if moves.current >= moves.from { 1. } else { -1. };
    let moved = moves.count > 0;
    div().relative().size_full().child(page).with_animation(
        ("step-page", moves.count),
        Animation::new(Duration::from_millis(220)).with_easing(ease_in_out_cubic),
        move |page, delta| match moved {
            true => page.opacity(delta).left(px(side * 32. * (1. - delta))),
            false => page,
        },
    )
}

/// Back and Next, for `count` steps.
pub fn back_next<V: 'static>(
    moves: Moves,
    count: usize,
    busy: bool,
    go: Go<V>,
    cx: &mut Context<V>,
) -> [Button; 2] {
    let ix = moves.current;
    [
        Button::new("back")
            .outline()
            .label("Back")
            .min_w(px(80.))
            .disabled(busy || ix == 0)
            .on_click(
                cx.listener(move |this, _, window, cx| go(this, ix.saturating_sub(1), window, cx)),
            ),
        Button::new("next")
            .outline()
            .label("Next")
            .min_w(px(80.))
            .disabled(busy || ix + 1 == count)
            .on_click(cx.listener(move |this, _, window, cx| {
                go(this, (ix + 1).min(count - 1), window, cx)
            })),
    ]
}

pub fn cancel(busy: bool) -> Button {
    Button::new("cancel")
        .outline()
        .label("Cancel")
        .min_w(px(80.))
        .disabled(busy)
        .on_click(|_, window, cx| {
            use gpui_kit::component::WindowExt;
            window.close_dialog(cx)
        })
}

/// A wizard's dialog: the steps, the page, and a bar with `status` on the
/// left and `buttons` on the right.
pub fn frame(
    header: impl IntoElement,
    page: AnyElement,
    moves: Moves,
    busy: bool,
    status: impl IntoElement,
    buttons: Vec<AnyElement>,
    border: Hsla,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .h(px(BODY_HEIGHT))
        .gap_4()
        .child(header)
        .child(
            v_flex()
                .relative()
                .flex_1()
                .min_h_0()
                .child(sliding(page, moves))
                // Nothing changes while it works.
                .when(busy, |body| {
                    body.child(div().id("busy").absolute().inset_0().occlude())
                }),
        )
        .child(
            h_flex()
                .gap_2()
                .pt_2()
                .border_t_1()
                .border_color(border)
                .child(v_flex().flex_1().min_w_0().gap_1().pr_4().child(status))
                .children(buttons),
        )
}

/// Opens `view` as a wizard titled `title`; while `busy` it cannot be
/// closed.
pub fn open<V: Render>(
    title: impl Into<SharedString>,
    view: Entity<V>,
    busy: fn(&V) -> bool,
    window: &mut Window,
    cx: &mut App,
) {
    use gpui_kit::component::WindowExt;
    let title = title.into();
    window.open_dialog(cx, move |dialog, window, cx| {
        let free = window.viewport_size().height - px(BODY_HEIGHT + 80.);
        let busy = busy(view.read(cx));
        dialog
            .title(title.clone())
            .width(px(WIDTH))
            .margin_top((free / 2.).max(px(16.)))
            .overlay_closable(false)
            .close_button(!busy)
            .keyboard(!busy)
            .child(view.clone())
    });
}
