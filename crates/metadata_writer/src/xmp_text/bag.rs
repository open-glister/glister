// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! Editing an unordered list property (`dc:subject`) as text, in its one
//! plain form: an element holding one `rdf:Bag` of `rdf:li` items, each
//! holding only text, with nothing but white space between them:
//!
//! ```xml
//! <dc:subject>
//!  <rdf:Bag>
//!   <rdf:li>Paris</rdf:li>
//!  </rdf:Bag>
//! </dc:subject>
//! ```
//!
//! The bag's items are replaced as a whole, laid out as its first one;
//! every byte outside them stays. A missing property is added as the last
//! child of the first `rdf:Description`, declaring its namespace on itself
//! when the document does not declare it yet; a bag left empty goes with
//! the white space before it. Adding then removing a property gives back
//! the same bytes: a `rdf:Description` written `<…/>` before the addition
//! is written so again. Any other form (attributes, comments, another
//! container, a property given twice) is refused.

use roxmltree::Node;

use super::{
    NS_RDF, Property, Unsupported, escape, is, newline, parse, prefix_for, splice, start_tag_end,
    top_level_descriptions,
};

/// The items of the bag `property` in `text`, empty when it is missing.
pub(crate) fn bag_items(text: &str, property: Property) -> Result<Vec<String>, Unsupported> {
    let document = parse(text)?;
    let descriptions = top_level_descriptions(&document)?;
    Ok(find_bag(&descriptions, property)?
        .map(|found| found.items)
        .unwrap_or_default())
}

/// `text` with the bag `property` holding exactly `items`, in that order,
/// or `None` when it does already. No items removes the property.
pub(crate) fn set_bag(
    text: &str,
    property: Property,
    items: &[String],
) -> Result<Option<String>, Unsupported> {
    let document = parse(text)?;
    let descriptions = top_level_descriptions(&document)?;
    let edited = match find_bag(&descriptions, property)? {
        Some(found) if found.items == items => return Ok(None),
        None if items.is_empty() => return Ok(None),
        None => add_element(text, descriptions[0], property, items)?,
        Some(found) if items.is_empty() => remove_element(text, found.element),
        Some(found) => replace_items(text, &found, property, items)?,
    };
    // Read the result back: it must parse, still be XMP, and hold the
    // items asked for.
    match bag_items(&edited, property) {
        Ok(written) if written == items => Ok(Some(edited)),
        _ => Err(Unsupported::NotVerified),
    }
}

/// A bag property as found: its element, its `rdf:Bag` and its items.
struct Bag<'a, 'input> {
    element: Node<'a, 'input>,
    bag: Node<'a, 'input>,
    items: Vec<String>,
}

/// The one occurrence of the bag `property` among the top-level
/// descriptions.
fn find_bag<'a, 'input>(
    descriptions: &[Node<'a, 'input>],
    property: Property,
) -> Result<Option<Bag<'a, 'input>>, Unsupported> {
    let mut found = None;
    for description in descriptions {
        // A bag cannot be an attribute: a document saying so is wrong.
        if description.attributes().any(|attribute| {
            attribute.namespace() == Some(property.namespace) && attribute.name() == property.name
        }) {
            return Err(Unsupported::PropertyForm);
        }
        for element in description.children() {
            if !is(element, property.namespace, property.name) {
                continue;
            }
            if found.is_some() {
                return Err(Unsupported::PropertyForm);
            }
            found = Some(read_bag(element)?);
        }
    }
    Ok(found)
}

/// The property `element` in its plain form, with its items.
fn read_bag<'a, 'input>(element: Node<'a, 'input>) -> Result<Bag<'a, 'input>, Unsupported> {
    let mut elements = element.children().filter(|child| !is_blank(*child));
    let bag = match (elements.next(), elements.next()) {
        (Some(bag), None) if is(bag, NS_RDF, "Bag") => bag,
        _ => return Err(Unsupported::PropertyForm),
    };
    if element.attributes().len() != 0 || bag.attributes().len() != 0 {
        return Err(Unsupported::PropertyForm);
    }
    let mut items = Vec::new();
    for item in bag.children().filter(|child| !is_blank(*child)) {
        if !is(item, NS_RDF, "li") || item.attributes().len() != 0 {
            return Err(Unsupported::PropertyForm);
        }
        let mut texts = item.children();
        let value = match (texts.next(), texts.next()) {
            (None, _) => "",
            (Some(text), None) if text.is_text() => text.text().unwrap_or_default(),
            _ => return Err(Unsupported::PropertyForm),
        };
        items.push(value.to_owned());
    }
    Ok(Bag {
        element,
        bag,
        items,
    })
}

/// Text made of XML white space only, as between elements laid out one
/// per line.
fn is_blank(node: Node<'_, '_>) -> bool {
    node.is_text()
        && node
            .text()
            .is_some_and(|text| text.trim_matches([' ', '\t', '\r', '\n']).is_empty())
}

/// Replaces the items of the bag `found` with `items`. Each goes where the
/// first one was, after the same white space; the white space after the
/// last one stays. An empty bag has no layout to follow: the whole
/// property is written anew, where it was.
fn replace_items(
    text: &str,
    found: &Bag<'_, '_>,
    property: Property,
    items: &[String],
) -> Result<String, Unsupported> {
    let children: Vec<_> = found.bag.children().collect();
    let Some(first) = children.iter().position(|child| !is_blank(*child)) else {
        let description = found.element.parent().ok_or(Unsupported::NotXmp)?;
        let layout = Layout::of(text, found.element.range().start);
        let element = new_element(text, description, property, items, &layout)?;
        return Ok(splice(text, found.element.range(), &element));
    };
    // White space before the first item, which goes before each.
    let before = &text[children[0].range().start..children[first].range().start];
    // The white space after the last item stays where it is.
    let last = children[children.len() - 1];
    let end = if is_blank(last) {
        last.range().start
    } else {
        last.range().end
    };
    let li = format!("{}li", prefix_of(text, found.bag, "Bag")?);
    let mut content = String::new();
    for item in items {
        content.push_str(&format!("{before}<{li}>{}</{li}>", escape(item)));
    }
    Ok(splice(text, children[0].range().start..end, &content))
}

/// How a new element is laid out: on lines of its own, indented from its
/// parent by one space as exiv2 does, or all on one line.
struct Layout {
    newline: &'static str,
    indentation: String,
    step: &'static str,
}

impl Layout {
    /// The layout of the element starting at `start`: on its own line if
    /// only white space precedes it there.
    fn of(text: &str, start: usize) -> Self {
        let line_start = text[..start].rfind('\n').map_or(0, |newline| newline + 1);
        let indentation = &text[line_start..start];
        if text[..start].contains('\n') && indentation.trim_start_matches([' ', '\t']).is_empty() {
            Self {
                newline: newline(text),
                indentation: indentation.to_owned(),
                step: " ",
            }
        } else {
            Self {
                newline: "",
                indentation: String::new(),
                step: "",
            }
        }
    }

    /// The layout of a child of an element laid out as this one.
    fn child(&self) -> Self {
        Self {
            newline: self.newline,
            indentation: format!("{}{}", self.indentation, self.step),
            step: self.step,
        }
    }
}

/// The bag `property` holding `items`, as a child of `description`,
/// starting where the indentation of `layout` ends.
fn new_element(
    text: &str,
    description: Node<'_, '_>,
    property: Property,
    items: &[String],
    layout: &Layout,
) -> Result<String, Unsupported> {
    let (prefix, declare) = prefix_for(description, property)?;
    let rdf = prefix_of(text, description, "Description")?;
    let name = format!("{prefix}:{}", property.name);
    let declaration = if declare {
        format!(" xmlns:{prefix}=\"{}\"", property.namespace)
    } else {
        String::new()
    };
    let Layout {
        newline,
        indentation,
        step,
    } = layout;
    let mut element = format!("<{name}{declaration}>{newline}{indentation}{step}<{rdf}Bag>");
    for item in items {
        element.push_str(&format!(
            "{newline}{indentation}{step}{step}<{rdf}li>{}</{rdf}li>",
            escape(item)
        ));
    }
    element.push_str(&format!(
        "{newline}{indentation}{step}</{rdf}Bag>{newline}{indentation}</{name}>"
    ));
    Ok(element)
}

/// Adds the bag `property` holding `items` as the last child of
/// `description`, on a line of its own when its children are laid out so.
fn add_element(
    text: &str,
    description: Node<'_, '_>,
    property: Property,
    items: &[String],
) -> Result<String, Unsupported> {
    let range = description.range();
    let parent = Layout::of(text, range.start);
    // `<rdf:Description …/>`: it gets content and an end tag.
    if !description.has_children() && text[range.clone()].ends_with("/>") {
        let layout = parent.child();
        let element = new_element(text, description, property, items, &layout)?;
        let end_tag = format!("</{}>", qualified_name(text, description));
        let Layout {
            newline,
            indentation,
            ..
        } = &parent;
        let content = format!(
            ">{newline}{}{element}{newline}{indentation}{end_tag}",
            layout.indentation
        );
        return Ok(splice(text, range.end - 2..range.end, &content));
    }
    // Indented as the last element already there, else one step in.
    let layout = description.children().rfind(Node::is_element).map_or_else(
        || parent.child(),
        |last| Layout::of(text, last.range().start),
    );
    let element = new_element(text, description, property, items, &layout)?;
    let addition = format!("{}{}{element}", layout.newline, layout.indentation);
    // Before the white space ending the content, which then ends it still.
    match description.last_child() {
        Some(last) if is_blank(last) => Ok(splice(
            text,
            last.range().start..last.range().start,
            &addition,
        )),
        _ => {
            let end_tag = text[..range.end].rfind("</").ok_or(Unsupported::NotXml)?;
            let closing = format!("{addition}{}{}", parent.newline, parent.indentation);
            Ok(splice(text, end_tag..end_tag, &closing))
        }
    }
}

/// Removes the property `element` with the white space before it. A
/// description left holding only white space is written `<…/>` again.
fn remove_element(text: &str, element: Node<'_, '_>) -> String {
    if let Some(description) = element.parent()
        && description
            .children()
            .all(|child| child == element || is_blank(child))
        && let Some(start_tag_end) = start_tag_end(text, description.range().start)
    {
        return splice(text, start_tag_end..description.range().end, "/>");
    }
    let start = text[..element.range().start]
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .len();
    splice(text, start..element.range().end, "")
}

/// The name of `element` as its start tag writes it: `rdf:Bag`.
fn qualified_name<'t>(text: &'t str, element: Node<'_, '_>) -> &'t str {
    let tag = &text[element.range().start + 1..];
    let end = tag
        .find(|character: char| {
            character.is_ascii_whitespace() || character == '>' || character == '/'
        })
        .unwrap_or(tag.len());
    &tag[..end]
}

/// The prefix with its colon (`rdf:`) of `element`, whose local name is
/// `name`: what names its siblings in the same namespace.
fn prefix_of<'t>(text: &'t str, element: Node<'_, '_>, name: &str) -> Result<&'t str, Unsupported> {
    qualified_name(text, element)
        .strip_suffix(name)
        .ok_or(Unsupported::NotXmp)
}

#[cfg(test)]
mod tests;
