//! What a file says about its photographer: where a picture was taken, when, with which camera.
//!
//! Removing it is for the copy that leaves the house. The document changes only through
//! `photo.cleanMetadata`, one undoable step; an exporter uses [`cleaned`] on a copy.

use std::sync::Arc;

use magicpic_doc::Document;
use serde_json::{Value, json};

use super::{bad, known, opt, spec};
use crate::commands::CommandSpec;
use crate::{Result, Session};

const CLEAN: &str = "photo.cleanMetadata";
const GPS_TAG: u16 = 0x8825;

/// How much to leave out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remove {
    /// The recorded position (EXIF GPS directory, XMP `exif:GPS…`).
    Location,
    /// Everything the file says about itself: EXIF, XMP, IPTC and free text, and the
    /// photographic record.
    All,
}

impl Remove {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "location" => Some(Remove::Location),
            "all" => Some(Remove::All),
            _ => None,
        }
    }
}

/// Reads and writes numbers of an EXIF block at its own byte order.
struct Tiff {
    /// Bytes before the TIFF header (`Exif\0\0`).
    skip: usize,
    little: bool,
}

impl Tiff {
    fn of(b: &[u8]) -> Option<Self> {
        let skip = if b.starts_with(b"Exif\0\0") { 6 } else { 0 };
        let little = match b.get(skip..skip + 2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        Some(Tiff { skip, little })
    }
    fn u16(&self, b: &[u8], at: usize) -> Option<u16> {
        let at = at.checked_add(self.skip)?;
        let x = b.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little { u16::from_le_bytes(x) } else { u16::from_be_bytes(x) })
    }
    fn u32(&self, b: &[u8], at: usize) -> Option<u32> {
        let at = at.checked_add(self.skip)?;
        let x = b.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little { u32::from_le_bytes(x) } else { u32::from_be_bytes(x) })
    }
    /// The first directory: where it starts and how many entries it has.
    fn first(&self, b: &[u8]) -> Option<(usize, usize)> {
        let ifd = self.u32(b, 4)? as usize;
        Some((ifd, usize::from(self.u16(b, ifd)?)))
    }
    /// Which entry of the first directory names the GPS directory, and where that is.
    fn gps(&self, b: &[u8]) -> Option<(usize, usize)> {
        let (ifd, n) = self.first(b)?;
        (0..n).find_map(|k| {
            let at = ifd.checked_add(2 + k * 12)?;
            (self.u16(b, at)? == GPS_TAG).then(|| self.u32(b, at + 8).map(|g| (k, g as usize)))?
        })
    }
}

fn has_gps(b: &[u8]) -> bool {
    Tiff::of(b).is_some_and(|t| t.gps(b).is_some_and(|(_, g)| t.u16(b, g).is_some_and(|n| n > 0)))
}

/// `exif` without its GPS directory: the values are overwritten with zeros and the entry that
/// names it is taken out. `None` when the block can't be followed.
fn without_gps(exif: &[u8]) -> Option<Vec<u8>> {
    let mut b = exif.to_vec();
    let t = Tiff::of(&b)?;
    while let Some((entry, gps)) = t.gps(&b) {
        // Type sizes of TIFF 6.0: BYTE, ASCII, SHORT, LONG, RATIONAL, SBYTE, UNDEFINED, SSHORT, SLONG, SRATIONAL.
        const SIZES: [usize; 11] = [0, 1, 1, 2, 4, 8, 1, 1, 2, 4, 8];
        let n = usize::from(t.u16(&b, gps)?);
        for k in 0..n {
            let at = gps.checked_add(2 + k * 12)?;
            let size = SIZES.get(usize::from(t.u16(&b, at.checked_add(2)?)?)).copied()?.checked_mul(t.u32(&b, at.checked_add(4)?)? as usize)?;
            if size > 4 {
                let from = (t.u32(&b, at.checked_add(8)?)? as usize).checked_add(t.skip)?;
                b.get_mut(from..from.checked_add(size)?)?.fill(0);
            }
        }
        let table = gps.checked_add(t.skip)?;
        b.get_mut(table..table.checked_add(2 + n * 12)?)?.fill(0);
        // The later entries and the link to the next directory move up over the entry.
        let (ifd, count) = t.first(&b)?;
        let at = ifd.checked_add(t.skip)?;
        let (gone, end) = (at.checked_add(2 + entry * 12)?, at.checked_add(2 + count * 12 + 4)?);
        if end > b.len() || count == 0 {
            return None;
        }
        b.copy_within(gone + 12..end, gone);
        b.get_mut(end - 12..end)?.fill(0);
        let left = u16::try_from(count - 1).ok()?;
        b.get_mut(at..at + 2)?.copy_from_slice(&if t.little { left.to_le_bytes() } else { left.to_be_bytes() });
    }
    Some(b)
}

/// `xmp` without `exif:GPS…` properties, written as attributes or as elements. `None` when one
/// can't be cut out cleanly.
fn xmp_without_gps(xmp: &str) -> Option<String> {
    let mut x = xmp.to_string();
    while let Some(at) = x.find("exif:GPS") {
        let name_end = x.get(at..)?.find(|c: char| !(c.is_ascii_alphanumeric() || c == ':')).map(|n| at + n)?;
        let name = x.get(at..name_end)?.to_string();
        let end = if x.get(..at)?.ends_with('<') {
            let open_end = at + x.get(at..)?.find('>')?;
            if x.get(..open_end)?.ends_with('/') {
                open_end + 1
            } else {
                let close = format!("</{name}>");
                at + x.get(at..)?.find(&close)? + close.len()
            }
        } else {
            let rest = x.get(name_end..)?;
            let quote = rest.find(['"', '\''])?;
            let mark = rest.get(quote..)?.chars().next()?;
            name_end + quote + 1 + rest.get(quote + 1..)?.find(mark)? + 1
        };
        let start = if x.get(..at)?.ends_with('<') { at - 1 } else { at };
        x.replace_range(start..end, "");
    }
    // Under another prefix, or in another writer's words.
    (!x.contains("GPS")).then_some(x)
}

/// Whether the file's data says where the picture was taken, and whether it holds camera data.
pub(crate) fn private_data(doc: &Document) -> (bool, bool) {
    let exif = doc.metadata.exif.as_deref().map(Vec::as_slice);
    let xmp = doc.metadata.xmp.as_deref().unwrap_or_default();
    (exif.is_some_and(has_gps) || xmp.contains("GPSL"), exif.is_some() || xmp.contains("exif:") || xmp.contains("tiff:Model"))
}

/// `doc` with less said about it. A block that can't be read well enough to take the position
/// out is left out whole.
pub fn cleaned(doc: &Document, what: Remove) -> Document {
    let mut d = doc.clone();
    let m = &mut d.metadata;
    match what {
        Remove::Location => {
            if let Some(e) = m.exif.take() {
                m.exif = if has_gps(&e) { without_gps(&e).map(Arc::new) } else { Some(e) };
            }
            if let Some(x) = m.xmp.take() {
                m.xmp = if x.contains("GPS") { xmp_without_gps(&x).map(Arc::from) } else { Some(x) };
            }
        }
        Remove::All => {
            m.exif = None;
            m.xmp = None;
            m.text.clear();
            // IPTC (0x0404), captions, EXIF and XMP as Photoshop keeps them.
            m.psd_resources.retain(|(id, _, _)| !matches!(id, 0x0404 | 0x03F0 | 0x0422..=0x0425));
            d.notes.retain(|n| !super::record::is_record(n));
        }
    }
    d
}

fn clean(s: &mut Session, p: &Value) -> Result<Value> {
    known(CLEAN, p, &["remove"])?;
    let what = opt::<String>(CLEAN, p, "remove")?.unwrap_or_else(|| "location".into());
    let what = Remove::parse(&what).ok_or_else(|| bad(CLEAN, "`remove` must be \"location\" or \"all\""))?;
    let doc = s.active().ok_or(crate::EngineError::NoDocument)?.doc.clone();
    let after = cleaned(&doc, what);
    let changed = after.metadata != doc.metadata || after.notes.len() != doc.notes.len();
    if changed {
        s.edit("Remove Private Data", |d, _| {
            d.metadata = after.metadata;
            d.notes = after.notes;
            Ok(())
        })?;
    }
    let (location, camera) = s.active().map(|d| private_data(&d.doc)).unwrap_or_default();
    Ok(
        json!({"changed": changed, "hasLocation": location, "hasCameraData": camera, "note": "Text and faces in the picture itself, layer names and the file name are not touched"}),
    )
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec(
        CLEAN,
        "Remove Private Data",
        r##"{"remove":"location"="location" (the recorded position)|"all" (all camera data, captions and the photographic record)} → {changed,hasLocation,hasCameraData} (one undo step; to keep them in the master, save it first, or pass `metadata` to doc_save)"##,
        clean,
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A block with Make, a GPS directory (latitude as three rationals) and Orientation after it.
    fn block(little: bool) -> Vec<u8> {
        let mut b = if little { b"Exif\0\0II*\0".to_vec() } else { b"Exif\0\0MM\0*".to_vec() };
        let s = |b: &mut Vec<u8>, v: u16| b.extend(if little { v.to_le_bytes() } else { v.to_be_bytes() });
        let l = |b: &mut Vec<u8>, v: u32| b.extend(if little { v.to_le_bytes() } else { v.to_be_bytes() });
        l(&mut b, 8);
        s(&mut b, 3);
        let entry = |b: &mut Vec<u8>, tag: u16, kind: u16, n: u32, v: u32| {
            s(b, tag);
            s(b, kind);
            l(b, n);
            l(b, v);
        };
        entry(&mut b, 0x010F, 2, 6, 50); // at 8+2+36+4
        entry(&mut b, GPS_TAG, 4, 1, 56);
        entry(&mut b, 0x9000, 4, 1, 77);
        l(&mut b, 0);
        b.extend(b"Canon\0");
        s(&mut b, 1);
        entry(&mut b, 2, 5, 3, 74);
        l(&mut b, 0);
        for v in [21u32, 1, 2, 1, 1234, 100] {
            l(&mut b, v);
        }
        b
    }

    #[test]
    fn a_position_is_taken_out_of_exif_and_the_rest_stays() {
        for little in [true, false] {
            let b = block(little);
            assert!(has_gps(&b));
            let c = without_gps(&b).unwrap();
            assert!(!has_gps(&c) && c.len() == b.len());
            assert_eq!(magicpic_algo::exif::read(&c).make.as_deref(), Some("Canon"));
            let t = Tiff::of(&c).unwrap();
            assert_eq!((t.first(&c).unwrap().1, t.u16(&c, 22), t.u32(&c, 30)), (2, Some(0x9000), Some(77)), "the entry after it moved up");
            assert!(c[c.len() - 24..].iter().all(|v| *v == 0), "the numbers themselves are gone");
            // Damaged blocks never panic.
            for n in 0..b.len() {
                let _ = (has_gps(&b[..n]), without_gps(&b[..n]));
                let mut broken = b.clone();
                broken[n] = 0xff;
                let _ = without_gps(&broken);
            }
        }
    }

    #[test]
    fn a_position_is_taken_out_of_xmp() {
        let x = r#"<r exif:GPSLatitude="21,1N" exif:ISO="100"><exif:GPSLongitude>105,51E</exif:GPSLongitude><exif:GPSX/><dc:title>Hà Nội</dc:title></r>"#;
        let y = xmp_without_gps(x).unwrap();
        assert!(!y.contains("GPS") && !y.contains("105") && y.contains("ISO=\"100\"") && y.contains("Hà Nội"), "{y}");
        assert!(xmp_without_gps("<a exif:GPSLatitude=\"2").is_none());
        assert!(xmp_without_gps("<a x:GPSLatitude=\"2\"/>").is_none(), "another prefix: the packet is left out whole");
    }
}
