//! Query Builder's dialogs: a condition of WHERE or HAVING, and a join.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::select::{Select, SelectEvent};
use gpui_kit::component::{ActiveTheme, Disableable, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use gpui_look::dialogs::window::{self as dialog_window, Main};
use gpui_look::dialogs::{footer, line_over, ok_cancel};
use wds_catalog::query_builder::{CondOp, Condition, Expr, Func, Join, JoinOp};

use crate::register_dialog::field;
use crate::table_form::{Choice, choice, input, picked};

const NO_FUNCTION: &str = "None";

type Done<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// `done` on the opener's window, after the dialog closed.
fn on_opener<T: 'static>(
    window: &Window,
    done: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Done<T> {
    let (main, done) = (Main::of(window), Rc::new(done));
    Rc::new(move |value, _, cx| {
        let done = done.clone();
        main.run(cx, move |window, cx| done(value, window, cx))
    })
}

/// Opens the editor of `condition`; HAVING's takes a function.
pub fn condition(
    condition: Condition,
    having: bool,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(Condition, &mut Window, &mut App) + 'static,
) {
    let title = match having {
        true => "Having",
        false => "Where",
    };
    let done = on_opener(window, done);
    let build = move |_, window: &mut Window, cx: &mut App| {
        cx.new(|cx| ConditionDialog::new(condition, having, done, window, cx))
    };
    dialog_window::show(
        title.into(),
        size(px(520.), px(320.)),
        window,
        cx,
        build,
        |_, _, _| false,
    );
}

struct ConditionDialog {
    condition: Condition,
    having: bool,
    expression: Entity<InputState>,
    function: Choice,
    operator: Choice,
    value: Entity<InputState>,
    done: Done<Condition>,
    _subscriptions: Vec<Subscription>,
}

impl ConditionDialog {
    fn new(
        condition: Condition,
        having: bool,
        done: Done<Condition>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let functions: Vec<SharedString> = std::iter::once(NO_FUNCTION)
            .chain(Func::ALL.iter().map(|f| f.name()))
            .map(Into::into)
            .collect();
        let operators: Vec<SharedString> = CondOp::ALL.iter().map(|o| o.sql().into()).collect();
        let function = choice(
            &functions,
            condition.func.map_or(NO_FUNCTION, Func::name),
            window,
            cx,
        );
        let operator = choice(&operators, condition.op.sql(), window, cx);
        let expression = input(
            &match &condition.expr {
                Expr::Sql(sql) => sql.clone(),
                other => other.label(),
            },
            window,
            cx,
        );
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("A value; BETWEEN takes 1 AND 5, IN takes 1, 2, 3")
                .default_value(condition.value.clone())
        });
        let notify = |cx: &mut Context<Self>| cx.notify();
        let subscriptions = vec![
            cx.subscribe(
                &function,
                move |_, _, _: &SelectEvent<Vec<SharedString>>, cx| notify(cx),
            ),
            cx.subscribe(
                &operator,
                move |_, _, _: &SelectEvent<Vec<SharedString>>, cx| notify(cx),
            ),
            cx.subscribe(&value, move |_, _, _: &InputEvent, cx| notify(cx)),
            cx.subscribe(&expression, move |_, _, _: &InputEvent, cx| notify(cx)),
        ];
        Self {
            condition,
            having,
            expression,
            function,
            operator,
            value,
            done,
            _subscriptions: subscriptions,
        }
    }

    fn edited(&self, cx: &App) -> Condition {
        let mut condition = self.condition.clone();
        if let Expr::Sql(_) = condition.expr {
            condition.expr = Expr::Sql(self.expression.read(cx).value().trim().to_owned());
        }
        let function = picked(&self.function, cx);
        condition.func = Func::ALL.into_iter().find(|f| f.name() == function);
        let operator = picked(&self.operator, cx);
        condition.op = CondOp::ALL
            .into_iter()
            .find(|o| o.sql() == operator)
            .unwrap_or(CondOp::Eq);
        condition.value = self.value.read(cx).value().trim().to_owned();
        condition
    }
}

impl Render for ConditionDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let edited = self.edited(cx);
        let sql_expression = matches!(self.condition.expr, Expr::Sql(_));
        let theme = cx.theme();
        v_flex()
            .gap_3()
            .child(match sql_expression {
                true => field("Expression:", Input::new(&self.expression)),
                false => field(
                    "Column:",
                    div().text_sm().child(self.condition.expr.label()),
                ),
            })
            .when(self.having, |el| {
                el.child(field("Function:", Select::new(&self.function)))
            })
            .child(field("Operator:", Select::new(&self.operator)))
            .child(field(
                "Value:",
                Input::new(&self.value).disabled(!edited.op.takes_value()),
            ))
            .child(field(
                "",
                Checkbox::new("condition-quote")
                    .label("Values in quotes")
                    .checked(self.condition.quote)
                    .disabled(!edited.op.takes_value())
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.condition.quote = *checked;
                        cx.notify();
                    })),
            ))
            .child(field(
                "Preview:",
                div()
                    .p_2()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .font_family(theme.mono_font_family.clone())
                    .text_sm()
                    .child(edited.label()),
            ))
            .child(
                line_over(footer(cx), px(12.), cx).children(ok_cancel(
                    Button::new("condition-save")
                        .primary()
                        .label("Save")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let condition = this.edited(cx);
                            dialog_window::close(window, cx);
                            (this.done)(condition, window, cx);
                        })),
                    Button::new("condition-cancel")
                        .outline()
                        .label("Cancel")
                        .on_click(|_, window, cx| dialog_window::close(window, cx)),
                )),
            )
    }
}

/// Opens the editor of `join`; `done` gets it changed, or `None` when it is
/// to go.
pub fn join(
    join: Join,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(Option<Join>, &mut Window, &mut App) + 'static,
) {
    let done = on_opener(window, done);
    let build = move |_, window: &mut Window, cx: &mut App| {
        cx.new(|cx| JoinDialog::new(join, done, window, cx))
    };
    dialog_window::show(
        "Join".into(),
        size(px(480.), px(280.)),
        window,
        cx,
        build,
        |_, _, _| false,
    );
}

struct JoinDialog {
    join: Join,
    operator: Choice,
    done: Done<Option<Join>>,
    _operator: Subscription,
}

impl JoinDialog {
    fn new(
        join: Join,
        done: Done<Option<Join>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let operators: Vec<SharedString> = JoinOp::ALL.iter().map(|o| o.sql().into()).collect();
        let operator = choice(&operators, join.op.sql(), window, cx);
        let subscription = cx.subscribe(
            &operator,
            |this, operator, _: &SelectEvent<Vec<SharedString>>, cx| {
                let picked = picked(&operator, cx);
                if let Some(op) = JoinOp::ALL.into_iter().find(|o| o.sql() == picked) {
                    this.join.op = op;
                }
                cx.notify();
            },
        );
        Self {
            join,
            operator,
            done,
            _operator: subscription,
        }
    }
}

impl Render for JoinDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let side = |c: &wds_catalog::query_builder::ColumnRef| format!("{}.{}", c.table, c.column);
        let (left, right) = (self.join.left.table.clone(), self.join.right.table.clone());
        v_flex()
            .gap_3()
            .child(field("Left:", div().text_sm().child(side(&self.join.left))))
            .child(field(
                "Right:",
                div().text_sm().child(side(&self.join.right)),
            ))
            .child(field("Operator:", Select::new(&self.operator)))
            .child(field(
                "",
                Checkbox::new("join-all-left")
                    .label(format!("All rows of {left}"))
                    .checked(self.join.all_left)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.join.all_left = *checked;
                        cx.notify();
                    })),
            ))
            .child(field(
                "",
                Checkbox::new("join-all-right")
                    .label(format!("All rows of {right}"))
                    .checked(self.join.all_right)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.join.all_right = *checked;
                        cx.notify();
                    })),
            ))
            .child(field("Join:", div().text_sm().child(self.join.kind())))
            .child(
                line_over(footer(cx), px(12.), cx)
                    .child(
                        Button::new("join-remove")
                            .outline()
                            .label("Remove Join")
                            .on_click(cx.listener(|this, _, window, cx| {
                                dialog_window::close(window, cx);
                                (this.done)(None, window, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .children(ok_cancel(
                        Button::new("join-ok")
                            .primary()
                            .label("OK")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let join = this.join.clone();
                                dialog_window::close(window, cx);
                                (this.done)(Some(join), window, cx);
                            })),
                        Button::new("join-cancel")
                            .outline()
                            .label("Cancel")
                            .on_click(|_, window, cx| dialog_window::close(window, cx)),
                    )),
            )
    }
}
