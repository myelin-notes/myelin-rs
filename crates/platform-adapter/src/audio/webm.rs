//! Core Audio decodes Opus but cannot open WebM, the recording format of the Tauri app, so its packets are rewrapped as CAF.

use std::ops::Range;

const OPUS_RATE: f64 = 48_000.0;
/// Elements whose children are read in place, which also covers the unknown sizes a live recorder writes.
const MASTERS: [u32; 5] = [0x1853_8067, 0x1654_AE6B, 0xAE, 0x1F43_B675, 0xA0];

pub fn is_webm(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3])
}

/// An EBML variable integer; `keep_marker` for element ids. `None` for a size means unknown.
fn vint(b: &[u8], at: &mut usize, keep_marker: bool) -> Option<Option<u64>> {
    let first = *b.get(*at)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let raw = b.get(*at..*at + len)?;
    *at += len;
    let mut v = raw.iter().fold(0u64, |v, &x| v << 8 | u64::from(x));
    if !keep_marker {
        v &= (1 << (7 * len)) - 1;
        if v == (1 << (7 * len)) - 1 {
            return Some(None);
        }
    }
    Some(Some(v))
}

/// Samples at 48 kHz in one Opus packet, read from its TOC byte.
fn frames(packet: &[u8]) -> Option<u32> {
    let toc = *packet.first()?;
    let config = toc >> 3;
    let size = match config {
        0..=11 => [480, 960, 1920, 2880][usize::from(config & 3)],
        12..=15 => [480, 960][usize::from(config & 1)],
        _ => [120, 240, 480, 960][usize::from(config & 3)],
    };
    let count = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u32::from(packet.get(1)? & 0x3F),
    };
    Some(size * count)
}

/// CAF's big-endian base-128 integers.
fn varint(out: &mut Vec<u8>, v: u64) {
    let groups = (64 - v.leading_zeros()).div_ceil(7).max(1);
    for i in (0..groups).rev() {
        out.push((v >> (7 * i)) as u8 & 0x7F | if i > 0 { 0x80 } else { 0 });
    }
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(kind);
    out.extend((body.len() as i64).to_be_bytes());
    out.extend_from_slice(body);
}

/// A CAF file whose audio data stays in the WebM: `head`, then the bytes of each packet range.
pub struct Caf {
    pub head: Vec<u8>,
    pub packets: Vec<Range<usize>>,
}

/// The first Opus track as a CAF file, or `None` for any other content, laced blocks or a damaged header.
pub fn opus_to_caf(bytes: &[u8]) -> Option<Caf> {
    let mut at = 0;
    let (mut track, mut codec_is_opus, mut head) = (0, false, None);
    let mut opus = None;
    let mut packets: Vec<&[u8]> = Vec::new();
    while at < bytes.len() {
        // A recording cut off mid-element keeps what came before it.
        let Some(Some(id)) = vint(bytes, &mut at, true) else {
            break;
        };
        let Some(size) = vint(bytes, &mut at, false) else {
            break;
        };
        let id = id as u32;
        if MASTERS.contains(&id) {
            continue;
        }
        let Some(body) = size.and_then(|n| bytes.get(at..at.checked_add(n as usize)?)) else {
            break;
        };
        at += body.len();
        match id {
            0xD7 => {
                track = body.iter().fold(0, |v, &x| v << 8 | u64::from(x));
                (codec_is_opus, head) = (false, None);
            }
            0x86 => codec_is_opus = body == b"A_OPUS",
            0x63A2 => head = Some(body),
            0xA3 | 0xA1 => {
                let mut p = 0;
                let of = vint(body, &mut p, false)??;
                let flags = *body.get(p + 2)?;
                if opus.is_some_and(|(n, _)| n == of) {
                    if flags & 0x06 != 0 {
                        return None;
                    }
                    packets.push(body.get(p + 3..)?);
                }
            }
            _ => {}
        }
        if codec_is_opus
            && opus.is_none()
            && let Some(head) = head
        {
            opus = Some((track, head));
        }
    }
    let (_, head) = opus?;
    let channels = u32::from(*head.get(9)?);
    let priming = u16::from_le_bytes([*head.get(10)?, *head.get(11)?]);
    let per_packet: Vec<u32> = packets.iter().map(|p| frames(p)).collect::<Option<_>>()?;
    let total: u64 = per_packet.iter().map(|&n| u64::from(n)).sum();
    let fixed = per_packet
        .first()
        .copied()
        .filter(|first| per_packet.iter().all(|n| n == first))
        .unwrap_or(0);

    let mut out = b"caff\0\x01\0\0".to_vec();
    let mut desc = OPUS_RATE.to_be_bytes().to_vec();
    desc.extend_from_slice(b"opus");
    for field in [0, 0, fixed, channels, 0] {
        desc.extend(u32::to_be_bytes(field));
    }
    chunk(&mut out, b"desc", &desc);
    let mut pakt = (packets.len() as i64).to_be_bytes().to_vec();
    pakt.extend((total.saturating_sub(priming.into()) as i64).to_be_bytes());
    pakt.extend(i32::from(priming).to_be_bytes());
    pakt.extend(0i32.to_be_bytes());
    for (p, n) in packets.iter().zip(&per_packet) {
        varint(&mut pakt, p.len() as u64);
        if fixed == 0 {
            varint(&mut pakt, u64::from(*n));
        }
    }
    chunk(&mut out, b"pakt", &pakt);
    // The data chunk: its length, a zero edit count, and the packets that follow `head`.
    let length: usize = packets.iter().map(|p| p.len()).sum();
    out.extend_from_slice(b"data");
    out.extend((length as i64 + 4).to_be_bytes());
    out.extend([0; 4]);
    let packets = packets
        .iter()
        .map(|p| {
            let at = p.as_ptr() as usize - bytes.as_ptr() as usize;
            at..at + p.len()
        })
        .collect();
    Some(Caf { head: out, packets })
}
