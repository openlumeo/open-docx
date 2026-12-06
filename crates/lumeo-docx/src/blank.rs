//! A new, empty Word document, and the built-in styles new content needs.
//!
//! Everything here is a constant: no clock, no user name, no machine detail,
//! so the same call always gives the same bytes. The package is complete (a
//! document with one empty paragraph and a Letter page, a style sheet with
//! Normal, the headings, Title, the list, table, note, comment and link
//! styles, settings, a font table and the document properties) and opens in
//! Word in its current mode, not in compatibility mode.
//!
//! The style sheet has no theme behind it: fonts and colours are written
//! out (Calibri, Calibri Light, the Office heading blues).

use crate::invalid;
use lumeo_core::Result;

const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
pub(crate) const NS_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub(crate) const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CT_W: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

/// A built-in style the engine can write: `(style id, display name, type)`.
/// Looked up by display name, as Word names them in every language.
pub(crate) const BUILT_IN: &[(&str, &str, &str)] = &[
    ("Normal", "Normal", "paragraph"),
    ("Heading1", "heading 1", "paragraph"),
    ("Heading2", "heading 2", "paragraph"),
    ("Heading3", "heading 3", "paragraph"),
    ("Heading4", "heading 4", "paragraph"),
    ("Heading5", "heading 5", "paragraph"),
    ("Heading6", "heading 6", "paragraph"),
    ("Heading7", "heading 7", "paragraph"),
    ("Heading8", "heading 8", "paragraph"),
    ("Heading9", "heading 9", "paragraph"),
    ("Title", "Title", "paragraph"),
    ("Subtitle", "Subtitle", "paragraph"),
    ("ListParagraph", "List Paragraph", "paragraph"),
    ("Caption", "caption", "paragraph"),
    ("Header", "header", "paragraph"),
    ("Footer", "footer", "paragraph"),
    ("FootnoteText", "footnote text", "paragraph"),
    ("EndnoteText", "endnote text", "paragraph"),
    ("CommentText", "annotation text", "paragraph"),
    (
        "DefaultParagraphFont",
        "Default Paragraph Font",
        "character",
    ),
    ("Hyperlink", "Hyperlink", "character"),
    ("FootnoteReference", "footnote reference", "character"),
    ("EndnoteReference", "endnote reference", "character"),
    ("CommentReference", "annotation reference", "character"),
    ("TableNormal", "Normal Table", "table"),
    ("TableGrid", "Table Grid", "table"),
    ("NoList", "No List", "numbering"),
];

/// `(size in half points, colour, italic)` of heading 1 to 9; size 0 keeps
/// the body size.
const HEADINGS: [(u32, &str, bool); 9] = [
    (32, "2F5496", false),
    (26, "2F5496", false),
    (24, "1F3763", false),
    (0, "2F5496", true),
    (0, "2F5496", false),
    (0, "1F3763", false),
    (0, "1F3763", true),
    (21, "272727", false),
    (21, "272727", true),
];

fn heading(level: usize) -> String {
    let (size, colour, italic) = HEADINGS[level - 1];
    let before = if level == 1 { 240 } else { 40 };
    let sz = if size > 0 {
        format!(r#"<w:sz w:val="{size}"/><w:szCs w:val="{size}"/>"#)
    } else {
        String::new()
    };
    let i = if italic { "<w:i/><w:iCs/>" } else { "" };
    format!(
        r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{before}" w:after="0"/><w:outlineLvl w:val="{}"/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri Light" w:hAnsi="Calibri Light" w:eastAsia="Calibri Light" w:cs="Calibri Light"/>{i}<w:color w:val="{colour}"/>{sz}</w:rPr></w:style>"#,
        level - 1
    )
}

/// The definition of a built-in style, written with the `w:` prefix, by
/// style id as listed in [`BUILT_IN`].
pub(crate) fn style_xml(id: &str) -> Option<String> {
    if let Some(n) = id
        .strip_prefix("Heading")
        .and_then(|n| n.parse::<usize>().ok())
    {
        return (1..=9).contains(&n).then(|| heading(n));
    }
    let note_text = |id: &str, name: &str| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#
        )
    };
    let note_ref = |id: &str, name: &str| {
        format!(
            r#"<w:style w:type="character" w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>"#
        )
    };
    let page_edge = |id: &str, name: &str| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:pPr><w:tabs><w:tab w:val="center" w:pos="4680"/><w:tab w:val="right" w:pos="9360"/></w:tabs><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:style>"#
        )
    };
    let border =
        |side: &str| format!(r#"<w:{side} w:val="single" w:sz="4" w:space="0" w:color="auto"/>"#);
    Some(match id {
        "Normal" => r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>"#.to_string(),
        "Title" => r#"<w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="10"/><w:qFormat/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/><w:contextualSpacing/></w:pPr><w:rPr><w:rFonts w:ascii="Calibri Light" w:hAnsi="Calibri Light" w:eastAsia="Calibri Light" w:cs="Calibri Light"/><w:spacing w:val="-10"/><w:kern w:val="28"/><w:sz w:val="56"/><w:szCs w:val="56"/></w:rPr></w:style>"#.to_string(),
        "Subtitle" => r#"<w:style w:type="paragraph" w:styleId="Subtitle"><w:name w:val="Subtitle"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="11"/><w:qFormat/><w:rPr><w:color w:val="5A5A5A"/><w:spacing w:val="15"/></w:rPr></w:style>"#.to_string(),
        "ListParagraph" => r#"<w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="34"/><w:qFormat/><w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style>"#.to_string(),
        "Caption" => r#"<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="35"/><w:unhideWhenUsed/><w:qFormat/><w:pPr><w:spacing w:after="200" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:i/><w:iCs/><w:color w:val="44546A"/><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr></w:style>"#.to_string(),
        "Header" => page_edge("Header", "header"),
        "Footer" => page_edge("Footer", "footer"),
        "FootnoteText" => note_text("FootnoteText", "footnote text"),
        "EndnoteText" => note_text("EndnoteText", "endnote text"),
        "CommentText" => r#"<w:style w:type="paragraph" w:styleId="CommentText"><w:name w:val="annotation text"/><w:basedOn w:val="Normal"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:pPr><w:spacing w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#.to_string(),
        "DefaultParagraphFont" => r#"<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#.to_string(),
        "Hyperlink" => r#"<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:unhideWhenUsed/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>"#.to_string(),
        "FootnoteReference" => note_ref("FootnoteReference", "footnote reference"),
        "EndnoteReference" => note_ref("EndnoteReference", "endnote reference"),
        "CommentReference" => r#"<w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:rPr><w:sz w:val="16"/><w:szCs w:val="16"/></w:rPr></w:style>"#.to_string(),
        "TableNormal" => r#"<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>"#.to_string(),
        "TableGrid" => format!(
            r#"<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:uiPriority w:val="39"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders>{}{}{}{}{}{}</w:tblBorders></w:tblPr></w:style>"#,
            border("top"),
            border("left"),
            border("bottom"),
            border("right"),
            border("insideH"),
            border("insideV")
        ),
        "NoList" => r#"<w:style w:type="numbering" w:default="1" w:styleId="NoList"><w:name w:val="No List"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#.to_string(),
        _ => return None,
    })
}

/// An empty style sheet: the document defaults and nothing else.
fn styles_open() -> String {
    format!(
        r#"{XML}<w:styles xmlns:w="{NS_W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US" w:eastAsia="en-US" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>"#
    )
}

fn styles() -> String {
    let mut s = styles_open();
    for (id, _, _) in BUILT_IN {
        s.push_str(&style_xml(id).expect("every built-in has a definition"));
    }
    s.push_str("</w:styles>");
    s
}

fn font(name: &str, panose: &str, charset: &str, family: &str, pitch: &str) -> String {
    format!(
        r#"<w:font w:name="{name}"><w:panose1 w:val="{panose}"/><w:charset w:val="{charset}"/><w:family w:val="{family}"/><w:pitch w:val="{pitch}"/></w:font>"#
    )
}

fn valid_utc(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, &c)| match i {
            4 | 7 => c == b'-',
            10 => c == b'T',
            13 | 16 => c == b':',
            19 => c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

/// The parts of a new, empty document as `(part name, xml)`, in the order
/// they are written. `created` (UTC, `2026-11-20T09:30:00Z`) is recorded as
/// the creation and modification time; without it the properties carry no
/// date.
pub fn parts(created: Option<&str>) -> Result<Vec<(String, String)>> {
    if let Some(c) = created {
        if !valid_utc(c) {
            return Err(invalid(format!(
                "created time '{c}' must be UTC ISO 8601 like 2026-11-20T09:30:00Z"
            ))
            .at("created"));
        }
    }
    let content_types = format!(
        r#"{XML}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CT_W}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{CT_W}.styles+xml"/><Override PartName="/word/settings.xml" ContentType="{CT_W}.settings+xml"/><Override PartName="/word/fontTable.xml" ContentType="{CT_W}.fontTable+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"{XML}<Relationships xmlns="{NS_PKG_REL}"><Relationship Id="rId1" Type="{NS_R}/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="{NS_R}/extended-properties" Target="docProps/app.xml"/></Relationships>"#
    );
    let dates = match created {
        Some(c) => format!(
            r#"<dcterms:created xsi:type="dcterms:W3CDTF">{c}</dcterms:created><dcterms:modified xsi:type="dcterms:W3CDTF">{c}</dcterms:modified>"#
        ),
        None => String::new(),
    };
    let core = format!(
        r#"{XML}<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:dcmitype="http://purl.org/dc/dcmitype/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">{dates}</cp:coreProperties>"#
    );
    let app = format!(
        r#"{XML}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><Application>Lumeo Office</Application><DocSecurity>0</DocSecurity><ScaleCrop>false</ScaleCrop><LinksUpToDate>false</LinksUpToDate><SharedDoc>false</SharedDoc><HyperlinksChanged>false</HyperlinksChanged></Properties>"#
    );
    let document = format!(
        r#"{XML}<w:document xmlns:w="{NS_W}" xmlns:r="{NS_R}"><w:body><w:p/><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/><w:docGrid w:linePitch="360"/></w:sectPr></w:body></w:document>"#
    );
    let doc_rels = format!(
        r#"{XML}<Relationships xmlns="{NS_PKG_REL}"><Relationship Id="rId1" Type="{NS_R}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{NS_R}/settings" Target="settings.xml"/><Relationship Id="rId3" Type="{NS_R}/fontTable" Target="fontTable.xml"/></Relationships>"#
    );
    let compat = |name: &str, val: &str| {
        format!(
            r#"<w:compatSetting w:name="{name}" w:uri="http://schemas.microsoft.com/office/word" w:val="{val}"/>"#
        )
    };
    let settings = format!(
        r#"{XML}<w:settings xmlns:w="{NS_W}"><w:zoom w:percent="100"/><w:defaultTabStop w:val="720"/><w:characterSpacingControl w:val="doNotCompress"/><w:compat>{}{}{}{}{}</w:compat><w:decimalSymbol w:val="."/><w:listSeparator w:val=","/></w:settings>"#,
        compat("compatibilityMode", "15"),
        compat("overrideTableStyleFontSizeAndJustification", "1"),
        compat("enableOpenTypeFeatures", "1"),
        compat("doNotFlipMirrorIndents", "1"),
        compat("differentiateMultirowTableHeaders", "1"),
    );
    let fonts = format!(
        r#"{XML}<w:fonts xmlns:w="{NS_W}">{}{}{}{}{}{}</w:fonts>"#,
        font("Calibri", "020F0502020204030204", "00", "swiss", "variable"),
        font(
            "Calibri Light",
            "020F0302020204030204",
            "00",
            "swiss",
            "variable"
        ),
        font(
            "Times New Roman",
            "02020603050405020304",
            "00",
            "roman",
            "variable"
        ),
        font("Symbol", "05050102010706020507", "02", "roman", "variable"),
        font(
            "Courier New",
            "02070309020205020404",
            "00",
            "modern",
            "fixed"
        ),
        font(
            "Wingdings",
            "05000000000000000000",
            "02",
            "auto",
            "variable"
        ),
    );
    let p = |a: &str, b: String| (a.to_string(), b);
    Ok(vec![
        p("[Content_Types].xml", content_types),
        p("_rels/.rels", root_rels),
        p("docProps/app.xml", app),
        p("docProps/core.xml", core),
        p("word/document.xml", document),
        p("word/_rels/document.xml.rels", doc_rels),
        p("word/styles.xml", styles()),
        p("word/settings.xml", settings),
        p("word/fontTable.xml", fonts),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_is_well_formed_and_the_same_every_time() {
        let a = parts(None).unwrap();
        assert_eq!(a, parts(None).unwrap());
        for (name, xml) in &a {
            lumeo_core::xml::check_well_formed(xml).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let dated = parts(Some("2026-11-20T09:30:00Z")).unwrap();
        assert!(dated
            .iter()
            .any(|(n, x)| n == "docProps/core.xml" && x.contains("2026-11-20T09:30:00Z")));
        assert!(parts(Some("yesterday")).is_err());
    }

    #[test]
    fn every_built_in_style_is_defined_under_its_id_and_name() {
        for (id, name, kind) in BUILT_IN {
            let xml = style_xml(id).unwrap();
            assert!(xml.contains(&format!(r#"w:styleId="{id}""#)), "{id}");
            assert!(
                xml.contains(&format!(r#"<w:name w:val="{name}"/>"#)),
                "{id}"
            );
            assert!(xml.contains(&format!(r#"w:type="{kind}""#)), "{id}");
        }
        assert!(style_xml("Heading10").is_none());
    }
}
