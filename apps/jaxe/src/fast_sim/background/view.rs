//! A component flag is not an on-screen test. Only use an independent
//! viewport check when both recent cameras belong to the player's vicinity.
use super::{Position, Views};
use jaxe_gpu::dlssfg::Camera;
use std::time::{Duration, Instant};

type Point = [f32; 3];

impl Position {
    fn world(self) -> Point {
        let [x, y, z] = self.local;
        [
            x + 32. * f32::from(self.cell[0]),
            y + 32. * f32::from(self.cell[1]),
            z,
        ]
    }
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn delta(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

struct View {
    eye: Point,
    right: Point,
    up: Point,
    back: Point,
    slopes: [f32; 2],
}

impl View {
    fn new(camera: Camera, player: Point) -> Option<Self> {
        let [right, up, back, eye] = camera.matrix.map(|[x, y, z, _]| [x, y, z]);
        let offset = delta(eye, player);
        if !(dot(offset, offset) <= 12. * 12.
            && [right, up, back]
                .into_iter()
                .all(|v| (dot(v, v) - 1.).abs() < 0.01)
            && dot(right, up).abs() < 0.01
            && dot(right, back).abs() < 0.01
            && dot(up, back).abs() < 0.01
            && (10. ..=120.).contains(&camera.fov_degrees)
            && (0.5..=5.).contains(&camera.aspect)
            && camera.near.is_finite()
            && camera.near > 0.
            && camera.far.is_finite()
            && camera.far > 0.
            && camera.near != camera.far)
        {
            return None;
        }
        let vertical = (camera.fov_degrees.to_radians() * 0.5).tan();
        Some(Self {
            eye,
            right,
            up,
            back,
            slopes: [vertical * camera.aspect, vertical],
        })
    }

    fn outside(&self, point: Point) -> bool {
        let relative = delta(point, self.eye);
        let depth = -dot(relative, self.back);
        // Leave an extra 3 m for the full body and motion, plus a margin
        // proportional to distance. Never rely on near/far clipping.
        let margin = 3. + depth.abs() * 0.15;
        depth < -margin
            || dot(relative, self.right).abs() > (depth.max(0.) + margin) * self.slopes[0] + margin
            || dot(relative, self.up).abs() > (depth.max(0.) + margin) * self.slopes[1] + margin
    }
}

pub(super) struct Pair([View; 2]);

impl Pair {
    pub(super) fn new(views: Views, now: Instant, player: Position) -> Option<Self> {
        let [(old, before), (new, after)] = views;
        if before >= after
            || after > now
            || now.duration_since(before) > Duration::from_millis(80)
            || (new.fov_degrees - old.fov_degrees).abs() > 1.
            || (new.aspect - old.aspect).abs() > 0.01
        {
            return None;
        }
        let a = View::new(old, player.world())?;
        let b = View::new(new, player.world())?;
        let movement = delta(a.eye, b.eye);
        if dot(movement, movement) > 4.
            || [delta(a.back, b.back), delta(a.up, b.up)]
                .into_iter()
                .any(|d| dot(d, d) > 0.0025)
        {
            return None;
        }
        Some(Self([a, b]))
    }

    pub(super) fn outside(&self, position: Position) -> bool {
        let point = position.world();
        point.iter().all(|x| x.is_finite()) && self.0.iter().all(|view| view.outside(point))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(x: f32, y: f32, z: f32) -> Position {
        Position {
            local: [x, y, z],
            cell: [0; 2],
        }
    }

    #[test]
    fn protects_visible_peds_edges_and_wide_displays() {
        let mut views = crate::fast_sim::tests::away_views();
        let pair = |v| Pair::new(v, views[1].1, position(0., 0., 0.)).unwrap();
        let standard = pair(views);
        assert!(standard.outside(position(80., 0., 0.)));
        assert!(!standard.outside(position(-80., 0., 0.)));
        assert!(!standard.outside(position(-80., 85., 0.)));
        assert!(!standard.outside(position(-80., 0., 48.)));
        assert!(!standard.outside(position(f32::NAN, 1., 0.)));
        let to_side = position(-80., 135., 0.);
        assert!(standard.outside(to_side));
        for (c, _) in &mut views {
            c.aspect = 32. / 9.;
        }
        assert!(
            !Pair::new(views, views[1].1, position(0., 0., 0.))
                .unwrap()
                .outside(to_side)
        );
    }

    #[test]
    fn rejects_stale_detached_turning_and_invalid_views() {
        let views = crate::fast_sim::tests::away_views();
        let now = views[1].1;
        let player = position(0., 0., 0.);
        assert!(Pair::new(views, now + Duration::from_millis(100), player).is_none());
        assert!(Pair::new(views, now, position(30., 0., 0.)).is_none());
        assert!(Pair::new([views[1]; 2], now, player).is_none());
        let invalid = |edit: fn(&mut Camera)| {
            let mut v = views;
            edit(&mut v[1].0);
            assert!(Pair::new(v, now, player).is_none());
        };
        invalid(|c| c.matrix[2][0] = f32::NAN);
        invalid(|c| c.matrix[3][0] += 5.);
        invalid(|c| c.matrix[2][0] = -1.);
        invalid(|c| c.aspect = f32::INFINITY);
        invalid(|c| c.fov_degrees += 5.);
    }
}
