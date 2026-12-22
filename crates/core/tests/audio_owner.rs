use std::collections::HashMap;

use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle},
};

fn empty_slot(d: &mut Document) -> BlockId {
    let layer = d.add_layer();
    let kind = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    d.add_block(layer, [0.0, 0.0, 280.0, 64.0], kind).unwrap()
}

fn open(bytes: &[u8], peer: &str) -> Document {
    let mut d = Document::load(bytes).unwrap();
    d.set_peer_id(peer);
    d
}

#[test]
fn an_empty_recording_slot_stays_with_its_creating_device_and_a_copy_goes_to_the_paster() {
    let mut mine = Document::new();
    mine.set_peer_id("laptop");
    let slot = empty_slot(&mut mine);
    let saved = mine.encode();

    assert!(open(&saved, "laptop").is_local_audio(slot));
    let mut phone = open(&saved, "phone");
    assert!(!phone.is_local_audio(slot));
    // A document that was given no device id owns nothing it loads.
    assert!(!Document::load(&saved).unwrap().is_local_audio(slot));

    let clip = phone.copy_elements(&[ElementHandle::Block(slot)], &HashMap::new());
    let layer = phone.layers()[0].id;
    let pasted = phone.paste_elements(&clip, layer, [10.0, 10.0]);
    let ElementHandle::Block(copy) = pasted[0] else {
        unreachable!()
    };
    assert!(open(&phone.encode(), "phone").is_local_audio(copy));
    assert!(!open(&phone.encode(), "laptop").is_local_audio(copy));
}
