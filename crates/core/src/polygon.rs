//! Polygon shape tests for painting scene paths without a general
//! tessellator.

/// Whether the closed polygon through `points` is convex and simple (it
/// doesn't cross itself), so a fan of triangles from its first point covers
/// it exactly once. Repeated points and straight runs are fine; fewer than
/// three distinct corners, or any `NaN`, is not convex.
pub fn convex(points: &[[f64; 2]]) -> bool {
    let n = points.len();
    if n < 3 {
        return false;
    }
    // The edge from each point to the next distinct one, wrapping around.
    let mut turn = 0.0f64;
    let (mut x_flips, mut y_flips) = (0, 0);
    let (mut last_dx, mut last_dy) = (0.0f64, 0.0f64);
    let (mut first_dx, mut first_dy) = (0.0f64, 0.0f64);
    let mut prev: Option<(f64, f64)> = None;
    let mut edges = 0;
    for i in 0..n {
        let [ax, ay] = points[i];
        let [bx, by] = points[(i + 1) % n];
        let (dx, dy) = (bx - ax, by - ay);
        if dx.is_nan() || dy.is_nan() {
            return false;
        }
        if dx == 0.0 && dy == 0.0 {
            continue;
        }
        edges += 1;
        if let Some((px, py)) = prev {
            let cross = px * dy - py * dx;
            if cross != 0.0 {
                if turn != 0.0 && cross.signum() != turn.signum() {
                    return false;
                }
                turn = cross;
            }
        } else {
            (first_dx, first_dy) = (dx, dy);
        }
        // A convex outline heads left and right (and up and down) at most
        // once each way: more flips mean it winds around twice (a star).
        if dx != 0.0 {
            if last_dx != 0.0 && dx.signum() != last_dx.signum() {
                x_flips += 1;
            }
            last_dx = dx;
        }
        if dy != 0.0 {
            if last_dy != 0.0 && dy.signum() != last_dy.signum() {
                y_flips += 1;
            }
            last_dy = dy;
        }
        prev = Some((dx, dy));
    }
    // The corner where the last edge meets the first.
    if let Some((px, py)) = prev {
        let cross = px * first_dy - py * first_dx;
        if cross != 0.0 && turn != 0.0 && cross.signum() != turn.signum() {
            return false;
        }
        if first_dx != 0.0 && last_dx != 0.0 && first_dx.signum() != last_dx.signum() {
            x_flips += 1;
        }
        if first_dy != 0.0 && last_dy != 0.0 && first_dy.signum() != last_dy.signum() {
            y_flips += 1;
        }
    }
    edges >= 3 && turn != 0.0 && x_flips <= 2 && y_flips <= 2
}

#[cfg(test)]
mod tests {
    use super::convex;

    #[test]
    fn squares_triangles_and_circles_are_convex_either_way_round() {
        let square = [[0., 0.], [10., 0.], [10., 10.], [0., 10.]];
        assert!(convex(&square));
        let mut back = square;
        back.reverse();
        assert!(convex(&back));
        assert!(convex(&[[0., 0.], [5., 8.], [-3., 2.]]));
        let circle: Vec<[f64; 2]> = (0..32)
            .map(|i| {
                let a = i as f64 / 32. * std::f64::consts::TAU;
                [a.cos() * 7., a.sin() * 3.]
            })
            .collect();
        assert!(convex(&circle));
    }

    #[test]
    fn repeated_points_and_straight_runs_dont_matter() {
        let square = [
            [0., 0.],
            [0., 0.],
            [5., 0.],
            [10., 0.],
            [10., 10.],
            [0., 10.],
            [0., 0.],
        ];
        assert!(convex(&square));
    }

    #[test]
    fn a_dent_or_a_star_is_not_convex() {
        let l_shape = [
            [0., 0.],
            [10., 0.],
            [10., 4.],
            [4., 4.],
            [4., 10.],
            [0., 10.],
        ];
        assert!(!convex(&l_shape));
        // Every turn goes the same way, but it winds around twice.
        let star: Vec<[f64; 2]> = (0..5)
            .map(|i| {
                let a = (i * 2) as f64 / 5. * std::f64::consts::TAU;
                [a.cos(), a.sin()]
            })
            .collect();
        assert!(!convex(&star));
    }

    #[test]
    fn too_few_corners_or_nan_is_not_convex() {
        assert!(!convex(&[[0., 0.], [1., 1.]]));
        assert!(!convex(&[[0., 0.], [1., 1.], [2., 2.]]));
        assert!(!convex(&[[0., 0.], [0., 0.], [0., 0.], [0., 0.]]));
        assert!(!convex(&[[0., 0.], [f64::NAN, 1.], [2., 0.]]));
    }
}
