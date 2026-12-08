use std::{
    collections::BTreeMap,
    fs, io,
    path::PathBuf,
    sync::Mutex,
};

/// Keys are `/`-separated relative paths; `write` is atomic and `delete` of a missing key succeeds.
pub trait Storage {
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>>;
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()>;
    fn delete(&self, key: &str) -> io::Result<()>;
    fn list(&self, prefix: &str) -> io::Result<Vec<String>>;
}

pub struct FsStorage(pub PathBuf);

impl FsStorage {
    fn path(&self, key: &str) -> io::Result<PathBuf> {
        if key.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad key"));
        }
        Ok(self.0.join(key))
    }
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
        let path = self.path(key)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        fs::write(&tmp, bytes)?;
        fs::rename(tmp, path)
    }

    fn delete(&self, key: &str) -> io::Result<()> {
        missing_ok(fs::remove_file(self.path(key)?))
    }

    fn list(&self, prefix: &str) -> io::Result<Vec<String>> {
        let (dir, stem) = prefix.rsplit_once('/').unwrap_or(("", prefix));
        let mut out = Vec::new();
        let entries = match fs::read_dir(if dir.is_empty() { self.0.clone() } else { self.path(dir)? }) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            r => r?,
        };
        for e in entries {
            let name = e?.file_name().to_string_lossy().into_owned();
            if name.starts_with(stem) && !name.ends_with(".tmp") {
                out.push(if dir.is_empty() { name } else { format!("{dir}/{name}") });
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
        Ok(m.range(prefix.to_string()..).map(|(k, _)| k).take_while(|k| k.starts_with(prefix)).cloned().collect())
    }
}
