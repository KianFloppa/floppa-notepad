//! A window for egui that the processor draws alone. A small window needs no graphics card, and only loading its driver takes
//! more memory than everything else in here together. Colors are mixed exactly like egui's own drawing on the graphics card does it.
use egui::{ClippedPrimitive, Color32, Context, TextureId, TextureOptions, ViewportBuilder, ViewportCommand, ViewportId, epaint::{ImageData, Primitive, Vertex}};
use egui_winit::ActionRequested;
use std::collections::HashMap;
use std::os::fd::AsFd;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::Instant;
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

#[derive(Default)]
pub struct Painter {
    pictures: HashMap<TextureId, (Picture, u64)>,
    changes: u64,
    parts: Vec<Part>,
    tiles: Vec<Vec<u32>>,
    shows: Vec<Shows>,
    size: [usize; 2],
}

impl Painter {
    pub fn set(&mut self, id: TextureId, d: &egui::epaint::ImageDelta) {
        let ImageData::Color(i) = &d.image;
        let [w, h] = i.resolution();
        let mut px = i.pixels().iter().map(|c| argb(*c));
        self.changes += 1;
        match (d.pos, self.pictures.get_mut(&id)) {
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
            _ => drop(self.pictures.insert(id, (Picture { w, h, px: px.collect(), smooth: d.options.magnification == TextureOptions::LINEAR.magnification }, self.changes))),
        }
    }

    pub fn free(&mut self, id: TextureId) {
        self.pictures.remove(&id);
    }

    /// Sorts everything into the tiles
    pub fn sort(&mut self, size: [usize; 2], scale: f32, all: &[ClippedPrimitive]) {
        let across = size[0].div_ceil(TILE);
        self.size = size;
        self.parts.clear();
        self.tiles.iter_mut().for_each(Vec::clear);
        self.tiles.resize_with(across * size[1].div_ceil(TILE), Vec::new);
        self.shows.clear();
        self.shows.resize(self.tiles.len(), 1);
        for p in all {
            let Primitive::Mesh(m) = &p.primitive else { continue };
            let Some((pic, change)) = self.pictures.get(&m.texture_id) else { continue };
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
                        shows[i] = mix(shows[i], h);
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
    pub fn paint(&self, px: &mut [u32], has: &mut Vec<Shows>) {
        let across = self.size[0].div_ceil(TILE);
        has.resize(self.shows.len(), 0);
        let old = std::mem::replace(has, self.shows.clone());
        let todo: usize = old.iter().zip(&self.shows).filter(|(a, b)| a != b).count();
        let rows = px.chunks_mut(self.size[0] * TILE).enumerate().filter(|(n, _)| old[n * across..][..across] != self.shows[n * across..][..across]);
        let row = |(n, px): (usize, &mut [u32])| {
            for t in n * across..(n + 1) * across {
                if old[t] != self.shows[t] {
                    self.tile(px, n, t - n * across, &self.tiles[t]);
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

    fn tile(&self, px: &mut [u32], ty: usize, tx: usize, parts: &[u32]) {
        let (x0, y0) = ((tx * TILE) as i32, (ty * TILE) as i32);
        let (x1, y1) = ((x0 + TILE as i32).min(self.size[0] as i32), (y0 + TILE as i32).min(self.size[1] as i32));
        let mut c = Canvas { px, w: self.size[0], top: y0, clip: [0; 4] };
        for y in y0..y1 {
            c.row(y, x0, x1).fill(0);
        }
        for p in parts {
            let p = &self.parts[*p as usize];
            let Some((pic, _)) = self.pictures.get(&p.picture) else { continue };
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

struct Screen {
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

impl Screen {
    fn new(w: &Window) -> Result<Self, Error> {
        let (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(s)) = (w.display_handle()?.as_raw(), w.window_handle()?.as_raw()) else { return Err("only for Wayland".into()) };
        // both live as long as the window, and the window lives longer than this
        let to = Connection::from_backend(unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) });
        let surface = WlSurface::from_id(&to, unsafe { ObjectId::from_ptr(WlSurface::interface(), s.surface.as_ptr().cast()) }?)?;
        let (globals, queue) = registry_queue_init::<Nothing>(&to)?;
        let shm = globals.bind(&queue.handle(), 1..=1, ())?;
        Ok(Screen { sheets: Vec::new(), size: [0, 0], shown: Vec::new(), surface, shm, queue, _to: to })
    }

    fn show(&mut self, w: &Window, p: &Painter) -> Result<(), Error> {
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
        p.paint(px, &mut s.has);
        s.free.store(false, Ordering::Release);
        self.surface.attach(Some(&s.buffer), 0, 0);
        // the desktop only has to take over what is different
        self.shown.resize(p.shows.len(), 0);
        let across = size[0].div_ceil(TILE);
        for (n, (old, new)) in self.shown.chunks(across).zip(p.shows.chunks(across)).enumerate() {
            let differs = |x: &usize| old[*x] != new[*x];
            if let (Some(a), Some(b)) = ((0..across).find(differs), (0..across).rfind(differs)) {
                self.surface.damage_buffer((a * TILE) as i32, (n * TILE) as i32, ((b + 1 - a) * TILE) as i32, TILE as i32);
            }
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
}

thread_local!(static STARTS: std::cell::RefCell<Vec<std::process::Command>> = const { std::cell::RefCell::new(Vec::new()) });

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

/// "Draw again at this time", asked for when picture number .1 was drawn
struct Again(Instant, u64);

struct Open {
    painter: Painter,
    screen: Screen,
    input: egui_winit::State,
    info: egui::ViewportInfo,
    // after the screen, which draws on it
    window: Window,
}

struct Run<A, F> {
    ctx: Context,
    how: ViewportBuilder,
    make: Option<F>,
    app: Option<A>,
    open: Option<Open>,
    next: Option<Instant>,
    failed: Option<Error>,
}

impl<A: App, F: FnOnce(&Context, &Window) -> Result<A, Error>> Run<A, F> {
    fn start(&mut self, el: &ActiveEventLoop) -> Result<(), Error> {
        let window = egui_winit::create_window(&self.ctx, el, &self.how)?;
        let screen = Screen::new(&window)?;
        let mut input = egui_winit::State::new(self.ctx.clone(), ViewportId::ROOT, el, Some(window.scale_factor() as f32), window.theme(), Some(4096));
        let mut info = egui::ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &self.ctx, &window, true);
        input.egui_input_mut().viewports.insert(ViewportId::ROOT, info.clone());
        self.app = self.make.take().map(|m| m(&self.ctx, &window)).transpose()?;
        window.request_redraw();
        self.open = Some(Open { painter: Painter::default(), screen, input, info, window });
        Ok(())
    }

    fn draw(&mut self, el: &ActiveEventLoop) -> Result<(), Error> {
        let (Some(o), Some(app)) = (&mut self.open, &mut self.app) else { return Ok(()) };
        self.next = None;
        egui_winit::update_viewport_info(&mut o.info, &self.ctx, &o.window, false);
        let size: [u32; 2] = o.window.inner_size().into();
        let size = size.map(|n| n.max(1) as usize);
        let mut now = o.input.take_egui_input(&o.window);
        now.viewports.insert(ViewportId::ROOT, o.info.clone());
        for e in &mut now.events {
            // paste, as in every other program (the emoji picker presses it)
            if let egui::Event::Key { key: egui::Key::Insert, pressed: true, modifiers, .. } = e && modifiers.shift_only() && let Some(t) = o.input.clipboard_text() {
                *e = egui::Event::Paste(t.replace("\r\n", "\n"));
            }
        }
        app.input(&self.ctx, &mut now);
        let mut out = self.ctx.run_ui(now, |ui| {
            app.logic(ui.ctx());
            app.ui(ui);
        });
        let closing = o.info.close_requested();
        o.info.events.clear();
        o.input.handle_platform_output(&o.window, out.platform_output);
        for (id, all) in out.textures_delta.set.drain() {
            all.iter().for_each(|d| o.painter.set(id, d));
        }
        let old: Vec<_> = out.textures_delta.free.drain().collect();
        let commands = out.viewport_output.remove(&ViewportId::ROOT).map(|v| v.commands).unwrap_or_default();
        if closing && !commands.contains(&ViewportCommand::CancelClose) {
            el.exit();
            return Ok(());
        }
        let all = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        o.painter.sort(size, out.pixels_per_point, &all);
        o.screen.show(&o.window, &o.painter)?;
        old.into_iter().for_each(|id| o.painter.free(id));
        // ---- what the program wants of its window
        let mut asked = Vec::new();
        egui_winit::process_viewport_commands(&self.ctx, &mut o.info, commands, &o.window, &mut asked);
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
            self.ctx.request_repaint();
        }
        if o.info.close_requested() {
            self.ctx.request_repaint();
        }
        if STARTS.with_borrow(|s| !s.is_empty()) && o.window.request_activation_token().is_err() {
            STARTS.take().into_iter().for_each(|c| go(c, None));
        }
        Ok(())
    }

    fn check(&mut self, el: &ActiveEventLoop, r: Result<(), Error>) {
        if let Err(e) = r {
            self.failed = Some(e);
            el.exit();
        }
    }
}

impl<A: App, F: FnOnce(&Context, &Window) -> Result<A, Error>> ApplicationHandler<Again> for Run<A, F> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.open.is_none() {
            let r = self.start(el);
            self.check(el, r);
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, Again(when, nr): Again) {
        // an older wish was answered by a picture since then
        let now = self.ctx.cumulative_pass_nr();
        if now == nr || now == nr + 1 {
            self.next = Some(self.next.map_or(when, |n| n.min(when)));
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        let Some(o) = &mut self.open else { return };
        match &e {
            WindowEvent::RedrawRequested => {
                let r = self.draw(el);
                return self.check(el, r);
            }
            WindowEvent::CloseRequested => {
                o.info.events.push(egui::ViewportEvent::Close);
                return o.window.request_redraw();
            }
            WindowEvent::ActivationTokenDone { token, .. } => {
                let token = token.clone().into_raw();
                return STARTS.take().into_iter().for_each(|c| go(c, Some(token.clone())));
            }
            WindowEvent::Destroyed => return el.exit(),
            WindowEvent::Resized(_) => o.window.request_redraw(),
            _ => {}
        }
        if o.input.on_window_event(&o.window, &e).repaint {
            o.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.next.is_some_and(|t| t <= Instant::now()) {
            self.next = None;
            if let Some(o) = &self.open {
                o.window.request_redraw();
            }
        }
        el.set_control_flow(self.next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Some(a) = &mut self.app {
            a.exit();
        }
    }
}

/// Opens the window and stays until it is closed
pub fn run<A: App>(how: ViewportBuilder, make: impl FnOnce(&Context, &Window) -> Result<A, Error>) -> Result<(), Error> {
    let el = EventLoop::<Again>::with_user_event().build()?;
    let ctx = Context::default();
    ctx.set_embed_viewports(true);
    let to = std::sync::Mutex::new(el.create_proxy());
    ctx.set_request_repaint_callback(move |i| {
        if let (Some(when), Ok(to)) = (Instant::now().checked_add(i.delay), to.lock()) {
            let _ = to.send_event(Again(when, i.current_cumulative_pass_nr));
        }
    });
    let mut r = Run { ctx, how, make: Some(make), app: None, open: None, next: None, failed: None };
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
    let mut painter = Painter::default();
    let (mut px, mut has) = (vec![0; size[0] * size[1]], Vec::new());
    for _ in 0..frames {
        let mut now = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0] as f32, size[1] as f32) / scale)), focused: true, ..Default::default() };
        now.viewports.entry(ViewportId::ROOT).or_default().native_pixels_per_point = Some(scale);
        let mut out = ctx.run_ui(now, |ui| app.ui(ui));
        out.textures_delta.set.drain().for_each(|(id, all)| all.iter().for_each(|d| painter.set(id, d)));
        out.textures_delta.free.drain().for_each(|id| painter.free(id));
        let all = ctx.tessellate(out.shapes, out.pixels_per_point);
        painter.sort(size, out.pixels_per_point, &all);
        painter.paint(&mut px, &mut has);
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

    fn white() -> Painter {
        let mut p = Painter::default();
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
            let mut p = white();
            let (mut px, mut has) = (vec![7; size[0] * size[1]], vec![]);
            p.sort(size, 1.0, &[mesh(m, Rect::EVERYTHING)]);
            p.paint(&mut px, &mut has);
            assert!(px.iter().all(|c| *c == argb(half)), "{n}");
        }
    }

    /// Drawing only what changed gives the same picture as drawing everything
    #[test]
    fn only_what_changed() {
        let ctx = Context::default();
        let (mut p, size, scale) = (Painter::default(), [500, 390], 1.25);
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
            out.textures_delta.set.drain().for_each(|(id, all)| all.iter().for_each(|d| p.set(id, d)));
            out.textures_delta.free.clear();
            let all = ctx.tessellate(out.shapes, scale);
            p.sort(size, scale, &all);
            p.paint(&mut px, &mut has);
            let (mut fresh, mut none) = (vec![9; px.len()], vec![]);
            p.paint(&mut fresh, &mut none);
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
