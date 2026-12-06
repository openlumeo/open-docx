//! Namespace classes used with [`lumeo_core::xmltree::XmlDoc`].
//!
//! Every part is parsed with [`classify`], so `doc.is(node, W, "p")` is true
//! for a paragraph whatever prefix the file binds to WordprocessingML, in the
//! transitional and in the strict (ISO) namespace alike.

use lumeo_core::xmltree::NS_OTHER;

pub use lumeo_core::xmltree::{NS_NONE, NS_XML};

/// WordprocessingML main (`w:`).
pub const W: u8 = 1;
/// Office relationships (`r:id`, `r:embed`).
pub const R: u8 = 2;
/// Markup compatibility (`mc:AlternateContent`).
pub const MC: u8 = 3;
pub const W14: u8 = 4;
pub const W15: u8 = 5;
/// DrawingML wordprocessing drawing (`wp:inline`, `wp:docPr`).
pub const WP: u8 = 6;
/// DrawingML main (`a:blip`).
pub const A: u8 = 7;
/// Word shapes (`wps:txbx`).
pub const WPS: u8 = 8;
/// VML (`v:textbox`, `v:imagedata`).
pub const V: u8 = 9;
/// Office math (`m:oMath`).
pub const M: u8 = 10;
/// Package relationships (`Relationships` / `Relationship` in .rels parts).
pub const REL: u8 = 11;
/// DrawingML picture (`pic:pic`).
pub const PIC: u8 = 12;
/// `w16cid` comment ids.
pub const W16CID: u8 = 13;
/// `w16cex` extensible comments.
pub const W16CEX: u8 = 14;
/// Content types.
pub const CT: u8 = 15;

pub fn classify(uri: &str) -> u8 {
    match uri {
        "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
        | "http://purl.oclc.org/ooxml/wordprocessingml/main" => W,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
        | "http://purl.oclc.org/ooxml/officeDocument/relationships" => R,
        "http://schemas.openxmlformats.org/markup-compatibility/2006" => MC,
        "http://schemas.microsoft.com/office/word/2010/wordml" => W14,
        "http://schemas.microsoft.com/office/word/2012/wordml" => W15,
        "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
        | "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing" => WP,
        "http://schemas.openxmlformats.org/drawingml/2006/main"
        | "http://purl.oclc.org/ooxml/drawingml/main" => A,
        "http://schemas.microsoft.com/office/word/2010/wordprocessingShape" => WPS,
        "urn:schemas-microsoft-com:vml" => V,
        "http://schemas.openxmlformats.org/officeDocument/2006/math"
        | "http://purl.oclc.org/ooxml/officeDocument/math" => M,
        "http://schemas.openxmlformats.org/package/2006/relationships" => REL,
        "http://schemas.openxmlformats.org/drawingml/2006/picture"
        | "http://purl.oclc.org/ooxml/drawingml/picture" => PIC,
        "http://schemas.microsoft.com/office/word/2016/wordml/cid" => W16CID,
        "http://schemas.microsoft.com/office/word/2018/wordml/cex" => W16CEX,
        "http://schemas.openxmlformats.org/package/2006/content-types" => CT,
        _ => NS_OTHER,
    }
}

pub const REL_HYPERLINK: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
