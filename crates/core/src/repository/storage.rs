use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub const JOURNAL: &str = "journal.bin";

pub enum Op {
    Put(String, Vec<u8>),
    Delete(String),
}

fn encode(batch: &[Op]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in batch {
        let (tag, key, val) = match op {
            Op::Put(k, v) => (1u8, k, Some(v)),
            Op::Delete(k) => (0, k, None),
        };
        out.push(tag);
        out.extend((key.len() as u32).to_le_bytes());
        out.extend(key.as_bytes());
        if let Some(v) = val {
            out.extend((v.len() as u64).to_le_bytes());
            out.extend(v);
        }
    }
    out
}

fn decode(mut b: &[u8]) -> io::Result<Vec<Op>> {
    fn take<'a>(b: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
        if b.len() < n {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "truncated journal",
            ));
        }
        let (h, t) = b.split_at(n);
        *b = t;
        Ok(h)
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let tag = take(&mut b, 1)?[0];
        let n = u32::from_le_bytes(take(&mut b, 4)?.try_into().unwrap()) as usize;
        let key = String::from_utf8(take(&mut b, n)?.to_vec())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        out.push(if tag == 1 {
            let n = u64::from_le_bytes(take(&mut b, 8)?.try_into().unwrap()) as usize;
            Op::Put(key, take(&mut b, n)?.to_vec())
        } else {
            Op::Delete(key)
        });
    }
    Ok(out)
}

fn replay<S: Storage + ?Sized>(s: &S, batch: &[Op]) -> io::Result<()> {
    for op in batch {
        match op {
            Op::Put(k, v) => s.write(k, v)?,
            Op::Delete(k) => s.delete(k)?,
        }
    }
    Ok(())
}

pub fn read_json<T: serde::de::DeserializeOwned, S: Storage + ?Sized>(
    s: &S,
    key: &str,
) -> io::Result<Option<T>> {
    s.read(key)?
        .map(|b| Ok(serde_json::from_slice(&b)?))
        .transpose()
}

/// Keys are `/`-separated relative paths; `write` is atomic and `delete` of a missing key succeeds.
pub trait Storage {
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>>;
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()>;
    fn delete(&self, key: &str) -> io::Result<()>;
    fn list(&self, prefix: &str) -> io::Result<Vec<String>>;

    /// `read` of each key, in order.
    fn read_many(&self, keys: &[String]) -> io::Result<Vec<Option<Vec<u8>>>> {
        keys.iter().map(|k| self.read(k)).collect()
    }

    // ponytail: the batch is written twice (journal, then keys) and never fsynced; upgrade if large media makes that costly.
    /// All-or-nothing across keys: the journal is durable before any key changes, and `recover` finishes it.
    fn apply(&self, batch: &[Op]) -> io::Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        // Overwriting a journal that failed to replay would lose the rest of its batch.
        if self.read(JOURNAL)?.is_some() {
            return Err(io::Error::other(
                "unrecovered journal; reopen the repository",
            ));
        }
        self.write(JOURNAL, &encode(batch))?;
        replay(self, batch)?;
        self.delete(JOURNAL)
    }

    fn recover(&self) -> io::Result<()> {
        if let Some(b) = self.read(JOURNAL)? {
            replay(self, &decode(&b)?)?;
            self.delete(JOURNAL)?;
        }
        Ok(())
    }
}

pub struct FsStorage(pub PathBuf);

impl FsStorage {
    fn path(&self, key: &str) -> io::Result<PathBuf> {
        if key
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad key"));
        }
        Ok(self.0.join(key))
    }
}

/// Creates parent dirs, writes a user-only sibling `.tmp`, then renames it over `path` so readers never see a partial file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use io::Write;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&tmp)?.write_all(bytes)?;
    fs::rename(tmp, path)
}

fn missing_ok<T: Default>(r: io::Result<T>) -> io::Result<T> {
    match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        r => r,
    }
}

impl Storage for FsStorage {
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.path(key)?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            r => r.map(Some),
        }
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        write_atomic(&self.path(key)?, bytes)
    }

    fn delete(&self, key: &str) -> io::Result<()> {
        missing_ok(fs::remove_file(self.path(key)?))
    }

    // Opening a repository is mostly waiting on one small file per node.
    fn read_many(&self, keys: &[String]) -> io::Result<Vec<Option<Vec<u8>>>> {
        const THREADS: usize = 8;
        let read = |keys: &[String]| {
            keys.iter()
                .map(|k| self.read(k))
                .collect::<io::Result<Vec<_>>>()
        };
        if keys.len() < 256 || cfg!(target_family = "wasm") {
            return read(keys);
        }
        std::thread::scope(|scope| {
            let parts: Vec<_> = keys
                .chunks(keys.len().div_ceil(THREADS))
                .map(|part| scope.spawn(move || read(part)))
                .collect();
            let mut out = Vec::with_capacity(keys.len());
            for part in parts {
                out.extend(part.join().expect("reading thread")?);
            }
            Ok(out)
        })
    }

    fn list(&self, prefix: &str) -> io::Result<Vec<String>> {
        let (dir, stem) = prefix.rsplit_once('/').unwrap_or(("", prefix));
        let mut out = Vec::new();
        let entries = match fs::read_dir(if dir.is_empty() {
            self.0.clone()
        } else {
            self.path(dir)?
        }) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            r => r?,
        };
        for e in entries {
            let name = e?.file_name().to_string_lossy().into_owned();
            if name.starts_with(stem) && !name.ends_with(".tmp") {
                out.push(if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                });
            }
        }
        Ok(out)
    }
}

#[derive(Default)]
pub struct MemStorage(Mutex<BTreeMap<String, Vec<u8>>>);

impl Storage for MemStorage {
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
        Ok(())
    }

    fn delete(&self, key: &str) -> io::Result<()> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }

    fn list(&self, prefix: &str) -> io::Result<Vec<String>> {
        let m = self.0.lock().unwrap();
        Ok(m.range(prefix.to_string()..)
            .map(|(k, _)| k)
            .take_while(|k| k.starts_with(prefix))
            .cloned()
            .collect())
    }
}
