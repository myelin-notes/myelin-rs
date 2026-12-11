// Copies records within one level buffer, shifting positions like stroke::pack would; one thread per record.
struct Op { src: u32, dst: u32, len: u32, first: u32, by: vec2<i32> };
@group(0) @binding(0) var<storage, read_write> pts: array<vec2<u32>>;
@group(0) @binding(1) var<storage, read> ops: array<Op>;

fn shift(v: u32, by: i32) -> u32 {
    let s = clamp((bitcast<i32>(v << 10u) >> 10u) + by, -2097152, 2097151);
    return (v & 0xffc00000u) | (bitcast<u32>(s) & 0x3fffffu);
}

@compute @workgroup_size(64)
fn move_ink(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.y * 4194240u + id.x; // 65535 groups * 64 per row
    var lo = 0u;
    var hi = arrayLength(&ops);
    let last = ops[hi - 1u];
    if (i >= last.first + last.len) { return; }
    while (hi - lo > 1u) {
        let mid = (lo + hi) / 2u;
        if (ops[mid].first <= i) { lo = mid; } else { hi = mid; }
    }
    let o = ops[lo];
    let w = pts[o.src + i - o.first];
    pts[o.dst + i - o.first] = vec2<u32>(shift(w.x, o.by.x), shift(w.y, o.by.y));
}
