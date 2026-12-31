use magnet_core::models::settings::GraphDisplaySettings;
use std::collections::HashMap;

pub(super) type Edge = (usize, usize, String, f32);
pub(super) type Point = (f32, f32);

/// Move neighbors relative to their settled positions. With no displacement,
/// every force is exactly zero, so a click cannot reheat the layout.
pub(super) fn deform(
    positions: &mut [Point],
    velocities: &mut [Point],
    anchors: &[Point],
    edges: &[Edge],
    settings: &GraphDisplaySettings,
    pinned: Option<usize>,
) -> bool {
    let n = positions.len().min(anchors.len()).min(velocities.len());
    let mut forces = vec![(0., 0.); n];
    let strength = settings.link_strength as f32 / 100. * 0.10;
    for (a, b, _, weight) in edges {
        if *a >= n || *b >= n {
            continue;
        }
        let dx = (positions[*b].0 - anchors[*b].0) - (positions[*a].0 - anchors[*a].0);
        let dy = (positions[*b].1 - anchors[*b].1) - (positions[*a].1 - anchors[*a].1);
        let f = strength * weight.clamp(0.05, 2.);
        forces[*a].0 += dx * f;
        forces[*a].1 += dy * f;
        forces[*b].0 -= dx * f;
        forces[*b].1 -= dy * f;
    }
    let mut moving = pinned.is_some();
    for i in 0..n {
        if pinned == Some(i) {
            velocities[i] = (0., 0.);
            continue;
        }
        let dx = anchors[i].0 - positions[i].0;
        let dy = anchors[i].1 - positions[i].1;
        velocities[i].0 = (velocities[i].0 + forces[i].0 + dx * 0.075) * 0.78;
        velocities[i].1 = (velocities[i].1 + forces[i].1 + dy * 0.075) * 0.78;
        positions[i].0 += velocities[i].0;
        positions[i].1 += velocities[i].1;
        if dx.hypot(dy) < 0.00015 && velocities[i].0.hypot(velocities[i].1) < 0.0001 {
            positions[i] = anchors[i];
            velocities[i] = (0., 0.);
        } else {
            moving = true;
        }
    }
    moving
}

/// Local repulsion uses a spatial grid. Limit samples in crowded cells so
/// large graphs remain responsive even before the initial layout settles.
pub(super) fn step(
    positions: &mut [Point],
    velocities: &mut [Point],
    edges: &[Edge],
    settings: &GraphDisplaySettings,
    anchors: Option<&[Point]>,
    pinned: Option<usize>,
) {
    let n = positions.len();
    if n == 0 {
        return;
    }
    let spacing = 0.9 / (n as f32).sqrt();
    let cell = spacing * 4.;
    let cell_at = |(x, y): Point| ((x / cell).floor() as i32, (y / cell).floor() as i32);
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, &p) in positions.iter().enumerate() {
        grid.entry(cell_at(p)).or_default().push(i);
    }
    let mut forces = vec![(0., 0.); n];
    let repulsion = spacing * spacing * settings.repulsion as f32 / 50.;
    for (i, &(x, y)) in positions.iter().enumerate() {
        let (gx, gy) = cell_at((x, y));
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(bucket) = grid.get(&(gx + dx, gy + dy)) {
                    let stride = bucket.len().div_ceil(48).max(1);
                    // Offset sampling per node to avoid privileging the first
                    // entries of a crowded cell.
                    for k in (i % stride..bucket.len()).step_by(stride) {
                        let j = bucket[k];
                        if i == j {
                            continue;
                        }
                        let mut vx = x - positions[j].0;
                        let vy = y - positions[j].1;
                        if vx.abs() + vy.abs() < 0.000001 {
                            vx = if i < j { -0.00001 } else { 0.00001 };
                        }
                        let d2 = (vx * vx + vy * vy).max(spacing * spacing * 0.025);
                        let f = repulsion / d2 * stride as f32 * 0.12;
                        forces[i].0 += vx * f;
                        forces[i].1 += vy * f;
                    }
                }
            }
        }
    }
    let distance = spacing * (0.35 + settings.link_distance as f32 * 0.012);
    let strength = settings.link_strength as f32 / 100. * 0.32;
    for (a, b, _, weight) in edges {
        if *a >= n || *b >= n {
            continue;
        }
        let dx = positions[*b].0 - positions[*a].0;
        let dy = positions[*b].1 - positions[*a].1;
        let d = dx.hypot(dy).max(0.00001);
        let f = (d - distance) / d * strength * weight.max(0.05);
        forces[*a].0 += dx * f;
        forces[*a].1 += dy * f;
        forces[*b].0 -= dx * f;
        forces[*b].1 -= dy * f;
    }
    for i in 0..n {
        if pinned == Some(i) {
            velocities[i] = (0., 0.);
            continue;
        }
        let center = settings.center_force as f32 * 0.0008;
        forces[i].0 -= positions[i].0 * center;
        forces[i].1 -= positions[i].1 * center;
        if let Some(anchor) = anchors.and_then(|a| a.get(i)) {
            forces[i].0 += (anchor.0 - positions[i].0) * 0.035;
            forces[i].1 += (anchor.1 - positions[i].1) * 0.035;
        }
        velocities[i].0 = (velocities[i].0 + forces[i].0) * 0.72;
        velocities[i].1 = (velocities[i].1 + forces[i].1) * 0.72;
        let speed = velocities[i].0.hypot(velocities[i].1);
        let max = spacing * 0.4;
        if speed > max {
            velocities[i].0 *= max / speed;
            velocities[i].1 *= max / speed;
        }
        positions[i].0 += velocities[i].0;
        positions[i].1 += velocities[i].1;
    }
}

pub(super) fn layout(
    n: usize,
    edges: &[Edge],
    settings: &GraphDisplaySettings,
) -> (Vec<Point>, Vec<Vec<Point>>) {
    if n == 0 {
        return (vec![], vec![]);
    }
    let mut p: Vec<_> = (0..n)
        .map(|i| {
            let angle = i as f32 * 2.399963;
            let r = 0.42 * ((i + 1) as f32 / n as f32).sqrt();
            (r * angle.cos(), r * angle.sin())
        })
        .collect();
    let mut velocity = vec![(0., 0.); n];
    let steps = if n > 1000 { 32 } else { 72 };
    let mut frames = Vec::new();
    if settings.animate_layout && n > 1 {
        let mut initial = p.clone();
        normalize(&mut initial);
        frames.push(initial);
    }
    for i in 0..steps {
        step(&mut p, &mut velocity, edges, settings, None, None);
        if settings.animate_layout && n > 1 && (i + 1) % (steps / 8) == 0 {
            let mut frame = p.clone();
            normalize(&mut frame);
            frames.push(frame);
        }
    }
    normalize(&mut p);
    (p, frames)
}

fn normalize(p: &mut [Point]) {
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for &(x, y) in p.iter() {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let extent = (max_x - min_x).max(max_y - min_y).max(0.01);
    for (x, y) in p {
        *x = (*x - (min_x + max_x) / 2.) / extent * 0.86;
        *y = (*y - (min_y + max_y) / 2.) / extent * 0.86;
    }
}
