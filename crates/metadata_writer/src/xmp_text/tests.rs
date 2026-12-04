// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

use super::*;
use crate::fixtures::{DARKTABLE, DIGIKAM};

const DATE: &str = "1990-06-15T12:00:00+02:00";

fn value(text: &str, property: Property) -> Option<String> {
    let document = parse(text).expect("parses");
    let descriptions = top_level_descriptions(&document).expect("XMP");
    find(text, &descriptions, property)
        .expect("editable")
        .map(|found| found.value)
}

fn set(text: &str, property: Property) -> String {
    set_property(text, property, DATE)
        .expect("editable")
        .expect("changed")
}

#[test]
fn a_new_sidecar_lists_the_dates_below_their_namespaces() {
    let text = set(&set(NEW_SIDECAR, DATE_TIME_ORIGINAL), DATE_CREATED);

    assert_eq!(
        text,
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
            " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
            "  <rdf:Description rdf:about=\"\"\n",
            "    xmlns:exif=\"http://ns.adobe.com/exif/1.0/\"\n",
            "    xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n",
            "    exif:DateTimeOriginal=\"1990-06-15T12:00:00+02:00\"\n",
            "    photoshop:DateCreated=\"1990-06-15T12:00:00+02:00\"/>\n",
            " </rdf:RDF>\n",
            "</x:xmpmeta>\n",
        )
    );
}

#[test]
fn a_darktable_sidecar_changes_only_at_the_dates() {
    let text = set(&set(DARKTABLE, DATE_TIME_ORIGINAL), DATE_CREATED);

    // The old value replaced in place, the new property added on a line
    // of its own, its namespace declared: nothing else differs.
    let expected = DARKTABLE
        .replace(
            "exif:DateTimeOriginal=\"2019:08:01 18:28:42.000\"",
            "exif:DateTimeOriginal=\"1990-06-15T12:00:00+02:00\"",
        )
        .replace(
            "   darktable:history_end=\"1\">",
            "   darktable:history_end=\"1\"\n   \
             xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"\n   \
             photoshop:DateCreated=\"1990-06-15T12:00:00+02:00\">",
        );
    assert_eq!(text, expected);
    assert_eq!(value(&text, DATE_CREATED).as_deref(), Some(DATE));
}

#[test]
fn a_digikam_sidecar_changes_only_at_the_dates() {
    let text = set(&set(DIGIKAM, DATE_TIME_ORIGINAL), DATE_CREATED);

    let expected = DIGIKAM
        .replace(
            "exif:DateTimeOriginal=\"2016-05-21T14:03:27\"",
            "exif:DateTimeOriginal=\"1990-06-15T12:00:00+02:00\"",
        )
        .replace(
            "photoshop:DateCreated=\"2016-05-21T14:03:27\"",
            "photoshop:DateCreated=\"1990-06-15T12:00:00+02:00\"",
        );
    assert_eq!(text, expected);
    // The digitised date is another fact: it stays.
    assert!(text.contains("xmp:CreateDate=\"2016-05-21T14:03:27\""));
}

#[test]
fn a_value_in_element_form_is_replaced_in_place() {
    let original = "<x:xmpmeta xmlns:x='adobe:ns:meta/'><rdf:RDF \
         xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\
         <rdf:Description rdf:about='' xmlns:ps='http://ns.adobe.com/photoshop/1.0/'>\
         <ps:DateCreated>2001-01-01T00:00:00</ps:DateCreated>\
         </rdf:Description></rdf:RDF></x:xmpmeta>";

    let text = set(original, DATE_CREATED);

    assert_eq!(text, original.replace("2001-01-01T00:00:00", DATE));
}

#[test]
fn an_existing_prefix_and_quotes_are_kept() {
    let original = "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#' \
         xmlns:e='http://ns.adobe.com/exif/1.0/'>\
         <rdf:Description rdf:about='' e:DateTimeOriginal='2001-01-01T00:00:00'/>\
         </rdf:RDF>";

    let text = set(&set(original, DATE_TIME_ORIGINAL), DATE_CREATED);

    assert_eq!(
        text,
        original.replace("2001-01-01T00:00:00", DATE).replace(
            "'/>",
            "' xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\" \
                 photoshop:DateCreated=\"1990-06-15T12:00:00+02:00\"/>"
        )
    );
}

#[test]
fn a_value_already_there_is_not_written_again() {
    let text = set(NEW_SIDECAR, DATE_CREATED);

    assert_eq!(set_property(&text, DATE_CREATED, DATE), Ok(None));
}

#[test]
fn documents_glister_cannot_edit_safely_are_refused() {
    let rdf = "xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'";
    let exif = "xmlns:exif='http://ns.adobe.com/exif/1.0/'";
    let cases = [
        (&DARKTABLE[..DARKTABLE.len() / 2], Unsupported::NotXml),
        (
            "<!DOCTYPE x [<!ENTITY e 'x'>]><x:xmpmeta xmlns:x='adobe:ns:meta/'/>",
            Unsupported::NotXml,
        ),
        ("<html><body/></html>", Unsupported::NotXmp),
        (
            &format!("<rdf:RDF {rdf}><rdf:Seq/></rdf:RDF>"),
            Unsupported::NotXmp,
        ),
        // Twice, in two descriptions.
        (
            &format!(
                "<rdf:RDF {rdf} {exif}>\
                 <rdf:Description exif:DateTimeOriginal='2001-01-01T00:00:00'/>\
                 <rdf:Description exif:DateTimeOriginal='2002-01-01T00:00:00'/></rdf:RDF>"
            ),
            Unsupported::PropertyForm,
        ),
        // Not a plain text value.
        (
            &format!(
                "<rdf:RDF {rdf} {exif}><rdf:Description>\
                 <exif:DateTimeOriginal rdf:resource='urn:x'/></rdf:Description></rdf:RDF>"
            ),
            Unsupported::PropertyForm,
        ),
        (
            &format!(
                "<rdf:RDF {rdf} {exif}><rdf:Description><exif:DateTimeOriginal>\
                 <![CDATA[2001-01-01T00:00:00]]></exif:DateTimeOriginal>\
                 </rdf:Description></rdf:RDF>"
            ),
            Unsupported::PropertyForm,
        ),
        // `exif` names another namespace.
        (
            &format!("<rdf:RDF {rdf} xmlns:exif='urn:other'><rdf:Description/></rdf:RDF>"),
            Unsupported::PrefixTaken,
        ),
    ];
    for (text, refusal) in cases {
        assert_eq!(
            set_property(text, DATE_TIME_ORIGINAL, DATE),
            Err(refusal),
            "{text}"
        );
    }
}

#[test]
fn a_nested_property_of_the_same_name_is_left_alone() {
    // A structure's field is not the top-level property.
    let original = "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#' \
         xmlns:exif='http://ns.adobe.com/exif/1.0/' xmlns:o='urn:other'>\
         <rdf:Description><o:History><rdf:Seq>\
         <rdf:li exif:DateTimeOriginal='2001-01-01T00:00:00'/>\
         </rdf:Seq></o:History></rdf:Description></rdf:RDF>";

    let text = set(original, DATE_TIME_ORIGINAL);

    assert!(text.contains("<rdf:li exif:DateTimeOriginal='2001-01-01T00:00:00'/>"));
    assert!(text.contains(&format!(
        "<rdf:Description exif:DateTimeOriginal=\"{DATE}\">"
    )));
}

#[test]
fn special_characters_are_escaped() {
    let text = set_property(NEW_SIDECAR, DATE_CREATED, "a \"b\" & <c>")
        .expect("editable")
        .expect("changed");

    assert!(text.contains("photoshop:DateCreated=\"a &quot;b&quot; &amp; &lt;c&gt;\""));
    assert_eq!(value(&text, DATE_CREATED).as_deref(), Some("a \"b\" & <c>"));
}

fn remove(text: &str, property: Property) -> String {
    remove_property(text, property, DATE)
        .expect("editable")
        .expect("removed")
}

#[test]
fn removing_both_dates_from_a_new_sidecar_gives_it_back_empty() {
    let text = set(&set(NEW_SIDECAR, DATE_TIME_ORIGINAL), DATE_CREATED);

    let text = remove(&remove(&text, DATE_TIME_ORIGINAL), DATE_CREATED);

    assert_eq!(text, NEW_SIDECAR);
}

#[test]
fn removing_the_dates_glister_wrote_keeps_everything_else() {
    // Only the two properties and the white space before them go. A
    // namespace Glister declared stays: it is harmless, and another
    // property may use it by then.
    let darktable = DARKTABLE
        .replace("\n   exif:DateTimeOriginal=\"2019:08:01 18:28:42.000\"", "")
        .replace(
            "   darktable:history_end=\"1\">",
            "   darktable:history_end=\"1\"\n   \
             xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\">",
        );
    let digikam = DIGIKAM
        .replace("\n   exif:DateTimeOriginal=\"2016-05-21T14:03:27\"", "")
        .replace("\n   photoshop:DateCreated=\"2016-05-21T14:03:27\"", "");
    for (fixture, expected) in [(DARKTABLE, darktable), (DIGIKAM, digikam)] {
        let written = set(&set(fixture, DATE_TIME_ORIGINAL), DATE_CREATED);

        let text = remove(&remove(&written, DATE_TIME_ORIGINAL), DATE_CREATED);

        assert_eq!(text, expected);
    }
}

#[test]
fn a_value_another_program_wrote_is_not_removed() {
    // darktable's own date, and digiKam's.
    for fixture in [DARKTABLE, DIGIKAM] {
        assert_eq!(remove_property(fixture, DATE_TIME_ORIGINAL, DATE), Ok(None));
    }
    assert_eq!(remove_property(NEW_SIDECAR, DATE_CREATED, DATE), Ok(None));
}

#[test]
fn a_value_in_element_form_is_removed_with_its_line() {
    let original = "<x:xmpmeta xmlns:x='adobe:ns:meta/'>\n <rdf:RDF \
         xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\n  \
         <rdf:Description rdf:about='' xmlns:ps='http://ns.adobe.com/photoshop/1.0/'>\n   \
         <ps:DateCreated>1990-06-15T12:00:00+02:00</ps:DateCreated>\n   \
         <ps:City>Lyon</ps:City>\n  \
         </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n";

    let text = remove(original, DATE_CREATED);

    assert_eq!(
        text,
        original.replace(
            "\n   <ps:DateCreated>1990-06-15T12:00:00+02:00</ps:DateCreated>",
            ""
        )
    );
}

#[test]
fn an_attribute_on_one_line_goes_with_its_space() {
    let original = "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#' \
         xmlns:e='http://ns.adobe.com/exif/1.0/'>\
         <rdf:Description rdf:about='' e:DateTimeOriginal='1990-06-15T12:00:00+02:00' a='b'/>\
         </rdf:RDF>";

    let text = remove(original, DATE_TIME_ORIGINAL);

    assert_eq!(
        text,
        original.replace(" e:DateTimeOriginal='1990-06-15T12:00:00+02:00'", "")
    );
}

#[test]
fn removing_from_documents_glister_cannot_edit_safely_is_refused() {
    let rdf = "xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'";
    let exif = "xmlns:exif='http://ns.adobe.com/exif/1.0/'";
    let cases = [
        (&DARKTABLE[..DARKTABLE.len() / 2], Unsupported::NotXml),
        ("<html><body/></html>", Unsupported::NotXmp),
        (
            &format!(
                "<rdf:RDF {rdf} {exif}>\
                 <rdf:Description exif:DateTimeOriginal='{DATE}'/>\
                 <rdf:Description exif:DateTimeOriginal='{DATE}'/></rdf:RDF>"
            ),
            Unsupported::PropertyForm,
        ),
        (
            &format!(
                "<rdf:RDF {rdf} {exif}><rdf:Description><exif:DateTimeOriginal>\
                 <![CDATA[{DATE}]]></exif:DateTimeOriginal>\
                 </rdf:Description></rdf:RDF>"
            ),
            Unsupported::PropertyForm,
        ),
    ];
    for (text, refusal) in cases {
        assert_eq!(
            remove_property(text, DATE_TIME_ORIGINAL, DATE),
            Err(refusal),
            "{text}"
        );
    }
}
