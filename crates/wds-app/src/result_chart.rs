//! A result set as a chart: one column's values along another's, totalled
//! where a label repeats, as bars, a line, an area or a pie; saved as SVG
//! or PNG. Read only once the chart is turned on, and again as what it
//! shows changes.

use std::collections::HashMap;
use std::fmt::Write as _;

use gpui_kit::component::ActiveTheme;
use gpui_kit::component::chart::{AreaChart, BarChart, LineChart, PieChart};
use gpui_kit::*;

use crate::icons::AppIcon;
use crate::result_grid::ResultGrid;

/// Bars and points drawn at most; a pie's smallest slices go into Other.
const BARS: usize = 1000;
const POINTS: usize = 5000;
const SLICES: usize = 12;
/// Labels along the bottom, spread over many bars or points.
const TICKS: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bar,
    Line,
    Area,
    Pie,
}

pub const KINDS: [(Kind, &str, AppIcon); 4] = [
    (Kind::Bar, "Bar", AppIcon::ChartBar),
    (Kind::Line, "Line", AppIcon::ChartLine),
    (Kind::Area, "Area", AppIcon::ChartArea),
    (Kind::Pie, "Pie", AppIcon::ChartPie),
];

/// How the values of a label's rows make one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Total {
    Sum,
    Average,
    Count,
    Minimum,
    Maximum,
}

pub const TOTALS: [(Total, &str); 5] = [
    (Total::Sum, "Sum"),
    (Total::Average, "Average"),
    (Total::Count, "Count"),
    (Total::Minimum, "Minimum"),
    (Total::Maximum, "Maximum"),
];

/// What the chart shows; `None` columns are picked from the result.
#[derive(Clone, PartialEq)]
pub struct Chart {
    pub kind: Kind,
    pub label: Option<usize>,
    pub value: Option<usize>,
    pub total: Total,
}

impl Default for Chart {
    fn default() -> Self {
        Self {
            kind: Kind::Bar,
            label: None,
            value: None,
            total: Total::Sum,
        }
    }
}

/// The columns a chart of `grid` takes: the label's, and the value's,
/// none when it counts rows.
pub fn columns(chart: &Chart, grid: &ResultGrid) -> (usize, Option<usize>) {
    let count = grid.columns().len();
    let label = chart
        .label
        .filter(|label| *label < count)
        .or_else(|| (0..count).find(|col| !grid.numeric(*col)))
        .unwrap_or(0);
    let value = chart
        .value
        .filter(|value| *value < count && *value != label)
        .or_else(|| (0..count).find(|col| *col != label && grid.numeric(*col)));
    match chart.total {
        Total::Count => (label, None),
        _ => (label, value),
    }
}

#[derive(Clone)]
pub struct Point {
    pub label: SharedString,
    pub value: f64,
    /// Its place, for its colour.
    pub ix: usize,
}

/// The chart's points from the rows `grid` shows, and how many labels
/// there were in all.
pub fn points(chart: &Chart, grid: &ResultGrid) -> (Vec<Point>, usize) {
    let (label, value) = columns(chart, grid);
    // Sum, count of values, least, most; by label in their order.
    let mut totals: Vec<(String, f64, usize, f64, f64)> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for row in 0..grid.counts().0 {
        let name = grid.shown_value(row, label).unwrap_or("(null)").to_owned();
        let at = *seen.entry(name.clone()).or_insert_with(|| {
            totals.push((name, 0., 0, f64::INFINITY, f64::NEG_INFINITY));
            totals.len() - 1
        });
        let total = &mut totals[at];
        let number = match value {
            None => Some(1.),
            Some(col) => grid
                .shown_value(row, col)
                .and_then(|text| text.trim().parse::<f64>().ok()),
        };
        if let Some(number) = number.filter(|n| n.is_finite()) {
            total.1 += number;
            total.2 += 1;
            total.3 = total.3.min(number);
            total.4 = total.4.max(number);
        }
    }
    let labels = totals.len();
    let mut points: Vec<Point> = totals
        .into_iter()
        .filter_map(|(name, sum, count, least, most)| {
            let value = match chart.total {
                Total::Sum => sum,
                Total::Count if value.is_none() => sum,
                Total::Count => count as f64,
                _ if count == 0 => return None,
                Total::Average => sum / count as f64,
                Total::Minimum => least,
                Total::Maximum => most,
            };
            Some(Point {
                label: name.into(),
                value,
                ix: 0,
            })
        })
        .collect();
    if chart.kind == Kind::Pie {
        points.retain(|point| point.value > 0.);
        points.sort_by(|a, b| b.value.total_cmp(&a.value));
        if points.len() > SLICES {
            let other: f64 = points[SLICES - 1..].iter().map(|point| point.value).sum();
            points.truncate(SLICES - 1);
            points.push(Point {
                label: "Other".into(),
                value: other,
                ix: 0,
            });
        }
    } else {
        points.truncate(match chart.kind {
            Kind::Bar => BARS,
            _ => POINTS,
        });
    }
    for (ix, point) in points.iter_mut().enumerate() {
        point.ix = ix;
    }
    (points, labels)
}

/// A number as short as it reads well: no decimals for whole ones.
pub fn number(value: f64) -> String {
    if value.fract() == 0. && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// The theme's chart colours, a slice's by its place.
fn palette(cx: &App) -> [Hsla; 5] {
    let theme = cx.theme();
    [
        theme.chart_1,
        theme.chart_2,
        theme.chart_3,
        theme.chart_4,
        theme.chart_5,
    ]
}

pub fn render(kind: Kind, points: Vec<Point>, cx: &App) -> AnyElement {
    let colors = palette(cx);
    // As many as fit side by side across a chart some 800 px wide.
    let longest = points
        .iter()
        .map(|p| p.label.chars().count())
        .max()
        .unwrap_or(1);
    let ticks = points.len().min((800 / (longest * 7 + 24)).clamp(2, TICKS));
    let title = |point: &Point| point.label.clone();
    let value = |_: &Point, value: f64| SharedString::from(number(value));
    match kind {
        Kind::Bar => BarChart::new(points)
            .band(|point| point.label.clone())
            .value(|point| point.value)
            .value_axis(true)
            .value_tick_format(number)
            .band_tick_count(ticks)
            .fill(move |_, _, _, _| colors[0])
            .tooltip_title(title)
            .tooltip_value(value)
            .into_any_element(),
        Kind::Line => LineChart::new(points)
            .x(|point| point.label.clone())
            .y(|point| point.value)
            .stroke(colors[0])
            .linear()
            .y_axis(true)
            .y_tick_format(number)
            .x_tick_count(ticks)
            .tooltip_title(title)
            .tooltip_value(value)
            .into_any_element(),
        Kind::Area => AreaChart::new(points)
            .x(|point| point.label.clone())
            .y(|point| point.value)
            .stroke(colors[0])
            .fill(colors[0].opacity(0.3))
            .linear()
            .y_axis(true)
            .y_tick_format(number)
            .x_tick_count(ticks)
            .tooltip_title(title)
            .tooltip_value(move |_, _, value| SharedString::from(number(value)))
            .into_any_element(),
        Kind::Pie => PieChart::new(points)
            .value(|point| point.value as f32)
            .color(move |point| colors[point.ix % colors.len()])
            .label(|point| point.label.clone())
            .tooltip_name(|point| point.label.clone())
            .tooltip_value(|_, value, share| {
                format!("{}  ({:.1}%)", number(value as f64), share * 100.).into()
            })
            .into_any_element(),
    }
}

fn hex(color: Hsla) -> String {
    let rgb = color.to_rgb();
    let byte = |c: f32| (c.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(rgb.r), byte(rgb.g), byte(rgb.b))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Ticks from zero or the least value to the most, at a round step.
fn ticks(least: f64, most: f64) -> Vec<f64> {
    let (low, high) = (least.min(0.), most.max(0.));
    let span = (high - low).max(f64::EPSILON);
    let rough = span / 5.;
    let magnitude = 10f64.powf(rough.log10().floor());
    let step = [1., 2., 2.5, 5., 10.]
        .into_iter()
        .map(|m| m * magnitude)
        .find(|step| span / step <= 6.)
        .unwrap_or(magnitude * 10.);
    let first = (low / step).floor() * step;
    let mut ticks = Vec::new();
    let mut at = first;
    while at <= high + step * 0.5 {
        ticks.push(at);
        at += step;
    }
    ticks
}

const WIDTH: f64 = 960.;
const HEIGHT: f64 = 560.;

/// The theme's chart colours as SVG takes them.
pub fn colors(cx: &App) -> Vec<String> {
    palette(cx).into_iter().map(hex).collect()
}

/// The chart as SVG, titled `title`, in `colors`.
pub fn svg(kind: Kind, points: &[Point], title: &str, colors: &[String]) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="sans-serif" font-size="12"><rect width="100%" height="100%" fill="white"/><text x="{}" y="28" text-anchor="middle" font-size="16" font-weight="600" fill="#222">{}</text>"##,
        WIDTH / 2.,
        escape(title)
    );
    if kind == Kind::Pie {
        pie_svg(&mut out, points, colors);
    } else {
        axes_svg(&mut out, kind, points, &colors[0]);
    }
    out.push_str("</svg>");
    out
}

fn pie_svg(out: &mut String, points: &[Point], colors: &[String]) {
    let total: f64 = points.iter().map(|point| point.value).sum();
    let (cx, cy, r) = (300., HEIGHT / 2. + 15., 210.);
    let mut angle = -std::f64::consts::FRAC_PI_2;
    for point in points {
        let share = point.value / total.max(f64::EPSILON);
        let sweep = share * std::f64::consts::TAU;
        let color = &colors[point.ix % colors.len()];
        if share >= 0.9999 {
            let _ = write!(
                out,
                r#"<circle cx="{cx}" cy="{cy}" r="{r}" fill="{color}"/>"#
            );
        } else {
            let (x1, y1) = (cx + r * angle.cos(), cy + r * angle.sin());
            let end = angle + sweep;
            let (x2, y2) = (cx + r * end.cos(), cy + r * end.sin());
            let large = i32::from(sweep > std::f64::consts::PI);
            let _ = write!(
                out,
                r#"<path d="M{cx},{cy} L{x1:.2},{y1:.2} A{r},{r} 0 {large} 1 {x2:.2},{y2:.2} Z" fill="{color}" stroke="white" stroke-width="1"/>"#
            );
        }
        angle += sweep;
    }
    for (row, point) in points.iter().enumerate() {
        let y = 90. + row as f64 * 28.;
        let color = &colors[point.ix % colors.len()];
        let share = point.value / total.max(f64::EPSILON) * 100.;
        let _ = write!(
            out,
            r##"<rect x="580" y="{}" width="14" height="14" fill="{color}"/><text x="602" y="{}" fill="#222">{}  {} ({share:.1}%)</text>"##,
            y - 11.,
            y,
            escape(&point.label),
            number(point.value)
        );
    }
}

fn axes_svg(out: &mut String, kind: Kind, points: &[Point], color: &str) {
    let (left, right, top, bottom) = (80., WIDTH - 24., 52., HEIGHT - 96.);
    let least = points.iter().map(|p| p.value).fold(f64::INFINITY, f64::min);
    let most = points
        .iter()
        .map(|p| p.value)
        .fold(f64::NEG_INFINITY, f64::max);
    let (least, most) = if points.is_empty() {
        (0., 1.)
    } else {
        (least, most)
    };
    let ticks = ticks(least, most);
    let (low, high) = (ticks[0], *ticks.last().expect("one tick at least"));
    let y = |value: f64| bottom - (value - low) / (high - low).max(f64::EPSILON) * (bottom - top);
    for tick in &ticks {
        let at = y(*tick);
        let _ = write!(
            out,
            r##"<line x1="{left}" y1="{at:.1}" x2="{right}" y2="{at:.1}" stroke="#e5e5e5"/><text x="{}" y="{:.1}" text-anchor="end" fill="#666">{}</text>"##,
            left - 8.,
            at + 4.,
            number(*tick)
        );
    }
    let count = points.len().max(1);
    let band = (right - left) / count as f64;
    let x = |ix: usize| left + band * (ix as f64 + 0.5);
    // Every label while they fit, else every nth.
    let every = (count as f64 * 14. / (right - left)).ceil().max(1.) as usize;
    for (ix, point) in points.iter().enumerate().filter(|(ix, _)| ix % every == 0) {
        let (lx, ly) = (x(ix), bottom + 14.);
        let label: String = point.label.chars().take(24).collect();
        let _ = write!(
            out,
            r##"<text x="{lx:.1}" y="{ly:.1}" text-anchor="end" fill="#444" transform="rotate(-40 {lx:.1} {ly:.1})">{}</text>"##,
            escape(&label)
        );
    }
    let zero = y(0f64.clamp(low, high));
    match kind {
        Kind::Bar => {
            let width = (band * 0.7).max(1.);
            for (ix, point) in points.iter().enumerate() {
                let (top, height) = {
                    let at = y(point.value);
                    (at.min(zero), (at - zero).abs())
                };
                let _ = write!(
                    out,
                    r#"<rect x="{:.1}" y="{top:.1}" width="{width:.1}" height="{height:.1}" fill="{color}"/>"#,
                    x(ix) - width / 2.
                );
            }
        }
        _ => {
            let line: Vec<String> = points
                .iter()
                .enumerate()
                .map(|(ix, point)| format!("{:.1},{:.1}", x(ix), y(point.value)))
                .collect();
            if kind == Kind::Area && !points.is_empty() {
                let _ = write!(
                    out,
                    r#"<polygon points="{:.1},{zero:.1} {} {:.1},{zero:.1}" fill="{color}" fill-opacity="0.3"/>"#,
                    x(0),
                    line.join(" "),
                    x(points.len() - 1)
                );
            }
            let _ = write!(
                out,
                r#"<polyline points="{}" fill="none" stroke="{color}" stroke-width="2"/>"#,
                line.join(" ")
            );
        }
    }
    let _ = write!(
        out,
        r##"<line x1="{left}" y1="{zero:.1}" x2="{right}" y2="{zero:.1}" stroke="#999"/>"##
    );
}

#[cfg(test)]
mod tests {
    use super::{KINDS, Point, number, svg, ticks};

    #[test]
    fn numbers_and_ticks() {
        assert_eq!(number(12.), "12");
        assert_eq!(number(12.5), "12.5");
        assert_eq!(number(0.126), "0.13");
        assert_eq!(ticks(3., 47.), [0., 10., 20., 30., 40., 50.]);
        assert_eq!(ticks(-5., 5.), [-6., -4., -2., 0., 2., 4., 6.]);
    }

    #[test]
    fn every_kind_draws() {
        let points: Vec<Point> = [("Duna", 2850.), ("Tisza & <Maros>", 966.), ("Dráva", -12.5)]
            .into_iter()
            .enumerate()
            .map(|(ix, (label, value))| Point {
                label: label.into(),
                value,
                ix,
            })
            .collect();
        let colors = vec!["#336699".to_owned(), "#993366".to_owned()];
        for (kind, ..) in KINDS {
            let svg = svg(kind, &points, "Sum of length by name", &colors);
            let png = crate::er_view::png_of(&svg).expect("the SVG draws");
            assert!(png.starts_with(b"\x89PNG"));
        }
    }
}
