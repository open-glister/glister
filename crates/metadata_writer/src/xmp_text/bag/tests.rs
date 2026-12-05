// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use super::*;
use crate::fixtures::{DARKTABLE, DIGIKAM, LIGHTROOM};
use crate::xmp_text::{
    DATE_CREATED, DESCRIPTION, HIERARCHICAL_SUBJECT, NEW_SIDECAR, SUBJECT, TITLE, set_property,
};

const RDF: &str = "xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'";
const DC: &str = "xmlns:dc='http://purl.org/dc/elements/1.1/'";

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn set(text: &str, property: Property, items: &[&str]) -> String {
    set_bag(text, property, &strings(items))
        .expect("editable")
        .expect("changed")
}

#[test]
fn a_new_sidecar_gets_its_keywords_then_is_as_before_without_them() {
    let text = set(NEW_SIDECAR, SUBJECT, &["Paris", "Tom & Jerry"]);
    let text = set(&text, HIERARCHICAL_SUBJECT, &["Places|Paris"]);

    assert_eq!(
        text,
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
            " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
            "  <rdf:Description rdf:about=\"\"\n",
            "    xmlns:exif=\"http://ns.adobe.com/exif/1.0/\"\n",
            "    xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\">\n",
            "   <dc:subject xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n",
            "    <rdf:Bag>\n",
            "     <rdf:li>Paris</rdf:li>\n",
            "     <rdf:li>Tom &amp; Jerry</rdf:li>\n",
            "    </rdf:Bag>\n",
            "   </dc:subject>\n",
            "   <lr:hierarchicalSubject xmlns:lr=\"http://ns.adobe.com/lightroom/1.0/\">\n",
            "    <rdf:Bag>\n",
            "     <rdf:li>Places|Paris</rdf:li>\n",
            "    </rdf:Bag>\n",
            "   </lr:hierarchicalSubject>\n",
            "  </rdf:Description>\n",
            " </rdf:RDF>\n",
            "</x:xmpmeta>\n",
        )
    );
    assert_eq!(
        bag_items(&text, SUBJECT),
        Ok(strings(&["Paris", "Tom & Jerry"]))
    );

    let text = set(&text, SUBJECT, &[]);
    let text = set(&text, HIERARCHICAL_SUBJECT, &[]);

    assert_eq!(text, NEW_SIDECAR);
}

#[test]
fn keywords_and_dates_come_and_go_in_any_order() {
    let dated = set_property(NEW_SIDECAR, DATE_CREATED, "2001-01-01T00:00:00")
        .expect("editable")
        .expect("changed");

    let tagged = set(&dated, SUBJECT, &["Paris"]);
    let both = set_property(&tagged, DATE_CREATED, "2002-02-02T00:00:00")
        .expect("editable")
        .expect("changed");

    assert_eq!(set(&tagged, SUBJECT, &[]), dated);
    assert_eq!(
        set(&both, SUBJECT, &[]),
        dated.replace("2001-01-01", "2002-02-02")
    );
}

#[test]
fn a_digikam_sidecar_changes_only_at_its_items() {
    let text = set(DIGIKAM, SUBJECT, &["Beach", "Paris"]);

    assert_eq!(
        text,
        DIGIKAM.replace(
            "     <rdf:li>Beach</rdf:li>\n    </rdf:Bag>\n   </dc:subject>",
            "     <rdf:li>Beach</rdf:li>\n     <rdf:li>Paris</rdf:li>\n    </rdf:Bag>\n   \
             </dc:subject>"
        )
    );
    assert_eq!(set(&text, SUBJECT, &["Beach"]), DIGIKAM);
    assert_eq!(
        set(DIGIKAM, HIERARCHICAL_SUBJECT, &[]),
        DIGIKAM.replace(
            "\n   <lr:hierarchicalSubject>\n    <rdf:Bag>\n     <rdf:li>Places|Beach</rdf:li>\n    \
             </rdf:Bag>\n   </lr:hierarchicalSubject>",
            ""
        )
    );
    assert_eq!(set_bag(DIGIKAM, SUBJECT, &strings(&["Beach"])), Ok(None));
}

#[test]
fn a_darktable_sidecar_gets_its_keywords_after_its_history_and_back() {
    let text = set(DARKTABLE, SUBJECT, &["Paris"]);

    assert_eq!(
        text,
        DARKTABLE.replace(
            "   </darktable:history>\n",
            "   </darktable:history>\n   \
             <dc:subject xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    \
             <rdf:Bag>\n     <rdf:li>Paris</rdf:li>\n    </rdf:Bag>\n   </dc:subject>\n"
        )
    );
    assert_eq!(set(&text, SUBJECT, &[]), DARKTABLE);
}

#[test]
fn a_document_on_one_line_stays_on_one_line() {
    let original = format!(
        "<rdf:RDF {RDF} {DC}><rdf:Description rdf:about=''>\
         <dc:title>t</dc:title></rdf:Description></rdf:RDF>"
    );

    let text = set(&original, SUBJECT, &["a", "b"]);

    assert_eq!(
        text,
        original.replace(
            "</dc:title>",
            "</dc:title><dc:subject><rdf:Bag><rdf:li>a</rdf:li><rdf:li>b</rdf:li>\
             </rdf:Bag></dc:subject>"
        )
    );
    assert_eq!(set(&text, SUBJECT, &[]), original);
}

#[test]
fn an_empty_description_and_an_empty_bag_get_items() {
    let empty = format!("<rdf:RDF {RDF} {DC}><rdf:Description></rdf:Description></rdf:RDF>");
    let text = set(&empty, SUBJECT, &["a"]);
    assert_eq!(
        text,
        empty.replace(
            "></rdf:Description>",
            "><dc:subject><rdf:Bag><rdf:li>a</rdf:li></rdf:Bag></dc:subject></rdf:Description>"
        )
    );

    let empty_bag = format!(
        "<rdf:RDF {RDF} {DC}>\n <rdf:Description>\n  <dc:subject><rdf:Bag/></dc:subject>\n  \
         <dc:title>t</dc:title>\n </rdf:Description>\n</rdf:RDF>"
    );
    assert_eq!(bag_items(&empty_bag, SUBJECT), Ok(Vec::new()));
    let text = set(&empty_bag, SUBJECT, &["a"]);
    assert_eq!(
        text,
        empty_bag.replace(
            "<dc:subject><rdf:Bag/></dc:subject>",
            "<dc:subject>\n   <rdf:Bag>\n    <rdf:li>a</rdf:li>\n   </rdf:Bag>\n  </dc:subject>"
        )
    );
}

#[test]
fn another_rdf_prefix_and_line_break_are_followed() {
    let original = "<r:RDF xmlns:r='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\r\n \
         <r:Description/>\r\n</r:RDF>";

    let text = set(original, SUBJECT, &["a"]);

    assert_eq!(
        text,
        original.replace(
            "<r:Description/>",
            "<r:Description>\r\n  <dc:subject xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
             \r\n   <r:Bag>\r\n    <r:li>a</r:li>\r\n   </r:Bag>\r\n  </dc:subject>\r\n \
             </r:Description>"
        )
    );
    assert_eq!(set(&text, SUBJECT, &[]), original);
}

#[test]
fn items_are_read_as_text_and_empty_ones_kept() {
    let original = format!(
        "<rdf:RDF {RDF} {DC}><rdf:Description><dc:subject><rdf:Bag>\
         <rdf:li>Tom &amp; Jerry</rdf:li><rdf:li><![CDATA[a<b]]></rdf:li><rdf:li/>\
         </rdf:Bag></dc:subject></rdf:Description></rdf:RDF>"
    );

    assert_eq!(
        bag_items(&original, SUBJECT),
        Ok(strings(&["Tom & Jerry", "a<b", ""]))
    );
    assert_eq!(
        set(&original, SUBJECT, &["a<b"]),
        original.replace(
            "<rdf:li>Tom &amp; Jerry</rdf:li><rdf:li><![CDATA[a<b]]></rdf:li><rdf:li/>",
            "<rdf:li>a&lt;b</rdf:li>"
        )
    );
}

#[test]
fn documents_glister_cannot_edit_safely_are_refused() {
    let document = |content: &str| {
        format!("<rdf:RDF {RDF} {DC}><rdf:Description>{content}</rdf:Description></rdf:RDF>")
    };
    let cases = [
        (
            DARKTABLE[..DARKTABLE.len() / 2].to_owned(),
            Unsupported::NotXml,
        ),
        ("<html><body/></html>".to_owned(), Unsupported::NotXmp),
        (
            format!("<rdf:RDF {RDF} {DC}><rdf:Description dc:subject='a'/></rdf:RDF>"),
            Unsupported::PropertyForm,
        ),
        (
            document("<dc:subject><rdf:Seq><rdf:li>a</rdf:li></rdf:Seq></dc:subject>"),
            Unsupported::PropertyForm,
        ),
        (
            document("<dc:subject><rdf:Bag><!-- a --></rdf:Bag></dc:subject>"),
            Unsupported::PropertyForm,
        ),
        (
            document(
                "<dc:subject><rdf:Bag><rdf:li xml:lang='fr'>a</rdf:li></rdf:Bag></dc:subject>",
            ),
            Unsupported::PropertyForm,
        ),
        (
            document("<dc:subject><rdf:Bag><rdf:li><b>a</b></rdf:li></rdf:Bag></dc:subject>"),
            Unsupported::PropertyForm,
        ),
        (
            document("<dc:subject rdf:parseType='Resource'><rdf:Bag/></dc:subject>"),
            Unsupported::PropertyForm,
        ),
        (
            document("<dc:subject><rdf:Bag rdf:ID='x'/></dc:subject>"),
            Unsupported::PropertyForm,
        ),
        (
            document("<dc:subject>a<rdf:Bag/></dc:subject>"),
            Unsupported::PropertyForm,
        ),
        (
            document("<dc:subject><rdf:Bag/></dc:subject><dc:subject><rdf:Bag/></dc:subject>"),
            Unsupported::PropertyForm,
        ),
        (
            format!(
                "<rdf:RDF {RDF} {DC}><rdf:Description><dc:subject><rdf:Bag/></dc:subject>\
                 </rdf:Description><rdf:Description><dc:subject><rdf:Bag/></dc:subject>\
                 </rdf:Description></rdf:RDF>"
            ),
            Unsupported::PropertyForm,
        ),
    ];
    for (text, refusal) in cases {
        assert_eq!(bag_items(&text, SUBJECT), Err(refusal), "{text}");
        assert_eq!(
            set_bag(&text, SUBJECT, &strings(&["b"])),
            Err(refusal),
            "{text}"
        );
        assert_eq!(set_bag(&text, SUBJECT, &[]), Err(refusal), "{text}");
    }
}

#[test]
fn a_prefix_naming_another_namespace_is_not_reused() {
    let text = format!("<rdf:RDF {RDF} xmlns:dc='urn:other'><rdf:Description/></rdf:RDF>");

    assert_eq!(
        set_bag(&text, SUBJECT, &strings(&["a"])),
        Err(Unsupported::PrefixTaken)
    );
}

#[test]
fn a_keyword_xml_cannot_hold_is_caught_before_anything_is_written() {
    assert_eq!(
        set_bag(NEW_SIDECAR, SUBJECT, &strings(&["a\u{1}"])),
        Err(Unsupported::NotVerified)
    );
}

fn set_alt(text: &str, property: Property, value: Option<&str>) -> String {
    set_alt_default(text, property, value)
        .expect("editable")
        .expect("changed")
}

#[test]
fn a_new_sidecar_gets_a_title_and_a_description_then_is_as_before_without_them() {
    let text = set_alt(NEW_SIDECAR, TITLE, Some("Harbour"));
    let text = set_alt(&text, DESCRIPTION, Some("Boats at dusk"));

    assert_eq!(
        text,
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
            " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
            "  <rdf:Description rdf:about=\"\"\n",
            "    xmlns:exif=\"http://ns.adobe.com/exif/1.0/\"\n",
            "    xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\">\n",
            "   <dc:title xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n",
            "    <rdf:Alt>\n",
            "     <rdf:li xml:lang=\"x-default\">Harbour</rdf:li>\n",
            "    </rdf:Alt>\n",
            "   </dc:title>\n",
            "   <dc:description xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n",
            "    <rdf:Alt>\n",
            "     <rdf:li xml:lang=\"x-default\">Boats at dusk</rdf:li>\n",
            "    </rdf:Alt>\n",
            "   </dc:description>\n",
            "  </rdf:Description>\n",
            " </rdf:RDF>\n",
            "</x:xmpmeta>\n",
        )
    );
    assert_eq!(alt_default(&text, TITLE), Ok(Some("Harbour".to_owned())));
    assert_eq!(
        alt_default(&text, DESCRIPTION),
        Ok(Some("Boats at dusk".to_owned()))
    );
    // Already there: nothing to write.
    assert_eq!(set_alt_default(&text, TITLE, Some("Harbour")), Ok(None));

    let changed = set_alt(&text, TITLE, Some("Port"));
    assert_eq!(changed, text.replace(">Harbour<", ">Port<"));

    let text = set_alt(&changed, TITLE, None);
    let text = set_alt(&text, DESCRIPTION, None);

    assert_eq!(text, NEW_SIDECAR);
    assert_eq!(set_alt_default(&text, TITLE, None), Ok(None));
}

#[test]
fn a_title_with_markup_quotes_emoji_and_line_breaks_reads_back_as_written() {
    let title = "<b> & \"quoted\" 'too' \u{1F305}\nsecond line\r\nthird\ttabbed ";

    let text = set_alt(NEW_SIDECAR, TITLE, Some(title));

    assert!(
        text.contains(
            "<rdf:li xml:lang=\"x-default\">&lt;b&gt; &amp; &quot;quoted&quot; &apos;too&apos; \
             \u{1F305}\nsecond line&#xD;\nthird\ttabbed </rdf:li>"
        ),
        "{text}"
    );
    assert_eq!(alt_default(&text, TITLE), Ok(Some(title.to_owned())));
    // Written again, it is already there.
    assert_eq!(set_alt_default(&text, TITLE, Some(title)), Ok(None));
}

#[test]
fn a_lightroom_title_changes_only_at_its_text_and_goes_with_its_lines() {
    assert_eq!(
        alt_default(LIGHTROOM, TITLE),
        Ok(Some("Harbour".to_owned()))
    );

    let changed = set_alt(LIGHTROOM, TITLE, Some("Port & quay"));
    assert_eq!(changed, LIGHTROOM.replace(">Harbour<", ">Port &amp; quay<"));

    let removed = set_alt(&changed, TITLE, None);
    assert_eq!(
        removed,
        LIGHTROOM.replace(
            "\n   <dc:title>\n    <rdf:Alt>\n     <rdf:li xml:lang=\"x-default\">Harbour</rdf:li>\n    \
             </rdf:Alt>\n   </dc:title>",
            ""
        )
    );
}

#[test]
fn a_description_goes_after_the_last_element_and_comes_back_out_byte_for_byte() {
    for fixture in [DARKTABLE, DIGIKAM, LIGHTROOM] {
        let text = set_alt(fixture, DESCRIPTION, Some("Boats"));

        assert_eq!(
            alt_default(&text, DESCRIPTION),
            Ok(Some("Boats".to_owned()))
        );
        assert_eq!(set_alt(&text, DESCRIPTION, None), fixture);
    }
}

#[test]
fn language_alternatives_glister_cannot_edit_safely_are_refused() {
    let document = |content: &str| {
        format!("<rdf:RDF {RDF} {DC}><rdf:Description>{content}</rdf:Description></rdf:RDF>")
    };
    let cases = [
        // Other languages, which would keep saying the old title.
        document(
            "<dc:title><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>\
             <rdf:li xml:lang='fr-FR'>a</rdf:li></rdf:Alt></dc:title>",
        ),
        document("<dc:title><rdf:Alt><rdf:li xml:lang='fr-FR'>a</rdf:li></rdf:Alt></dc:title>"),
        document("<dc:title><rdf:Alt><rdf:li>a</rdf:li></rdf:Alt></dc:title>"),
        document(
            "<dc:title><rdf:Alt><rdf:li xml:lang='x-default' rdf:ID='b'>a</rdf:li>\
             </rdf:Alt></dc:title>",
        ),
        document("<dc:title><rdf:Bag><rdf:li>a</rdf:li></rdf:Bag></dc:title>"),
        document("<dc:title>a</dc:title>"),
        document(
            "<dc:title xml:lang='x-default'><rdf:Alt><rdf:li xml:lang='x-default'>a</rdf:li>\
             </rdf:Alt></dc:title>",
        ),
        format!("<rdf:RDF {RDF} {DC}><rdf:Description dc:title='a'/></rdf:RDF>"),
    ];
    for text in cases {
        assert_eq!(
            alt_default(&text, TITLE),
            Err(Unsupported::PropertyForm),
            "{text}"
        );
        assert_eq!(
            set_alt_default(&text, TITLE, Some("b")),
            Err(Unsupported::PropertyForm),
            "{text}"
        );
        assert_eq!(
            set_alt_default(&text, TITLE, None),
            Err(Unsupported::PropertyForm),
            "{text}"
        );
    }
}

#[test]
fn an_empty_language_alternative_gets_its_default() {
    let original = format!(
        "<rdf:RDF {RDF} {DC}><rdf:Description><dc:title><rdf:Alt/></dc:title>\
         </rdf:Description></rdf:RDF>"
    );
    assert_eq!(alt_default(&original, TITLE), Ok(None));

    let text = set_alt(&original, TITLE, Some("a"));

    assert_eq!(
        text,
        original.replace(
            "<dc:title><rdf:Alt/></dc:title>",
            "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">a</rdf:li></rdf:Alt></dc:title>"
        )
    );
}

#[test]
fn a_title_xml_cannot_hold_is_caught_before_anything_is_written() {
    assert_eq!(
        set_alt_default(NEW_SIDECAR, TITLE, Some("a\u{1}")),
        Err(Unsupported::NotVerified)
    );
}
