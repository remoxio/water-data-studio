//! ER diagrams: tables and views with their columns and keys, the foreign
//! keys between them, and where each box goes, every table below the tables
//! it refers to.

use crate::forms::Forms;
use crate::table::{ColumnDef, ConstraintKind, TableDef};

/// A table or view as a box.
#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub schema: String,
    pub name: String,
    pub view: bool,
    pub attributes: Vec<Attribute>,
    pub comment: String,
}

/// A column in its box.
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub name: String,
    pub data_type: String,
    /// In the primary key.
    pub key: bool,
    /// In a foreign key.
    pub foreign: bool,
    pub nullable: bool,
}

/// A foreign key: the child refers to the parent.
#[derive(Debug, Clone, PartialEq)]
pub struct Relationship {
    pub name: String,
    pub child: usize,
    pub parent: usize,
    /// A child row may refer to none: a column of the key takes NULL.
    pub optional: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Diagram {
    pub entities: Vec<Entity>,
    pub relationships: Vec<Relationship>,
}

/// A box's place and size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn right(&self) -> f32 {
        self.x + self.w
    }

    fn bottom(&self) -> f32 {
        self.y + self.h
    }

    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
}

const GAP_X: f32 = 60.;
const GAP_Y: f32 = 90.;
/// How wide a row of boxes grows before the next row starts.
const ROW_WIDTH: f32 = 1500.;

/// The type as declared: `numeric(9,2)`, `varchar(60)`, `text[]`.
pub fn type_label(column: &ColumnDef) -> String {
    let mut label = column.data_type.clone();
    if !column.length.is_empty() {
        label.push_str(&format!("({})", column.length));
    } else if !column.precision.is_empty() {
        match column.scale.as_str() {
            "" => label.push_str(&format!("({})", column.precision)),
            scale => label.push_str(&format!("({},{scale})", column.precision)),
        }
    }
    let dimensions = column.array_dimensions.parse::<usize>().unwrap_or(0);
    label.push_str(&"[]".repeat(dimensions));
    label
}

/// The type of a column the tree labels `name (type)`.
pub fn labelled_type(name: &str, label: &str) -> String {
    label
        .strip_prefix(name)
        .map(str::trim)
        .and_then(|rest| rest.strip_prefix('('))
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_default()
        .to_owned()
}

/// The diagram of `tables` and `views`, the tables' types as `forms` label
/// them; a foreign key to a table outside them is left out.
pub fn diagram(forms: &dyn Forms, tables: &[TableDef], views: Vec<Entity>) -> Diagram {
    let mut entities: Vec<Entity> = tables.iter().map(|t| entity(forms, t)).collect();
    entities.extend(views);
    let find = |schema: &str, name: &str| {
        entities
            .iter()
            .position(|e| !e.view && e.name == name && (schema.is_empty() || e.schema == schema))
    };
    let mut relationships = Vec::new();
    for (child, table) in tables.iter().enumerate() {
        for fk in table
            .constraints
            .iter()
            .filter(|c| c.kind == ConstraintKind::ForeignKey)
        {
            let schema = if fk.ref_schema.is_empty() {
                table.schema.as_str()
            } else {
                fk.ref_schema.as_str()
            };
            let Some(parent) = find(schema, &fk.ref_table) else {
                continue;
            };
            let optional = fk
                .columns
                .iter()
                .any(|name| table.columns.iter().any(|c| &c.name == name && c.nullable));
            relationships.push(Relationship {
                name: fk.name.clone(),
                child,
                parent,
                optional,
            });
        }
    }
    Diagram {
        entities,
        relationships,
    }
}

fn entity(forms: &dyn Forms, table: &TableDef) -> Entity {
    let in_kind = |kind: ConstraintKind, name: &str| {
        table
            .constraints
            .iter()
            .any(|c| c.kind == kind && c.columns.iter().any(|c| c == name))
    };
    Entity {
        schema: table.schema.clone(),
        name: table.name.clone(),
        view: false,
        attributes: table
            .columns
            .iter()
            .map(|column| Attribute {
                name: column.name.clone(),
                data_type: forms.type_label(column),
                key: in_kind(ConstraintKind::PrimaryKey, &column.name),
                foreign: in_kind(ConstraintKind::ForeignKey, &column.name),
                nullable: column.nullable,
            })
            .collect(),
        comment: table.comment.clone(),
    }
}

/// Where each box of `sizes` (width, height) goes: in layers, each table
/// below the tables it refers to, ordered under its parents; the boxes in
/// no relationship after them.
pub fn layout(diagram: &Diagram, sizes: &[(f32, f32)]) -> Vec<Rect> {
    let n = diagram.entities.len();
    let related: Vec<bool> = (0..n)
        .map(|ix| {
            diagram
                .relationships
                .iter()
                .any(|r| r.child != r.parent && (r.child == ix || r.parent == ix))
        })
        .collect();
    // A layer below its deepest parent; a cycle stops growing after n.
    let mut layer = vec![0usize; n];
    for _ in 0..n {
        let mut moved = false;
        for r in diagram.relationships.iter().filter(|r| r.child != r.parent) {
            if layer[r.child] <= layer[r.parent] && layer[r.parent] + 1 < n {
                layer[r.child] = layer[r.parent] + 1;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    let depth = (0..n).filter(|ix| related[*ix]).map(|ix| layer[ix]).max();
    let mut rects = vec![
        Rect {
            x: 0.,
            y: 0.,
            w: 0.,
            h: 0.
        };
        n
    ];
    let mut y = 0.;
    let mut order: Vec<f32> = vec![0.; n];
    for depth in 0..=depth.unwrap_or(0) {
        let mut row: Vec<usize> = (0..n)
            .filter(|ix| related[*ix] && layer[*ix] == depth)
            .collect();
        if row.is_empty() {
            continue;
        }
        // Under the parents' places, then by name.
        let place = |ix: usize| {
            let parents: Vec<f32> = diagram
                .relationships
                .iter()
                .filter(|r| r.child == ix && r.parent != ix && layer[r.parent] < depth)
                .map(|r| order[r.parent])
                .collect();
            match parents.is_empty() {
                true => f32::MAX,
                false => parents.iter().sum::<f32>() / parents.len() as f32,
            }
        };
        row.sort_by(|a, b| {
            place(*a)
                .total_cmp(&place(*b))
                .then_with(|| diagram.entities[*a].name.cmp(&diagram.entities[*b].name))
        });
        y = place_rows(&row, sizes, y, &mut rects);
        for ix in &row {
            order[*ix] = rects[*ix].center().0;
        }
    }
    let mut alone: Vec<usize> = (0..n).filter(|ix| !related[*ix]).collect();
    alone.sort_by(|a, b| {
        let (a, b) = (&diagram.entities[*a], &diagram.entities[*b]);
        a.view.cmp(&b.view).then_with(|| a.name.cmp(&b.name))
    });
    place_rows(&alone, sizes, y, &mut rects);
    rects
}

/// `boxes` left to right from `y`, a new row where one grows too wide;
/// where the next ones start below them.
fn place_rows(boxes: &[usize], sizes: &[(f32, f32)], mut y: f32, rects: &mut [Rect]) -> f32 {
    let (mut x, mut tallest) = (0., 0f32);
    for &ix in boxes {
        let (w, h) = sizes[ix];
        if x > 0. && x + w > ROW_WIDTH {
            y += tallest + GAP_Y;
            (x, tallest) = (0., 0.);
        }
        rects[ix] = Rect { x, y, w, h };
        x += w + GAP_X;
        tallest = tallest.max(h);
    }
    if boxes.is_empty() {
        y
    } else {
        y + tallest + GAP_Y
    }
}

/// The line of a relationship from the child's box to the parent's, in
/// straight segments that leave and enter the boxes square to their sides.
pub fn route(child: Rect, parent: Rect) -> Vec<(f32, f32)> {
    let ((cx, cy), (px, py)) = (child.center(), parent.center());
    if parent.bottom() <= child.y || child.bottom() <= parent.y {
        let (from, to) = if parent.bottom() <= child.y {
            (child.y, parent.bottom())
        } else {
            (child.bottom(), parent.y)
        };
        let middle = (from + to) / 2.;
        vec![(cx, from), (cx, middle), (px, middle), (px, to)]
    } else {
        let (from, to) = if parent.right() <= child.x {
            (child.x, parent.right())
        } else if child.right() <= parent.x {
            (child.right(), parent.x)
        } else {
            // Overlapping: from the child's left side around to the parent's.
            let left = child.x.min(parent.x) - GAP_X / 2.;
            return vec![(child.x, cy), (left, cy), (left, py), (parent.x, py)];
        };
        let middle = (from + to) / 2.;
        vec![(from, cy), (middle, cy), (middle, py), (to, py)]
    }
}

/// How a box is laid out inside: the heights of its header and rows, the
/// space at its sides, and the width of the column of key marks.
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub header: f32,
    pub row: f32,
    pub pad: f32,
    pub mark: f32,
}

/// A straight stroke.
pub type Stroke = ((f32, f32), (f32, f32));

/// The marks where a relationship's line meets its boxes: a crow's foot at
/// the child, many of whose rows refer to one; a bar at the parent, two
/// when each child row refers to one, else a bar and a ring.
#[derive(Debug, Clone, PartialEq)]
pub struct Ends {
    pub strokes: Vec<Stroke>,
    /// The ring's middle and radius.
    pub ring: Option<((f32, f32), f32)>,
}

pub fn ends(points: &[(f32, f32)], optional: bool) -> Ends {
    // Along the line from an end, and across it.
    let along = |end: (f32, f32), next: (f32, f32)| {
        let (dx, dy) = (next.0 - end.0, next.1 - end.1);
        let length = (dx * dx + dy * dy).sqrt().max(1.);
        let (ux, uy) = (dx / length, dy / length);
        move |at: f32, side: f32| (end.0 + ux * at - uy * side, end.1 + uy * at + ux * side)
    };
    let child = along(points[0], points[1]);
    let n = points.len();
    let parent = along(points[n - 1], points[n - 2]);
    let bar = |at: f32| (parent(at, -6.), parent(at, 6.));
    let mut strokes = vec![
        (child(12., 0.), child(0., -7.)),
        (child(12., 0.), child(0., 0.)),
        (child(12., 0.), child(0., 7.)),
        bar(7.),
    ];
    let ring = match optional {
        true => Some((parent(16., 0.), 4.)),
        false => {
            strokes.push(bar(12.));
            None
        }
    };
    Ends { strokes, ring }
}

/// The diagram as SVG, its boxes at `rects` laid out by `metrics`.
pub fn svg(diagram: &Diagram, rects: &[Rect], metrics: Metrics) -> String {
    let Metrics {
        header,
        row,
        pad,
        mark,
    } = metrics;
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let width = rects.iter().map(|r| r.right()).fold(0., f32::max) + 40.;
    let height = rects.iter().map(|r| r.bottom()).fold(0., f32::max) + 40.;
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"-20 -20 {width} {height}\" font-family=\"sans-serif\" font-size=\"12\">\n\
         <rect x=\"-20\" y=\"-20\" width=\"{width}\" height=\"{height}\" fill=\"#ffffff\"/>\n"
    );
    let line = |(a, b): Stroke| {
        format!(
            "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#64748b\"/>\n",
            a.0, a.1, b.0, b.1
        )
    };
    for r in &diagram.relationships {
        let points = route(rects[r.child], rects[r.parent]);
        let path: Vec<String> = points.iter().map(|(x, y)| format!("{x},{y}")).collect();
        out.push_str(&format!(
            "<polyline points=\"{}\" fill=\"none\" stroke=\"#64748b\"/>\n",
            path.join(" ")
        ));
        let ends = ends(&points, r.optional);
        for stroke in ends.strokes {
            out.push_str(&line(stroke));
        }
        if let Some(((x, y), radius)) = ends.ring {
            out.push_str(&format!(
                "<circle cx=\"{x}\" cy=\"{y}\" r=\"{radius}\" fill=\"#ffffff\" stroke=\"#64748b\"/>\n"
            ));
        }
    }
    for (entity, rect) in diagram.entities.iter().zip(rects) {
        let fill = if entity.view { "#f1f5f9" } else { "#e2e8f0" };
        out.push_str(&format!(
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"4\" fill=\"#ffffff\" stroke=\"#94a3b8\"/>\n\
             <path d=\"M{},{} v{} h{} v-{} a4,4 0 0 0 -4,-4 h-{} a4,4 0 0 0 -4,4 z\" fill=\"{fill}\"/>\n\
             <text x=\"{}\" y=\"{}\" font-weight=\"bold\">{}</text>\n",
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            rect.x + 0.5,
            rect.y + 4.,
            header - 4.,
            rect.w - 1.,
            header - 4.,
            rect.w - 9.,
            rect.x + pad,
            rect.y + header / 2. + 4.,
            escape(&entity.name)
        ));
        for (ix, attribute) in entity.attributes.iter().enumerate() {
            let y = rect.y + header + row * ix as f32 + row / 2. + 4.;
            let tag = match (attribute.key, attribute.foreign) {
                (true, _) => "PK",
                (false, true) => "FK",
                (false, false) => "",
            };
            out.push_str(&format!(
                "<text x=\"{}\" y=\"{}\" font-size=\"8\" font-weight=\"bold\" fill=\"#64748b\">{tag}</text>\n\
                 <text x=\"{}\" y=\"{y}\">{}</text>\n\
                 <text x=\"{}\" y=\"{y}\" text-anchor=\"end\" fill=\"#64748b\">{}</text>\n",
                rect.x + pad,
                y - 1.,
                rect.x + pad + mark,
                escape(&attribute.name),
                rect.right() - pad,
                escape(&attribute.data_type)
            ));
        }
    }
    out.push_str("</svg>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::ConstraintDef;

    fn table(name: &str, refers: &[&str]) -> TableDef {
        let column = |name: &str, nullable: bool| ColumnDef {
            name: name.into(),
            data_type: "integer".into(),
            nullable,
            ..ColumnDef::default()
        };
        let mut columns = vec![column("id", false)];
        let mut constraints = vec![ConstraintDef {
            name: format!("{name}_pk"),
            kind: ConstraintKind::PrimaryKey,
            columns: vec!["id".into()],
            ..ConstraintDef::default()
        }];
        for parent in refers {
            columns.push(column(&format!("{parent}_id"), true));
            constraints.push(ConstraintDef {
                name: format!("{name}_{parent}_fk"),
                kind: ConstraintKind::ForeignKey,
                columns: vec![format!("{parent}_id")],
                ref_table: (*parent).into(),
                ref_columns: vec!["id".into()],
                ..ConstraintDef::default()
            });
        }
        TableDef {
            schema: "hydro".into(),
            name: name.into(),
            columns,
            constraints,
            ..TableDef::default()
        }
    }

    #[test]
    fn children_sit_below_their_parents() {
        let tables = [
            table("measurements", &["stations"]),
            table("rivers", &[]),
            table("stations", &["rivers"]),
            table("notes", &[]),
        ];
        let diagram = diagram(crate::Dialect::Postgres.forms(), &tables, Vec::new());
        assert_eq!(diagram.relationships.len(), 2);
        assert!(diagram.relationships.iter().all(|r| r.optional));
        let rects = layout(&diagram, &[(200., 100.); 4]);
        let (measurements, rivers, stations, notes) = (rects[0], rects[1], rects[2], rects[3]);
        assert!(rivers.bottom() < stations.y);
        assert!(stations.bottom() < measurements.y);
        // In no relationship: after them.
        assert!(measurements.bottom() < notes.y);
        let key = &diagram.entities[0].attributes;
        assert!(key[0].key && !key[0].foreign && key[1].foreign);
    }

    #[test]
    fn lines_leave_and_enter_square() {
        let child = Rect {
            x: 0.,
            y: 200.,
            w: 100.,
            h: 50.,
        };
        let parent = Rect {
            x: 300.,
            y: 0.,
            w: 100.,
            h: 50.,
        };
        assert_eq!(
            route(child, parent),
            [(50., 200.), (50., 125.), (350., 125.), (350., 50.)]
        );
        let svg = svg(
            &Diagram {
                entities: vec![
                    Entity {
                        schema: String::new(),
                        name: "a<b".into(),
                        view: false,
                        attributes: Vec::new(),
                        comment: String::new(),
                    };
                    2
                ],
                relationships: vec![Relationship {
                    name: "fk".into(),
                    child: 0,
                    parent: 1,
                    optional: false,
                }],
            },
            &[child, parent],
            Metrics {
                header: 26.,
                row: 20.,
                pad: 10.,
                mark: 18.,
            },
        );
        assert!(svg.contains("a&lt;b") && svg.contains("<polyline"));
        // A child row refers to one parent: two bars, no ring.
        let ends = ends(&route(child, parent), false);
        assert_eq!((ends.strokes.len(), ends.ring), (5, None));
    }

    #[test]
    fn types_show_their_sizes() {
        let column = ColumnDef {
            data_type: "numeric".into(),
            precision: "9".into(),
            scale: "2".into(),
            ..ColumnDef::default()
        };
        assert_eq!(type_label(&column), "numeric(9,2)");
        let column = ColumnDef {
            data_type: "text".into(),
            array_dimensions: "1".into(),
            ..ColumnDef::default()
        };
        assert_eq!(type_label(&column), "text[]");
        assert_eq!(
            labelled_type("level", "level (numeric(6,2))"),
            "numeric(6,2)"
        );
        assert_eq!(labelled_type("level", "level"), "");
        // MySQL's are read with their character set and collation.
        let column = ColumnDef {
            data_type: "char CHARACTER SET ascii COLLATE ascii_bin".into(),
            length: "5".into(),
            ..ColumnDef::default()
        };
        assert_eq!(crate::Dialect::MySql.forms().type_label(&column), "char(5)");
    }
}
