//! Temperature-to-duty curves.

use serde::{Deserialize, Serialize};

/// Below this the fan may stall, so software control never asks for less.
pub const MIN_PERCENT: u8 = 25;
/// At this temperature software control always runs the fans flat out.
pub const CRITICAL_TEMP_C: u8 = 90;
/// How far the temperature has to fall before a fan slows down again.
const HYSTERESIS_C: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub temp_c: u8,
    pub percent: u8,
}

/// Curve points in ascending temperature order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<Point>", into = "Vec<Point>")]
pub struct Curve(Vec<Point>);

impl From<Vec<Point>> for Curve {
    /// Sorts and repairs the points, since they may come from an edited file.
    fn from(mut points: Vec<Point>) -> Self {
        if points.is_empty() {
            return Self::default();
        }
        points.sort_by_key(|p| p.temp_c);
        points.dedup_by_key(|p| p.temp_c);
        let mut floor = MIN_PERCENT;
        for p in &mut points {
            p.percent = p.percent.clamp(floor, 100);
            floor = p.percent;
        }
        Self(points)
    }
}

impl From<Curve> for Vec<Point> {
    fn from(curve: Curve) -> Self {
        curve.0
    }
}

impl Default for Curve {
    fn default() -> Self {
        let point = |temp_c, percent| Point { temp_c, percent };
        Self(vec![
            point(45, 25),
            point(55, 35),
            point(65, 50),
            point(75, 70),
            point(85, 100),
        ])
    }
}

impl Curve {
    pub fn points(&self) -> &[Point] {
        &self.0
    }

    /// Moves one point, keeping the curve ascending in both directions.
    pub fn move_point(&mut self, index: usize, to: Point) {
        let before = index.checked_sub(1).map(|i| self.0[i]);
        let after = self.0.get(index + 1).copied();
        let low_t = before.map_or(20, |p| p.temp_c + 1);
        let high_t = after
            .map_or(CRITICAL_TEMP_C, |p| p.temp_c.saturating_sub(1))
            .max(low_t);
        let low_p = before.map_or(MIN_PERCENT, |p| p.percent);
        let high_p = after.map_or(100, |p| p.percent).max(low_p);
        self.0[index] = Point {
            temp_c: to.temp_c.clamp(low_t, high_t),
            percent: to.percent.clamp(low_p, high_p),
        };
    }

    pub fn percent_at(&self, temp_c: u8) -> u8 {
        if temp_c >= CRITICAL_TEMP_C {
            return 100;
        }
        let after = self.0.partition_point(|p| p.temp_c <= temp_c);
        let percent = match (after.checked_sub(1).map(|i| self.0[i]), self.0.get(after)) {
            (Some(a), Some(b)) => {
                let span = u32::from(b.temp_c - a.temp_c);
                let into = u32::from(temp_c - a.temp_c);
                let rise = u32::from(b.percent - a.percent);
                a.percent + ((rise * into + span / 2) / span) as u8
            }
            (Some(last), None) => last.percent,
            (None, Some(first)) => first.percent,
            (None, None) => 100,
        };
        percent.clamp(MIN_PERCENT, 100)
    }
}

/// Follows a curve upwards at once and downwards with hysteresis, so a fan
/// does not hunt when the temperature hovers around a point.
#[derive(Debug, Default)]
pub struct Follower {
    held_temp: Option<u8>,
}

impl Follower {
    pub fn next(&mut self, curve: &Curve, temp_c: u8) -> u8 {
        let held = match self.held_temp {
            Some(held) if temp_c <= held => held.min(temp_c.saturating_add(HYSTERESIS_C)),
            _ => temp_c,
        };
        self.held_temp = Some(held);
        curve.percent_at(held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(points: &[(u8, u8)]) -> Curve {
        let point = |&(temp_c, percent)| Point { temp_c, percent };
        points.iter().map(point).collect::<Vec<_>>().into()
    }

    #[test]
    fn interpolates_between_points() {
        let c = curve(&[(40, 30), (60, 50), (80, 90)]);
        for (temp, percent) in [
            (20, 30),
            (40, 30),
            (50, 40),
            (60, 50),
            (70, 70),
            (80, 90),
            (85, 90),
        ] {
            assert_eq!(c.percent_at(temp), percent, "at {temp} °C");
        }
    }

    #[test]
    fn critical_temperature_overrides_any_curve() {
        let c = curve(&[(40, 25), (80, 25)]);
        assert_eq!(c.percent_at(CRITICAL_TEMP_C - 1), 25);
        assert_eq!(c.percent_at(CRITICAL_TEMP_C), 100);
        assert_eq!(c.percent_at(255), 100);
    }

    #[test]
    fn repairs_a_hand_edited_curve() {
        let c = curve(&[(80, 60), (40, 0), (60, 90), (60, 10), (90, 255)]);
        let temps: Vec<_> = c.points().iter().map(|p| p.temp_c).collect();
        assert_eq!(temps, [40, 60, 80, 90]);
        assert!(c.points().is_sorted_by_key(|p| p.percent));
        assert!(
            c.points()
                .iter()
                .all(|p| (MIN_PERCENT..=100).contains(&p.percent))
        );
        assert_eq!(curve(&[]), Curve::default());
    }

    #[test]
    fn duty_never_falls_as_temperature_rises() {
        let c = Curve::default();
        assert!((0..=255).map(|t| c.percent_at(t)).is_sorted());
    }

    #[test]
    fn dragging_a_point_cannot_cross_its_neighbours() {
        let mut c = curve(&[(40, 30), (60, 50), (80, 90)]);
        let far = |temp_c, percent| Point { temp_c, percent };
        c.move_point(1, far(200, 200));
        assert_eq!(c.points()[1], far(79, 90));
        c.move_point(1, far(0, 0));
        assert_eq!(c.points()[1], far(41, 30));
        c.move_point(0, far(0, 0));
        assert_eq!(c.points()[0], far(20, MIN_PERCENT));
        c.move_point(2, far(255, 255));
        assert_eq!(c.points()[2], far(CRITICAL_TEMP_C, 100));
    }

    #[test]
    fn slows_down_only_after_a_real_drop() {
        let c = curve(&[(40, 30), (80, 70)]);
        let mut f = Follower::default();
        assert_eq!(f.next(&c, 60), 50);
        assert_eq!(f.next(&c, 58), 50);
        assert_eq!(f.next(&c, 56), 50);
        assert_eq!(f.next(&c, 50), 44);
        assert_eq!(f.next(&c, 70), 60);
    }
}
