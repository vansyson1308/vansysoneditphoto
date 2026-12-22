//! What a file says about its photographer: where a picture was taken, when, with which camera.
//!
//! Removing it is for the copy that leaves the house. The document changes only through
//! `photo.cleanMetadata`, one undoable step; an exporter uses [`cleaned`] on a copy.

use std::sync::Arc;

use magicpic_doc::{Document, LayerContent, SmartSource};
use serde_json::{Value, json};

use super::{bad, known, opt, spec};
use crate::commands::CommandSpec;
use crate::{Result, Session};

const CLEAN: &str = "photo.cleanMetadata";
const GPS_TAG: u16 = 0x8825;

/// How much to leave out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remove {
    /// The recorded position and place names (EXIF, XMP, IPTC and text).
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

/// Whether an XMP name says where a picture was taken: positions under any writer's prefix and
/// spelling (`exif:GPSLatitude`, `drone-dji:GpsLatitude`), and the places of IPTC and Photoshop.
fn is_place(name: &str) -> bool {
    const PLACES: [&str; 13] = [
        "city",
        "state",
        "provincestate",
        "country",
        "countryname",
        "countrycode",
        "location",
        "sublocation",
        "locationcreated",
        "locationshown",
        "locationname",
        "locationid",
        "worldregion",
    ];
    let local = name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase();
    ["gps", "latitude", "longitude"].iter().any(|w| local.contains(w)) || PLACES.contains(&local.as_str())
}

/// The next piece of markup in `x`, which starts with `<`: its length.
fn markup(x: &str) -> Option<usize> {
    for (open, close) in [("<?", "?>"), ("<!--", "-->"), ("<![CDATA[", "]]>")] {
        if x.starts_with(open) {
            return x.get(open.len()..)?.find(close).map(|n| open.len() + n + close.len());
        }
    }
    let mut quote = None;
    x.char_indices().find_map(|(i, c)| {
        match (quote, c) {
            (Some(q), _) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(i + 1),
            _ => {}
        }
        None
    })
}

/// The name in a tag such as `<a:b c="d">` or `</a:b>`; empty for other markup.
fn tag_name(tag: &str) -> &str {
    let t = tag.trim_start_matches('<').trim_start_matches('/');
    t.split(|c: char| c.is_whitespace() || matches!(c, '/' | '>')).next().unwrap_or_default()
}

/// `tag` without the attributes that name a place.
fn tag_without_place(tag: &str) -> Option<String> {
    let head = 1 + tag_name(tag).len();
    let mut out = tag.get(..head)?.to_string();
    let mut rest = tag.get(head..)?;
    loop {
        let body = rest.trim_start();
        if body.is_empty() || body == ">" || body == "/>" {
            out.push_str(rest);
            return Some(out);
        }
        let equals = body.find('=')?;
        let value = body.get(equals + 1..)?.trim_start();
        let mark = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let after = value.get(1..)?.find(mark).and_then(|n| value.get(n + 2..))?;
        if !is_place(body.get(..equals)?.trim_end()) {
            out.push_str(rest.get(..rest.len() - after.len())?);
        }
        rest = after;
    }
}

/// `xmp` without the properties that say where the picture was taken, written as attributes or as
/// elements. One pass over the text. `None` when it is not well formed.
fn xmp_without_place(xmp: &str) -> Option<String> {
    let mut out = String::with_capacity(xmp.len());
    let mut rest = xmp;
    // The element being left out, and how many of its name are open.
    let mut skipping: Option<(&str, usize)> = None;
    while let Some(at) = rest.find('<') {
        let (text, from) = (rest.get(..at)?, rest.get(at..)?);
        let (tag, after) = from.split_at_checked(markup(from)?)?;
        rest = after;
        if skipping.is_none() {
            out.push_str(text);
        }
        let name = tag_name(tag);
        let (close, alone) = (tag.starts_with("</"), tag.ends_with("/>"));
        if let Some((skipped, open)) = &mut skipping {
            if name == *skipped && !alone {
                *open = if close { *open - 1 } else { *open + 1 };
                if *open == 0 {
                    skipping = None;
                }
            }
        } else if close || tag.starts_with("<?") || tag.starts_with("<!") {
            out.push_str(tag);
        } else if !is_place(name) {
            out.push_str(&tag_without_place(tag)?);
        } else if !alone {
            skipping = Some((name, 1));
        }
    }
    out.push_str(rest);
    skipping.is_none().then_some(out)
}

fn xmp_has_place(xmp: &str) -> bool {
    xmp_without_place(xmp).map_or_else(|| xmp.to_ascii_lowercase().contains("gps"), |x| x != xmp)
}

/// An IPTC-IIM block without city, sublocation, region, country and location codes. `None` when it
/// can't be followed.
fn iptc_without_place(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(b.len());
    let mut rest = b;
    while !rest.is_empty() {
        let [0x1c, record, set, hi, lo, ..] = rest else {
            // Padding at the end.
            return rest.iter().all(|v| *v == 0).then_some(out);
        };
        let len = u16::from_be_bytes([*hi, *lo]);
        if len & 0x8000 != 0 {
            return None;
        }
        let (field, after) = rest.split_at_checked(5 + usize::from(len))?;
        if !(*record == 2 && matches!(set, 26 | 27 | 90 | 92 | 95 | 100 | 101)) {
            out.extend_from_slice(field);
        }
        rest = after;
    }
    Some(out)
}

fn text_has_place((key, value): &(String, String)) -> bool {
    // PNG writers also keep whole EXIF and XMP blocks as text.
    let k = key.to_ascii_lowercase();
    is_place(key) || k.starts_with("raw profile type") || k == "xml:com.adobe.xmp" || value.to_ascii_lowercase().contains("gps")
}

/// One of Photoshop's own copies of the file's data, without the place. `None`: leave it out.
fn resource_without_place(id: u16, data: &[u8]) -> Option<Vec<u8>> {
    match id {
        0x0404 => iptc_without_place(data),
        0x0422 | 0x0423 if has_gps(data) => without_gps(data),
        0x0424 => xmp_without_place(std::str::from_utf8(data).ok()?).map(String::into_bytes),
        _ => Some(data.to_vec()),
    }
}

/// Whether the file's data says where the picture was taken, and whether it holds camera data.
pub(crate) fn private_data(doc: &Document) -> (bool, bool) {
    let m = &doc.metadata;
    let exif = m.exif.as_deref().map(Vec::as_slice);
    let xmp = m.xmp.as_deref().unwrap_or_default();
    let place = exif.is_some_and(has_gps)
        || xmp_has_place(xmp)
        || m.text.iter().any(text_has_place)
        || m.psd_resources.iter().any(|(id, _, d)| match id {
            0x0404 => iptc_without_place(d).is_none_or(|x| x.len() < d.iter().rposition(|v| *v != 0).map_or(0, |n| n + 1)),
            0x0422 | 0x0423 => has_gps(d),
            0x0424 => std::str::from_utf8(d).is_ok_and(xmp_has_place),
            _ => false,
        });
    (place, exif.is_some() || xmp.contains("exif:") || xmp.contains("tiff:Model"))
}

/// Whether a file inside the document carries data of its own about where and how it was taken.
fn carries_data(b: &[u8]) -> bool {
    let has = |mark: &[u8]| b.windows(mark.len()).any(|w| w == mark);
    // TIFF and most camera raws are EXIF from their first byte on.
    b.starts_with(b"II*\0")
        || b.starts_with(b"MM\0*")
        || (b.get(4..8) == Some(b"ftyp") && has(b"Exif"))
        || [b"Exif\0\0".as_slice(), b"eXIf", b"http://ns.adobe.com/xap/1.0/\0", b"exif:"].into_iter().any(has)
}

/// Placed originals (smart objects) that keep their own camera data in a layered file. They are
/// whole files, which this command does not take apart.
pub fn embedded_originals(doc: &Document) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, _, l) in doc.walk() {
        if let LayerContent::Smart(o) = &l.content
            && let SmartSource::Embedded { bytes, .. } = &o.source
            && carries_data(bytes)
        {
            out.push(l.name.clone());
        }
    }
    if out.is_empty() && doc.metadata.psd_global_blocks.iter().any(|(_, key, data)| key.starts_with(b"ln") && carries_data(data)) {
        out.push("a file embedded in the PSD".into());
    }
    out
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
                m.xmp = xmp_without_place(&x).map(Arc::from);
            }
            m.text.retain(|x| !text_has_place(x));
            m.psd_resources.retain_mut(|(id, _, data)| {
                if !matches!(id, 0x0404 | 0x0422..=0x0424) {
                    return true;
                }
                let less = resource_without_place(*id, data);
                if let Some(x) = less.as_ref().filter(|x| x.as_slice() != data.as_slice()) {
                    *data = Arc::new(x.clone());
                }
                less.is_some()
            });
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
    known(CLEAN, p, &["remove", "expectRevision", "expectDocument"])?;
    super::plan::guard(s, CLEAN, p)?;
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
    let inside = s.active().map(|d| embedded_originals(&d.doc)).unwrap_or_default();
    let warning = (!inside.is_empty())
        .then_some("These placed originals keep their own camera data and place in a layered file. Send a flat copy (JPEG, PNG), or rasterize them first");
    Ok(json!({
        "changed": changed, "hasLocation": location, "hasCameraData": camera, "embeddedOriginals": inside, "warning": warning,
        "note": "Text and faces in the picture itself, layer names and the file name are not touched",
    }))
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec(
        CLEAN,
        "Remove Private Data",
        r##"{"remove":"location"="location" (the recorded position and place names)|"all" (all camera data, captions and the photographic record)} → {changed,hasLocation,hasCameraData,embeddedOriginals,warning} (one undo step; to keep them in the master, save it first, or pass `metadata` to doc_save)"##,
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
        let y = xmp_without_place(x).unwrap();
        assert!(!y.contains("GPS") && !y.contains("105") && y.contains("ISO=\"100\"") && y.contains("Hà Nội"), "{y}");
        assert!(xmp_without_place("<a exif:GPSLatitude=\"2").is_none());
        // Other writers, other spellings, whole structures.
        let x = r#"<?xpacket begin=''?><!-- a > b --><r a='1' drone-dji:GpsLatitude = "+21.03" photoshop:City='Hà Nội' b="x>y"><e:LocationCreated><rdf:li e:CountryName="VN"><e:LocationCreated/></rdf:li></e:LocationCreated><dc:title>State of things</dc:title></r>"#;
        let y = xmp_without_place(x).unwrap();
        assert_eq!(y, r#"<?xpacket begin=''?><!-- a > b --><r a='1' b="x>y"><dc:title>State of things</dc:title></r>"#);
        assert!(xmp_has_place(x) && !xmp_has_place(&y));
        // Damaged text ends in an answer, and a hostile one takes a moment, not minutes.
        for n in (0..x.len()).filter(|n| x.is_char_boundary(*n)) {
            let _ = xmp_without_place(&x[..n]);
        }
        let hostile = format!("<r {}/>", r#"exif:GPSA="1" "#.repeat(200_000));
        assert_eq!(xmp_without_place(&hostile).unwrap().trim_end(), "<r />");
    }

    #[test]
    fn a_place_is_taken_out_of_iptc_and_text() {
        let set = |n: u8, v: &str| [&[0x1c, 2, n, 0, v.len() as u8], v.as_bytes()].concat();
        let b = [set(5, "Title"), set(90, "Hanoi"), set(101, "Vietnam"), set(80, "By me"), vec![0]].concat();
        assert_eq!(iptc_without_place(&b).unwrap(), [set(5, "Title"), set(80, "By me")].concat());
        assert!(iptc_without_place(&b[..12]).is_none() && iptc_without_place(&[0x1c, 2, 90, 0x80, 4, 0, 0, 0, 1]).is_none());
        let mut d = Document::new("x", magicpic_geom::Size::new(4, 4), magicpic_color::ColorMode::Rgb, magicpic_color::SampleType::U8);
        d.metadata.psd_resources.push((0x0404, String::new(), Arc::new(b)));
        d.metadata.text = vec![("Location".into(), "Hanoi".into()), ("Title".into(), "x".into())];
        assert!(private_data(&d).0);
        let c = cleaned(&d, Remove::Location);
        assert!(!private_data(&c).0);
        assert_eq!((c.metadata.text.len(), c.metadata.psd_resources.len()), (1, 1));
    }
}
