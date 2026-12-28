//! `convert <directory> <out>` converts every `<name>.yjs` in a directory, with its updates and media,
//! to `<out>/<name>.v1` and `<out>/<name>.blobs/<digest>`.
use migrate::{Legacy, Media};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

struct Folder(PathBuf);

impl Media for Folder {
    fn read(&self, digest: &str) -> io::Result<Option<Vec<u8>>> {
        let Ok(entries) = fs::read_dir(&self.0) else {
            return Ok(None);
        };
        let path = entries
            .filter_map(|e| Some(e.ok()?.path()))
            .find(|p| p.file_stem().is_some_and(|s| s == digest));
        path.map(fs::read).transpose()
    }
}

fn run(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "yjs") {
            continue;
        }
        let name = path.file_stem().unwrap().to_str().unwrap();
        let updates: Vec<_> = (1..)
            .map_while(|i| fs::read(from.join(format!("{name}.{i}.update"))).ok())
            .collect();
        let legacy = Legacy::open(Some(&fs::read(&path).unwrap()), &updates).unwrap();
        let converted =
            migrate::convert(&legacy, &Folder(from.join(format!("{name}.media")))).unwrap();
        fs::write(to.join(format!("{name}.v1")), &converted.bytes).unwrap();
        let blobs = to.join(format!("{name}.blobs"));
        fs::create_dir_all(&blobs).unwrap();
        for (digest, bytes) in &converted.media {
            fs::write(blobs.join(digest), bytes).unwrap();
        }
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let work = move || run(&args[0], &args[1]);
    let thread = std::thread::Builder::new().stack_size(64 << 20).spawn(work);
    thread.unwrap().join().unwrap();
}
