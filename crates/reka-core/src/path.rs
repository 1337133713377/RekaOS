//! Shapes made of lines and curves: symbols, written as in SVG files, and rectangles whose
//! corners turn smoothly.

/// Coordinates, in the unit of the shape.
pub type Pair = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move(Pair),
    Line(Pair),
    /// Two control points, then the end.
    Curve(Pair, Pair, Pair),
    Close,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    steps: Vec<Step>,
}

impl Path {
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// Reads the `d` attribute of a path of an SVG file.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut pen = Pen::default();
        let mut reader = Reader { rest: text };
        let mut command = None;
        while let Some(next) = reader.command(command)? {
            pen.run(next, &mut reader)?;
            command = Some(next);
        }
        Ok(Self { steps: pen.steps })
    }

    /// A rectangle with round corners, which turn little by little as those of a pebble, and
    /// not all at once as those of a circle.
    pub fn pebble(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Self {
        // How far from the corner the edge begins to turn, for a radius of 1.
        const REACH: f32 = 1.528_665;
        const NEAR: [f32; 2] = [1.088_493, 0.868_407];
        const KNEE: Pair = (0.631_494, 0.074_911);
        const TURN: Pair = (0.372_824, 0.169_060);
        let most = w.min(h) / 2.0;
        // A half circle has no room for more.
        let r = radius.clamp(0.0, most);
        if r * REACH > most {
            return Self::rounded(x, y, w, h, r);
        }
        if r <= 0.0 {
            return Self::rounded(x, y, w, h, 0.0);
        }
        // One corner after the other, clockwise. `at` goes from distances along both edges to
        // a point.
        let mut steps = Vec::with_capacity(22);
        let (right, bottom) = (x + w, y + h);
        let corners: [&dyn Fn(f32, f32) -> Pair; 4] = [
            &|along, across| (right - along * r, y + across * r),
            &|along, across| (right - across * r, bottom - along * r),
            &|along, across| (x + along * r, bottom - across * r),
            &|along, across| (x + across * r, y + along * r),
        ];
        steps.push(Step::Move((x + REACH * r, y)));
        for at in corners {
            steps.push(Step::Line(at(REACH, 0.0)));
            steps.push(Step::Curve(at(NEAR[0], 0.0), at(NEAR[1], 0.0), at(KNEE.0, KNEE.1)));
            steps.push(Step::Curve(at(TURN.0, TURN.1), at(TURN.1, TURN.0), at(KNEE.1, KNEE.0)));
            steps.push(Step::Curve(at(0.0, NEAR[1]), at(0.0, NEAR[0]), at(0.0, REACH)));
        }
        steps.push(Step::Close);
        Self { steps }
    }

    /// The same with quarters of circles.
    pub fn rounded(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Self {
        let r = radius.clamp(0.0, w.min(h).max(0.0) / 2.0);
        // Where the control points of a quarter of circle are.
        let k = r * (1.0 - 0.552_285);
        let (right, bottom) = (x + w, y + h);
        let mut steps = vec![Step::Move((x + r, y)), Step::Line((right - r, y))];
        if r > 0.0 {
            steps.push(Step::Curve((right - k, y), (right, y + k), (right, y + r)));
        }
        steps.push(Step::Line((right, bottom - r)));
        if r > 0.0 {
            steps.push(Step::Curve((right, bottom - k), (right - k, bottom), (right - r, bottom)));
        }
        steps.push(Step::Line((x + r, bottom)));
        if r > 0.0 {
            steps.push(Step::Curve((x + k, bottom), (x, bottom - k), (x, bottom - r)));
        }
        steps.push(Step::Line((x, y + r)));
        if r > 0.0 {
            steps.push(Step::Curve((x, y + k), (x + k, y), (x + r, y)));
        }
        steps.push(Step::Close);
        Self { steps }
    }

    /// From one angle to another, in degrees: 0 is on the right, 90 at the bottom.
    pub fn arc(center: Pair, radius: f32, from: f32, to: f32) -> Self {
        let on = |angle: f32| {
            let (sin, cos) = angle.to_radians().sin_cos();
            (center.0 + radius * cos, center.1 + radius * sin)
        };
        let mut steps = vec![Step::Move(on(from))];
        let count = ((to - from).abs() / 90.0).ceil().max(1.0);
        let part = (to - from) / count;
        let k = radius * 4.0 / 3.0 * (part.to_radians() / 4.0).tan();
        for i in 0..count as usize {
            let (start, end) = (from + part * i as f32, from + part * (i + 1) as f32);
            let along = |angle: f32, by: f32| {
                let (sin, cos) = angle.to_radians().sin_cos();
                let (x, y) = on(angle);
                (x - by * sin, y + by * cos)
            };
            steps.push(Step::Curve(along(start, k), along(end, -k), on(end)));
        }
        Self { steps }
    }

    /// Straight lines from one point to the next, and back to the first one.
    pub fn polygon(points: &[Pair]) -> Self {
        let lines = points.iter().skip(1).map(|p| Step::Line(*p));
        let first = points.first().map(|p| Step::Move(*p));
        Self { steps: first.into_iter().chain(lines).chain([Step::Close]).collect() }
    }

    /// Two straight lines, then a curve between them.
    pub fn curved(corner: Pair, from: Pair, control: [Pair; 2], to: Pair) -> Self {
        let steps = vec![
            Step::Move(corner),
            Step::Line(from),
            Step::Curve(control[0], control[1], to),
            Step::Close,
        ];
        Self { steps }
    }

    /// Goes on with another line, in the same shape.
    pub fn joined(mut self, other: Self) -> Self {
        let steps = other.steps.into_iter().map(|step| match step {
            Step::Move(p) => Step::Line(p),
            step => step,
        });
        self.steps.extend(steps);
        self.steps.push(Step::Close);
        self
    }

    /// Several shapes as one.
    pub fn and(mut self, other: Self) -> Self {
        self.steps.extend(other.steps);
        self
    }

    /// Points of the shape, close enough to each other to tell where it goes.
    fn points(&self) -> impl Iterator<Item = Pair> + '_ {
        const PARTS: u8 = 12;
        let mut at = (0.0, 0.0);
        self.steps.iter().flat_map(move |step| {
            let from = at;
            let (count, curve) = match *step {
                Step::Move(p) | Step::Line(p) => (1, (p, p, p)),
                Step::Curve(a, b, c) => (PARTS, (a, b, c)),
                Step::Close => (0, (at, at, at)),
            };
            at = curve.2;
            (1..=count).map(move |i| {
                let t = f32::from(i) / f32::from(count);
                let u = 1.0 - t;
                let mix = |p: f32, a: f32, b: f32, c: f32| {
                    if t == 1.0 {
                        return c;
                    }
                    u * u * u * p + 3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t * c
                };
                let (a, b, c) = curve;
                (mix(from.0, a.0, b.0, c.0), mix(from.1, a.1, b.1, c.1))
            })
        })
    }

    /// The smallest rectangle around it, as its corner and its size.
    pub fn bounds(&self) -> (Pair, Pair) {
        let mut low = (f32::INFINITY, f32::INFINITY);
        let mut high = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for (x, y) in self.points() {
            low = (low.0.min(x), low.1.min(y));
            high = (high.0.max(x), high.1.max(y));
        }
        if low.0 > high.0 {
            return Default::default();
        }
        (low, (high.0 - low.0, high.1 - low.1))
    }
}

/// Reads numbers that follow each other with as few separators as possible.
struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    fn skip(&mut self) {
        self.rest = self.rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
    }

    /// The next letter, or `last` again if there are more numbers. `None` at the end.
    fn command(&mut self, last: Option<char>) -> Result<Option<char>, String> {
        self.skip();
        let Some(next) = self.rest.chars().next() else { return Ok(None) };
        if next.is_ascii_alphabetic() {
            self.rest = &self.rest[1..];
            return Ok(Some(next));
        }
        match last {
            // What follows a move are lines.
            Some('M') => Ok(Some('L')),
            Some('m') => Ok(Some('l')),
            Some(c) if !matches!(c, 'Z' | 'z') => Ok(Some(c)),
            _ => Err(format!("a command was expected before `{}`", self.start())),
        }
    }

    fn start(&self) -> String {
        self.rest.chars().take(12).collect()
    }

    fn number(&mut self) -> Result<f32, String> {
        self.skip();
        let (mut has_dot, mut has_exponent, mut after_exponent) = (false, false, false);
        let is_part = |(i, c): (usize, char)| {
            let ok = match c {
                '0'..='9' => true,
                '-' | '+' => i == 0 || after_exponent,
                '.' => !has_dot && !has_exponent,
                'e' | 'E' => !has_exponent && i > 0,
                _ => false,
            };
            has_dot |= c == '.';
            after_exponent = matches!(c, 'e' | 'E');
            has_exponent |= after_exponent;
            ok
        };
        let length = self.rest.char_indices().map(is_part).take_while(|ok| *ok).count();
        let value = self.rest[..length].parse::<f32>();
        let value = value.map_err(|_| format!("a number was expected at `{}`", self.start()))?;
        self.rest = &self.rest[length..];
        Ok(value)
    }

    fn pair(&mut self) -> Result<Pair, String> {
        Ok((self.number()?, self.number()?))
    }

    /// A single digit, that may touch what follows.
    fn flag(&mut self) -> Result<bool, String> {
        self.skip();
        let flag = match self.rest.as_bytes().first() {
            Some(b'0') => false,
            Some(b'1') => true,
            _ => return Err(format!("0 or 1 was expected at `{}`", self.start())),
        };
        self.rest = &self.rest[1..];
        Ok(flag)
    }
}

#[derive(Default)]
struct Pen {
    steps: Vec<Step>,
    at: Pair,
    /// Where the current shape started.
    start: Pair,
    /// The last control point, and whether it is the one of a quadratic curve.
    control: Option<(Pair, bool)>,
}

impl Pen {
    fn run(&mut self, command: char, reader: &mut Reader) -> Result<(), String> {
        let from = if command.is_ascii_lowercase() { self.at } else { (0.0, 0.0) };
        let mut point = || reader.pair().map(|p| (p.0 + from.0, p.1 + from.1));
        let last = self.control.take();
        let mirror = |quadratic: bool, at: Pair| match last {
            Some((c, was)) if was == quadratic => (2.0 * at.0 - c.0, 2.0 * at.1 - c.1),
            _ => at,
        };
        match command.to_ascii_uppercase() {
            'M' => {
                self.at = point()?;
                self.start = self.at;
                self.steps.push(Step::Move(self.at));
            }
            'L' => {
                let to = point()?;
                self.line(to);
            }
            'H' => {
                let x = reader.number()? + from.0;
                self.line((x, self.at.1));
            }
            'V' => {
                let y = reader.number()? + from.1;
                self.line((self.at.0, y));
            }
            'C' => {
                let (a, b, to) = (point()?, point()?, point()?);
                self.curve(a, b, to);
            }
            'S' => {
                let a = mirror(false, self.at);
                let (b, to) = (point()?, point()?);
                self.curve(a, b, to);
            }
            'Q' => {
                let (c, to) = (point()?, point()?);
                self.quadratic(c, to);
            }
            'T' => {
                let c = mirror(true, self.at);
                let to = point()?;
                self.quadratic(c, to);
            }
            'A' => {
                let (radii, turn) = (reader.pair()?, reader.number()?);
                let (large, clockwise) = (reader.flag()?, reader.flag()?);
                let to = reader.pair()?;
                self.arc(radii, turn, large, clockwise, (to.0 + from.0, to.1 + from.1));
            }
            'Z' => {
                self.steps.push(Step::Close);
                self.at = self.start;
            }
            _ => return Err(format!("unknown command `{command}`")),
        }
        Ok(())
    }

    fn line(&mut self, to: Pair) {
        self.steps.push(Step::Line(to));
        self.at = to;
    }

    fn curve(&mut self, a: Pair, b: Pair, to: Pair) {
        self.steps.push(Step::Curve(a, b, to));
        self.control = Some((b, false));
        self.at = to;
    }

    fn quadratic(&mut self, c: Pair, to: Pair) {
        let towards = |p: Pair| (p.0 + (c.0 - p.0) * 2.0 / 3.0, p.1 + (c.1 - p.1) * 2.0 / 3.0);
        self.steps.push(Step::Curve(towards(self.at), towards(to), to));
        self.control = Some((c, true));
        self.at = to;
    }

    /// As the SVG standard explains it, in its notes about implementation.
    fn arc(&mut self, radii: Pair, turn: f32, large: bool, clockwise: bool, to: Pair) {
        let from = self.at;
        let (mut rx, mut ry) = (f64::from(radii.0.abs()), f64::from(radii.1.abs()));
        if from == to {
            return;
        }
        if rx == 0.0 || ry == 0.0 {
            return self.line(to);
        }
        let (sin, cos) = f64::from(turn).to_radians().sin_cos();
        let wide = |a: f32| f64::from(a);
        let half = ((wide(from.0) - wide(to.0)) / 2.0, (wide(from.1) - wide(to.1)) / 2.0);
        let (x, y) = (cos * half.0 + sin * half.1, -sin * half.0 + cos * half.1);
        // Too small to reach the end: they grow just enough.
        let excess = (x / rx).powi(2) + (y / ry).powi(2);
        if excess > 1.0 {
            (rx, ry) = (rx * excess.sqrt(), ry * excess.sqrt());
        }
        let below = (rx * y).powi(2) + (ry * x).powi(2);
        let part = (((rx * ry).powi(2) - below) / below).max(0.0).sqrt();
        let part = if large == clockwise { -part } else { part };
        let (cx, cy) = (part * rx * y / ry, -part * ry * x / rx);
        let center = (
            cos * cx - sin * cy + (wide(from.0) + wide(to.0)) / 2.0,
            sin * cx + cos * cy + (wide(from.1) + wide(to.1)) / 2.0,
        );
        let angle = |x: f64, y: f64| (y / ry).atan2(x / rx);
        let start = angle(x - cx, y - cy);
        let mut sweep = angle(-x - cx, -y - cy) - start;
        let whole = std::f64::consts::TAU;
        if clockwise && sweep < 0.0 {
            sweep += whole;
        } else if !clockwise && sweep > 0.0 {
            sweep -= whole;
        }
        let count = (sweep.abs() / (whole / 4.0) - 1e-6).ceil().max(1.0);
        let step = sweep / count;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        // Of the unit circle.
        let place = |(x, y): (f64, f64)| {
            let (x, y) = (x * rx, y * ry);
            ((cos * x - sin * y + center.0) as f32, (sin * x + cos * y + center.1) as f32)
        };
        for i in 0..count as usize {
            let a = start + step * i as f64;
            let ((s1, c1), (s2, c2)) = (a.sin_cos(), (a + step).sin_cos());
            let end = if i + 1 == count as usize { to } else { place((c2, s2)) };
            let controls = [(c1 - k * s1, s1 + k * c1), (c2 + k * s2, s2 - k * c2)].map(place);
            self.steps.push(Step::Curve(controls[0], controls[1], end));
        }
        self.at = to;
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn close(a: Pair, b: Pair) -> bool {
        (a.0 - b.0).hypot(a.1 - b.1) < 0.01
    }

    fn ends(path: &Path) -> Vec<Pair> {
        let end = |step: &Step| match *step {
            Step::Move(p) | Step::Line(p) | Step::Curve(_, _, p) => Some(p),
            Step::Close => None,
        };
        path.steps.iter().filter_map(end).collect()
    }

    fn samples(path: &Path) -> Vec<Pair> {
        path.points().collect()
    }

    #[test]
    fn compact_numbers() {
        // As icon sets write them.
        let path = Path::parse("M1.5.5l-1-2.25h.5V4c0 .5-.5.75-1 1zm5e-1 0").unwrap();
        assert_eq!(
            path.steps,
            [
                Step::Move((1.5, 0.5)),
                Step::Line((0.5, -1.75)),
                Step::Line((1.0, -1.75)),
                Step::Line((1.0, 4.0)),
                Step::Curve((1.0, 4.5), (0.5, 4.75), (0.0, 5.0)),
                Step::Close,
                Step::Move((2.0, 0.5)),
            ]
        );
        // Lines follow a move without saying so, and flags touch what follows.
        assert_eq!(
            ends(&Path::parse("M0 0 1 1 2 0").unwrap()),
            [(0.0, 0.0), (1.0, 1.0), (2.0, 0.0)]
        );
        let arc = Path::parse("M0 0a1 1 0 012 0").unwrap();
        assert!(close(*ends(&arc).last().unwrap(), (2.0, 0.0)));
        for wrong in ["1 2", "M1", "M0 0 X", "M0 0A1 1 0 2 1 0 0", "M0 0z1", "M--1 0"] {
            assert!(Path::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn smooth_curves_go_on() {
        let path = Path::parse("M0 0C0 1 1 2 2 2S4 3 4 4Q5 5 6 4T8 4").unwrap();
        assert_eq!(path.steps[2], Step::Curve((3.0, 2.0), (4.0, 3.0), (4.0, 4.0)));
        let Step::Curve(a, ..) = path.steps[4] else { panic!() };
        // Towards (7, 3), the mirror of (5, 5).
        assert!(close(a, (6.0 + 2.0 / 3.0, 4.0 - 2.0 / 3.0)), "{a:?}");
    }

    #[test]
    fn arcs_are_circles() {
        for text in
            ["M10 0A10 10 0 0 1 0 10", "M10 0A10 10 0 1 1 0 -10", "M-10 0A10 10 30 0 0 0 10"]
        {
            let path = Path::parse(text).unwrap();
            for (x, y) in samples(&path) {
                assert!((x.hypot(y) - 10.0).abs() < 0.02, "{text}: {x} {y}");
            }
        }
        // Radii that are too small grow.
        let path = Path::parse("M0 0A1 1 0 0 1 10 0").unwrap();
        assert!(samples(&path).iter().all(|(x, y)| ((x - 5.0).hypot(*y) - 5.0).abs() < 0.02));
        let arc = Path::arc((5.0, 5.0), 3.0, 200.0, 340.0);
        let all = samples(&arc);
        assert!(all.iter().all(|(x, y)| ((x - 5.0).hypot(y - 5.0) - 3.0).abs() < 0.01));
        assert!(all.iter().all(|(_, y)| *y < 5.0));
    }

    #[test]
    fn pebbles() {
        let path = Path::pebble(10.0, 20.0, 200.0, 100.0, 20.0);
        assert_eq!(path.bounds(), ((10.0, 20.0), (200.0, 100.0)));
        // Its corners are close to those of circles.
        let middle = samples(&path).into_iter().map(|(x, y)| (210.0 - x).hypot(y - 20.0));
        let nearest = middle.fold(f32::INFINITY, f32::min);
        let circle = 20.0 * (2f32.sqrt() - 1.0);
        assert!((nearest - circle).abs() < 0.8, "{nearest} {circle}");
        // Without enough room, it is a pill.
        assert_eq!(
            Path::pebble(0.0, 0.0, 90.0, 30.0, 99.0),
            Path::rounded(0.0, 0.0, 90.0, 30.0, 15.0)
        );
        assert_eq!(ends(&Path::pebble(0.0, 0.0, 2.0, 1.0, 0.0)).len(), 5);
    }

    proptest! {
        #[test]
        fn pebbles_stay_inside(
            (x, y) in (-50f32..50.0, -50f32..50.0),
            (w, h) in (0f32..300.0, 0f32..300.0),
            radius in -5f32..200.0,
        ) {
            for (px, py) in samples(&Path::pebble(x, y, w, h, radius)) {
                prop_assert!(px >= x - 0.01 && px <= x + w + 0.01, "{px}");
                prop_assert!(py >= y - 0.01 && py <= y + h + 0.01, "{py}");
            }
        }

        #[test]
        fn anything_can_be_read(text in "[MLHVCSQTAZmlhvcsqtaz0-9 .,eE+-]{0,60}") {
            let _ = Path::parse(&text);
        }

        #[test]
        fn arcs_end_where_they_must(
            (rx, ry) in (0.1f32..50.0, 0.1f32..50.0),
            turn in 0f32..360.0,
            (large, clockwise) in (0..2u8, 0..2u8),
            (x, y) in (-60f32..60.0, -60f32..60.0),
        ) {
            let path = Path::parse(&format!("M1 2A{rx} {ry} {turn} {large} {clockwise} {x} {y}"));
            let end = *ends(&path.unwrap()).last().unwrap();
            prop_assert!(close(end, (x, y)) || close((x, y), (1.0, 2.0)), "{end:?}");
        }
    }
}
