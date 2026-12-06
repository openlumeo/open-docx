//! Generated .docx fixtures for the engine tests.
#![allow(dead_code)]

use lumeo_core::{Package, Receipt, Refusal, Session};
use lumeo_docx::DocxEngine;
use serde_json::Value;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

pub const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
pub const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math" xmlns:x="urn:example:unknown" mc:Ignorable="w14""#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A document under construction.
#[derive(Default)]
pub struct Doc {
    body: String,
    /// (part name under word/, relationship short type, xml)
    parts: Vec<(String, String, String)>,
    /// (id, url)
    links: Vec<(String, String)>,
    sect: String,
}

pub fn doc(body: &str) -> Doc {
    Doc {
        body: body.to_string(),
        ..Doc::default()
    }
}

impl Doc {
    /// Add a part related to the main document (`header1.xml`, "header", xml).
    pub fn part(mut self, name: &str, rel: &str, xml: &str) -> Doc {
        self.parts.push((name.into(), rel.into(), xml.into()));
        self
    }
    pub fn link(mut self, id: &str, url: &str) -> Doc {
        self.links.push((id.into(), url.into()));
        self
    }
    pub fn header(self, n: u32, inner: &str) -> Doc {
        let xml = format!("{XML}<w:hdr {NS}>{inner}</w:hdr>");
        let mut d = self.part(&format!("header{n}.xml"), "header", &xml);
        d.sect.push_str(&format!(
            r#"<w:headerReference w:type="default" r:id="rIdP{}"/>"#,
            d.parts.len()
        ));
        d
    }
    pub fn footnotes(self, inner: &str) -> Doc {
        self.part("footnotes.xml", "footnotes", &format!(
            r#"{XML}<w:footnotes {NS}><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>{inner}</w:footnotes>"#
        ))
    }
    pub fn comments(self, inner: &str) -> Doc {
        self.part(
            "comments.xml",
            "comments",
            &format!("{XML}<w:comments {NS}>{inner}</w:comments>"),
        )
    }
    pub fn settings(self, inner: &str) -> Doc {
        self.part("settings.xml", "settings", &format!("{XML}<w:settings {NS}><w:zoom w:percent=\"100\"/>{inner}<w:defaultTabStop w:val=\"720\"/></w:settings>"))
    }
    pub fn styles(self) -> Doc {
        self.part("styles.xml", "styles", &format!(
            r#"{XML}<w:styles {NS}><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="BodyText"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="BodyText"><w:name w:val="Body Text"/><w:basedOn w:val="Normal"/></w:style><w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/></w:style></w:styles>"#
        ))
    }

    pub fn main_xml(&self) -> String {
        format!(
            "{XML}\n<w:document {NS}><w:body>{}<w:sectPr>{}<w:pgSz w:w=\"12240\" w:h=\"15840\"/></w:sectPr></w:body></w:document>",
            self.body, self.sect
        )
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut rels = format!(
            r#"{XML}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#
        );
        for (i, (name, rel, _)) in self.parts.iter().enumerate() {
            rels.push_str(&format!(
                r#"<Relationship Id="rIdP{}" Type="{REL}/{rel}" Target="{name}"/>"#,
                i + 1
            ));
        }
        for (id, url) in &self.links {
            rels.push_str(&format!(r#"<Relationship Id="{id}" Type="{REL}/hyperlink" Target="{url}" TargetMode="External"/>"#));
        }
        rels.push_str("</Relationships>");
        let mut files: Vec<(String, String)> = vec![
            (
                "[Content_Types].xml".into(),
                format!(
                    r#"{XML}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
                ),
            ),
            (
                "_rels/.rels".into(),
                format!(
                    r#"{XML}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>"#
                ),
            ),
            ("word/document.xml".into(), self.main_xml()),
            ("word/_rels/document.xml.rels".into(), rels),
        ];
        for (name, _, xml) in &self.parts {
            files.push((format!("word/{name}"), xml.clone()));
        }
        let mut w = ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());
        for (name, body) in files {
            w.start_file(name.as_str(), opts).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    pub fn session(&self) -> Session {
        session(self.bytes())
    }
}

pub fn session(bytes: Vec<u8>) -> Session {
    let pkg = Package::open_bytes(bytes).unwrap();
    Session::new(Box::new(DocxEngine::from_package(pkg).unwrap()), None)
}

pub fn part(s: &Session, name: &str) -> String {
    s.engine().package().part_str(name).unwrap()
}

pub fn main(s: &Session) -> String {
    part(s, "word/document.xml")
}

pub fn commit(s: &mut Session, ops: Value) -> Receipt {
    let ops = ops.as_array().cloned().unwrap_or_else(|| vec![ops]);
    match s.commit(&ops, None) {
        Ok(r) => r,
        Err(e) => panic!("refused: {}", serde_json::to_string_pretty(&e).unwrap()),
    }
}

pub fn refused(s: &mut Session, ops: Value) -> Refusal {
    let ops = ops.as_array().cloned().unwrap_or_else(|| vec![ops]);
    let before = s.revision();
    let r = s.commit(&ops, None).expect_err("the op should be refused");
    assert_eq!(s.revision(), before, "a refusal changes nothing");
    r
}

pub fn kind(r: &Refusal) -> String {
    serde_json::to_value(r.kind)
        .unwrap()
        .as_str()
        .unwrap()
        .to_string()
}

pub fn verify_passes(s: &Session) {
    let v = s.verify().unwrap();
    assert!(v.passed, "{}", serde_json::to_string_pretty(&v).unwrap());
}

pub fn read(s: &Session, target: &str) -> Value {
    s.engine().read(target, 0, 0).unwrap()
}

pub fn texts(s: &Session, target: &str) -> Vec<String> {
    read(s, target)["paragraphs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["text"].as_str().unwrap().to_string())
        .collect()
}

/// `<w:p><w:r><w:t>text</w:t></w:r></w:p>`
pub fn p(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

pub fn heading(level: u8, text: &str) -> String {
    format!(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading{level}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
    )
}

/// The text of a part with revisions resolved: `accept` keeps insertions and
/// drops deletions, otherwise the reverse. Paragraphs whose mark is removed
/// by the decision join the next one. Only what the tests need.
pub fn resolved_text(xml: &str, accept: bool) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    let mut hide = 0usize; // depth of dropped wrappers
    let mut stack: Vec<bool> = vec![];
    let mut drop_mark = false;
    let mut in_ppr = false;
    let mut i = 0;
    while let Some(lt) = xml[i..].find('<') {
        let start = i + lt;
        let end = start + xml[start..].find('>').unwrap();
        let tag = &xml[start + 1..end];
        let closing = tag.starts_with('/');
        let empty = tag.ends_with('/');
        let name = tag
            .trim_start_matches('/')
            .split([' ', '/'])
            .next()
            .unwrap();
        match name {
            "w:pPr" => in_ppr = !closing && !empty,
            "w:ins" | "w:del" | "w:moveTo" | "w:moveFrom" => {
                let is_ins = matches!(name, "w:ins" | "w:moveTo");
                let dropped = is_ins != accept;
                if in_ppr {
                    if !closing && dropped {
                        drop_mark = true;
                    }
                } else if closing {
                    if stack.pop() == Some(true) {
                        hide -= 1;
                    }
                } else if !empty {
                    stack.push(dropped);
                    if dropped {
                        hide += 1;
                    }
                }
            }
            "w:t" | "w:delText" if !closing && !empty => {
                let close = end + 1 + xml[end + 1..].find('<').unwrap();
                if hide == 0 {
                    cur.push_str(
                        &xml[end + 1..close]
                            .replace("&amp;", "&")
                            .replace("&lt;", "<")
                            .replace("&gt;", ">"),
                    );
                }
            }
            "w:tab" if hide == 0 => cur.push('\t'),
            "w:p" if closing || empty => {
                if drop_mark {
                    drop_mark = false; // joins the next paragraph
                } else {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => {}
        }
        i = end + 1;
    }
    out
}
