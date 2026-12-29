//! The phone gamepad's background (the C++ app's gamepad_art.hpp): a graffiti painted in a game's colours (its
//! cover's, from the computer), as custom controller skins are. Five kinds, chosen by the game (the same game always
//! gets the same painting): flames, waves, brush strokes, splashes, neon. Mostly on the grips, as a controller is
//! painted, so the middle (the touchpad, the sticks) stays calm.

use crate::model::GameTheme;
use kompoz::prelude::*;
use kompoz::runtime::KotlinProperties;
use std::cell::RefCell;
use std::collections::HashMap;

/// One shape of the painting, as remote.kr's Canvas draws it.
#[derive(Clone, PartialEq, Debug, KotlinProperties)]
pub struct ArtStroke {
    pub path: Path,
    pub color: Color,
    pub alpha: f32,
    pub style: DrawStyle,
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.unit()
    }
}

/// Colours for a game without a cover: a few ready palettes.
fn preset_palette(pick: u64) -> Vec<u32> {
    const PALETTES: [[u32; 4]; 8] = [
        [0xFF6B35, 0xF7C548, 0xD7263D, 0x1B998B], // fire
        [0x2E86DE, 0x54A0FF, 0xC8D6E5, 0x1B4F72], // ocean
        [0xF368E0, 0x7D5FFF, 0x18DCFF, 0x3D3D3D], // neon
        [0xD4AF37, 0xF5E6C8, 0x8C6D1F, 0x2C2C2C], // gold ink
        [0x10AC84, 0x1DD1A1, 0xFECA57, 0x222F3E], // jungle
        [0xEE5253, 0xFF9FF3, 0x5F27CD, 0x341F97], // sunset
        [0x48DBFB, 0xFFFFFF, 0x0ABDE3, 0x2E4053], // ice
        [0xFF9F43, 0x576574, 0xFECA57, 0x1E272E], // street
    ];
    PALETTES[(pick % PALETTES.len() as u64) as usize].to_vec()
}

fn rgb(c: u32, darken: f32) -> Color {
    let ch = |shift: u32| ((c >> shift) & 0xFF) as f32 / 255.0 * (1.0 - darken);
    Color((ch(16), ch(8), ch(0), 1.0))
}

/// The cover's colour about where (x, y) is on a w × h surface (its 8 × 5 cells), or `fallback`.
fn grid_at(grid: &[u32], x: f32, y: f32, w: f32, h: f32, fallback: u32) -> u32 {
    if grid.len() != 40 || w <= 0.0 || h <= 0.0 {
        return fallback;
    }
    let cx = ((x / w * 8.0) as i32).clamp(0, 7);
    let cy = ((y / h * 5.0) as i32).clamp(0, 4);
    grid[(cy * 8 + cx) as usize]
}

/// A colour made livelier (the grid's means are dull): towards its own saturation's full.
fn livelier(c: u32) -> u32 {
    let (r, g, b) = (((c >> 16) & 0xFF) as f32, ((c >> 8) & 0xFF) as f32, (c & 0xFF) as f32);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    if mx - mn < 8.0 {
        return c;
    }
    let f = |v: f32| (mn * 0.6 + (v - mn) * 1.5 + 30.0).clamp(0.0, 255.0) as u32;
    (f(r) << 16) | (f(g) << 8) | f(b)
}

fn rect(p: &mut Path, x0: f32, y0: f32, x1: f32, y1: f32) {
    p.move_to(x0, y0);
    p.line_to(x1, y0);
    p.line_to(x1, y1);
    p.line_to(x0, y1);
    p.close();
}

/// A flame tongue standing on y = base, from x0 to x1, its tip at (tx, ty).
fn flame(x0: f32, x1: f32, base: f32, tx: f32, ty: f32, bend: f32) -> Path {
    let mut p = Path::new();
    p.move_to(x0, base);
    p.cubic_to(x0 - bend, base - (base - ty) * 0.45, tx - bend * 1.4, ty + (base - ty) * 0.35, tx, ty);
    p.cubic_to(tx + bend * 0.6, ty + (base - ty) * 0.4, x1 + bend, base - (base - ty) * 0.3, x1, base);
    p.close();
    p
}

/// A soft blob around (cx, cy), radius r, its edge wandering.
fn blob(rnd: &mut Random, cx: f32, cy: f32, r: f32) -> Path {
    const N: usize = 9;
    let (mut xs, mut ys) = ([0f32; N], [0f32; N]);
    for i in 0..N {
        let a = i as f32 / N as f32 * std::f32::consts::TAU;
        let rr = r * rnd.between(0.7, 1.25);
        xs[i] = cx + a.cos() * rr;
        ys[i] = cy + a.sin() * rr;
    }
    let mut p = Path::new();
    p.move_to((xs[0] + xs[N - 1]) / 2.0, (ys[0] + ys[N - 1]) / 2.0);
    for i in 0..N {
        let j = (i + 1) % N;
        p.quadratic_to(xs[i], ys[i], (xs[i] + xs[j]) / 2.0, (ys[i] + ys[j]) / 2.0);
    }
    p.close();
    p
}

fn circle(cx: f32, cy: f32, r: f32) -> Path {
    let mut p = Path::new();
    p.add_oval(Rect::new(cx - r, cy - r, cx + r, cy + r), PathDirection::CounterClockwise);
    p
}

/// Which painting a game gets (0 flames, 1 waves, 2 brush strokes, 3 splashes, 4 neon).
fn art_kind_of_seed(seed: u64) -> i32 {
    ((seed >> 11) % 5) as i32
}

/// ...as its cover feels: dark and sharp → neon, warm and vivid → flames, cold → waves, vivid and busy → splashes,
/// calm → brush strokes; a cover between them gets its own pick.
fn art_kind(t: &GameTheme, seed: u64) -> i32 {
    if !t.mood {
        return art_kind_of_seed(seed);
    }
    let mut lum: f32 = t
        .grid
        .iter()
        .map(|c| (0.299 * ((c >> 16) & 0xFF) as f32 + 0.587 * ((c >> 8) & 0xFF) as f32 + 0.114 * (c & 0xFF) as f32) / 255.0)
        .sum();
    if !t.grid.is_empty() {
        lum /= t.grid.len() as f32;
    }
    if lum < 0.3 && t.contrast > 0.35 {
        4
    } else if t.warm > 0.12 && t.sat > 0.4 {
        0
    } else if t.warm < -0.08 {
        1
    } else if t.sat > 0.45 {
        3
    } else if t.sat < 0.28 {
        2
    } else {
        art_kind_of_seed(seed)
    }
}

type ArtKey = (i64, i64, Vec<u32>, Vec<u32>, u32, i32, i32);

thread_local! {
    static MADE: RefCell<HashMap<ArtKey, Vec<ArtStroke>>> = RefCell::new(HashMap::new());
}

/// The painting for a gamepad surface this size.
pub fn gamepad_art(theme: GameTheme, w: f32, h: f32) -> Vec<ArtStroke> {
    let key = (theme.app, theme.seed, theme.colors.clone(), theme.grid.clone(), theme.angle.to_bits(), w as i32, h as i32);
    if let Some(made) = MADE.with(|m| m.borrow().get(&key).cloned()) {
        return made;
    }
    let out = paint(&theme, w, h);
    MADE.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 8 {
            m.clear();
        }
        m.insert(key, out.clone());
    });
    out
}

fn paint(theme: &GameTheme, w: f32, h: f32) -> Vec<ArtStroke> {
    let seed = (if theme.app != 0 { theme.app } else { theme.seed } as u64).wrapping_mul(2654435761).wrapping_add(17);
    let mut rnd = Random(seed);
    let mut c = if theme.colors.is_empty() { preset_palette(rnd.next()) } else { theme.colors.clone() };
    while c.len() < 3 {
        let next = c.last().map_or(0x7D5FFF, |l| l ^ 0x404040);
        c.push(next);
    }
    let mut out = Vec::new();
    let fill = |out: &mut Vec<ArtStroke>, path: Path, color: u32, alpha: f32, darken: f32| {
        out.push(ArtStroke { path, color: rgb(color, darken), alpha, style: DrawStyle::Fill });
    };
    let line = |out: &mut Vec<ArtStroke>, path: Path, color: u32, alpha: f32, width: f32| {
        out.push(ArtStroke {
            path,
            color: rgb(color, 0.0),
            alpha,
            style: DrawStyle::Stroke(Stroke::new(width, 4.0, StrokeCap::Round, StrokeJoin::Round, None)),
        });
    };
    // The ground: the palette's first colour, deep, and a wash of the second over the bottom.
    {
        let mut p = Path::new();
        rect(&mut p, 0.0, 0.0, w, h);
        fill(&mut out, p, c[0], 1.0, 0.84);
        let mut wash = Path::new();
        wash.move_to(0.0, h * 0.55);
        wash.cubic_to(w * 0.3, h * 0.45, w * 0.7, h * 0.7, w, h * 0.5);
        wash.line_to(w, h);
        wash.line_to(0.0, h);
        wash.close();
        fill(&mut out, wash, c[1], 1.0, 0.8);
    }
    let kind = art_kind(theme, seed);
    // Each shape takes the cover's colour where it is (made livelier), else the palette's.
    let at = |rnd: &mut Random, x: f32, y: f32, i: usize| {
        let fallback = c[i % c.len()];
        if theme.grid.len() == 40 && rnd.unit() < 0.75 { livelier(grid_at(&theme.grid, x, y, w, h, fallback)) } else { fallback }
    };
    // The cover's lines' direction, for the strokes (radians; 0 across, down positive).
    let lean = (if theme.mood { theme.angle } else { 60.0 }) * std::f32::consts::PI / 180.0;
    let color = |i: usize| c[i % c.len()];
    match kind {
        0 => {
            // flames up the grips
            for side in 0..2 {
                for layer in 0..3 {
                    let tongues = 6 + (rnd.next() % 4) as i32;
                    let span = w * 0.4;
                    for i in 0..tongues {
                        let x0 = (if side == 0 { -w * 0.04 } else { w - span }) + span * i as f32 / tongues as f32;
                        let x1 = x0 + span / tongues as f32 * rnd.between(1.2, 1.8);
                        let tx = (x0 + x1) / 2.0 + rnd.between(-20.0, 20.0) + if side == 0 { 18.0 } else { -18.0 };
                        let ty = h * rnd.between(0.02, 0.4) + layer as f32 * h * 0.14;
                        let bend = rnd.between(10.0, 26.0) * if side == 0 { 1.0 } else { -1.0 };
                        let col = at(&mut rnd, tx, ty, layer);
                        fill(&mut out, flame(x0, x1, h + 6.0, tx, ty, bend), col, 0.85 - layer as f32 * 0.1, 0.0);
                    }
                }
            }
        }
        1 => {
            // waves breaking over the grips
            for side in 0..2 {
                for band in 0..5 {
                    let y = h * (0.25 + band as f32 * 0.16) + rnd.between(-10.0, 10.0);
                    let amp = rnd.between(14.0, 30.0);
                    let mut p = Path::new();
                    let (x0, x1, dir) = if side == 0 { (-10.0, w * 0.42, 1.0) } else { (w + 10.0, w * 0.58, -1.0) };
                    p.move_to(x0, h + 10.0);
                    p.line_to(x0, y);
                    let seg = (x1 - x0) / 3.0;
                    for k in 0..3 {
                        let sx = x0 + seg * k as f32;
                        p.cubic_to(sx + seg * 0.3, y - amp, sx + seg * 0.7, y + amp, sx + seg, y - amp * 0.3);
                    }
                    // the crest rolling over, round
                    p.cubic_to(x1 + dir * 34.0, y - amp * 1.6, x1 + dir * 46.0, y + amp * 0.6, x1 + dir * 12.0, y + amp * 1.2);
                    p.line_to(x1 + dir * 12.0, h + 10.0);
                    p.close();
                    let col = at(&mut rnd, x1, y, band);
                    fill(&mut out, p, col, 0.8, if band % 2 == 1 { 0.25 } else { 0.0 });
                    for _ in 0..6 {
                        let (fx, fy, r) = (x1 - dir * rnd.between(0.0, 60.0), y - amp * rnd.between(0.6, 2.4), rnd.between(2.0, 6.0));
                        fill(&mut out, circle(fx, fy, r), 0xFFFFFF, 0.8, 0.0);
                    }
                }
            }
        }
        2 => {
            // brush strokes across the grips
            for i in 0..14 {
                let left = i % 2 == 0;
                let cx = if left { w * rnd.between(0.0, 0.34) } else { w * rnd.between(0.66, 1.0) };
                // along the cover's lines, bending a little
                let cy = h * rnd.between(0.1, 0.9);
                let len = rnd.between(120.0, 260.0);
                let a = lean + rnd.between(-0.5, 0.5);
                let (dx, dy, bend) = (a.cos() * len / 2.0, a.sin() * len / 2.0, rnd.between(-60.0, 60.0));
                let mut p = Path::new();
                p.move_to(cx - dx, cy - dy);
                p.cubic_to(
                    cx - dx / 3.0 - dy / len * bend,
                    cy - dy / 3.0 + dx / len * bend,
                    cx + dx / 3.0 + dy / len * bend,
                    cy + dy / 3.0 - dx / len * bend,
                    cx + dx,
                    cy + dy,
                );
                let col = at(&mut rnd, cx, cy, i);
                let (alpha, width) = (rnd.between(0.55, 0.9), rnd.between(26.0, 84.0));
                line(&mut out, p, col, alpha, width);
            }
            for i in 0..14 {
                let x = if rnd.unit() < 0.5 { w * rnd.between(0.0, 0.32) } else { w * rnd.between(0.68, 1.0) };
                let (y, r) = (h * rnd.unit(), rnd.between(2.0, 7.0));
                fill(&mut out, circle(x, y, r), color(i), 0.7, 0.0);
            }
        }
        3 => {
            // paint splashed on
            for i in 0..16 {
                let x = if i % 2 == 0 { w * rnd.between(-0.02, 0.34) } else { w * rnd.between(0.66, 1.02) };
                let (y, r) = (h * rnd.between(0.0, 1.05), rnd.between(34.0, 96.0));
                let col = at(&mut rnd, x, y, i);
                let shape = blob(&mut rnd, x, y, r);
                let alpha = rnd.between(0.6, 0.9);
                fill(&mut out, shape, col, alpha, 0.0);
                for _ in 0..7 {
                    let (a, dist) = (rnd.between(0.0, std::f32::consts::TAU), r * rnd.between(1.2, 2.2));
                    let dot = rnd.between(2.0, 8.0);
                    fill(&mut out, circle(x + a.cos() * dist, y + a.sin() * dist, dot), col, 0.85, 0.0);
                }
            }
        }
        _ => {
            // neon lines, each with its glow
            for i in 0..14 {
                let left = i % 2 == 0;
                let mut p = Path::new();
                let mut x = if left { w * rnd.between(0.0, 0.12) } else { w * rnd.between(0.88, 1.0) };
                let mut y = h * rnd.between(0.0, 0.3);
                p.move_to(x, y);
                for _ in 0..4 {
                    x += (if left { 1.0 } else { -1.0 }) * rnd.between(20.0, 70.0);
                    y += rnd.between(30.0, 90.0);
                    p.line_to(x, y);
                }
                let col = at(&mut rnd, x, y, i);
                line(&mut out, p.clone(), col, 0.22, 14.0);
                line(&mut out, p, col, 0.95, 3.0);
            }
            for i in 0..4 {
                let x = if i % 2 == 0 { w * 0.12 } else { w * 0.88 };
                let (y, r) = (h * rnd.between(0.3, 0.9), rnd.between(20.0, 46.0));
                line(&mut out, circle(x, y, r), color(i + 1), 0.2, 12.0);
                line(&mut out, circle(x, y, r), color(i + 1), 0.9, 2.5);
            }
        }
    }
    out
}

/// (previews) a game per kind of painting, some with a cover's colours
pub fn preview_seeds() -> Vec<i64> {
    let (mut seeds, mut kinds) = (Vec::new(), Vec::new());
    let mut app = 1i64;
    while seeds.len() < 6 && app < 5000 {
        let kind = art_kind_of_seed((app as u64).wrapping_mul(2654435761).wrapping_add(17));
        let all = (0..5).all(|k| kinds.contains(&k));
        if !kinds.contains(&kind) || all {
            kinds.push(kind);
            seeds.push(app);
        }
        app += 1;
    }
    seeds
}

pub fn preview_theme(app: i64) -> GameTheme {
    let mut t = GameTheme { app, ..Default::default() };
    if app % 2 == 1 {
        t.colors = vec![0xE8B04A, 0x3C6E9F, 0xD94F3D, 0x1C2833];
    } else {
        // (a made-up cover: a warm sky over a cold sea, its lines across)
        t.colors = vec![0xF28C38, 0x2B6CB0, 0xF6E05E, 0x1A202C];
        for y in 0..5 {
            for x in 0..8 {
                t.grid.push(if y < 2 { if x < 4 { 0xC8642A } else { 0xB89A3A } } else if x % 3 != 0 { 0x2B4F80 } else { 0x1E3A5F });
            }
        }
        t.mood = true;
        t.warm = if app % 4 != 0 { 0.2 } else { -0.2 };
        t.sat = 0.55;
        t.contrast = 0.3;
        t.angle = (app * 37 % 180) as f32;
    }
    t
}

#[cfg(test)]
mod tests {
    #[test]
    fn same_game_same_painting_and_every_kind_previewed() {
        let t = super::preview_theme(3);
        assert_eq!(super::paint(&t, 800.0, 400.0).len(), super::paint(&t, 800.0, 400.0).len());
        assert_eq!(super::preview_seeds().len(), 6);
        assert!(!super::gamepad_art(t, 800.0, 400.0).is_empty());
    }
}
