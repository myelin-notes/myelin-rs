use editor::session::{Phase, Session};
use myelin_core::doc::Document;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "driven by the sibling Tauri equivalence test"]
fn exchange() {
    let dir = PathBuf::from(env::var_os("MYELIN_EXCHANGE").unwrap());
    let mut doc = if dir.join("input").exists() {
        Document::load(&fs::read(dir.join("input")).unwrap()).unwrap()
    } else {
        Document::new()
    };
    let before = doc.state_vector();
    match env::var("ACTION").unwrap().as_str() {
        "open" => (),
        "merge" => {
            for file in ["late", "late", "early", "early"] {
                doc.apply_snapshot(&fs::read(dir.join(file)).unwrap())
                    .unwrap();
            }
        }
        "draw" => {
            let mut session = Session::default();
            let layer = session.add_layer(&mut doc);
            for i in 0..=24 {
                let phase = match i {
                    0 => Phase::Started,
                    24 => Phase::Ended,
                    _ => Phase::Moved,
                };
                session.pointer(
                    &mut doc,
                    1,
                    phase,
                    [50.0 + i as f32 * 4.0, 80.0],
                    0.2 + i as f32 / 40.0,
                    false,
                );
            }
            assert_eq!(doc.strokes(layer, 0).len(), 1);
        }
        _ => panic!("unknown exchange operation"),
    }
    fs::write(
        dir.join("delta"),
        [Document::FORMAT.as_slice(), &doc.update_since(&before)].concat(),
    )
    .unwrap();
    fs::write(dir.join("output"), doc.encode()).unwrap();
}
