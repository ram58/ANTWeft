//! records.

pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy)]
pub enum Kind {
    Open,
    Closed = 3,
}

pub struct Tag {
    pub name: String,
    pub weight: Option<u8>,
}

pub struct Shape {
    pub label: String,
    pub kind: Kind,
    pub points: Vec<Point>,
    pub tags: Vec<Tag>,
    pub origin: Option<Point>,
    pub data: Vec<u8>,
    pub id: i16,
    pub visible: bool,
}

pub fn norm(p: Point) -> f64 {
    (p.x * p.x + p.y * p.y).sqrt()
}

pub fn norm_ref(p: &Point) -> f64 {
    p.x.hypot(p.y)
}

pub fn mid(a: Point, b: Point) -> Point {
    Point { x: (a.x + b.x) / 2.0, y: (a.y + b.y) / 2.0 }
}

pub fn grid(n: usize) -> Vec<Point> {
    (0..n).map(|i| Point { x: i as f64, y: -(i as f64) }).collect()
}

pub fn sum_x(ps: &[Point]) -> f64 {
    ps.iter().map(|p| p.x).sum::<f64>() + 0.0
}

pub fn first(ps: Vec<Point>) -> Option<Point> {
    ps.into_iter().next()
}

pub fn maybe_norm(p: Option<&Point>) -> f64 {
    p.map_or(-1.0, |p| p.x.hypot(p.y))
}

pub fn square(label: &str, side: f64) -> Shape {
    let points = vec![
        Point { x: 0.0, y: 0.0 },
        Point { x: side, y: 0.0 },
        Point { x: side, y: side },
        Point { x: 0.0, y: side },
    ];
    Shape {
        label: label.to_string(),
        kind: Kind::Closed,
        points,
        tags: vec![Tag { name: "square".into(), weight: Some(9) }, Tag { name: "flat".into(), weight: None }],
        origin: None,
        data: vec![1, 2, 3],
        id: -7,
        visible: true,
    }
}

pub fn describe(s: &Shape) -> String {
    let tags: Vec<String> = s
        .tags
        .iter()
        .map(|t| format!("{}:{}", t.name, t.weight.map_or("-".to_string(), |w| w.to_string())))
        .collect();
    format!(
        "{} {} pts={} tags=[{}] origin={} data={:?} id={} visible={} kind={}",
        s.label,
        s.points.len(),
        s.points.iter().map(|p| p.x + p.y).sum::<f64>() + 0.0,
        tags.join(","),
        s.origin.as_ref().map_or("none".to_string(), |o| format!("({}, {})", o.x, o.y)),
        s.data,
        s.id,
        s.visible,
        s.kind as i64
    )
}

pub fn relabel(mut s: Shape, label: String) -> Shape {
    s.label = label;
    s.origin = Some(Point { x: 1.0, y: 1.0 });
    s
}

pub fn parse(text: &str) -> Result<Point, String> {
    let (a, b) = text.split_once(',').ok_or("expected x,y")?;
    let x = a.trim().parse::<f64>().map_err(|e| e.to_string())?;
    let y = b.trim().parse::<f64>().map_err(|e| e.to_string())?;
    Ok(Point { x, y })
}

pub fn shapes(n: usize) -> Vec<Shape> {
    (0..n).map(|i| square(&format!("s{i}"), i as f64)).collect()
}
