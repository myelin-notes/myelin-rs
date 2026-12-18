use super::*;

#[test]
fn raster_aspect_matches_natural_size_at_bucket() {
    let f = layout(r"\frac{a+b}{c}", true).unwrap();
    for b in [0, 1, 2] {
        let r = rasterize(&f.list, b).unwrap();
        assert_eq!(r.rgba.len(), (r.width * r.height * 4) as usize);
        let s = 2f32.powi(b);
        assert!(
            (r.width as f32 - f.size[0] * s).abs() <= 1.0
                && (r.height as f32 - f.size[1] * s).abs() <= 1.0
        );
        // White ink, premultiplied: some texels are opaque, none exceed their alpha.
        assert!(r.rgba.chunks(4).any(|p| p[3] > 200));
        assert!(r.rgba.chunks(4).all(|p| p[0] <= p[3]));
    }
}

#[test]
fn size_cap_lowers_bucket() {
    let size = [100.0, 40.0];
    assert_eq!(fit_bucket(size, 8.0, MAX_SIDE), 3);
    assert_eq!(fit_bucket(size, 64.0, MAX_SIDE), 5);
    assert_eq!(fit_bucket(size, 64.0, 1024.0), 3);
    assert_eq!(fit_bucket([1e5, 1.0], 1.0, MAX_SIDE), -5);
}

#[test]
fn bad_input_is_rejected_without_panicking() {
    for src in [
        "",
        "   ",
        r"\frac{",
        r"\undefinedmacro",
        "}{",
        &"{".repeat(100_000),
        &"x".repeat(MAX_SRC + 1),
    ] {
        assert!(layout(src, true).is_none(), "{src:.20}");
    }
    let nested = format!("{}x{}", r"\frac{".repeat(60), "}{1}".repeat(60));
    let _ = layout(&nested, true);
}

#[test]
fn rescale_preserves_the_blocks_scale() {
    let new = [60.0, 20.0];
    assert_eq!(
        rescaled([5.0, 6.0, 140.0, 44.0], None, new),
        [5.0, 6.0, 60.0, 20.0]
    );
    assert_eq!(
        rescaled([5.0, 6.0, 120.0, 30.0], Some([40.0, 10.0]), new),
        [5.0, 6.0, 180.0, 60.0]
    );
    assert_eq!(
        rescaled([0.0, 0.0, 0.0, 0.0], Some([40.0, 10.0]), new),
        [0.0, 0.0, 60.0, 20.0]
    );
}

#[test]
fn texture_key_depends_on_source_only() {
    assert_eq!(
        layout("x^2", true).unwrap().key,
        layout("x^2", true).unwrap().key
    );
    assert_ne!(
        layout("x^2", true).unwrap().key,
        layout("x^3", true).unwrap().key
    );
}

#[test]
fn edit_keeps_scale_across_unparsable_sources() {
    let (a, b) = (
        layout("x", true).unwrap().size,
        layout("x+y+z", true).unwrap().size,
    );
    let rect = [3.0, 4.0, a[0] * 2.0, a[1] * 2.0];
    let mut size = Some(a);
    assert_eq!(edited_rect(rect, &mut size, r"\frac{"), None);
    assert_eq!(size, Some(a));
    assert_eq!(
        edited_rect(rect, &mut size, "x+y+z"),
        Some([3.0, 4.0, b[0] * 2.0, b[1] * 2.0])
    );
    assert_eq!(size, Some(b));
}
