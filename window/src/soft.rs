//! A window for egui that the processor draws alone. A small window needs no graphics card, and only loading its driver takes
//! more memory than everything else in here together. Colors are mixed exactly like egui's own drawing on the graphics card does it.
use egui::{ClippedPrimitive, Color32, Context, TextureId, TextureOptions, ViewportBuilder, ViewportCommand, ViewportId, epaint::{ImageData, Primitive, Vertex}};
use egui_winit::ActionRequested;
use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::AsFd;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::rc::Rc;
use std::time::{Duration, Instant};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, backend::{Backend, ObjectId}, delegate_noop, globals::{GlobalListContents, registry_queue_init}, protocol::{wl_buffer::{self, WlBuffer}, wl_registry, wl_shm::{self, WlShm}, wl_shm_pool::WlShmPool, wl_surface::WlSurface}};
use winit::{application::ApplicationHandler, event::WindowEvent, event_loop::{ActiveEventLoop, ControlFlow, EventLoop}, platform::startup_notify::WindowExtStartupNotify, raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle}, window::{Window, WindowId}};

// ------------------------------------------------------------------ colors: 0xAARRGGBB, already multiplied with their alpha

const fn argb(c: Color32) -> u32 {
    let [r, g, b, a] = c.to_array();
    u32::from_be_bytes([a, r, g, b])
}

/// All four parts times `by` / 255
#[inline(always)]
fn scale(c: u32, by: u32) -> u32 {
    let half = |x: u32| {
        let x = x * by + 0x0080_0080;
        ((x + ((x >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF
    };
    half(c & 0x00FF_00FF) | half((c >> 8) & 0x00FF_00FF) << 8
}

#[inline(always)]
fn times(a: u32, b: u32) -> u32 {
    if b == u32::MAX {
        return a;
    }
    // letters: the same value in all four parts
    if a == (a & 0xFF) * 0x0101_0101 {
        return scale(b, a & 0xFF);
    }
    let (a, b) = (a.to_le_bytes(), b.to_le_bytes());
    u32::from_le_bytes(std::array::from_fn(|i| ((a[i] as u32 * b[i] as u32 + 127) / 255) as u8))
}

/// `new` on top of `old`
#[inline(always)]
fn over(old: &mut u32, new: u32) {
    let a = new >> 24;
    if a == 255 {
        *old = new;
    } else if new != 0 {
        let o = scale(*old, 255 - a);
        let add = |x: u32, y: u32| {
            let s = x + y;
            let too_much = s & 0x0100_0100;
            (s | (too_much - (too_much >> 8))) & 0x00FF_00FF
        };
        *old = add(o & 0x00FF_00FF, new & 0x00FF_00FF) | add((o >> 8) & 0x00FF_00FF, (new >> 8) & 0x00FF_00FF) << 8;
    }
}

struct Picture {
    w: usize,
    h: usize,
    px: Vec<u32>,
    smooth: bool,
}

impl Picture {
    #[inline(always)]
    fn at(&self, x: i32, y: i32) -> u32 {
        self.px[y.clamp(0, self.h as i32 - 1) as usize * self.w + x.clamp(0, self.w as i32 - 1) as usize]
    }

    /// x and y count in pixels of this picture
    #[inline(always)]
    fn look(&self, x: f32, y: f32) -> u32 {
        if !self.smooth {
            return self.at(x.floor() as i32, y.floor() as i32);
        }
        let (x, y) = (((x - 0.5) * 256.0).round() as i32, ((y - 0.5) * 256.0).round() as i32);
        let (xi, yi, xf, yf) = (x >> 8, y >> 8, (x & 255) as u32, (y & 255) as u32);
        if xf | yf == 0 {
            return self.at(xi, yi);
        }
        let mix = |a: u32, b: u32, f: u32| {
            let half = |a: u32, b: u32| ((a * (256 - f) + b * f + 0x0080_0080) >> 8) & 0x00FF_00FF;
            half(a & 0x00FF_00FF, b & 0x00FF_00FF) | half((a >> 8) & 0x00FF_00FF, (b >> 8) & 0x00FF_00FF) << 8
        };
        mix(mix(self.at(xi, yi), self.at(xi + 1, yi), xf), mix(self.at(xi, yi + 1), self.at(xi + 1, yi + 1), xf), yf)
    }
}

// ------------------------------------------------------------------ the drawing
// The window is cut into tiles. Each knows what it shows; only tiles that show something else than before are drawn again.

const TILE: usize = 64;

/// One triangle, or a rectangle with straight edges (letters, pictures, plain areas), in pixels of the screen
#[derive(Clone, Copy)]
struct Part {
    v: [Vertex; 3],
    square: bool,
    /// left, top, right, bottom of what may be drawn on
    clip: [i32; 4],
    picture: TextureId,
    /// the one color it has everywhere
    flat: Option<u32>,
}

/// What a tile shows: a number that is different when anything of it is different
type Shows = u64;

#[inline(always)]
fn mix(h: u64, v: u64) -> u64 {
    (h.rotate_left(5) ^ v).wrapping_mul(0x517C_C1B7_2722_0A95)
}

/// The letters and pictures of the app; all its windows draw with the same
#[derive(Default)]
pub struct Pictures {
    all: HashMap<TextureId, (Picture, u64)>,
    changes: u64,
}

/// What one window shows
#[derive(Default)]
pub struct Painter {
    parts: Vec<Part>,
    /// where nothing is drawn
    back: u32,
    tiles: Vec<Vec<u32>>,
    shows: Vec<Shows>,
    size: [usize; 2],
}

impl Pictures {
    pub fn set(&mut self, id: TextureId, d: &egui::epaint::ImageDelta) {
        let ImageData::Color(i) = &d.image;
        let [w, h] = i.resolution();
        let mut px = i.pixels().iter().map(|c| argb(*c));
        self.changes += 1;
        match (d.pos, self.all.get_mut(&id)) {
            (Some([x, y]), Some((p, change))) => {
                for row in y..y + h {
                    for to in &mut p.px[row * p.w + x..row * p.w + x + w] {
                        *to = px.next().unwrap_or(0);
                    }
                }
                // new letters go where nothing was, so what is on the screen stays right
                if id != TextureId::default() {
                    *change = self.changes;
                }
            }
            _ => drop(self.all.insert(id, (Picture { w, h, px: px.collect(), smooth: d.options.magnification == TextureOptions::LINEAR.magnification }, self.changes))),
        }
    }

    pub fn free(&mut self, id: TextureId) {
        self.all.remove(&id);
    }
}

impl Painter {
    /// Sorts everything into the tiles
    pub fn sort(&mut self, pictures: &Pictures, size: [usize; 2], scale: f32, all: &[ClippedPrimitive]) {
        let across = size[0].div_ceil(TILE);
        self.size = size;
        self.parts.clear();
        self.tiles.iter_mut().for_each(Vec::clear);
        self.tiles.resize_with(across * size[1].div_ceil(TILE), Vec::new);
        self.shows.clear();
        self.shows.resize(self.tiles.len(), 1 + self.back as u64);
        for p in all {
            let Primitive::Mesh(m) = &p.primitive else { continue };
            let Some((pic, change)) = pictures.all.get(&m.texture_id) else { continue };
            let at = |v: f32, max: usize| ((v * scale).round() as i32).clamp(0, max as i32);
            let r = p.clip_rect;
            let clip = [at(r.min.x, size[0]), at(r.min.y, size[1]), at(r.max.x, size[0]), at(r.max.y, size[1])];
            if clip[0] >= clip[2] || clip[1] >= clip[3] {
                continue;
            }
            let v = |i: usize| {
                let v = m.vertices[m.indices[i] as usize];
                Vertex { pos: (v.pos.to_vec2() * scale).to_pos2(), ..v }
            };
            let (parts, tiles, shows) = (&mut self.parts, &mut self.tiles, &mut self.shows);
            let mut add = |v: [Vertex; 3], square: bool| {
                let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for v in &v {
                    (l, t, r, b) = (l.min(v.pos.x), t.min(v.pos.y), r.max(v.pos.x), b.max(v.pos.y));
                }
                // the pixels it can touch
                let (x0, y0) = ((l.floor() as i32).max(clip[0]), (t.floor() as i32).max(clip[1]));
                let (x1, y1) = ((r.ceil() as i32).min(clip[2]), (b.ceil() as i32).min(clip[3]));
                if x0 >= x1 || y0 >= y1 {
                    return;
                }
                let same = v[0].color == v[1].color && v[0].color == v[2].color;
                let place = v[0].uv == v[1].uv && v[0].uv == v[2].uv;
                let flat = (same && place).then(|| times(pic.look(v[0].uv.x * pic.w as f32, v[0].uv.y * pic.h as f32), argb(v[0].color)));
                if flat == Some(0) {
                    return;
                }
                let mut h = mix(*change, u64::from(square));
                for v in &v {
                    h = mix(h, (v.pos.x.to_bits() as u64) << 32 | v.pos.y.to_bits() as u64);
                    h = mix(h, (v.uv.x.to_bits() as u64) << 32 | v.uv.y.to_bits() as u64);
                    h = mix(h, argb(v.color) as u64);
                }
                h = mix(mix(h, (clip[0] as u64) << 32 | clip[1] as u64), (clip[2] as u64) << 32 | clip[3] as u64);
                let n = parts.len() as u32;
                parts.push(Part { v, square, clip, picture: m.texture_id, flat });
                let whole = square && flat.is_some_and(|c| c >> 24 == 255);
                for ty in y0 as usize / TILE..=(y1 - 1) as usize / TILE {
                    for tx in x0 as usize / TILE..=(x1 - 1) as usize / TILE {
                        let i = ty * across + tx;
                        // hides everything below it
                        let (px, py) = ((tx * TILE) as i32, (ty * TILE) as i32);
                        let (ex, ey) = ((px + TILE as i32).min(size[0] as i32), (py + TILE as i32).min(size[1] as i32));
                        if whole && l <= px as f32 && t <= py as f32 && r >= ex as f32 && b >= ey as f32 && clip[0] <= px && clip[1] <= py && clip[2] >= ex && clip[3] >= ey {
                            tiles[i].clear();
                            shows[i] = 1;
                        }
                        tiles[i].push(n);
                        // of a plain area only the part inside this tile counts: when it grows, only its edges are drawn again
                        shows[i] = mix(shows[i], match flat {
                            Some(c) if square => {
                                let first = |v: f32| (v - 0.5).ceil() as i32;
                                let from = (first(l).max(clip[0]).max(px), first(t).max(clip[1]).max(py));
                                let to = (first(r).min(clip[2]).min(ex), first(b).min(clip[3]).min(ey));
                                mix(mix(c as u64, (from.0 as u64) << 32 | from.1 as u32 as u64), (to.0 as u64) << 32 | to.1 as u32 as u64)
                            }
                            _ => h,
                        });
                    }
                }
            };
            let mut n = 0;
            while n + 2 < m.indices.len() {
                if n + 5 < m.indices.len() && m.indices[n + 3] == m.indices[n + 2] && m.indices[n + 4] == m.indices[n + 1] {
                    let (a, b, c, d) = (v(n), v(n + 1), v(n + 2), v(n + 5));
                    if a.color == b.color && a.color == c.color && a.color == d.color
                        && a.pos.y == b.pos.y && c.pos.y == d.pos.y && a.pos.x == c.pos.x && b.pos.x == d.pos.x
                        && a.uv.y == b.uv.y && c.uv.y == d.uv.y && a.uv.x == c.uv.x && b.uv.x == d.uv.x
                        && a.pos.x < b.pos.x && a.pos.y < c.pos.y
                    {
                        add([a, d, a], true);
                        n += 6;
                        continue;
                    }
                }
                add([v(n), v(n + 1), v(n + 2)], false);
                n += 3;
            }
        }
    }

    /// Draws the tiles that are different from what is in `px`, which `has` tells. Large pieces of work are shared among a few threads
    pub fn paint(&self, pictures: &Pictures, px: &mut [u32], has: &mut Vec<Shows>) {
        let across = self.size[0].div_ceil(TILE);
        has.resize(self.shows.len(), 0);
        let old = std::mem::replace(has, self.shows.clone());
        let todo: usize = old.iter().zip(&self.shows).filter(|(a, b)| a != b).count();
        let rows = px.chunks_mut(self.size[0] * TILE).enumerate().filter(|(n, _)| old[n * across..][..across] != self.shows[n * across..][..across]);
        let row = |(n, px): (usize, &mut [u32])| {
            for t in n * across..(n + 1) * across {
                if old[t] != self.shows[t] {
                    self.tile(pictures, px, n, t - n * across, &self.tiles[t]);
                }
            }
        };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
        if todo < 80 || threads < 2 {
            return rows.for_each(row);
        }
        let rows = std::sync::Mutex::new(rows);
        let next = || rows.lock().unwrap_or_else(|e| e.into_inner()).next();
        std::thread::scope(|s| {
            for _ in 1..threads {
                s.spawn(|| while let Some(r) = next() { row(r) });
            }
            while let Some(r) = next() {
                row(r);
            }
        });
    }

    fn tile(&self, pictures: &Pictures, px: &mut [u32], ty: usize, tx: usize, parts: &[u32]) {
        let (x0, y0) = ((tx * TILE) as i32, (ty * TILE) as i32);
        let (x1, y1) = ((x0 + TILE as i32).min(self.size[0] as i32), (y0 + TILE as i32).min(self.size[1] as i32));
        let mut c = Canvas { px, w: self.size[0], top: y0, clip: [0; 4] };
        for y in y0..y1 {
            c.row(y, x0, x1).fill(self.back);
        }
        for p in parts {
            let p = &self.parts[*p as usize];
            let Some((pic, _)) = pictures.all.get(&p.picture) else { continue };
            c.clip = [p.clip[0].max(x0), p.clip[1].max(y0), p.clip[2].min(x1), p.clip[3].min(y1)];
            if p.square {
                c.square(&p.v[0], &p.v[1], p.flat, pic);
            } else {
                c.triangle(p.v, p.flat, pic);
            }
        }
    }
}

struct Canvas<'a> {
    /// from the row `top` on
    px: &'a mut [u32],
    w: usize,
    top: i32,
    clip: [i32; 4],
}

impl Canvas<'_> {
    #[inline(always)]
    fn row(&mut self, y: i32, x0: i32, x1: i32) -> &mut [u32] {
        &mut self.px[(y - self.top) as usize * self.w..][x0 as usize..x1 as usize]
    }

    fn square(&mut self, a: &Vertex, d: &Vertex, flat: Option<u32>, pic: &Picture) {
        let (l, t, r, b) = (a.pos.x, a.pos.y, d.pos.x, d.pos.y);
        let first = |v: f32| (v - 0.5).ceil() as i32;
        let (x0, x1) = (first(l).max(self.clip[0]), first(r).min(self.clip[2]));
        let (y0, y1) = (first(t).max(self.clip[1]), first(b).min(self.clip[3]));
        if x0 >= x1 {
            return;
        }
        if let Some(c) = flat {
            for y in y0..y1 {
                match c >> 24 {
                    255 => self.row(y, x0, x1).fill(c),
                    _ => self.row(y, x0, x1).iter_mut().for_each(|p| over(p, c)),
                }
            }
            return;
        }
        let color = argb(a.color);
        let (pw, ph) = (pic.w as f32, pic.h as f32);
        let (du, dv) = ((d.uv.x - a.uv.x) * pw / (r - l), (d.uv.y - a.uv.y) * ph / (b - t));
        let (u, w) = (a.uv.x * pw + (x0 as f32 + 0.5 - l) * du, a.uv.y * ph + (y0 as f32 + 0.5 - t) * dv);
        let near = |v: f32, to: f32| (v - to).abs() < 0.004;
        // one pixel of the picture is one pixel of the screen: no mixing needed
        let exact = near(du, 1.0) && near(dv, 1.0) && near(u.fract(), 0.5) && near(w.fract(), 0.5)
            && u >= 0.0 && w >= 0.0 && u as usize + (x1 - x0) as usize <= pic.w && w as usize + (y1 - y0).max(0) as usize <= pic.h;
        for y in y0..y1 {
            let row = self.row(y, x0, x1);
            if exact {
                let from = &pic.px[(w as usize + (y - y0) as usize) * pic.w + u as usize..];
                for (p, t) in row.iter_mut().zip(from) {
                    if *t != 0 {
                        over(p, times(*t, color));
                    }
                }
            } else {
                let v = w + (y - y0) as f32 * dv;
                for (n, p) in row.iter_mut().enumerate() {
                    over(p, times(pic.look(u + n as f32 * du, v), color));
                }
            }
        }
    }

    /// Which pixels belong to it follows the rule of the graphics cards: the middle of the pixel, and an edge that two share
    /// counts for one of them
    fn triangle(&mut self, mut t: [Vertex; 3], flat: Option<u32>, pic: &Picture) {
        let fix = |v: f32| (v * 256.0).round() as i64;
        let mut p = t.map(|v| (fix(v.pos.x), fix(v.pos.y)));
        let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[1].1 - p[0].1) * (p[2].0 - p[0].0);
        if area == 0 {
            return;
        }
        if area < 0 {
            p.swap(1, 2);
            t.swap(1, 2);
        }
        let low = p.iter().map(|p| p.1).min().unwrap_or(0);
        let high = p.iter().map(|p| p.1).max().unwrap_or(0);
        let y0 = ((low + 127).div_euclid(256) as i32).max(self.clip[1]);
        let y1 = ((high + 128).div_euclid(256) as i32 + 1).min(self.clip[3]);

        // ---- what a pixel gets: values that change evenly over the triangle. At the first corner, per pixel right, per pixel down
        let q = p.map(|p| (p.0 as f32 / 256.0, p.1 as f32 / 256.0));
        let full = area.abs() as f32 / 65536.0;
        let even = |v: [f32; 3]| {
            let (a, b) = (v[1] - v[0], v[2] - v[0]);
            (v[0], (a * (q[2].1 - q[0].1) - b * (q[1].1 - q[0].1)) / full, (b * (q[1].0 - q[0].0) - a * (q[2].0 - q[0].0)) / full)
        };
        let shaded = flat.is_none().then(|| {
            let colors: [_; 4] = std::array::from_fn(|n| even(t.map(|v| argb(v.color).to_le_bytes()[n] as f32)));
            let place = t[0].uv == t[1].uv && t[0].uv == t[2].uv;
            let (pw, ph) = (pic.w as f32, pic.h as f32);
            let texel = place.then(|| pic.look(t[0].uv.x * pw, t[0].uv.y * ph));
            (colors, texel, even(t.map(|v| v.uv.x * pw)), even(t.map(|v| v.uv.y * ph)))
        });

        for y in y0..y1 {
            // ---- from where to where
            let (mut x0, mut x1) = (self.clip[0] as i64, self.clip[2] as i64);
            for n in 0..3 {
                let (a, b) = (p[n], p[(n + 1) % 3]);
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let counts = dy < 0 || dy == 0 && dx > 0;
                // inside: rest - dy * 256 * x >= 0
                let rest = dx * (y as i64 * 256 + 128 - a.1) - dy * (128 - a.0) - i64::from(!counts);
                match dy.signum() {
                    -1 => x0 = x0.max((-rest).div_euclid(-dy * 256) + i64::from((-rest).rem_euclid(-dy * 256) != 0)),
                    1 => x1 = x1.min(rest.div_euclid(dy * 256) + 1),
                    _ if rest < 0 => x1 = x0,
                    _ => {}
                }
            }
            if x0 >= x1 {
                continue;
            }
            let row = self.row(y, x0 as i32, x1 as i32);
            match (flat, &shaded) {
                (Some(c), _) if c >> 24 == 255 => row.fill(c),
                (Some(c), _) => row.iter_mut().for_each(|p| over(p, c)),
                (None, Some((colors, texel, us, vs))) => {
                    let down = y as f32 + 0.5 - q[0].1;
                    for (n, p) in row.iter_mut().enumerate() {
                        let right = (x0 + n as i64) as f32 + 0.5 - q[0].0;
                        let v = |e: &(f32, f32, f32)| e.0 + e.1 * right + e.2 * down;
                        let c = u32::from_le_bytes(std::array::from_fn(|n| (v(&colors[n]) + 0.5).clamp(0.0, 255.0) as u8));
                        over(p, times(c, texel.unwrap_or_else(|| pic.look(v(us), v(vs)))));
                    }
                }
                _ => {}
            }
        }
    }
}

// ------------------------------------------------------------------ onto the screen: memory shared with the desktop

struct Nothing;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Nothing {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<WlBuffer, Arc<AtomicBool>> for Nothing {
    fn event(_: &mut Self, _: &WlBuffer, e: wl_buffer::Event, free: &Arc<AtomicBool>, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = e {
            free.store(true, Ordering::Release);
        }
    }
}
delegate_noop!(Nothing: ignore WlShm);
delegate_noop!(Nothing: ignore WlShmPool);

struct Sheet {
    map: memmap2::MmapMut,
    buffer: WlBuffer,
    free: Arc<AtomicBool>,
    has: Vec<Shows>,
}

/// How the picture gets onto the screen
enum Screen {
    Wayland(Memory),
    /// the older kind of desktop, or an app that needs it
    #[cfg(feature = "x11")]
    X11 { to: softbuffer::Surface<winit::event_loop::OwnedDisplayHandle, Arc<Window>>, has: Vec<Shows>, size: [usize; 2] },
}

impl Screen {
    fn new(el: &ActiveEventLoop, w: &Arc<Window>) -> Result<Self, Error> {
        match w.window_handle()?.as_raw() {
            RawWindowHandle::Wayland(_) => Ok(Screen::Wayland(Memory::new(w)?)),
            #[cfg(feature = "x11")]
            RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_) => {
                let of = softbuffer::Context::new(el.owned_display_handle()).map_err(|e| e.to_string())?;
                Ok(Screen::X11 { to: softbuffer::Surface::new(&of, w.clone()).map_err(|e| e.to_string())?, has: Vec::new(), size: [0, 0] })
            }
            _ => {
                let _ = el;
                Err("not for this desktop".into())
            }
        }
    }

    /// `again`: the desktop asked for it, it lost the last one
    fn show(&mut self, w: &Window, p: &Painter, pictures: &Pictures, again: bool) -> Result<(), Error> {
        let _ = again;
        match self {
            Screen::Wayland(s) => s.show(w, p, pictures),
            #[cfg(feature = "x11")]
            Screen::X11 { to, has, size } => {
                let side = |n: usize| std::num::NonZeroU32::new(n as u32).unwrap_or(std::num::NonZeroU32::MIN);
                if *size != p.size {
                    to.resize(side(p.size[0]), side(p.size[1])).map_err(|e| e.to_string())?;
                    has.clear();
                    *size = p.size;
                }
                if *has == p.shows && !again {
                    return Ok(());
                }
                let mut px = to.buffer_mut().map_err(|e| e.to_string())?;
                if px.age() != 1 {
                    has.clear();
                }
                p.paint(pictures, &mut px, has);
                // all of it: what was on the screen before can be lost there (minimized, covered)
                px.present().map_err(|e| e.to_string())?;
                Ok(())
            }
        }
    }

    /// Does the desktop say when the next picture is due?
    fn paced(&self) -> bool {
        matches!(self, Screen::Wayland(_))
    }
}

/// Left, top and width of what is different, row by row. `old` can be empty: everything is
fn differ(old: &[Shows], new: &[Shows], across: usize) -> impl Iterator<Item = [usize; 3]> {
    new.chunks(across).enumerate().filter_map(move |(n, row)| {
        let differs = |x: &usize| old.get(n * across + x) != Some(&row[*x]);
        let (a, b) = ((0..row.len()).find(differs)?, (0..row.len()).rfind(differs)?);
        Some([a * TILE, n * TILE, (b + 1 - a) * TILE])
    })
}

struct Memory {
    sheets: Vec<Sheet>,
    size: [usize; 2],
    /// what is on the screen now
    shown: Vec<Shows>,
    surface: WlSurface,
    shm: WlShm,
    queue: EventQueue<Nothing>,
    // last: everything above belongs to it
    _to: Connection,
}

type Error = Box<dyn std::error::Error>;

impl Memory {
    fn new(w: &Window) -> Result<Self, Error> {
        let (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(s)) = (w.display_handle()?.as_raw(), w.window_handle()?.as_raw()) else { return Err("only for Wayland".into()) };
        // both live as long as the window, and the window lives longer than this
        let to = Connection::from_backend(unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) });
        let surface = WlSurface::from_id(&to, unsafe { ObjectId::from_ptr(WlSurface::interface(), s.surface.as_ptr().cast()) }?)?;
        let (globals, queue) = registry_queue_init::<Nothing>(&to)?;
        let shm = globals.bind(&queue.handle(), 1..=1, ())?;
        Ok(Memory { sheets: Vec::new(), size: [0, 0], shown: Vec::new(), surface, shm, queue, _to: to })
    }

    fn show(&mut self, w: &Window, p: &Painter, pictures: &Pictures) -> Result<(), Error> {
        self.queue.dispatch_pending(&mut Nothing)?;
        let size = p.size;
        if self.size != size {
            self.sheets.drain(..).for_each(|s| s.buffer.destroy());
            self.size = size;
            self.shown.clear();
        }
        // asked before the drawing: then the desktop says when the next one is due, also when nothing is different
        w.pre_present_notify();
        if self.shown == p.shows {
            self.surface.commit();
            return Ok(self.queue.flush()?);
        }
        // the desktop may still read the last one
        if self.sheets.len() > 2 && !self.sheets.iter().any(|s| s.free.load(Ordering::Acquire)) {
            self.queue.roundtrip(&mut Nothing)?;
        }
        let n = match self.sheets.iter().position(|s| s.free.load(Ordering::Acquire)) {
            Some(n) => n,
            None => {
                let bytes = size[0] * size[1] * 4;
                let file = std::fs::File::from(rustix::fs::memfd_create("window", rustix::fs::MemfdFlags::CLOEXEC)?);
                file.set_len(bytes as u64)?;
                let map = unsafe { memmap2::MmapMut::map_mut(&file)? };
                let to = self.queue.handle();
                let pool = self.shm.create_pool(file.as_fd(), bytes as i32, &to, ());
                let free = Arc::new(AtomicBool::new(true));
                let buffer = pool.create_buffer(0, size[0] as i32, size[1] as i32, size[0] as i32 * 4, wl_shm::Format::Argb8888, &to, free.clone());
                pool.destroy();
                self.sheets.push(Sheet { map, buffer, free, has: Vec::new() });
                self.sheets.len() - 1
            }
        };
        let s = &mut self.sheets[n];
        // whole pages are always aligned for this
        let (_, px, _) = unsafe { s.map.align_to_mut::<u32>() };
        p.paint(pictures, px, &mut s.has);
        s.free.store(false, Ordering::Release);
        self.surface.attach(Some(&s.buffer), 0, 0);
        // the desktop only has to take over what is different
        for [x, y, wide] in differ(&self.shown, &p.shows, size[0].div_ceil(TILE)) {
            self.surface.damage_buffer(x as i32, y as i32, wide as i32, TILE as i32);
        }
        self.shown.clone_from(&p.shows);
        self.surface.commit();
        self.queue.flush()?;
        Ok(())
    }
}

// ------------------------------------------------------------------ the window

pub trait App {
    fn ui(&mut self, ui: &mut egui::Ui);
    /// Before each picture
    fn logic(&mut self, _: &Context) {}
    fn input(&mut self, _: &Context, _: &mut egui::RawInput) {}
    fn exit(&mut self) {}
    /// Does logic() do everything that has to go on while the window can't be seen? Otherwise ui() gets its turn then too
    fn hidden_is_enough(&self) -> bool {
        false
    }
    /// Where nothing is drawn
    fn back(&self, _: &Context) -> Color32 {
        Color32::TRANSPARENT
    }
}

thread_local!(static STARTS: RefCell<Vec<std::process::Command>> = const { RefCell::new(Vec::new()) });

/// Starts another program, whose window gets the keyboard: the desktop wants to know that a click in this window opened it.
/// Only for windows opened by `run`
pub fn start(c: std::process::Command) {
    STARTS.with_borrow_mut(|s| s.push(c));
}

fn go(mut c: std::process::Command, token: Option<String>) {
    if let Some(t) = token {
        c.env("XDG_ACTIVATION_TOKEN", t);
    }
    if let Ok(mut child) = c.spawn() {
        // so nothing stays behind when it ends
        std::thread::spawn(move || child.wait());
    }
}

/// "Draw again at this time", asked for by window .2 when its picture number .1 was drawn
struct Again(Instant, u64, ViewportId);

struct Open {
    painter: Painter,
    screen: Screen,
    input: egui_winit::State,
    info: egui::ViewportInfo,
    how: ViewportBuilder,
    // after the screen, which draws on it
    window: Arc<Window>,
}

/// The app's window, and the further ones it shows (Context::show_viewport_immediate)
#[derive(Default)]
struct Windows {
    all: HashMap<ViewportId, Open>,
    pictures: Pictures,
    /// let go when every window is drawn
    old: Vec<TextureId>,
    /// the desktop wants to have all pictures again
    again: bool,
    failed: Option<Error>,
}
type Shared = Rc<RefCell<Windows>>;

thread_local!(static LOOP: std::cell::Cell<Option<std::ptr::NonNull<ActiveEventLoop>>> = const { std::cell::Cell::new(None) });

impl Windows {
    fn open(&mut self, ctx: &Context, el: &ActiveEventLoop, id: ViewportId, how: ViewportBuilder) -> Result<(), Error> {
        let window = Arc::new(egui_winit::create_window(ctx, el, &how)?);
        let screen = Screen::new(el, &window)?;
        let input = egui_winit::State::new(ctx.clone(), id, el, Some(window.scale_factor() as f32), window.theme(), Some(4096));
        let mut info = egui::ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, ctx, &window, true);
        window.request_redraw();
        self.all.insert(id, Open { painter: Painter::default(), screen, input, info, how, window });
        Ok(())
    }

    /// What happened in this window since the last picture
    fn input(&mut self, ctx: &Context, id: ViewportId) -> egui::RawInput {
        let Some(o) = self.all.get_mut(&id) else { return egui::RawInput::default() };
        egui_winit::update_viewport_info(&mut o.info, ctx, &o.window, false);
        let mut now = o.input.take_egui_input(&o.window);
        for e in &mut now.events {
            // paste, as in every other program (the emoji picker presses it)
            if let egui::Event::Key { key: egui::Key::Insert, pressed: true, modifiers, .. } = e && modifiers.shift_only() && let Some(t) = o.input.clipboard_text() {
                *e = egui::Event::Paste(t.replace("\r\n", "\n"));
            }
        }
        // one clock for all
        now.time = Some(ctx.time().max(now.time.unwrap_or(0.0)));
        now.viewports = self.all.iter().map(|(id, o)| (*id, o.info.clone())).collect();
        now
    }

    /// Shows it
    fn done(&mut self, ctx: &Context, id: ViewportId, mut out: egui::FullOutput, back: Color32) -> Result<(), Error> {
        for (id, all) in out.textures_delta.set.drain() {
            all.iter().for_each(|d| self.pictures.set(id, d));
        }
        self.old.extend(out.textures_delta.free.drain());
        if let Some(o) = self.all.get_mut(&id) {
            o.info.events.clear();
            o.input.handle_platform_output(&o.window, out.platform_output);
            let all = ctx.tessellate(out.shapes, out.pixels_per_point);
            let size: [u32; 2] = o.window.inner_size().into();
            o.painter.back = argb(back);
            o.painter.sort(&self.pictures, size.map(|n| n.max(1) as usize), out.pixels_per_point, &all);
            o.screen.show(&o.window, &o.painter, &self.pictures, self.again)?;
        }
        for (id, v) in out.viewport_output {
            self.wishes(ctx, id, v.commands);
        }
        Ok(())
    }

    /// What the program wants of a window
    fn wishes(&mut self, ctx: &Context, id: ViewportId, commands: Vec<ViewportCommand>) {
        let Some(o) = self.all.get_mut(&id) else { return };
        let mut asked = Vec::new();
        egui_winit::process_viewport_commands(ctx, &mut o.info, commands, &o.window, &mut asked);
        for a in asked {
            let event = match a {
                ActionRequested::Cut => egui::Event::Cut,
                ActionRequested::Copy => egui::Event::Copy,
                ActionRequested::Paste => match (o.input.clipboard_text(), o.input.clipboard_image()) {
                    (Some(t), _) if !t.is_empty() => egui::Event::Paste(t.replace("\r\n", "\n")),
                    (None, Some(i)) => egui::Event::PasteImage(Arc::new(i)),
                    _ => continue,
                },
                _ => continue,
            };
            o.input.egui_input_mut().events.push(event);
            ctx.request_repaint();
        }
        if o.info.close_requested() {
            ctx.request_repaint();
        }
    }
}

/// A further window, drawn in the middle of the app's own picture
fn further(ctx: &Context, w: &Shared, v: egui::ImmediateViewport) {
    let egui::ImmediateViewport { ids, builder, mut viewport_ui_cb } = v;
    let ready = {
        let mut w = w.borrow_mut();
        match (w.all.get_mut(&ids.this), LOOP.get()) {
            (Some(o), _) => {
                let (commands, _) = o.how.patch(builder);
                w.wishes(ctx, ids.this, commands);
                Ok(())
            }
            // it is there while the app draws (Run::draw)
            (None, Some(el)) => w.open(ctx, unsafe { el.as_ref() }, ids.this, builder),
            (None, None) => Ok(()),
        }
    };
    if let Err(e) = ready {
        w.borrow_mut().failed = Some(e);
        return;
    }
    let now = w.borrow_mut().input(ctx, ids.this);
    let out = ctx.run_ui(now, |ui| viewport_ui_cb(ui));
    let r = w.borrow_mut().done(ctx, ids.this, out, Color32::TRANSPARENT);
    if let Err(e) = r {
        w.borrow_mut().failed = Some(e);
    }
}

struct Run<A, F> {
    ctx: Context,
    how: ViewportBuilder,
    make: Option<F>,
    app: Option<A>,
    windows: Shared,
    next: Option<Instant>,
    last: Instant,
    drawn: Instant,
    /// the desktop has asked for a next picture before. One that never does hides nothing, it just never asks
    asks: bool,
    /// somebody clicked or typed since the last picture: whatever the desktop asks for, the window is there
    used: bool,
    /// the next picture is our own wish
    asked: bool,
    /// the desktop asks for no picture while a window is hidden: at this time the app gets its turn anyway
    late: Option<Instant>,
    /// what happened meanwhile
    kept: Option<egui::RawInput>,
    failed: Option<Error>,
}

/// So long may a picture that is wanted take
const LATE: Duration = Duration::from_millis(100);

impl<A: App, F: FnOnce(&Context, &Window) -> Result<A, Error>> Run<A, F> {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<(), Error> {
        let mut w = self.windows.borrow_mut();
        w.open(&self.ctx, el, ViewportId::ROOT, self.how.clone())?;
        self.app = self.make.take().map(|m| m(&self.ctx, &w.all[&ViewportId::ROOT].window)).transpose()?;
        let to = self.windows.clone();
        Context::set_immediate_viewport_renderer(move |ctx, v| further(ctx, &to, v));
        Ok(())
    }

    fn draw(&mut self, el: &ActiveEventLoop) -> Result<(), Error> {
        let Some(app) = &mut self.app else { return Ok(()) };
        (self.next, self.late, self.last, self.used) = (None, None, Instant::now(), false);
        let mut now = self.windows.borrow_mut().input(&self.ctx, ViewportId::ROOT);
        if let Some(mut k) = self.kept.take() {
            k.append(now);
            now = k;
        }
        app.input(&self.ctx, &mut now);
        let closing = now.viewport().close_requested();
        LOOP.set(Some(std::ptr::NonNull::from(el)));
        let out = self.ctx.run_ui(now, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        LOOP.set(None);
        let mut w = self.windows.borrow_mut();
        if closing && out.viewport_output.get(&ViewportId::ROOT).is_none_or(|v| !v.commands.contains(&ViewportCommand::CancelClose)) {
            let mut out = out;
            out.textures_delta.clear();
            el.exit();
            return Ok(());
        }
        w.all.retain(|id, _| out.viewport_output.contains_key(id));
        let back = app.back(&self.ctx);
        w.done(&self.ctx, ViewportId::ROOT, out, back)?;
        let old = std::mem::take(&mut w.old);
        old.into_iter().for_each(|id| w.pictures.free(id));
        if let Some(e) = w.failed.take() {
            return Err(e);
        }
        if let Some(o) = w.all.get(&ViewportId::ROOT) && STARTS.with_borrow(|s| !s.is_empty()) && o.window.request_activation_token().is_err() {
            STARTS.take().into_iter().for_each(|c| go(c, None));
        }
        Ok(())
    }

    /// Hidden: only what the app does without a window
    fn hidden(&mut self, el: &ActiveEventLoop) {
        let Some(app) = &mut self.app else { return };
        self.last = Instant::now();
        let mut w = self.windows.borrow_mut();
        let mut now = w.input(&self.ctx, ViewportId::ROOT);
        drop(w);
        if let Some(mut k) = self.kept.take() {
            k.append(now);
            now = k;
        }
        let closing = now.viewport().close_requested();
        let out = self.ctx.run_logic(&now, |ctx| app.logic(ctx));
        self.kept = Some(now);
        w = self.windows.borrow_mut();
        if closing && out.viewport_commands.get(&ViewportId::ROOT).is_none_or(|c| !c.contains(&ViewportCommand::CancelClose)) {
            return el.exit();
        }
        if let Some(o) = w.all.get_mut(&ViewportId::ROOT) {
            o.info.events.clear();
            o.input.handle_platform_output(&o.window, out.platform_output);
        }
        for (id, c) in out.viewport_commands {
            w.wishes(&self.ctx, id, c);
        }
    }

    fn check(&mut self, el: &ActiveEventLoop, r: Result<(), Error>) {
        if let Err(e) = r {
            self.failed = Some(e);
            el.exit();
        }
    }

    fn redraw(&mut self) {
        if let Some(o) = self.windows.borrow().all.get(&ViewportId::ROOT) {
            if o.window.is_minimized() == Some(true) || o.window.is_visible() == Some(false) {
                // nothing to draw, ten times a second is enough for the rest
                let due = self.last + Duration::from_millis(100);
                *(if due > Instant::now() { &mut self.next } else { &mut self.late }) = Some(due);
                return;
            }
            if !o.screen.paced() {
                // not more often than the screen can show it
                let rate = o.window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).unwrap_or(60_000).max(1000);
                let due = self.last + Duration::from_micros(1_000_000_000 / rate as u64);
                if due > Instant::now() {
                    self.next = Some(due);
                    return;
                }
            }
            self.asked = true;
        }
        // any of them can be the one that is not covered
        self.windows.borrow().all.values().for_each(|o| o.window.request_redraw());
        self.late.get_or_insert(Instant::now() + LATE);
    }
}

impl<A: App, F: FnOnce(&Context, &Window) -> Result<A, Error>> ApplicationHandler<Again> for Run<A, F> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.app.is_none() {
            let r = self.start(el);
            self.check(el, r);
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, Again(when, nr, of): Again) {
        // an older wish was answered by a picture since then
        let now = self.ctx.cumulative_pass_nr_for(of);
        if now == nr || now == nr + 1 {
            self.next = Some(self.next.map_or(when, |n| n.min(when)));
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, e: WindowEvent) {
        match &e {
            // the further windows are drawn together with the app's own: one picture answers all of them
            WindowEvent::RedrawRequested if !self.asked && self.drawn.elapsed() < Duration::from_millis(3) => return,
            WindowEvent::RedrawRequested => {
                self.windows.borrow_mut().again = !std::mem::take(&mut self.asked);
                self.asks |= self.ctx.cumulative_pass_nr() > 0;
                let r = self.draw(el);
                self.drawn = Instant::now();
                return self.check(el, r);
            }
            WindowEvent::ActivationTokenDone { token, .. } => {
                let token = token.clone().into_raw();
                return STARTS.take().into_iter().for_each(|c| go(c, Some(token.clone())));
            }
            _ => {}
        }
        let mut w = self.windows.borrow_mut();
        let Some((which, o)) = w.all.iter_mut().find(|(_, o)| o.window.id() == id) else { return };
        match &e {
            WindowEvent::CloseRequested => o.info.events.push(egui::ViewportEvent::Close),
            WindowEvent::Destroyed if *which == ViewportId::ROOT => return el.exit(),
            WindowEvent::Destroyed => return,
            WindowEvent::Resized(_) => o.window.request_redraw(),
            _ => {}
        }
        if o.input.on_window_event(&o.window, &e).repaint || matches!(e, WindowEvent::CloseRequested) {
            o.window.request_redraw();
            self.asked = true;
            self.used |= matches!(e, WindowEvent::KeyboardInput { .. } | WindowEvent::Ime(_) | WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } | WindowEvent::CursorMoved { .. } | WindowEvent::Focused(true));
            self.late.get_or_insert(Instant::now() + LATE);
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        if self.next.is_some_and(|t| t <= now) {
            self.next = None;
            self.redraw();
        }
        if self.late.is_some_and(|t| t <= now) {
            self.late = None;
            // A desktop that has asked before and now doesn't has hidden the window: what the app does without one is enough then. With
            // further windows, or when its own one is only there to keep it going, the app needs its whole turn as well
            let w = self.windows.borrow();
            let whole = self.used || !self.asks || !self.app.as_ref().is_some_and(App::hidden_is_enough) || w.all.len() > 1 || w.all.get(&ViewportId::ROOT).is_some_and(|o| o.window.inner_size().width.max(o.window.inner_size().height) < 9);
            drop(w);
            if whole {
                let r = self.draw(el);
                self.check(el, r);
            } else {
                self.hidden(el);
            }
        }
        el.set_control_flow([self.next, self.late].into_iter().flatten().min().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(mut a) = self.app.take() {
            a.exit();
        }
        // while the connection to the desktop is still there
        self.windows.borrow_mut().all.clear();
    }
}

/// Opens the window and stays until it is closed
pub fn run<A: App>(how: ViewportBuilder, make: impl FnOnce(&Context, &Window) -> Result<A, Error>) -> Result<(), Error> {
    run_on(false, how, make)
}

/// `x11`: on the older kind of desktop even when there is a Wayland one (there a window can hide and come back)
pub fn run_on<A: App>(x11: bool, how: ViewportBuilder, make: impl FnOnce(&Context, &Window) -> Result<A, Error>) -> Result<(), Error> {
    let mut b = EventLoop::<Again>::with_user_event();
    #[cfg(feature = "x11")]
    if x11 {
        use winit::platform::x11::EventLoopBuilderExtX11;
        b.with_x11();
    }
    let _ = x11;
    let el = b.build()?;
    let ctx = Context::default();
    ctx.set_embed_viewports(false);
    let to = std::sync::Mutex::new(el.create_proxy());
    ctx.set_request_repaint_callback(move |i| {
        if let (Some(when), Ok(to)) = (Instant::now().checked_add(i.delay), to.lock()) {
            let _ = to.send_event(Again(when, i.current_cumulative_pass_nr, i.viewport_id));
        }
    });
    let mut r = Run { ctx, how, make: Some(make), app: None, windows: Shared::default(), next: None, last: Instant::now(), drawn: Instant::now(), asks: false, used: false, asked: false, late: None, kept: None, failed: None };
    el.run_app(&mut r)?;
    r.failed.map_or(Ok(()), Err)
}

/// A font file, looked into instead of loaded: only the parts that are really used take memory, and they are shared with every other
/// program that uses it. It stays as long as the program runs; an update of the font puts a new file next to it and changes nothing here
pub fn font(file: &std::path::Path) -> Option<egui::FontData> {
    let map = unsafe { memmap2::Mmap::map(&std::fs::File::open(file).ok()?) }.ok()?;
    Some(egui::FontData::from_static(Box::leak(Box::new(map))))
}

/// One picture of it without any window, for tests
pub fn picture<A: App>(size: [usize; 2], scale: f32, make: impl FnOnce(&Context) -> A, frames: usize) -> Vec<u32> {
    let ctx = Context::default();
    let mut app = make(&ctx);
    let (mut painter, mut pictures) = (Painter::default(), Pictures::default());
    let (mut px, mut has) = (vec![0; size[0] * size[1]], Vec::new());
    for _ in 0..frames {
        let mut now = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0] as f32, size[1] as f32) / scale)), focused: true, ..Default::default() };
        now.viewports.entry(ViewportId::ROOT).or_default().native_pixels_per_point = Some(scale);
        let mut out = ctx.run_ui(now, |ui| app.ui(ui));
        out.textures_delta.set.drain().for_each(|(id, all)| all.iter().for_each(|d| pictures.set(id, d)));
        out.textures_delta.free.drain().for_each(|id| pictures.free(id));
        let all = ctx.tessellate(out.shapes, out.pixels_per_point);
        painter.sort(&pictures, size, out.pixels_per_point, &all);
        painter.paint(&pictures, &mut px, &mut has);
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Stroke, pos2, vec2};

    fn mesh(m: egui::Mesh, clip: Rect) -> ClippedPrimitive {
        ClippedPrimitive { clip_rect: clip, primitive: Primitive::Mesh(m) }
    }

    fn white() -> Pictures {
        let mut p = Pictures::default();
        p.set(TextureId::default(), &egui::epaint::ImageDelta::full(egui::ColorImage::filled([4, 4], Color32::WHITE), TextureOptions::LINEAR));
        p
    }

    /// Many random triangles around one point: together they cover every pixel once, never twice, never not at all
    #[test]
    fn neighbours_share_no_pixel() {
        let half = Color32::from_rgba_premultiplied(100, 50, 0, 100);
        for n in 3..40u32 {
            let size = [300, 200];
            let middle = pos2(150.3 + n as f32 / 7.0, 99.9 - n as f32 / 3.0);
            // around the edge of the screen and a bit further
            let around = |i: u32| middle + 900.0 * egui::Vec2::angled((i % n) as f32 / n as f32 * std::f32::consts::TAU);
            let mut m = egui::Mesh::default();
            for i in 0..n {
                let from = m.vertices.len() as u32;
                [middle, around(i), around(i + 1)].into_iter().for_each(|p| m.colored_vertex(p, half));
                m.add_triangle(from, from + 1 + i % 2, from + 2 - i % 2);
            }
            let (w, mut p) = (white(), Painter::default());
            let (mut px, mut has) = (vec![7; size[0] * size[1]], vec![]);
            p.sort(&w, size, 1.0, &[mesh(m, Rect::EVERYTHING)]);
            p.paint(&w, &mut px, &mut has);
            assert!(px.iter().all(|c| *c == argb(half)), "{n}");
        }
    }

    /// Drawing only what changed gives the same picture as drawing everything
    #[test]
    fn only_what_changed() {
        let ctx = Context::default();
        let (mut w, mut p, size, scale) = (Pictures::default(), Painter::default(), [500, 390], 1.25);
        let (mut px, mut has) = (vec![0; size[0] * size[1]], vec![]);
        for n in 0..60 {
            let now = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 312.0))), time: Some(n as f64 / 60.0), ..Default::default() };
            let mut out = ctx.run_ui(now, |ui| {
                let d = ui.painter();
                d.rect_filled(Rect::from_min_size(pos2(20.0, 20.0), vec2(300.0, 200.0)), 12.0, Color32::from_gray(40));
                d.circle(pos2(40.0 + n as f32 * 5.3, 120.0 + (n as f32).sin() * 60.0), 20.0 + (n % 7) as f32, Color32::from_rgba_unmultiplied(255, 120, 0, 120), Stroke::new(1.5, Color32::WHITE));
                d.line_segment([pos2(0.0, n as f32 * 4.0), pos2(400.0, 300.0 - n as f32 * 3.0)], Stroke::new(2.0, Color32::LIGHT_BLUE));
                if n % 10 > 4 {
                    d.rect_filled(Rect::from_min_size(pos2(0.0, 0.0), vec2(n as f32 * 7.0, 90.0)), 0.0, Color32::DARK_GREEN);
                }
            });
            out.textures_delta.set.drain().for_each(|(id, all)| all.iter().for_each(|d| w.set(id, d)));
            out.textures_delta.free.clear();
            let all = ctx.tessellate(out.shapes, scale);
            p.sort(&w, size, scale, &all);
            p.paint(&w, &mut px, &mut has);
            let (mut fresh, mut none) = (vec![9; px.len()], vec![]);
            p.paint(&w, &mut fresh, &mut none);
            assert!(px == fresh, "picture {n}");
        }
        assert!(px.iter().any(|c| c >> 24 == 255) && px.contains(&0));
    }

    #[test]
    fn colors() {
        for (old, new) in [(0xFF80_4020u32, 0x8040_2010u32), (0, 0xFF01_0203), (0xFFFF_FFFF, 0x0000_0000), (0xFFFF_FFFF, 0x7F7F_7F7F), (0xFFF0_F0F0, 0x0030_3030)] {
            let mut is = old;
            over(&mut is, new);
            let should: [u8; 4] = std::array::from_fn(|n| ((old >> (n * 8) & 255) as f32 * (255 - (new >> 24)) as f32 / 255.0 + (new >> (n * 8) & 255) as f32).round().min(255.0) as u8);
            assert_eq!(is.to_le_bytes(), should, "{old:x} {new:x}");
        }
        for a in (0..=255u32).step_by(5) {
            for b in 0..=255u32 {
                assert_eq!(scale(a * 0x0101_0101, b), ((a * b) as f32 / 255.0).round() as u32 * 0x0101_0101);
            }
        }
    }
}
