#![cfg(not(target_family = "wasm"))]
use editor::blocks::page::{
    export::{Item, Sheet},
    layout::ObjKind,
    pdf::{Picture, Pictures, render},
};

#[test]
fn krilla_writes_a_pdf_page_per_sheet_at_paper_size() {
    let pixel = {
        let mut out = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut out),
            &[255, 0, 0, 255],
            1,
            1,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        out
    };
    let kind = ObjKind::Image("blob:x".into());
    let items = vec![
        Item::Rect {
            rect: [10.0, 10.0, 100.0, 20.0],
            radius: 0.0,
            color: [0, 0, 0],
            alpha: 0.1,
        },
        Item::Text {
            emoji: false,
            x: 20.0,
            y: 40.0,
            text: "Hello".into(),
            size: 12.0,
            mono: false,
            bold: true,
            italic: false,
            color: [26, 26, 26],
        },
        Item::Fill {
            pts: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 30.0]],
            color: [200, 0, 0],
            alpha: 1.0,
        },
        Item::Picture {
            rect: [50.0, 50.0, 20.0, 20.0],
            kind: kind.clone(),
        },
    ];
    let sheets = [
        Sheet {
            size: [612.0, 792.0],
            items,
        },
        Sheet {
            size: [612.0, 792.0],
            items: Vec::new(),
        },
    ];
    let pdf = render(&sheets, &Pictures::from([(kind, Picture::Png(pixel))])).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/MediaBox[0 0 612 792]").count(), 2);
}
