use std::{panic::catch_unwind, sync::Arc};

use hayro::hayro_syntax::Pdf;

/// Page sizes in points after rotation and crop; `Err` for anything unparsable, encrypted or empty.
pub fn page_sizes(bytes: &Arc<[u8]>) -> Result<Vec<[f32; 2]>, String> {
    let bytes = bytes.clone();
    catch_unwind(move || {
        let pdf = Pdf::new(Arc::new(bytes)).map_err(|e| format!("{e:?}"))?;
        let sizes: Vec<[f32; 2]> = pdf
            .pages()
            .iter()
            .map(|p| p.render_dimensions())
            .map(|(w, h)| [w, h])
            .collect();
        if sizes.is_empty() {
            return Err("no pages".into());
        }
        if sizes.iter().flatten().any(|v| !v.is_finite() || *v <= 0.0) {
            return Err("invalid page size".into());
        }
        Ok(sizes)
    })
    .unwrap_or_else(|_| Err("parser panicked".into()))
}
