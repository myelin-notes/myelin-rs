use std::{
    collections::{HashMap, HashSet},
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use editor::textures::Raster;
use gpui::{App, AppContext, Context, Entity, Global, RenderImage, Task};
use image::{ImageEncoder, RgbaImage, codecs::png};

/// Decoded images kept for the UI.
const BUDGET: usize = 32 << 20;

#[derive(Default)]
struct Tickets {
    latest: HashMap<String, u64>,
    /// Deleted notes, which no render may write back.
    gone: HashSet<String>,
    next: u64,
}

/// A local, never synced PNG per note id; safe to use from any thread. One directory serves every repository, as ids are
/// random and a copy of a repository is the same notes.
pub struct Files {
    dir: PathBuf,
    tickets: Mutex<Tickets>,
}

impl Files {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            tickets: Mutex::default(),
        }
    }

    /// `None` for an id that could name anything but a file of its own; ids can arrive by sync.
    pub fn path(&self, id: &str) -> Option<PathBuf> {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        (!id.is_empty() && id.len() <= 128 && id.chars().all(plain))
            .then(|| self.dir.join(format!("{id}.png")))
    }

    /// Claims the next write of `id`'s thumbnail, superseding earlier claims; `None` once deleted.
    pub fn claim(&self, id: &str) -> Option<u64> {
        self.path(id)?;
        let mut t = self.tickets.lock().unwrap();
        if t.gone.contains(id) {
            return None;
        }
        t.next += 1;
        let ticket = t.next;
        t.latest.insert(id.to_owned(), ticket);
        Some(ticket)
    }

    pub fn current(&self, id: &str, ticket: u64) -> bool {
        self.tickets.lock().unwrap().latest.get(id) == Some(&ticket)
    }

    /// Stores `png` if `ticket` still holds; atomic, but not synced to disk, as this is only a cache.
    pub fn write(&self, id: &str, ticket: u64, png: &[u8]) -> io::Result<bool> {
        let Some(path) = self.path(id) else {
            return Ok(false);
        };
        std::fs::create_dir_all(&self.dir)?;
        let temp = self.dir.join(format!("{id}.{ticket}.tmp"));
        std::fs::write(&temp, png)?;
        // Held across the rename, so a delete either stops it or removes what it wrote.
        let t = self.tickets.lock().unwrap();
        if t.latest.get(id) != Some(&ticket) {
            drop(t);
            std::fs::remove_file(temp)?;
            return Ok(false);
        }
        std::fs::rename(temp, path)?;
        Ok(true)
    }

    pub fn remove<I: AsRef<str>>(&self, ids: &[I]) {
        {
            let mut t = self.tickets.lock().unwrap();
            for id in ids {
                t.latest.remove(id.as_ref());
                t.gone.insert(id.as_ref().to_owned());
            }
        }
        for path in ids.iter().filter_map(|id| self.path(id.as_ref())) {
            if let Err(e) = std::fs::remove_file(path)
                && e.kind() != io::ErrorKind::NotFound
            {
                log::warn!("a thumbnail was not removed: {e}");
            }
        }
    }

    /// For notes a sync brought back.
    pub fn restore<'a>(&self, ids: impl IntoIterator<Item = &'a str>) {
        let mut t = self.tickets.lock().unwrap();
        for id in ids {
            t.gone.remove(id);
        }
    }
}

struct Entry<V> {
    value: V,
    bytes: usize,
    used: u64,
    pass: u64,
}

/// Least recently used, by bytes. What the latest pass of the UI asked for stays even over budget: evicting what is on
/// screen would decode it again at once, forever.
pub struct Lru<V> {
    entries: HashMap<String, Entry<V>>,
    budget: usize,
    bytes: usize,
    clock: u64,
    pass: u64,
}

impl<V> Lru<V> {
    pub fn new(budget: usize) -> Self {
        Self {
            entries: HashMap::new(),
            budget,
            bytes: 0,
            clock: 0,
            pass: 1,
        }
    }

    pub fn get(&mut self, id: &str) -> Option<&V> {
        let e = self.entries.get_mut(id)?;
        self.clock += 1;
        (e.used, e.pass) = (self.clock, self.pass);
        Some(&e.value)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }

    /// Ends a pass: what it touched is on screen until the next one ends.
    pub fn end_pass(&mut self) {
        self.pass += 1;
    }

    /// Returns what this pushed out, including any value it replaced.
    pub fn insert(&mut self, id: &str, value: V, bytes: usize) -> Vec<V> {
        let mut out: Vec<V> = self.remove(id).into_iter().collect();
        self.clock += 1;
        while self.bytes + bytes > self.budget {
            let shown = self.pass - 1;
            let Some(oldest) = self
                .entries
                .iter()
                .filter(|(_, e)| e.pass < shown)
                .min_by_key(|(_, e)| e.used)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            out.extend(self.remove(&oldest));
        }
        self.bytes += bytes;
        let entry = Entry {
            value,
            bytes,
            used: self.clock,
            pass: 0,
        };
        self.entries.insert(id.to_owned(), entry);
        out
    }

    pub fn remove(&mut self, id: &str) -> Option<V> {
        let e = self.entries.remove(id)?;
        self.bytes -= e.bytes;
        Some(e.value)
    }
}

#[derive(Clone)]
struct Decoded {
    image: Arc<RenderImage>,
    /// The widest the UI has asked for.
    asked: u32,
    /// Scaled down from the file, so a wider request decodes again.
    reduced: bool,
}

/// Scales to at most `width` and reorders to the BGRA gpui draws.
fn decoded(mut pixels: RgbaImage, width: u32) -> Decoded {
    let reduced = pixels.width() > width.max(1);
    if reduced {
        let height =
            (u64::from(pixels.height()) * u64::from(width) / u64::from(pixels.width())) as u32;
        pixels = image::imageops::thumbnail(&pixels, width.max(1), height.max(1));
    }
    pixels.pixels_mut().for_each(|p| p.0.swap(0, 2));
    Decoded {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
        asked: width,
        reduced,
    }
}

pub fn encode(raster: &Raster) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    png::PngEncoder::new(&mut out)
        .write_image(
            &raster.rgba,
            raster.width,
            raster.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| log::warn!("a thumbnail was not encoded: {e}"))
        .ok()?;
    Some(out)
}

/// A file that doesn't decode is removed, so the note gets a new one when next opened.
fn load(files: &Files, id: &str, width: u32) -> Option<Decoded> {
    let path = files.path(id)?;
    let bytes = std::fs::read(&path).ok()?;
    match image::load_from_memory_with_format(&bytes, image::ImageFormat::Png) {
        Ok(pixels) => Some(decoded(pixels.into_rgba8(), width)),
        Err(e) => {
            log::warn!("a thumbnail did not decode: {e}");
            let _ = std::fs::remove_file(path);
            None
        }
    }
}

pub struct Thumbnails {
    files: Option<Arc<Files>>,
    cache: Lru<Decoded>,
    /// The decode each id waits for, and the width it asked; any other that lands is stale.
    loading: HashMap<String, (u64, u32)>,
    /// Ids without a file, so drawing a placeholder doesn't hit the disk.
    missing: HashSet<String>,
    next_load: u64,
    pass_open: bool,
}

struct GlobalThumbnails(Entity<Thumbnails>);

impl Global for GlobalThumbnails {}

/// `dir` is `None` where there is nowhere to keep them.
pub fn init(dir: Option<PathBuf>, cx: &mut App) -> Entity<Thumbnails> {
    let thumbnails = cx.new(|_| Thumbnails {
        files: dir.map(|d| Arc::new(Files::new(d))),
        cache: Lru::new(BUDGET),
        loading: HashMap::new(),
        missing: HashSet::new(),
        next_load: 0,
        pass_open: false,
    });
    cx.set_global(GlobalThumbnails(thumbnails.clone()));
    thumbnails
}

pub fn global(cx: &App) -> Entity<Thumbnails> {
    cx.global::<GlobalThumbnails>().0.clone()
}

impl Thumbnails {
    pub fn files(&self) -> Option<&Arc<Files>> {
        self.files.as_ref()
    }

    /// The image for a note, decoded no wider than `width` device pixels; `None` shows the placeholder. Observe this
    /// entity to hear when it arrives or changes.
    pub fn image(
        &mut self,
        id: &str,
        width: u32,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        if !std::mem::replace(&mut self.pass_open, true) {
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                this.update(cx, |this, _| {
                    this.cache.end_pass();
                    this.pass_open = false;
                })
                .ok();
            });
        }
        let found = self.cache.get(id).cloned();
        let enough = found
            .as_ref()
            .is_some_and(|d| !d.reduced || d.image.size(0).width.0 >= width as i32);
        let asked = self.loading.get(id).is_some_and(|l| l.1 >= width);
        if !enough && !asked && !self.missing.contains(id) {
            self.load(id, width, cx);
        }
        found.map(|d| d.image)
    }

    fn load(&mut self, id: &str, width: u32, cx: &mut Context<Self>) {
        let Some(files) = self.files.clone() else {
            return;
        };
        self.next_load += 1;
        let ticket = self.next_load;
        self.loading.insert(id.to_owned(), (ticket, width));
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let key = id.clone();
            let loaded = cx
                .background_spawn(async move { load(&files, &key, width) })
                .await;
            this.update(cx, |this, cx| {
                if this.loading.get(&id).is_none_or(|l| l.0 != ticket) {
                    return;
                }
                this.loading.remove(&id);
                match loaded {
                    Some(decoded) => this.keep(&id, decoded, cx),
                    None => {
                        this.missing.insert(id);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn keep(&mut self, id: &str, decoded: Decoded, cx: &mut Context<Self>) {
        let size = decoded.image.size(0);
        let bytes = size.width.0 as usize * size.height.0 as usize * 4;
        for old in self.cache.insert(id, decoded, bytes) {
            release(old, cx);
        }
    }

    /// Writes what a render reads back as `id`'s thumbnail, unless a later render or a delete overtakes it.
    pub fn store(&mut self, id: &str, pixels: Task<Option<Raster>>, cx: &mut Context<Self>) {
        let Some(files) = self.files.clone() else {
            return;
        };
        let Some(ticket) = files.claim(id) else {
            return;
        };
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let Some(raster) = pixels.await else { return };
            let (key, writer) = (id.clone(), files.clone());
            let written = cx
                .background_spawn(async move {
                    let png = encode(&raster)?;
                    match writer.write(&key, ticket, &png) {
                        Ok(true) => Some(raster),
                        Ok(false) => None,
                        Err(e) => {
                            log::warn!("a thumbnail was not written: {e}");
                            None
                        }
                    }
                })
                .await;
            let Some(raster) = written else { return };
            // Only a thumbnail already asked for is worth decoding now.
            let Ok(width) = this.update(cx, |this, _| {
                let cached = this.cache.get(&id).map(|d| d.asked);
                let asked = this.loading.get(&id).map(|l| l.1);
                cached.max(asked)
            }) else {
                return;
            };
            let fresh = match width {
                Some(width) => {
                    cx.background_spawn(async move {
                        RgbaImage::from_raw(raster.width, raster.height, raster.rgba)
                            .map(|p| decoded(p, width))
                    })
                    .await
                }
                None => None,
            };
            this.update(cx, |this, cx| {
                if !files.current(&id, ticket) {
                    return;
                }
                this.missing.remove(&id);
                this.loading.remove(&id);
                if let Some(fresh) = fresh {
                    this.keep(&id, fresh, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// For notes whose deletion is committed.
    pub fn remove(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        for id in &ids {
            self.loading.remove(id);
            self.missing.remove(id);
            if let Some(old) = self.cache.remove(id) {
                release(old, cx);
                cx.notify();
            }
        }
        if let Some(files) = self.files.clone() {
            cx.background_spawn(async move { files.remove(&ids) })
                .detach();
        }
    }
}

/// Frees the atlas copy too. Deferred, because a window being updated can't be reached.
fn release(old: Decoded, cx: &mut App) {
    cx.defer(move |cx| cx.drop_image(old.image, None));
}
