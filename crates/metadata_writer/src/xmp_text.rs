// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Editing an XMP document as text. `roxmltree` finds where a property's
//! value lies, and only those bytes change: the document is never
//! re-serialised, so everything another program wrote (darktable's edit
//! history, digiKam's tags, its formatting, its comments) stays byte for
//! byte.
//!
//! Only the simple properties of the top-level `rdf:Description` elements
//! are edited, in their two plain forms: an attribute
//! (`exif:DateTimeOriginal="..."`) or an element holding only text
//! (`<exif:DateTimeOriginal>...</exif:DateTimeOriginal>`). A property
//! missing from the document is added as an attribute of the first
//! `rdf:Description`; a property removed goes with the white space before
//! it. Anything else (a property given twice, in another form, a document
//! that is not XMP) is refused: never guessed at.
//!
//! Arrays, the keywords of `dc:subject` and the language alternatives of
//! `dc:title` and `dc:description`, are edited by [`bag`].

use std::ops::Range;

use roxmltree::{Document, Node};

const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const NS_X: &str = "adobe:ns:meta/";
const NS_EXIF: &str = "http://ns.adobe.com/exif/1.0/";
const NS_PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
const NS_TIFF: &str = "http://ns.adobe.com/tiff/1.0/";
const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
const NS_LIGHTROOM: &str = "http://ns.adobe.com/lightroom/1.0/";
const NS_CAMERA_RAW: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
/// Glister's own namespace, for the edits no standard property states
/// exactly (`AGENTS.md`).
const NS_GLISTER: &str = "https://open-glister.github.io/glister/ns/edits/2.0/";
/// The namespace of `xml:lang`, which every XML document declares.
const NS_XML: &str = "http://www.w3.org/XML/1998/namespace";

/// Larger documents are refused, as the reader refuses them.
pub(crate) const MAX_DOCUMENT_BYTES: usize = 4 * 1024 * 1024;
const MAX_NODES: u32 = 100_000;

/// An XMP property: its namespace, the prefix it gets when the
/// document does not declare that namespace yet, and its name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Property {
    namespace: &'static str,
    prefix: &'static str,
    name: &'static str,
}

/// When the picture was taken, as the Exif schema states it.
pub(crate) const DATE_TIME_ORIGINAL: Property = Property {
    namespace: NS_EXIF,
    prefix: "exif",
    name: "DateTimeOriginal",
};

/// When the picture's content was created: the XMP form of the original
/// date in the Metadata Working Group's guidelines.
pub(crate) const DATE_CREATED: Property = Property {
    namespace: NS_PHOTOSHOP,
    prefix: "photoshop",
    name: "DateCreated",
};

/// How the picture is shown, as the TIFF schema states it: the Exif
/// orientation, 1 to 8, which darktable, digiKam and Lightroom read.
pub(crate) const ORIENTATION: Property = Property {
    namespace: NS_TIFF,
    prefix: "tiff",
    name: "Orientation",
};

/// Where the picture was taken, as the Exif schema states it: degrees and
/// decimal minutes with the hemisphere (`48,51.396000N`), which darktable,
/// digiKam, Lightroom and Immich read.
pub(crate) const GPS_LATITUDE: Property = Property {
    namespace: NS_EXIF,
    prefix: "exif",
    name: "GPSLatitude",
};
pub(crate) const GPS_LONGITUDE: Property = Property {
    namespace: NS_EXIF,
    prefix: "exif",
    name: "GPSLongitude",
};

/// The picture's title, a language alternative (`rdf:Alt`) as the Dublin
/// Core schema states it: the Metadata Working Group's title, which
/// darktable, digiKam, Lightroom and Immich read.
pub(crate) const TITLE: Property = Property {
    namespace: NS_DC,
    prefix: "dc",
    name: "title",
};

/// The picture's description, a language alternative: the Metadata
/// Working Group's form of a caption, where Glister writes the comment.
pub(crate) const DESCRIPTION: Property = Property {
    namespace: NS_DC,
    prefix: "dc",
    name: "description",
};

/// The keywords: the names of the picture's tags, an unordered list
/// (`rdf:Bag`) as the Dublin Core schema states it. darktable, digiKam,
/// Lightroom and Immich read them there.
pub(crate) const SUBJECT: Property = Property {
    namespace: NS_DC,
    prefix: "dc",
    name: "subject",
};

/// The keywords with their place among the tags, each a path from the top
/// with its levels joined by `|` (`Places|Paris`): Lightroom's form, which
/// darktable and digiKam read and write too.
pub(crate) const HIERARCHICAL_SUBJECT: Property = Property {
    namespace: NS_LIGHTROOM,
    prefix: "lr",
    name: "hierarchicalSubject",
};

/// A Camera Raw setting (`crs:`), as Lightroom writes them and darktable
/// reads them.
const fn camera_raw(name: &'static str) -> Property {
    Property {
        namespace: NS_CAMERA_RAW,
        prefix: "crs",
        name,
    }
}

/// One of Glister's edits (`glister:`).
const fn glister(name: &'static str) -> Property {
    Property {
        namespace: NS_GLISTER,
        prefix: "glister",
        name,
    }
}

/// A photo's crop, as Camera Raw states it: whether it has one, and its
/// edges as fractions of the stored pixels, before any orientation.
pub(crate) const HAS_CROP: Property = camera_raw("HasCrop");
pub(crate) const CROP_LEFT: Property = camera_raw("CropLeft");
pub(crate) const CROP_TOP: Property = camera_raw("CropTop");
pub(crate) const CROP_RIGHT: Property = camera_raw("CropRight");
pub(crate) const CROP_BOTTOM: Property = camera_raw("CropBottom");
pub(crate) const CROP_ANGLE: Property = camera_raw("CropAngle");

/// A photo's edits, exactly: the straightening in degrees, clockwise;
/// the crop box in the stored pixels once straightened, inclusive
/// (`left top right bottom`); the red-eye fixes in the stored pixels
/// (`x,y,radius`, separated by spaces); and the colour adjustments.
pub(crate) const STRAIGHTEN: Property = glister("Straighten");
pub(crate) const CROP: Property = glister("Crop");
pub(crate) const RED_EYES: Property = glister("RedEyes");
pub(crate) const BLACK_POINT: Property = glister("BlackPoint");
pub(crate) const WHITE_POINT: Property = glister("WhitePoint");
pub(crate) const EXPOSURE: Property = glister("Exposure");
pub(crate) const CONTRAST: Property = glister("Contrast");
pub(crate) const HIGHLIGHTS: Property = glister("Highlights");
pub(crate) const SHADOWS: Property = glister("Shadows");
pub(crate) const TEMPERATURE: Property = glister("Temperature");
pub(crate) const TINT: Property = glister("Tint");
pub(crate) const SATURATION: Property = glister("Saturation");

/// A new sidecar, before its properties are added. Both namespaces Glister
/// writes are declared, so the properties line up below them.
pub(crate) const NEW_SIDECAR: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
    "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n",
    " <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n",
    "  <rdf:Description rdf:about=\"\"\n",
    "    xmlns:exif=\"http://ns.adobe.com/exif/1.0/\"\n",
    "    xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\"/>\n",
    " </rdf:RDF>\n",
    "</x:xmpmeta>\n",
);

/// Whether `text` is a sidecar exactly as Glister creates one, holding
/// nothing: [`NEW_SIDECAR`], with at most the declarations of the
/// namespaces of the properties Glister added to it and took back out,
/// which stay.
pub(crate) fn holds_nothing(text: &str) -> bool {
    let mut rest = text.to_owned();
    for (prefix, namespace) in [
        ("tiff", NS_TIFF),
        ("crs", NS_CAMERA_RAW),
        ("glister", NS_GLISTER),
    ] {
        rest = rest.replacen(&format!("\n    xmlns:{prefix}=\"{namespace}\""), "", 1);
    }
    rest == NEW_SIDECAR
}

/// Why an XMP document cannot be edited safely.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unsupported {
    /// Not UTF-8, not well-formed XML, too large, or with a DTD.
    NotXml,
    /// Well-formed, but without the `rdf:RDF` and `rdf:Description`
    /// elements of XMP, or with other elements at their level.
    NotXmp,
    /// A property Glister writes is given more than once, or in a form
    /// other than an attribute or an element holding only text, or, for a
    /// list, an element holding one `rdf:Bag` of items holding only text,
    /// or, for a title or description, an element holding one `rdf:Alt`
    /// of at most one item, in the default language, holding only text.
    PropertyForm,
    /// The prefix Glister would declare already names another namespace.
    PrefixTaken,
    /// The edited document did not read back as intended: a bug, caught
    /// before anything was written.
    NotVerified,
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotXml => "not well-formed XML",
            Self::NotXmp => "not an XMP document",
            Self::PropertyForm => "a property Glister writes, in a form Glister does not edit",
            Self::PrefixTaken => "a namespace prefix used for another namespace",
            Self::NotVerified => "the edit did not read back as intended",
        })
    }
}

/// The value of `property` in `text`, `None` when it is missing.
pub(crate) fn property_value(
    text: &str,
    property: Property,
) -> Result<Option<String>, Unsupported> {
    let document = parse(text)?;
    let descriptions = top_level_descriptions(&document)?;
    Ok(find(text, &descriptions, property)?.map(|found| found.value))
}

/// `text` with `property` set to `value`, or `None` when it holds exactly
/// that value already.
pub(crate) fn set_property(
    text: &str,
    property: Property,
    value: &str,
) -> Result<Option<String>, Unsupported> {
    let document = parse(text)?;
    let descriptions = top_level_descriptions(&document)?;
    let edited = match find(text, &descriptions, property)? {
        Some(found) if found.value == value => return Ok(None),
        Some(found) => splice(text, found.range, &escape(value)),
        None => insert(text, descriptions[0], property, value)?,
    };
    // Read the result back: it must parse, and say what was written.
    let document = parse(&edited).map_err(|_| Unsupported::NotVerified)?;
    let descriptions = top_level_descriptions(&document).map_err(|_| Unsupported::NotVerified)?;
    match find(&edited, &descriptions, property) {
        Ok(Some(found)) if found.value == value => Ok(Some(edited)),
        _ => Err(Unsupported::NotVerified),
    }
}

/// `text` without `property`, if it holds exactly `value`: the value
/// Glister wrote there. `None` when there is nothing to remove: the
/// property is missing, or holds another value, which another program
/// wrote and which stays. The property goes with the white space before
/// it (its line, in a tag or element laid out one per line).
pub(crate) fn remove_property(
    text: &str,
    property: Property,
    value: &str,
) -> Result<Option<String>, Unsupported> {
    let document = parse(text)?;
    let descriptions = top_level_descriptions(&document)?;
    let Some(found) = find(text, &descriptions, property)? else {
        return Ok(None);
    };
    if found.value != value {
        return Ok(None);
    }
    // XML's white space only.
    let start = text[..found.whole.start]
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .len();
    let edited = splice(text, start..found.whole.end, "");
    // Read the result back: it must parse, still be XMP, and no longer
    // hold the property.
    let document = parse(&edited).map_err(|_| Unsupported::NotVerified)?;
    let descriptions = top_level_descriptions(&document).map_err(|_| Unsupported::NotVerified)?;
    match find(&edited, &descriptions, property) {
        Ok(None) => Ok(Some(edited)),
        _ => Err(Unsupported::NotVerified),
    }
}

fn parse(text: &str) -> Result<Document<'_>, Unsupported> {
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(Unsupported::NotXml);
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
        ..roxmltree::ParsingOptions::default()
    };
    Document::parse_with_options(text, options).map_err(|_| Unsupported::NotXml)
}

fn is(node: Node<'_, '_>, namespace: &str, name: &str) -> bool {
    node.is_element()
        && node.tag_name().namespace() == Some(namespace)
        && node.tag_name().name() == name
}

/// The top-level `rdf:Description` elements: those of `rdf:RDF`, itself
/// the root or inside `x:xmpmeta`.
fn top_level_descriptions<'a, 'input>(
    document: &'a Document<'input>,
) -> Result<Vec<Node<'a, 'input>>, Unsupported> {
    let root = document.root_element();
    let rdf = if is(root, NS_RDF, "RDF") {
        root
    } else if is(root, NS_X, "xmpmeta") {
        let mut elements = root.children().filter(Node::is_element);
        match (elements.next(), elements.next()) {
            (Some(rdf), None) if is(rdf, NS_RDF, "RDF") => rdf,
            _ => return Err(Unsupported::NotXmp),
        }
    } else {
        return Err(Unsupported::NotXmp);
    };
    let elements: Vec<_> = rdf.children().filter(Node::is_element).collect();
    if elements.is_empty() || !elements.iter().all(|node| is(*node, NS_RDF, "Description")) {
        return Err(Unsupported::NotXmp);
    }
    Ok(elements)
}

/// Where a property's value lies in the text, the value, and where the
/// whole property lies: the attribute, or the element.
struct Found {
    range: Range<usize>,
    value: String,
    whole: Range<usize>,
}

/// The one occurrence of `property` among the top-level descriptions.
fn find(
    text: &str,
    descriptions: &[Node<'_, '_>],
    property: Property,
) -> Result<Option<Found>, Unsupported> {
    let mut found = Vec::new();
    for description in descriptions {
        for attribute in description.attributes() {
            if attribute.namespace() == Some(property.namespace)
                && attribute.name() == property.name
            {
                found.push(Found {
                    range: attribute.range_value(),
                    value: attribute.value().to_owned(),
                    whole: attribute.range(),
                });
            }
        }
        for element in description.children() {
            if is(element, property.namespace, property.name) {
                found.push(text_element(text, element)?);
            }
        }
    }
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.pop()),
        _ => Err(Unsupported::PropertyForm),
    }
}

/// An element holding only text, written as it reads: no attributes, no
/// child elements, no character references or CDATA section.
fn text_element(text: &str, element: Node<'_, '_>) -> Result<Found, Unsupported> {
    let mut children = element.children();
    match (children.next(), children.next()) {
        (Some(child), None) if child.is_text() && element.attributes().len() == 0 => {
            let range = child.range();
            let value = child.text().unwrap_or_default();
            if text.get(range.clone()) == Some(value) {
                Ok(Found {
                    range,
                    value: value.to_owned(),
                    whole: element.range(),
                })
            } else {
                Err(Unsupported::PropertyForm)
            }
        }
        _ => Err(Unsupported::PropertyForm),
    }
}

/// Adds `property` as the last attribute of `description`, declaring its
/// namespace there if no prefix names it yet. A tag laid out one attribute
/// per line gets one more line, indented as its last one.
fn insert(
    text: &str,
    description: Node<'_, '_>,
    property: Property,
    value: &str,
) -> Result<String, Unsupported> {
    let (prefix, declare) = prefix_for(description, property)?;
    let start = description.range().start;
    let at = start_tag_content_end(text, start).ok_or(Unsupported::NotXml)?;
    let separator = attribute_separator(&text[start..at]);
    let mut addition = String::new();
    if declare {
        addition.push_str(&format!(
            "{separator}xmlns:{prefix}=\"{}\"",
            property.namespace
        ));
    }
    addition.push_str(&format!(
        "{separator}{prefix}:{}=\"{}\"",
        property.name,
        escape(value)
    ));
    Ok(splice(text, at..at, &addition))
}

/// The prefix naming `property`'s namespace in `description`, and whether
/// it must be declared: a prefix the document already gives that
/// namespace, else the usual one, unless it names another namespace there.
fn prefix_for<'input>(
    description: Node<'_, 'input>,
    property: Property,
) -> Result<(&'input str, bool), Unsupported> {
    let declared = description
        .namespaces()
        .find(|namespace| namespace.uri() == property.namespace && namespace.name().is_some())
        .and_then(|namespace| namespace.name());
    match declared {
        Some(prefix) => Ok((prefix, false)),
        None if description
            .lookup_namespace_uri(Some(property.prefix))
            .is_some() =>
        {
            Err(Unsupported::PrefixTaken)
        }
        None => Ok((property.prefix, true)),
    }
}

/// Where the start tag beginning at `start` ends: at its closing `>` or
/// `/>`.
fn start_tag_end(text: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (offset, byte) in text.as_bytes()[start..].iter().enumerate() {
        match (quote, byte) {
            (None, b'"' | b'\'') => quote = Some(*byte),
            (Some(open), _) if open == *byte => quote = None,
            (None, b'>') => {
                let close = start + offset;
                return Some(if text[..close].ends_with('/') {
                    close - 1
                } else {
                    close
                });
            }
            _ => {}
        }
    }
    None
}

/// Where the attributes of the start tag beginning at `start` end: before
/// the white space, if any, that precedes its closing `>` or `/>`.
fn start_tag_content_end(text: &str, start: usize) -> Option<usize> {
    let close = start_tag_end(text, start)?;
    Some(text[..close].trim_end().len())
}

/// What goes before a new attribute: a line break and the last line's
/// indentation in a tag spread over several lines, else one space.
fn attribute_separator(tag: &str) -> String {
    let Some((_, last_line)) = tag.rsplit_once('\n') else {
        return " ".to_owned();
    };
    let newline = newline(tag);
    let indentation = &last_line[..last_line.len() - last_line.trim_start().len()];
    format!("{newline}{indentation}")
}

/// The line break `text` uses.
fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn splice(text: &str, range: Range<usize>, replacement: &str) -> String {
    let mut edited = String::with_capacity(text.len() + replacement.len());
    edited.push_str(&text[..range.start]);
    edited.push_str(replacement);
    edited.push_str(&text[range.end..]);
    edited
}

/// `value` as attribute or element text, whichever quote surrounds it. A
/// carriage return is written as a reference: XML reads a literal one as
/// a line feed.
fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\r' => escaped.push_str("&#xD;"),
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

mod bag;

pub(crate) use bag::{alt_default, bag_items, set_alt_default, set_bag};

#[cfg(test)]
mod tests;
