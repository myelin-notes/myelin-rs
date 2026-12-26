use super::PreviousInkLocation;
use crate::block::{BlockId, Id};

/// PDF page placement for geometry retained in its permanent ink owner.
/// A point `g` projects as `origin + scale * displacement + (scale / reference_scale) * g`.
/// An unresolved target uses `fallback_scale * g + fallback`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfInkPlacement {
    pub frame: BlockId,
    pub page: Id,
    pub previous: PreviousInkLocation,
    pub displacement: [f32; 2],
    pub reference_scale: f32,
    pub fallback: [f32; 2],
    pub fallback_scale: f32,
}

impl PdfInkPlacement {
    const TAG: u8 = 3;
    const VERSION: u8 = 1;
    const LENGTH: usize = 76;

    fn valid(&self) -> bool {
        self.reference_scale.is_finite()
            && self.reference_scale > 0.
            && self.fallback_scale.is_finite()
            && self.fallback_scale > 0.
            && self
                .displacement
                .into_iter()
                .chain(self.fallback)
                .all(f32::is_finite)
    }

    /// Translation and uniform scale from permanent ink coordinates into the current PDF placement.
    pub fn projected_affine(&self, origin: [f32; 2], scale: f32) -> Option<([f32; 2], f32)> {
        if !self.valid() || !scale.is_finite() || scale <= 0. {
            return None;
        }
        let offset =
            std::array::from_fn(|axis| self.displacement[axis].mul_add(scale, origin[axis]));
        let coefficient = scale / self.reference_scale;
        (offset.iter().all(|v| v.is_finite()) && coefficient.is_finite() && coefficient > 0.)
            .then_some((offset, coefficient))
    }

    /// Translation and uniform scale from permanent ink coordinates into the authored fallback.
    pub fn fallback_affine(&self) -> Option<([f32; 2], f32)> {
        self.valid().then_some((self.fallback, self.fallback_scale))
    }

    pub fn encode(&self) -> Option<Vec<u8>> {
        if !self.valid() {
            return None;
        }
        let (previous, flag) = match self.previous {
            PreviousInkLocation::Layer(id) => (id, 0),
            PreviousInkLocation::Page(id) => (id, 1),
        };
        let mut bytes = Vec::with_capacity(Self::LENGTH);
        bytes.extend([Self::TAG, Self::VERSION, flag, 0]);
        for id in [self.frame, self.page, previous] {
            bytes.extend_from_slice(id.as_bytes());
        }
        for value in self
            .displacement
            .into_iter()
            .chain([self.reference_scale])
            .chain(self.fallback)
            .chain([self.fallback_scale])
        {
            bytes.extend(value.to_le_bytes());
        }
        Some(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; Self::LENGTH] = bytes.try_into().ok()?;
        if bytes[..2] != [Self::TAG, Self::VERSION] || bytes[2] > 1 || bytes[3] != 0 {
            return None;
        }
        let id = |at: usize| Id::from_bytes(bytes[at..at + 16].try_into().ok()?);
        let number = |at: usize| f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let previous = id(36)?;
        let placement = Self {
            frame: id(4)?,
            page: id(20)?,
            previous: if bytes[2] == 0 {
                PreviousInkLocation::Layer(previous)
            } else {
                PreviousInkLocation::Page(previous)
            },
            displacement: [number(52), number(56)],
            reference_scale: number(60),
            fallback: [number(64), number(68)],
            fallback_scale: number(72),
        };
        placement.valid().then_some(placement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: [u8; 76] = [
        3, 1, 1, 0, // tag, version, previous is a page frame, reserved
        0x10, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 1, // frame
        0x20, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 2, // page
        0x30, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 3, // previous
        0, 0, 0x80, 0x3f, 0, 0, 0, 0xc0, // displacement (1, -2)
        0, 0, 0, 0x3f, // reference scale 0.5
        0, 0, 0xc0, 0x40, 0, 0, 0, 0x41, // fallback (6, 8)
        0, 0, 0, 0x40, // fallback scale 2
    ];

    #[test]
    fn projection_changes_scale_without_rewriting_the_authored_fallback() {
        let placement = PdfInkPlacement::decode(&FIXTURE).unwrap();
        assert_eq!(
            placement.projected_affine([10., 20.], 2.),
            Some(([12., 16.], 4.))
        );
        assert_eq!(
            placement.projected_affine([20., 40.], 1.),
            Some(([21., 38.], 2.))
        );
        assert_eq!(placement.fallback_affine(), Some(([6., 8.], 2.)));
        assert!(placement.projected_affine([0.; 2], 0.).is_none());
        assert!(placement.projected_affine([0.; 2], f32::MAX).is_none());
        assert_eq!(placement.encode().unwrap(), FIXTURE);
    }

    #[test]
    fn reads_independent_pdf_ink_placement_fixture() {
        let placement = PdfInkPlacement::decode(&FIXTURE).unwrap();
        let previous = "30000000-0000-4000-8000-000000000003".parse().unwrap();
        assert_eq!(
            placement,
            PdfInkPlacement {
                frame: "10000000-0000-4000-8000-000000000001".parse().unwrap(),
                page: "20000000-0000-4000-8000-000000000002".parse().unwrap(),
                previous: PreviousInkLocation::Page(previous),
                displacement: [1., -2.],
                reference_scale: 0.5,
                fallback: [6., 8.],
                fallback_scale: 2.,
            }
        );
        assert_eq!(placement.encode().unwrap(), FIXTURE);
        let mut layer = FIXTURE;
        layer[2] = 0;
        assert_eq!(
            PdfInkPlacement::decode(&layer).unwrap().previous,
            PreviousInkLocation::Layer(previous)
        );
    }

    #[test]
    fn rejects_malformed_pdf_ink_placement() {
        let invalid_fields = [
            (0, 4), // unknown tag
            (1, 2), // unknown version
            (2, 2), // unknown previous kind
            (3, 1), // nonzero reserved flags
        ];
        for (index, value) in invalid_fields {
            let mut invalid = FIXTURE;
            invalid[index] = value;
            assert!(PdfInkPlacement::decode(&invalid).is_none());
        }
        for offset in [4, 20, 36] {
            let mut invalid = FIXTURE;
            invalid[offset..offset + 16].fill(0);
            assert!(PdfInkPlacement::decode(&invalid).is_none());
        }
        for (offset, value) in [
            (52, f32::NAN),
            (60, 0.),
            (60, -1.),
            (60, f32::INFINITY),
            (68, f32::INFINITY),
            (72, 0.),
            (72, -1.),
            (72, f32::NAN),
        ] {
            let mut invalid = FIXTURE;
            invalid[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(PdfInkPlacement::decode(&invalid).is_none());
        }
        let mut trailing = FIXTURE.to_vec();
        trailing.push(0);
        assert!(PdfInkPlacement::decode(&trailing).is_none());
        assert!(PdfInkPlacement::decode(&FIXTURE[..75]).is_none());
    }
}
