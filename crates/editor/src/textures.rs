use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use futures::channel::mpsc::UnboundedSender;
use gpui::BackgroundExecutor;
use gpui_wgpu::wgpu;

pub type TextureKey = (u64, i32);

const MAX_IN_FLIGHT: usize = 2;
#[cfg(any(target_os = "ios", target_os = "android"))]
const BUDGET: u64 = 64 << 20;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
const BUDGET: u64 = 128 << 20;

/// Power-of-2 zoom level whose texels best match `px_per_unit` screen pixels per unit.
pub fn bucket(px_per_unit: f32) -> i32 {
    px_per_unit.max(f32::MIN_POSITIVE).log2().round() as i32
}

pub struct Raster {
    pub width: u32,
    pub height: u32,
    /// Premultiplied, sRGB-encoded RGBA8.
    pub rgba: Vec<u8>,
}

struct StoreEntry<T> {
    value: T,
    bytes: u64,
    used: Cell<u64>,
}

/// GPU-free bookkeeping: bucketed entries per key with LRU eviction under a byte budget.
pub struct BucketStore<T> {
    map: HashMap<u64, Vec<(i32, StoreEntry<T>)>>,
    frame: u64,
    bytes: u64,
}

impl<T> Default for BucketStore<T> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            frame: 0,
            bytes: 0,
        }
    }
}

impl<T> BucketStore<T> {
    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    pub fn insert(&mut self, (key, bucket): TextureKey, value: T, bytes: u64) {
        let slots = self.map.entry(key).or_default();
        if let Some(i) = slots.iter().position(|s| s.0 == bucket) {
            self.bytes -= slots.swap_remove(i).1.bytes;
        }
        slots.push((
            bucket,
            StoreEntry {
                value,
                bytes,
                used: Cell::new(self.frame),
            },
        ));
        self.bytes += bytes;
    }

    pub fn contains(&self, (key, bucket): TextureKey) -> bool {
        self.map
            .get(&key)
            .is_some_and(|s| s.iter().any(|s| s.0 == bucket))
    }

    /// Exact bucket, else the nearest one (ties go to the sharper). Marks it used this frame.
    pub fn best(&self, key: u64, bucket: i32) -> Option<(TextureKey, &T)> {
        let (b, s) = self
            .map
            .get(&key)?
            .iter()
            .min_by_key(|s| ((s.0 - bucket).abs(), -s.0))?;
        s.used.set(self.frame);
        Some(((key, *b), &s.value))
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.map.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Drops least recently used entries until under `budget`; entries used this frame stay.
    pub fn evict(&mut self, budget: u64) -> Vec<TextureKey> {
        let mut evicted = Vec::new();
        while self.bytes > budget {
            let oldest = self
                .map
                .iter()
                .flat_map(|(k, v)| v.iter().map(move |(b, s)| ((*k, *b), s.used.get())))
                .filter(|(_, used)| *used != self.frame)
                .min_by_key(|(_, used)| *used);
            let Some(((key, bucket), _)) = oldest else {
                break;
            };
            let slots = self.map.get_mut(&key).unwrap();
            let i = slots.iter().position(|s| s.0 == bucket).unwrap();
            self.bytes -= slots.swap_remove(i).1.bytes;
            if slots.is_empty() {
                self.map.remove(&key);
            }
            evicted.push((key, bucket));
        }
        evicted
    }
}

pub struct TextureEntry {
    /// Pass this to `Quad::textured`.
    pub key: TextureKey,
    pub width: u32,
    pub height: u32,
    pub(crate) view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

type Job = Box<dyn FnOnce() -> Vec<Option<Raster>> + Send>;
type Done = Arc<Mutex<Vec<Vec<(TextureKey, Option<Raster>)>>>>;

pub struct TextureCache {
    store: BucketStore<TextureEntry>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    format: wgpu::TextureFormat,
    executor: BackgroundExecutor,
    wake: UnboundedSender<()>,
    done: Done,
    queue: Vec<(Vec<TextureKey>, Job)>,
    in_flight: HashSet<TextureKey>,
    running: usize,
    wanted: HashSet<TextureKey>,
    /// Some request since `take_missing` had nothing to show yet.
    missing: bool,
    // shortcut: a failed job is never retried; clear this on document reload if jobs can fail transiently.
    failed: HashSet<TextureKey>,
}

impl TextureCache {
    pub fn new(
        device: &wgpu::Device,
        layout: wgpu::BindGroupLayout,
        srgb: bool,
        executor: BackgroundExecutor,
        wake: UnboundedSender<()>,
    ) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let format = if srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        Self {
            store: BucketStore::default(),
            layout,
            sampler,
            format,
            executor,
            wake,
            done: Done::default(),
            queue: Vec::new(),
            in_flight: HashSet::new(),
            running: 0,
            wanted: HashSet::new(),
            missing: false,
            failed: HashSet::new(),
        }
    }

    pub fn bytes(&self) -> u64 {
        self.store.bytes()
    }

    pub fn len(&self) -> usize {
        self.store.len()
    }

    pub fn is_empty(&self) -> bool {
        self.store.is_empty()
    }

    /// Uploads finished jobs and resets the per-frame wanted set. Call once per frame before any `request`.
    pub fn begin_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.store.begin_frame();
        let done = std::mem::take(&mut *self.done.lock().unwrap());
        self.running -= done.len();
        for (key, raster) in done.into_iter().flatten() {
            self.in_flight.remove(&key);
            match raster.and_then(|r| self.upload(device, queue, r)) {
                Some((mut e, bytes)) => {
                    e.key = key;
                    self.store.insert(key, e, bytes)
                }
                None => {
                    self.failed.insert(key);
                }
            }
        }
        let wanted = &self.wanted;
        self.queue
            .retain(|(keys, _)| keys.iter().any(|k| wanted.contains(k)));
        self.wanted.clear();
    }

    /// Evicts over-budget entries and starts queued jobs, newest request first. Call once per frame after all requests.
    pub fn end_frame(&mut self) {
        self.store.evict(BUDGET);
        while self.running < MAX_IN_FLIGHT {
            let Some((keys, job)) = self.queue.pop() else {
                break;
            };
            self.in_flight.extend(&keys);
            self.running += 1;
            let (done, wake) = (self.done.clone(), self.wake.clone());
            self.executor
                .spawn(async move {
                    let mut rasters = job().into_iter();
                    let out = keys
                        .into_iter()
                        .map(|k| (k, rasters.next().flatten()))
                        .collect();
                    done.lock().unwrap().push(out);
                    let _ = wake.unbounded_send(());
                })
                .detach();
        }
    }

    /// Queues `job` unless that exact texture exists, is in flight, is queued, or failed before.
    pub fn request(
        &mut self,
        key: u64,
        bucket: i32,
        job: impl FnOnce() -> Option<Raster> + Send + 'static,
    ) {
        self.request_group(&[(key, bucket)], move |_| vec![job()]);
    }

    /// One job for every texture in `keys` that is missing; it gets their indices in `keys` and returns their rasters in that order.
    pub fn request_group(
        &mut self,
        keys: &[TextureKey],
        job: impl FnOnce(&[usize]) -> Vec<Option<Raster>> + Send + 'static,
    ) {
        self.wanted.extend(keys);
        self.missing |= keys
            .iter()
            .any(|k| !self.store.map.contains_key(&k.0) && !self.failed.contains(k));
        let known = |k: &TextureKey| {
            self.store.contains(*k)
                || self.in_flight.contains(k)
                || self.failed.contains(k)
                || self.queue.iter().any(|q| q.0.contains(k))
        };
        let missing: Vec<usize> = (0..keys.len()).filter(|&i| !known(&keys[i])).collect();
        if missing.is_empty() {
            return;
        }
        let group = missing.iter().map(|&i| keys[i]).collect();
        self.queue.push((group, Box::new(move || job(&missing))));
    }

    pub(crate) fn take_missing(&mut self) -> bool {
        std::mem::take(&mut self.missing)
    }

    /// Exact bucket if present, else the nearest, so stale content shows while the sharp one renders.
    pub fn best(&self, key: u64, bucket: i32) -> Option<&TextureEntry> {
        self.store.best(key, bucket).map(|(_, e)| e)
    }

    pub(crate) fn bind_group(&self, (key, bucket): TextureKey) -> Option<&wgpu::BindGroup> {
        self.store
            .map
            .get(&key)?
            .iter()
            .find(|s| s.0 == bucket)
            .map(|s| &s.1.value.bind_group)
    }

    fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        r: Raster,
    ) -> Option<(TextureEntry, u64)> {
        let max = device.limits().max_texture_dimension_2d;
        if r.width == 0
            || r.height == 0
            || r.width > max
            || r.height > max
            || r.rgba.len() != r.width as usize * r.height as usize * 4
        {
            return None;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("block"),
            size: wgpu::Extent3d {
                width: r.width,
                height: r.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            &r.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(r.width * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: r.width,
                height: r.height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&Default::default());
        let bind_group = texture_bind_group(device, &self.layout, &view, &self.sampler);
        Some((
            TextureEntry {
                key: (0, 0),
                width: r.width,
                height: r.height,
                view,
                bind_group,
            },
            u64::from(r.width) * u64::from(r.height) * 4,
        ))
    }
}

pub fn quad_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("quad-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

pub fn texture_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("quad-texture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}
