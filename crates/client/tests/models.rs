#![cfg(not(target_family = "wasm"))]

use std::{
    io::Read,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

use client::models::{ModelSpec, install};
use ring::digest;

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myelin-models-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn spec(data: &[u8]) -> ModelSpec {
    let sha: String = digest::digest(&digest::SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    ModelSpec {
        file: "t.bin",
        sha256: Box::leak(sha.into_boxed_str()),
        bytes: data.len() as u64,
    }
}

fn left(dir: &PathBuf) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .map(|d| {
            d.map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn verified_bytes_install_and_leave_no_part() {
    let (d, data) = (dir("ok"), vec![7u8; 3 << 20]);
    let mut steps = Vec::new();
    assert_eq!(
        install(&data[..], &d, &spec(&data), &AtomicBool::new(false), |n| {
            steps.push(n)
        }),
        Ok(true)
    );
    assert_eq!(std::fs::read(d.join("t.bin")).unwrap(), data);
    assert_eq!(left(&d), ["t.bin"]);
    assert_eq!(steps.last(), Some(&(3 << 20)));
}

#[test]
fn wrong_hash_or_size_installs_nothing() {
    let (d, data) = (dir("bad"), vec![1u8; 1000]);
    let mut wrong_hash = spec(&data);
    wrong_hash.sha256 = spec(&[2u8; 1000]).sha256;
    assert!(install(&data[..], &d, &wrong_hash, &AtomicBool::new(false), |_| {}).is_err());
    assert!(
        install(
            &data[..999],
            &d,
            &spec(&data),
            &AtomicBool::new(false),
            |_| {}
        )
        .is_err()
    );
    assert!(left(&d).is_empty());
}

#[test]
fn cancel_stops_without_installing() {
    let (d, data) = (dir("cancel"), vec![1u8; 1000]);
    let cancel = AtomicBool::new(false);
    let src = (&data[..500]).chain(CancelThenRead(&cancel, &data[500..]));
    assert_eq!(install(src, &d, &spec(&data), &cancel, |_| {}), Ok(false));
    assert!(left(&d).is_empty());
}

struct CancelThenRead<'a>(&'a AtomicBool, &'a [u8]);

impl Read for CancelThenRead<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.store(true, Relaxed);
        self.1.read(buf)
    }
}
