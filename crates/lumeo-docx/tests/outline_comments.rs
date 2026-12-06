//! The outline lists the comment stories once, as a count: their text is
//! already in the `comments` summary, so the budget goes to the content.

mod common;

use common::*;

fn commented(n: usize) -> Doc {
    let mut body = heading(1, "Terms");
    let mut comments = String::new();
    for i in 0..n {
        body.push_str(&format!(
            r#"<w:p><w:commentRangeStart w:id="{i}"/><w:r><w:t>Clause {i} applies.</w:t></w:r><w:commentRangeEnd w:id="{i}"/><w:r><w:commentReference w:id="{i}"/></w:r></w:p>"#
        ));
        comments.push_str(&format!(
            r#"<w:comment w:id="{i}" w:author="Ivo Brandt" w:initials="IB"><w:p><w:r><w:t>Remark number {i} on this clause.</w:t></w:r></w:p></w:comment>"#
        ));
    }
    doc(&body).styles().comments(&comments)
}

#[test]
fn comment_stories_are_one_entry_in_the_outline() {
    let s = commented(40).session();
    for budget in [400, 2000, 20_000] {
        let o = s.engine().outline(budget).unwrap();
        assert!(serde_json::to_string(&o).unwrap().len() / 4 <= budget);
        let stories = o["stories"].as_array().unwrap();
        let comment_entries: Vec<_> = stories
            .iter()
            .filter(|x| x["name"].as_str().unwrap().starts_with("comment:"))
            .collect();
        assert!(comment_entries.len() <= 1, "{budget}: {stories:?}");
        if let Some(c) = comment_entries.first() {
            assert_eq!(c["count"], 40, "{c}");
            assert!(c.get("text").is_none(), "{c}");
        }
        // the text of a comment is in the outline at most once
        let all = serde_json::to_string(&o).unwrap();
        assert!(all.matches("Remark number 1 on").count() <= 1, "{all}");
    }
    // with room, the comments summary still carries each comment's text
    let o = s.engine().outline(20_000).unwrap();
    assert_eq!(
        o["stories"][1],
        serde_json::json!({"name": "comment:ID", "count": 40})
    );
    assert_eq!(o["comments"]["items"].as_array().unwrap().len(), 40);
    assert!(serde_json::to_string(&o["comments"])
        .unwrap()
        .contains("Remark number 1 on"));
}
