use std::f64::consts::TAU;

use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MouseStep {
    pub x: i32,
    pub y: i32,
    pub delay_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScrollStep {
    pub dx: f64,
    pub dy: f64,
    pub delay_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KeyStep {
    pub ch: char,
    pub hold_ms: u64,
    pub after_ms: u64,
}

#[derive(Debug, Clone)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn from_os() -> Self {
        let mut seed = OsRng.next_u64();
        if seed == 0 {
            seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9E37_79B9_7F4A_7C15);
        }
        Self::new(seed)
    }

    pub fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }

    pub fn normal_pair(&mut self) -> (f64, f64) {
        let u1 = self.next_f64().max(1e-12);
        let u2 = self.next_f64();
        let radius = (-2.0 * u1.ln()).sqrt();
        let theta = TAU * u2;
        (radius * theta.cos(), radius * theta.sin())
    }
}

/// WindMouse physics pointer trajectory (gravity=9.0, wind=3.0, integer CSS pixels, Fitts ease-out delays).
pub fn wind_mouse_path(start: (f64, f64), end: (f64, f64)) -> Vec<MouseStep> {
    let mut rng = SplitMix64::from_os();
    wind_mouse_path_with_rng(start, end, &mut rng)
}

pub fn wind_mouse_path_with_seed(start: (f64, f64), end: (f64, f64), seed: u64) -> Vec<MouseStep> {
    let mut rng = SplitMix64::new(seed);
    wind_mouse_path_with_rng(start, end, &mut rng)
}

fn wind_mouse_path_with_rng(
    start: (f64, f64),
    end: (f64, f64),
    rng: &mut SplitMix64,
) -> Vec<MouseStep> {
    let gravity = 9.0_f64;
    let wind = 3.0_f64;
    let min_wait = 2.0_f64;
    let max_wait = 12.0_f64;
    let initial_max_step = 12.0_f64;
    let target_area = 10.0_f64;

    let sx = start.0.round() as i32;
    let sy = start.1.round() as i32;
    let tx = end.0.round() as i32;
    let ty = end.1.round() as i32;

    let mut path = vec![MouseStep {
        x: sx,
        y: sy,
        delay_ms: 0,
    }];
    if sx == tx && sy == ty {
        return path;
    }

    let sqrt3 = 3.0_f64.sqrt();
    let sqrt5 = 5.0_f64.sqrt();
    let total_dist = ((tx - sx) as f64).hypot((ty - sy) as f64).max(1.0);
    let max_iters = (total_dist * 4.0).ceil().max(200.0) as usize;

    let mut cx = sx as f64;
    let mut cy = sy as f64;
    let mut prev_x = sx;
    let mut prev_y = sy;
    let mut wind_x = 0.0_f64;
    let mut wind_y = 0.0_f64;
    let mut vel_x = 0.0_f64;
    let mut vel_y = 0.0_f64;

    for _ in 0..max_iters {
        let dist = (tx as f64 - cx).hypot(ty as f64 - cy);
        if dist < 1.0 {
            break;
        }
        let wind_mag = wind.min(dist);
        if dist >= target_area {
            wind_x = wind_x / sqrt3 + (rng.next_f64() * 2.0 - 1.0) * wind_mag / sqrt5;
            wind_y = wind_y / sqrt3 + (rng.next_f64() * 2.0 - 1.0) * wind_mag / sqrt5;
        } else {
            wind_x /= sqrt3;
            wind_y /= sqrt3;
        }

        let max_step = if dist < target_area {
            (dist * 0.45).clamp(1.2, 4.0)
        } else {
            initial_max_step
        };

        vel_x += wind_x + gravity * (tx as f64 - cx) / dist;
        vel_y += wind_y + gravity * (ty as f64 - cy) / dist;

        let vel_mag = vel_x.hypot(vel_y);
        if vel_mag > max_step {
            let random_dist = max_step * (0.55 + rng.next_f64() * 0.45);
            vel_x = (vel_x / vel_mag) * random_dist;
            vel_y = (vel_y / vel_mag) * random_dist;
        }

        cx += vel_x;
        cy += vel_y;

        let rx = cx.round() as i32;
        let ry = cy.round() as i32;
        if rx != prev_x || ry != prev_y {
            let remaining = (tx as f64 - cx).hypot(ty as f64 - cy);
            let progress = (1.0 - remaining / total_dist).clamp(0.0, 1.0);
            // Fitts ease-out: slower near target settling.
            let ease_out = 0.5 + 0.9 * progress * progress;
            let delay_ms = (min_wait + (max_wait - min_wait) * ease_out * (0.65 + 0.35 * rng.next_f64()))
                .round()
                .max(1.0) as u64;
            path.push(MouseStep {
                x: rx,
                y: ry,
                delay_ms,
            });
            prev_x = rx;
            prev_y = ry;
        }
    }

    if prev_x != tx || prev_y != ty {
        path.push(MouseStep {
            x: tx,
            y: ty,
            delay_ms: 6,
        });
    }
    path
}

/// Box-Muller Gaussian sampling clamped inside [0.15, 0.85] of rect, rounded to integer CSS px.
pub fn gaussian_point_in_rect(x: f64, y: f64, w: f64, h: f64) -> (i32, i32) {
    let mut rng = SplitMix64::from_os();
    gaussian_point_in_rect_with_rng(x, y, w, h, &mut rng)
}

pub fn gaussian_point_in_rect_with_seed(x: f64, y: f64, w: f64, h: f64, seed: u64) -> (i32, i32) {
    let mut rng = SplitMix64::new(seed);
    gaussian_point_in_rect_with_rng(x, y, w, h, &mut rng)
}

fn gaussian_point_in_rect_with_rng(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    rng: &mut SplitMix64,
) -> (i32, i32) {
    let width = w.max(1.0);
    let height = h.max(1.0);
    let (nx, ny) = rng.normal_pair();
    let sigma = 0.18_f64;
    let fx = (0.5 + nx * sigma).clamp(0.15, 0.85);
    let fy = (0.5 + ny * sigma).clamp(0.15, 0.85);
    ((x + fx * width).round() as i32, (y + fy * height).round() as i32)
}

/// Segmented inertial wheel scroll with exact sum and ease-out momentum decay.
pub fn inertial_scroll_steps(delta_y: f64, delta_x: f64) -> Vec<ScrollStep> {
    let mut rng = SplitMix64::from_os();
    inertial_scroll_steps_with_rng(delta_y, delta_x, &mut rng)
}

pub fn inertial_scroll_steps_with_seed(delta_y: f64, delta_x: f64, seed: u64) -> Vec<ScrollStep> {
    let mut rng = SplitMix64::new(seed);
    inertial_scroll_steps_with_rng(delta_y, delta_x, &mut rng)
}

fn inertial_scroll_steps_with_rng(
    delta_y: f64,
    delta_x: f64,
    rng: &mut SplitMix64,
) -> Vec<ScrollStep> {
    let mag = delta_x.hypot(delta_y);
    if mag < 1e-6 {
        return Vec::new();
    }
    let count = ((mag / 65.0).ceil() as usize).clamp(4, 16);
    let mut weights = Vec::with_capacity(count);
    for i in 0..count {
        // Monotonic ease-out decay from high momentum to gentle stop.
        let t = (count - i) as f64 / count as f64;
        let jitter = 0.96 + 0.08 * rng.next_f64();
        weights.push((t * t) * jitter);
    }
    // Sort descending so step magnitudes strictly decay smoothly.
    weights.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let sum_w: f64 = weights.iter().sum();

    let mut steps = Vec::with_capacity(count);
    let mut acc_x = 0.0_f64;
    let mut acc_y = 0.0_f64;
    for (idx, w) in weights.iter().enumerate() {
        let ratio = w / sum_w;
        let (dx, dy) = if idx + 1 == count {
            (delta_x - acc_x, delta_y - acc_y)
        } else {
            let sx = delta_x * ratio;
            let sy = delta_y * ratio;
            acc_x += sx;
            acc_y += sy;
            (sx, sy)
        };
        let progress = idx as f64 / count as f64;
        let delay_ms = (14.0 + progress * 24.0 + rng.next_f64() * 8.0).round() as u64;
        steps.push(ScrollStep { dx, dy, delay_ms });
    }
    steps
}

/// Log-normal human typing cadence with realistic key hold and punctuation pauses.
pub fn lognormal_typing_schedule(text: &str) -> Vec<KeyStep> {
    let mut rng = SplitMix64::from_os();
    lognormal_typing_schedule_with_rng(text, &mut rng)
}

pub fn lognormal_typing_schedule_with_seed(text: &str, seed: u64) -> Vec<KeyStep> {
    let mut rng = SplitMix64::new(seed);
    lognormal_typing_schedule_with_rng(text, &mut rng)
}

fn lognormal_typing_schedule_with_rng(text: &str, rng: &mut SplitMix64) -> Vec<KeyStep> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    for (idx, &ch) in chars.iter().enumerate() {
        let (z1, z2) = rng.normal_pair();
        let hold_ms = (52.0 * (0.28 * z1).exp()).clamp(22.0, 130.0).round() as u64;
        let base_after = (78.0 * (0.42 * z2).exp()).clamp(25.0, 260.0);
        let pause = if ch.is_ascii_punctuation() || matches!(ch, '。' | '，' | '！' | '？' | '\n') {
            70.0 + rng.next_f64() * 110.0
        } else if ch.is_whitespace() {
            25.0 + rng.next_f64() * 45.0
        } else {
            0.0
        };
        let after_ms = if idx + 1 == chars.len() {
            (18.0 + rng.next_f64() * 25.0).round() as u64
        } else {
            (base_after + pause).round().max(15.0) as u64
        };
        out.push(KeyStep {
            ch,
            hold_ms,
            after_ms,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wind_mouse_starts_at_origin_reaches_target_with_integer_coords() {
        let path = wind_mouse_path_with_seed((10.2, 20.4), (540.6, 380.1), 42);
        assert!(path.len() >= 5);
        assert_eq!((path.first().unwrap().x, path.first().unwrap().y), (10, 20));
        assert_eq!((path.last().unwrap().x, path.last().unwrap().y), (541, 380));
        for step in path.iter().skip(1) {
            assert!(step.delay_ms >= 1);
        }

        let same = wind_mouse_path_with_seed((100.0, 100.0), (100.0, 100.0), 42);
        assert_eq!(same.len(), 1);
        assert_eq!((same[0].x, same[0].y), (100, 100));
    }

    #[test]
    fn gaussian_point_stays_inside_central_band_of_rect() {
        let (rx, ry, rw, rh) = (100.0, 200.0, 200.0, 80.0);
        for seed in 1..=250u64 {
            let (px, py) = gaussian_point_in_rect_with_seed(rx, ry, rw, rh, seed);
            assert!((130..=270).contains(&px), "px={px} out of [130,270]");
            assert!((212..=268).contains(&py), "py={py} out of [212,268]");
        }
    }

    #[test]
    fn inertial_scroll_preserves_exact_sum_and_decays() {
        let steps = inertial_scroll_steps_with_seed(640.0, -48.0, 77);
        assert!(steps.len() >= 4);
        let sum_y: f64 = steps.iter().map(|s| s.dy).sum();
        let sum_x: f64 = steps.iter().map(|s| s.dx).sum();
        assert!((sum_y - 640.0).abs() < 1e-6, "sum_y={sum_y}");
        assert!((sum_x + 48.0).abs() < 1e-6, "sum_x={sum_x}");
        assert!(steps.first().unwrap().dy >= steps.last().unwrap().dy);
        assert!(steps.iter().all(|s| s.delay_ms >= 10));
    }

    #[test]
    fn lognormal_typing_produces_positive_latencies_and_punctuation_pauses() {
        let text = "hi, world!";
        let schedule = lognormal_typing_schedule_with_seed(text, 99);
        assert_eq!(schedule.len(), text.chars().count());
        assert!(schedule.iter().all(|k| k.hold_ms >= 20 && k.after_ms >= 15));
        assert!(schedule[2].after_ms >= 70); // ',' punctuation pause
    }
}
