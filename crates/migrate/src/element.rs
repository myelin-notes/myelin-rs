use myelin_core::{anchor::SharedGap, block::Id};
use sha2::{Digest, Sha256};
use yrs::{Any, Map, MapRef, Out, ReadTxn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Stroke,
    Text,
    Image,
    Page,
    Pdf,
    Shape,
    Latex,
    Audio,
    Output,
    Flag,
    Widget,
}

impl Kind {
    pub fn read(number: f64) -> Option<Self> {
        const ALL: [Kind; 11] = [
            Kind::Stroke,
            Kind::Text,
            Kind::Image,
            Kind::Page,
            Kind::Pdf,
            Kind::Shape,
            Kind::Latex,
            Kind::Audio,
            Kind::Output,
            Kind::Flag,
            Kind::Widget,
        ];
        let index = number as usize;
        ALL.get(index).copied().filter(|_| index as f64 == number)
    }

    /// The keys that Tauri reads from an element of this kind, besides those every element has.
    pub fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Stroke => &[
                "points",
                "color",
                "size",
                "stabilization",
                "hasPressure",
                "simulatePressure",
                "dashed",
            ],
            Self::Text => &[
                "text",
                "richText",
                "color",
                "fontSize",
                "fontFamily",
                "bold",
                "italic",
                "boxWidth",
                "boxHeight",
            ],
            Self::Image => &[
                "imageData",
                "naturalWidth",
                "naturalHeight",
                "cropX",
                "cropY",
                "cropW",
                "cropH",
                "sourceUrl",
            ],
            Self::Page => &[
                "displayName",
                "pageWidth",
                "pageHeight",
                "pageLayout",
                "pageMargin",
                "pagePreset",
                "showPageNumbers",
                "lineSpacing",
                "contentFormat",
            ],
            Self::Pdf => &[
                "pdfData",
                "fileName",
                "pageSizes",
                "pageOrder",
                "pageOrderCustom",
                "pageLayout",
                "pdfText",
            ],
            Self::Shape => &["shapeType", "geom", "color", "size", "dashed", "filled"],
            Self::Latex => &["latex"],
            Self::Audio => &[
                "audioData",
                "mimeType",
                "duration",
                "fileName",
                "transcriptSegments",
                "creatorPeerId",
                "transcribingPeerId",
            ],
            Self::Output => &[
                "frameUuid",
                "blockId",
                "detached",
                "savedOutput",
                "autoSize",
                "width",
                "height",
            ],
            Self::Flag => &["label", "flagTypeId"],
            Self::Widget => &["html", "state", "autoSize", "width", "height"],
        }
    }
}

/// `world = offset + R(angle) · S(scale) · local`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    pub offset: [f64; 2],
    pub scale: [f64; 2],
    pub angle: f64,
}

impl Pose {
    pub fn apply(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let (sin, cos) = self.angle.sin_cos();
        let [x, y] = [x * self.scale[0], y * self.scale[1]];
        [
            self.offset[0] + cos * x - sin * y,
            self.offset[1] + sin * x + cos * y,
        ]
    }

    pub fn is_finite(&self) -> bool {
        (self.offset.iter().chain(&self.scale))
            .chain([&self.angle])
            .all(|v| (*v as f32).is_finite())
    }
}

pub(crate) struct Element {
    pub id: Id,
    pub map: MapRef,
    pub kind: Kind,
    pub pose: Pose,
    pub locked: bool,
    pub makes_space: bool,
    pub anchor: Option<Anchor>,
}

pub(crate) enum Anchor {
    Text(TextAnchor),
    Pdf(PdfAnchor),
}

impl Anchor {
    pub fn frame(&self) -> Id {
        match self {
            Self::Text(a) => a.frame,
            Self::Pdf(a) => a.frame,
        }
    }
}

pub(crate) struct TextAnchor {
    pub frame: Id,
    /// Yjs relative positions, as bytes: the place in the text, and the block it was in.
    pub position: Option<Vec<u8>>,
    pub block: Option<Vec<u8>>,
    pub space_before: f64,
    pub offset: [f64; 2],
    pub shared: Option<SharedGap>,
}

pub(crate) struct PdfAnchor {
    pub frame: Id,
    pub page: PageKey,
    pub at: [f64; 2],
    pub scale: [f64; 2],
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PageKey {
    Original(usize),
    Blank(String),
}

/// The UUID an element keeps. A string that is not a canonical UUID always gives the same one.
pub(crate) fn id_of(text: &str) -> Id {
    text.parse().unwrap_or_else(|()| {
        let hash = Sha256::digest([b"myelin-element:", text.as_bytes()].concat());
        let mut bytes: [u8; 16] = hash[..16].try_into().unwrap();
        // Marked as an RFC 9562 version 8 UUID.
        bytes[6] = bytes[6] & 0x0f | 0x80;
        bytes[8] = bytes[8] & 0x3f | 0x80;
        Id::from_u128(u128::from_be_bytes(bytes))
    })
}

/// Reads of an element's keys as the Tauri app makes them.
pub(crate) trait Fields {
    fn any(&self, txn: &impl ReadTxn, key: &str) -> Option<Any>;

    fn num(&self, txn: &impl ReadTxn, key: &str) -> Option<f64> {
        number(&self.any(txn, key)?)
    }

    fn string(&self, txn: &impl ReadTxn, key: &str) -> Option<String> {
        match self.any(txn, key)? {
            Any::String(s) => Some(s.to_string()),
            _ => None,
        }
    }

    fn is(&self, txn: &impl ReadTxn, key: &str, on: bool) -> bool {
        self.any(txn, key) == Some(Any::Bool(on))
    }
}

impl Fields for MapRef {
    fn any(&self, txn: &impl ReadTxn, key: &str) -> Option<Any> {
        match self.get(txn, key)? {
            Out::Any(value) => Some(value),
            _ => None,
        }
    }
}

pub(crate) fn number(value: &Any) -> Option<f64> {
    match value {
        Any::Number(n) => n.as_f64(),
        _ => None,
    }
}

pub(crate) fn field<'a>(value: &'a Any, key: &str) -> Option<&'a Any> {
    match value {
        Any::Map(map) => map.get(key),
        _ => None,
    }
}
