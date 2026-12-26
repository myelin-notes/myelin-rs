use std::collections::HashMap;

use myelin_core::{
    block::{AudioSource, BlockKind, ImageBlock},
    doc::{CanvasStyleEdit, CanvasTile, Document, ElementHandle},
    repository::{MEDIA_TTL_MS, MemStorage, Node, NodeKind, Repository},
};

fn image(d: &mut Document, bytes: &[u8]) -> ElementHandle {
    let layer = d.layers()[0].id;
    let blob = d.blobs.insert(bytes.to_vec().into());
    let kind = BlockKind::Image(ImageBlock {
        blob,
        source_size: [1, 1],
        crop: [0.0, 0.0, 1.0, 1.0],
        source_url: None,
    });
    ElementHandle::Block(d.add_block(layer, [0.0, 0.0, 1.0, 1.0], kind).unwrap())
}

#[test]
fn every_kind_of_media_survives_reopen_and_collection_while_an_orphan_does_not() {
    let mut repo = Repository::open(MemStorage::default()).unwrap();
    let mut source = Document::new();
    source.add_layer();
    let copied = image(&mut source, b"pasted image");
    let clip = source.copy_elements(&[copied], &HashMap::new());

    let mut d = Document::new();
    let layer = d.add_layer();
    image(&mut d, b"inserted image");
    let orphan = image(&mut d, b"removed image");
    let pdf = d.blobs.insert(b"pdf".to_vec().into());
    let kind = BlockKind::Pdf {
        blob: pdf,
        pages: vec![[1.0, 1.0]],
    };
    d.add_block(layer, [0.0, 0.0, 10.0, 10.0], kind).unwrap();
    let empty = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    let audio = d.add_block(layer, [0.0, 0.0, 280.0, 64.0], empty).unwrap();
    let blob = d.blobs.insert(b"original mp3".to_vec().into());
    assert!(d.set_audio_source(
        audio,
        AudioSource {
            blob,
            codec: "encoded".into(),
            mime_type: "audio/mpeg".into(),
            file_name: "memo.mp3".into(),
            duration: 1.0,
        },
    ));
    let tile = d.blobs.insert(b"background tile".to_vec().into());
    assert!(
        d.edit_canvas_style(CanvasStyleEdit::Tile(Some(Some(CanvasTile {
            blob: tile,
            world_size: [8.0, 8.0],
        }))))
    );
    assert_eq!(d.paste_elements(&clip, layer, [5.0, 5.0]).len(), 1);

    repo.put_node(&Node::new("c", "c", NodeKind::File, 1))
        .unwrap();
    repo.save_document("c", &d, 2).unwrap();
    let ElementHandle::Block(orphan) = orphan else {
        unreachable!()
    };
    d.remove_block(orphan);
    repo.save_document("c", &d, 3).unwrap();

    assert!(repo.cleanup_media(10).unwrap().is_empty());
    let removed = repo.cleanup_media(10 + MEDIA_TTL_MS).unwrap();
    assert_eq!(removed, [myelin_core::block::sha256_hex(b"removed image")]);
    let reopened = repo.load_document("c").unwrap();
    for bytes in [
        &b"pasted image"[..],
        b"inserted image",
        b"pdf",
        b"original mp3",
        b"background tile",
    ] {
        let id = myelin_core::block::sha256_hex(bytes);
        assert_eq!(reopened.blobs.get(&id).as_deref(), Some(bytes));
    }
}
