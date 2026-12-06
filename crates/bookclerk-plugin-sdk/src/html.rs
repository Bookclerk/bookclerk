//! A small, tolerant HTML reader for store pages: a tree of elements and text
//! and a CSS selector subset to find things in it.
//!
//! Guests that scrape a store's HTML (catalog grids, product pages, account
//! pages) read it without a browser. The reader is sans-IO: [`parse_html`]
//! takes the page's text and never fails, so the fuzz target drives the same
//! code a guest does. It is a port of the TypeScript SDK's `parseHtml`
//! (`packages/plugin-sdk/src/html.ts`) and the Python SDK's `html_tree`, and
//! all three check the shared vectors in
//! `packages/plugin-sdk/scripts/fixtures/html-select-vectors.json`.
//!
//! Tree building follows the common HTML rules a store page relies on, not
//! the whole HTML5 algorithm:
//!
//! - void elements (`br`, `img`, `input`, `meta`, …) never hold children;
//! - `script`, `style`, `textarea`, `title` and the other raw text elements
//!   hold their text up to their own end tag (only `textarea` and `title`
//!   decode references in it);
//! - a new `li`, `dt`/`dd`, `option`, `tr`, `td`/`th` or table section, and a
//!   block element after an open `p`, close the element they imply;
//! - an end tag closes the nearest open element of that name, and one with
//!   no open element is ignored;
//! - comments, doctypes and processing instructions are dropped, and a tag
//!   cut off by the end of the input is dropped too;
//! - at most 512 elements are open at once: past that, a start tag closes
//!   the innermost element first, so the new element becomes its sibling.
//!
//! Character references that end in `;` decode in text and attribute values
//! (WHATWG named references, decimal and hex; one that does not decode is
//! kept as written). Tag and attribute names are lower-cased; the first of
//! two attributes with one name wins.
//!
//! ```
//! use bookclerk_plugin_sdk::html::parse_html;
//!
//! let page = parse_html(r#"<ul><li class="book"><a href="/b/1">Dune</a></ul>"#);
//! let links = page.root().select("li.book > a").expect("a supported selector");
//! assert_eq!(links[0].attr("href"), Some("/b/1"));
//! assert_eq!(links[0].text(), "Dune");
//! ```

use std::collections::HashSet;
use std::fmt;

/// Elements that never hold children.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "meta", "param",
    "source", "track", "wbr",
];

/// Elements whose content is text up to their own end tag.
const RAW_TEXT: &[&str] = &[
    "iframe", "noembed", "noframes", "noscript", "script", "style", "textarea", "title", "xmp",
];

/// Raw text elements whose text decodes references.
const RCDATA: &[&str] = &["textarea", "title"];

/// Elements whose start closes an open `p`.
const CLOSES_P: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "details",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];

/// Elements an implied end does not look past.
const SCOPE: &[&str] = &[
    "#document",
    "html",
    "body",
    "table",
    "td",
    "th",
    "caption",
    "button",
];

/// The root element's name.
const ROOT_NAME: &str = "#document";

/// The most elements open at once, the root included. A start tag past it
/// closes the innermost element first (as browsers cap nesting), so the
/// implied-end and end-tag scans of the open list stay bounded and a page
/// nested without end costs linear time.
const MAX_OPEN: usize = 512;

/// Whether `b` is ASCII white space as HTML defines it (tab, line feed, form
/// feed, carriage return, space).
fn is_space(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

/// Whether `c` is ASCII white space as HTML defines it.
fn is_space_char(c: char) -> bool {
    u8::try_from(c).is_ok_and(is_space)
}

/// Splits on ASCII white space, dropping empty pieces.
fn split_space(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_space_char).filter(|piece| !piece.is_empty())
}

/// Decodes the character references in `raw` that end in `;`.
fn decode(raw: &str) -> String {
    if raw.contains('&') {
        html_escape::decode_html_entities(raw).into_owned()
    } else {
        raw.to_string()
    }
}

/// One node of the arena a [`HtmlDocument`] holds.
#[derive(Debug, Clone)]
struct Node {
    /// Index of the element holding it; `None` only for the root.
    parent: Option<usize>,
    /// What the node is.
    kind: NodeKind,
}

/// An arena node's content.
#[derive(Debug, Clone)]
enum NodeKind {
    /// An element.
    Element {
        /// The lower-cased tag name (`#document` for the root).
        name: String,
        /// Attributes in source order, lower-cased names, decoded values,
        /// one per name (the first written wins).
        attributes: Vec<(String, String)>,
        /// Child node indexes, in order.
        children: Vec<usize>,
    },
    /// A run of text, references decoded; never empty, never next to
    /// another text run.
    Text(String),
}

/// A parsed page: the tree [`parse_html`] builds.
#[derive(Debug, Clone)]
pub struct HtmlDocument {
    /// Every node; index 0 is the root (`#document`).
    nodes: Vec<Node>,
}

impl HtmlDocument {
    /// The root element, named `#document`, whose children are the page's
    /// top-level nodes.
    #[must_use]
    pub fn root(&self) -> HtmlElement<'_> {
        HtmlElement { doc: self, id: 0 }
    }
}

/// An element of a [`HtmlDocument`]: a cheap handle that borrows the tree.
///
/// Two handles are equal when they name the same element of the same tree.
#[derive(Clone, Copy)]
pub struct HtmlElement<'a> {
    /// The tree.
    doc: &'a HtmlDocument,
    /// Index of the element's node.
    id: usize,
}

impl PartialEq for HtmlElement<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.doc, other.doc) && self.id == other.id
    }
}

impl Eq for HtmlElement<'_> {}

impl fmt::Debug for HtmlElement<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HtmlElement")
            .field("name", &self.name())
            .field("attributes", &self.attrs())
            .finish_non_exhaustive()
    }
}

/// A run of text in a [`HtmlDocument`].
#[derive(Clone, Copy)]
pub struct HtmlText<'a> {
    /// The tree.
    doc: &'a HtmlDocument,
    /// Index of the text's node.
    id: usize,
}

impl<'a> HtmlText<'a> {
    /// The text, references decoded (raw text elements keep theirs as
    /// written).
    #[must_use]
    pub fn text(&self) -> &'a str {
        match &self.doc.nodes[self.id].kind {
            NodeKind::Text(text) => text,
            NodeKind::Element { .. } => "",
        }
    }

    /// The element holding the text.
    #[must_use]
    pub fn parent(&self) -> HtmlElement<'a> {
        HtmlElement {
            doc: self.doc,
            id: self.doc.nodes[self.id].parent.unwrap_or(0),
        }
    }
}

impl fmt::Debug for HtmlText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("HtmlText").field(&self.text()).finish()
    }
}

/// A child of an element: an element or a text run.
#[derive(Debug, Clone, Copy)]
pub enum HtmlNode<'a> {
    /// An element.
    Element(HtmlElement<'a>),
    /// A run of text.
    Text(HtmlText<'a>),
}

impl<'a> HtmlElement<'a> {
    /// The element's node data: name, attributes and children.
    fn parts(&self) -> (&'a str, &'a [(String, String)], &'a [usize]) {
        match &self.doc.nodes[self.id].kind {
            NodeKind::Element {
                name,
                attributes,
                children,
            } => (name, attributes, children),
            NodeKind::Text(_) => ("", &[], &[]),
        }
    }

    /// The lower-cased tag name; the root of a parsed page is `#document`.
    #[must_use]
    pub fn name(&self) -> &'a str {
        self.parts().0
    }

    /// The parent element; `None` only for the root.
    #[must_use]
    pub fn parent(&self) -> Option<HtmlElement<'a>> {
        self.doc.nodes[self.id]
            .parent
            .map(|id| HtmlElement { doc: self.doc, id })
    }

    /// The attributes in source order: lower-cased names, decoded values,
    /// one per name.
    #[must_use]
    pub fn attrs(&self) -> &'a [(String, String)] {
        self.parts().1
    }

    /// One attribute's value.
    ///
    /// # Arguments
    ///
    /// * `name` - The attribute name, in any case.
    ///
    /// # Returns
    ///
    /// The decoded value, or `None` when the element has no such attribute.
    #[must_use]
    pub fn attr(&self, name: &str) -> Option<&'a str> {
        let wanted = name.to_ascii_lowercase();
        self.attr_exact(&wanted)
    }

    /// One attribute's value by its lower-cased name.
    fn attr_exact(&self, name: &str) -> Option<&'a str> {
        self.attrs()
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The element's class names: the `class` attribute split on ASCII
    /// white space.
    #[must_use]
    pub fn classes(&self) -> Vec<&'a str> {
        split_space(self.attr_exact("class").unwrap_or("")).collect()
    }

    /// The child elements and text runs, in order.
    #[must_use]
    pub fn children(&self) -> Vec<HtmlNode<'a>> {
        self.parts().2.iter().map(|&id| self.node(id)).collect()
    }

    /// The child elements, without text, in order.
    #[must_use]
    pub fn elements(&self) -> Vec<HtmlElement<'a>> {
        self.child_elements().collect()
    }

    /// The child elements, as an iterator.
    fn child_elements(&self) -> impl DoubleEndedIterator<Item = HtmlElement<'a>> + 'a {
        let doc = self.doc;
        self.parts().2.iter().filter_map(move |&id| {
            matches!(doc.nodes[id].kind, NodeKind::Element { .. })
                .then_some(HtmlElement { doc, id })
        })
    }

    /// A handle for node `id` of this tree.
    fn node(&self, id: usize) -> HtmlNode<'a> {
        match self.doc.nodes[id].kind {
            NodeKind::Element { .. } => HtmlNode::Element(HtmlElement { doc: self.doc, id }),
            NodeKind::Text(_) => HtmlNode::Text(HtmlText { doc: self.doc, id }),
        }
    }

    /// The ancestors, nearest first, ending with the root.
    #[must_use]
    pub fn ancestors(&self) -> Vec<HtmlElement<'a>> {
        let mut out = Vec::new();
        let mut at = self.parent();
        while let Some(el) = at {
            out.push(el);
            at = el.parent();
        }
        out
    }

    /// All the text under the element, in order, as written (raw text such
    /// as a script's included).
    #[must_use]
    pub fn text(&self) -> String {
        // A stack rather than recursion: a page may be very wide or deep.
        let mut out = String::new();
        let mut stack = vec![self.id];
        while let Some(id) = stack.pop() {
            match &self.doc.nodes[id].kind {
                NodeKind::Text(text) => out.push_str(text),
                NodeKind::Element { children, .. } => stack.extend(children.iter().rev()),
            }
        }
        out
    }

    /// Every descendant element matching `selector`, in document order, each
    /// once. Ancestors above this element count for descendant combinators,
    /// as in a browser's `querySelectorAll`.
    ///
    /// # Arguments
    ///
    /// * `selector` - A selector in the supported subset (see [`Selector`]).
    ///
    /// # Errors
    ///
    /// [`SelectorError`] when the selector is empty or outside the subset.
    pub fn select(&self, selector: &str) -> Result<Vec<HtmlElement<'a>>, SelectorError> {
        Ok(self.select_with(&parse_selector(selector)?))
    }

    /// Every descendant element matching an already parsed `selector`, in
    /// document order, each once.
    #[must_use]
    pub fn select_with(&self, selector: &Selector) -> Vec<HtmlElement<'a>> {
        let mut out = Vec::new();
        let mut stack: Vec<HtmlElement<'a>> = self.child_elements().rev().collect();
        while let Some(el) = stack.pop() {
            if selector.matches(el) {
                out.push(el);
            }
            stack.extend(el.child_elements().rev());
        }
        out
    }

    /// The first descendant element matching `selector`, in document order.
    ///
    /// # Errors
    ///
    /// [`SelectorError`] when the selector is empty or outside the subset.
    pub fn select_first(&self, selector: &str) -> Result<Option<HtmlElement<'a>>, SelectorError> {
        let parsed = parse_selector(selector)?;
        Ok(self.select_first_with(&parsed))
    }

    /// The first descendant element matching an already parsed `selector`.
    #[must_use]
    pub fn select_first_with(&self, selector: &Selector) -> Option<HtmlElement<'a>> {
        let mut stack: Vec<HtmlElement<'a>> = self.child_elements().rev().collect();
        while let Some(el) = stack.pop() {
            if selector.matches(el) {
                return Some(el);
            }
            stack.extend(el.child_elements().rev());
        }
        None
    }
}

/// Builds the tree as the tokenizer hands it tags and text.
struct TreeBuilder {
    /// The nodes so far; index 0 is the root.
    nodes: Vec<Node>,
    /// Indexes of the open elements, root first; never longer than
    /// [`MAX_OPEN`].
    open: Vec<usize>,
    /// Text read since the last tag that changed the tree, not yet added.
    pending: String,
}

impl TreeBuilder {
    /// A builder holding only the root.
    fn new() -> Self {
        Self {
            nodes: vec![Node {
                parent: None,
                kind: NodeKind::Element {
                    name: ROOT_NAME.to_string(),
                    attributes: Vec::new(),
                    children: Vec::new(),
                },
            }],
            open: vec![0],
            pending: String::new(),
        }
    }

    /// The innermost open element.
    fn current(&self) -> usize {
        self.open.last().copied().unwrap_or(0)
    }

    /// The name of element `id`.
    fn name_of(&self, id: usize) -> &str {
        match &self.nodes[id].kind {
            NodeKind::Element { name, .. } => name,
            NodeKind::Text(_) => "",
        }
    }

    /// Queues text for the innermost open element. Runs between tags are
    /// added once, when the next tag changes the tree.
    fn text(&mut self, text: &str) {
        self.pending.push_str(text);
    }

    /// Adds the queued text to the innermost open element, joining it to a
    /// text run that ends the element's children.
    fn settle(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.pending);
        let parent = self.current();
        let last = match &self.nodes[parent].kind {
            NodeKind::Element { children, .. } => children.last().copied(),
            NodeKind::Text(_) => None,
        };
        if let Some(last) = last {
            if let NodeKind::Text(run) = &mut self.nodes[last].kind {
                run.push_str(&text);
                return;
            }
        }
        self.push_child(parent, NodeKind::Text(text));
    }

    /// Adds a node as the last child of `parent`.
    fn push_child(&mut self, parent: usize, kind: NodeKind) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            parent: Some(parent),
            kind,
        });
        if let NodeKind::Element { children, .. } = &mut self.nodes[parent].kind {
            children.push(id);
        }
        id
    }

    /// Index in the open list of the nearest open element named in `names`,
    /// not looking past one named in `stop` (or the root).
    fn find(&self, names: &[&str], stop: &[&str]) -> Option<usize> {
        for i in (1..self.open.len()).rev() {
            let name = self.name_of(self.open[i]);
            if names.contains(&name) {
                return Some(i);
            }
            if stop.contains(&name) {
                return None;
            }
        }
        None
    }

    /// Closes the open elements from index `at` inwards.
    fn close_from(&mut self, at: Option<usize>) {
        if let Some(at) = at {
            if at > 0 {
                self.open.truncate(at);
            }
        }
    }

    /// Closes what a new `name` element implies.
    fn imply_ends(&mut self, name: &str) {
        if CLOSES_P.contains(&name) {
            self.close_from(self.find(&["p"], SCOPE));
        }
        let with = |extra: &[&'static str]| -> Vec<&'static str> {
            SCOPE.iter().chain(extra.iter()).copied().collect()
        };
        match name {
            "li" => self.close_from(self.find(&["li"], &with(&["ul", "ol", "menu"]))),
            "dt" | "dd" => self.close_from(self.find(&["dt", "dd"], &with(&["dl"]))),
            "option" | "optgroup" => {
                if self.name_of(self.current()) == "option" {
                    self.open.pop();
                }
                if name == "optgroup" && self.name_of(self.current()) == "optgroup" {
                    self.open.pop();
                }
            }
            "tr" => self.close_from(self.find(&["tr"], &[ROOT_NAME, "table"])),
            "td" | "th" => self.close_from(self.find(&["td", "th"], &[ROOT_NAME, "table", "tr"])),
            "thead" | "tbody" | "tfoot" => {
                self.close_from(self.find(&["thead", "tbody", "tfoot"], &[ROOT_NAME, "table"]));
            }
            _ => {}
        }
    }

    /// Opens an element, or adds a void one.
    fn start(&mut self, name: String, attributes: Vec<(String, String)>) {
        self.settle();
        self.imply_ends(&name);
        let void = VOID.contains(&name.as_str());
        // Past the depth cap the innermost element closes, so the new one
        // becomes its sibling and every scan of the open list stays short.
        // That close is an end tag the page did not write, so what the new
        // element implies is read again from where it leaves the open list:
        // a closed `ul` no longer shields an outer `li`, as it would not if
        // the page had closed it.
        if !void && self.open.len() >= MAX_OPEN {
            self.open.pop();
            self.imply_ends(&name);
        }
        let parent = self.current();
        let id = self.push_child(
            parent,
            NodeKind::Element {
                name,
                attributes,
                children: Vec::new(),
            },
        );
        if !void {
            self.open.push(id);
        }
    }

    /// Closes the nearest open element named `name`; ignored when none is
    /// open.
    fn end(&mut self, name: &str) {
        for i in (1..self.open.len()).rev() {
            if self.name_of(self.open[i]) == name {
                self.settle();
                self.open.truncate(i);
                return;
            }
        }
    }

    /// The finished tree.
    fn finish(mut self) -> HtmlDocument {
        self.settle();
        HtmlDocument { nodes: self.nodes }
    }
}

/// Finds `needle` in `hay` at or after byte `from`.
fn find_from(hay: &str, from: usize, needle: &str) -> Option<usize> {
    hay.get(from..)?.find(needle).map(|at| at + from)
}

/// Reads a page into a tree. Never fails: anything it cannot read becomes
/// text or is dropped (see the module notes).
///
/// # Arguments
///
/// * `html` - The page's text.
///
/// # Returns
///
/// The tree; [`HtmlDocument::root`] is `#document`, whose children are the
/// page's top-level nodes.
#[must_use]
pub fn parse_html(html: &str) -> HtmlDocument {
    let bytes = html.as_bytes();
    let n = bytes.len();
    let mut tree = TreeBuilder::new();
    let mut i = 0;
    let mut text_start = 0;
    let past_gt = |from: usize| find_from(html, from, ">").map_or(n, |gt| gt + 1);
    while i < n {
        let Some(lt) = find_from(html, i, "<") else {
            break;
        };
        i = lt;
        let next = bytes.get(i + 1).copied();
        // Every index below sits just after an ASCII byte, so slicing is on
        // character boundaries.
        if html[i..].starts_with("<!--") {
            flush(&mut tree, html, text_start, i);
            i = find_from(html, i + 4, "-->").map_or(n, |close| close + 3);
            text_start = i;
        } else if matches!(next, Some(b'!' | b'?')) {
            flush(&mut tree, html, text_start, i);
            i = past_gt(i + 2);
            text_start = i;
        } else if next == Some(b'/') {
            flush(&mut tree, html, text_start, i);
            if bytes.get(i + 2).is_some_and(u8::is_ascii_alphabetic) {
                let mut j = i + 2;
                while j < n && !is_space(bytes[j]) && bytes[j] != b'/' && bytes[j] != b'>' {
                    j += 1;
                }
                let name = html[i + 2..j].to_ascii_lowercase();
                match find_from(html, j, ">") {
                    None => i = n,
                    Some(end) => {
                        tree.end(&name);
                        i = end + 1;
                    }
                }
            } else {
                i = past_gt(i + 2);
            }
            text_start = i;
        } else if next.is_some_and(|b| b.is_ascii_alphabetic()) {
            let Some(tag) = read_start_tag(html, i + 1) else {
                // Cut off by the end of the input: dropped.
                flush(&mut tree, html, text_start, i);
                text_start = n;
                break;
            };
            flush(&mut tree, html, text_start, i);
            let name = tag.name;
            let raw = RAW_TEXT.contains(&name.as_str()) && !VOID.contains(&name.as_str());
            let rcdata = RCDATA.contains(&name.as_str());
            i = tag.end;
            text_start = i;
            if raw {
                let close = raw_text_end(html, i, &name);
                tree.start(name.clone(), tag.attributes);
                let content = &html[i..close];
                if rcdata {
                    tree.text(&decode(content));
                } else {
                    tree.text(content);
                }
                tree.end(&name);
                i = if close < n { past_gt(close) } else { n };
                text_start = i;
            } else {
                tree.start(name, tag.attributes);
            }
        } else {
            // A `<` that starts no tag is text.
            i += 1;
        }
    }
    flush(&mut tree, html, text_start, n);
    tree.finish()
}

/// Queues the text between `start` and `end`, references decoded.
fn flush(tree: &mut TreeBuilder, html: &str, start: usize, end: usize) {
    if end > start {
        tree.text(&decode(&html[start..end]));
    }
}

/// Where a raw text element's content ends: the `<` of its own end tag, or
/// the input's length.
fn raw_text_end(html: &str, from: usize, name: &str) -> usize {
    let bytes = html.as_bytes();
    let mut at = find_from(html, from, "</");
    while let Some(lt) = at {
        let start = lt + 2;
        let end = start + name.len();
        let same = bytes
            .get(start..end)
            .is_some_and(|got| got.eq_ignore_ascii_case(name.as_bytes()));
        let boundary = bytes
            .get(end)
            .is_none_or(|&b| b == b'>' || b == b'/' || is_space(b));
        if same && boundary {
            return lt;
        }
        at = find_from(html, start, "</");
    }
    html.len()
}

/// A start tag the tokenizer read.
struct StartTag {
    /// The lower-cased name.
    name: String,
    /// Its attributes, the first of each name kept.
    attributes: Vec<(String, String)>,
    /// Byte index just past its `>`.
    end: usize,
}

/// Reads a start tag's name and attributes from the name's first letter at
/// byte `from`; `None` when the input ends inside the tag.
fn read_start_tag(html: &str, from: usize) -> Option<StartTag> {
    let bytes = html.as_bytes();
    let n = bytes.len();
    let mut i = from;
    while i < n && !is_space(bytes[i]) && bytes[i] != b'/' && bytes[i] != b'>' {
        i += 1;
    }
    let name = html[from..i].to_ascii_lowercase();
    let mut attributes: Vec<(String, String)> = Vec::new();
    // The names already taken, so the first-wins check stays constant time
    // on a tag with many attributes.
    let mut seen: HashSet<String> = HashSet::new();
    loop {
        while i < n && (is_space(bytes[i]) || bytes[i] == b'/') {
            i += 1;
        }
        if i >= n {
            return None;
        }
        if bytes[i] == b'>' {
            return Some(StartTag {
                name,
                attributes,
                end: i + 1,
            });
        }
        // An attribute name runs to white space, `/`, `>` or `=` (a leading
        // `=` belongs to the name). Its first character may be non-ASCII, so
        // step over a whole character.
        let name_start = i;
        i += html[i..].chars().next().map_or(1, char::len_utf8);
        while i < n && !is_space(bytes[i]) && !matches!(bytes[i], b'/' | b'>' | b'=') {
            i += 1;
        }
        let attr = html[name_start..i].to_ascii_lowercase();
        let mut j = i;
        while j < n && is_space(bytes[j]) {
            j += 1;
        }
        let mut value = "";
        if bytes.get(j) == Some(&b'=') {
            j += 1;
            while j < n && is_space(bytes[j]) {
                j += 1;
            }
            match bytes.get(j) {
                Some(&quote @ (b'"' | b'\'')) => {
                    let close = find_from(html, j + 1, if quote == b'"' { "\"" } else { "'" })?;
                    value = &html[j + 1..close];
                    i = close + 1;
                }
                _ => {
                    let start = j;
                    while j < n && !is_space(bytes[j]) && bytes[j] != b'>' {
                        j += 1;
                    }
                    value = &html[start..j];
                    i = j;
                }
            }
        }
        if !seen.contains(&attr) {
            seen.insert(attr.clone());
            attributes.push((attr, decode(value)));
        }
    }
}

/// A selector outside the supported subset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectorError {
    /// The message: the selector, quoted, and what is wrong at which
    /// character.
    message: String,
}

impl fmt::Display for SelectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SelectorError {}

/// How an attribute test compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttrOp {
    /// `[name]`: present.
    Exists,
    /// `[name=v]`: equal.
    Equals,
    /// `[name*=v]`: contains a non-empty value.
    Contains,
    /// `[name^=v]`: starts with a non-empty value.
    Prefix,
    /// `[name$=v]`: ends with a non-empty value.
    Suffix,
    /// `[name~=v]`: one of the white-space separated words.
    Word,
}

/// One `[name op "value"]` test.
#[derive(Debug, Clone)]
struct AttrTest {
    /// The lower-cased attribute name.
    name: String,
    /// The comparison.
    op: AttrOp,
    /// The value compared with (empty for [`AttrOp::Exists`]).
    value: String,
}

/// One compound selector: a tag and the tests on one element.
#[derive(Debug, Clone)]
struct Compound {
    /// The lower-cased tag, or `None` for any.
    tag: Option<String>,
    /// Classes the element must have.
    classes: Vec<String>,
    /// Ids the element must have.
    ids: Vec<String>,
    /// Attribute tests.
    attrs: Vec<AttrTest>,
}

/// How a compound relates to the one on its left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Combinator {
    /// A space: any ancestor.
    Descendant,
    /// `>`: the parent.
    Child,
}

/// A compound, and how it relates to the compound on its left.
#[derive(Debug, Clone)]
struct Step {
    /// The compound.
    compound: Compound,
    /// Its relation to the previous step; `None` for the first.
    combinator: Option<Combinator>,
}

/// A parsed selector list, reusable across calls.
///
/// Supported: type selectors and `*`; `.class`, `#id` and `[attr]`,
/// `[attr=v]`, `[attr*=v]`, `[attr^=v]`, `[attr$=v]` and `[attr~=v]` (values
/// quoted or bare); the descendant (space) and child (`>`) combinators; and
/// comma-separated lists. A backslash escapes the next character in a name.
#[derive(Debug, Clone)]
pub struct Selector {
    /// Each comma-separated alternative's steps, left to right.
    alternatives: Vec<Vec<Step>>,
}

impl Selector {
    /// Whether `el` matches any alternative.
    #[must_use]
    pub fn matches(&self, el: HtmlElement<'_>) -> bool {
        self.alternatives.iter().any(|steps| {
            !steps.is_empty() && matches_from(el, steps, steps.len() - 1, &mut HashSet::new())
        })
    }
}

/// Whether `el` matches steps `0..=at`, with step `at` on `el` itself.
///
/// `failed` holds the `(step, element)` pairs already known not to match,
/// so a descendant chain tries each pair once rather than every ancestor
/// combination.
fn matches_from(
    el: HtmlElement<'_>,
    steps: &[Step],
    at: usize,
    failed: &mut HashSet<(usize, usize)>,
) -> bool {
    if failed.contains(&(at, el.id)) {
        return false;
    }
    let matched = step_matches(el, steps, at, failed);
    if !matched {
        failed.insert((at, el.id));
    }
    matched
}

/// [`matches_from`] without the lookup in `failed`.
fn step_matches(
    el: HtmlElement<'_>,
    steps: &[Step],
    at: usize,
    failed: &mut HashSet<(usize, usize)>,
) -> bool {
    let Some(step) = steps.get(at) else {
        return false;
    };
    if !matches_compound(el, &step.compound) {
        return false;
    }
    if at == 0 {
        return true;
    }
    if step.combinator == Some(Combinator::Child) {
        return el.parent().is_some_and(|parent| {
            parent.name() != ROOT_NAME && matches_from(parent, steps, at - 1, failed)
        });
    }
    let mut up = el.parent();
    while let Some(ancestor) = up {
        if ancestor.name() == ROOT_NAME {
            break;
        }
        if matches_from(ancestor, steps, at - 1, failed) {
            return true;
        }
        up = ancestor.parent();
    }
    false
}

/// Whether one element passes one compound's tests.
fn matches_compound(el: HtmlElement<'_>, c: &Compound) -> bool {
    if c.tag.as_deref().is_some_and(|tag| el.name() != tag) {
        return false;
    }
    if !c.classes.is_empty() {
        let have = el.classes();
        if !c.classes.iter().all(|cls| have.contains(&cls.as_str())) {
            return false;
        }
    }
    if c.ids
        .iter()
        .any(|id| el.attr_exact("id") != Some(id.as_str()))
    {
        return false;
    }
    c.attrs.iter().all(|test| {
        let Some(value) = el.attr_exact(&test.name) else {
            return false;
        };
        let wanted = test.value.as_str();
        match test.op {
            AttrOp::Exists => true,
            AttrOp::Equals => value == wanted,
            AttrOp::Contains => !wanted.is_empty() && value.contains(wanted),
            AttrOp::Prefix => !wanted.is_empty() && value.starts_with(wanted),
            AttrOp::Suffix => !wanted.is_empty() && value.ends_with(wanted),
            AttrOp::Word => split_space(value).any(|word| word == wanted),
        }
    })
}

/// Whether `ch` may appear unescaped in a selector name: an ASCII letter or
/// digit, `-`, `_`, or any non-ASCII character.
fn is_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || !ch.is_ascii()
}

/// The selector parser's state: the selector's characters and a cursor.
struct SelectorParser<'s> {
    /// The selector as written, for messages.
    text: &'s str,
    /// Its characters.
    chars: Vec<char>,
    /// The cursor, in characters.
    i: usize,
}

impl SelectorParser<'_> {
    /// An error naming the selector and `why`.
    fn fail(&self, why: &str) -> SelectorError {
        let quoted = serde_json::to_string(self.text).unwrap_or_else(|_| self.text.to_string());
        SelectorError {
            message: format!("selector {quoted}: {why}"),
        }
    }

    /// The character at the cursor plus `ahead`.
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.i + ahead).copied()
    }

    /// Skips white space; whether any was skipped.
    fn skip_space(&mut self) -> bool {
        let start = self.i;
        while self.peek(0).is_some_and(is_space_char) {
            self.i += 1;
        }
        self.i > start
    }

    /// Reads a name, with backslash escapes.
    ///
    /// # Errors
    ///
    /// Returns [`SelectorError`] when no name starts at the cursor or the
    /// text ends in a lone backslash.
    fn name(&mut self) -> Result<String, SelectorError> {
        let mut out = String::new();
        while let Some(ch) = self.peek(0) {
            if ch == '\\' {
                let Some(escaped) = self.peek(1) else {
                    return Err(self.fail("a trailing backslash"));
                };
                out.push(escaped);
                self.i += 2;
            } else if is_name_char(ch) {
                out.push(ch);
                self.i += 1;
            } else {
                break;
            }
        }
        if out.is_empty() {
            return Err(self.fail(&format!("a name expected at {}", self.i)));
        }
        Ok(out)
    }

    /// Reads one `[…]` test, the cursor on its `[`.
    ///
    /// # Errors
    ///
    /// Returns [`SelectorError`] for a missing name, an unknown operator, an
    /// unterminated string or a missing `]`.
    fn attr_test(&mut self) -> Result<AttrTest, SelectorError> {
        self.i += 1;
        self.skip_space();
        let name = self.name()?.to_ascii_lowercase();
        self.skip_space();
        if self.peek(0) == Some(']') {
            self.i += 1;
            return Ok(AttrTest {
                name,
                op: AttrOp::Exists,
                value: String::new(),
            });
        }
        let two = (self.peek(0), self.peek(1));
        let op = match two {
            (Some('*'), Some('=')) => AttrOp::Contains,
            (Some('^'), Some('=')) => AttrOp::Prefix,
            (Some('$'), Some('=')) => AttrOp::Suffix,
            (Some('~'), Some('=')) => AttrOp::Word,
            (Some('='), _) => AttrOp::Equals,
            _ => return Err(self.fail(&format!("an attribute operator expected at {}", self.i))),
        };
        self.i += if op == AttrOp::Equals { 1 } else { 2 };
        self.skip_space();
        let value = match self.peek(0) {
            Some(quote @ ('"' | '\'')) => {
                self.i += 1;
                let mut value = String::new();
                while let Some(ch) = self.peek(0) {
                    if ch == quote {
                        break;
                    }
                    if ch == '\\' && self.i + 1 < self.chars.len() {
                        self.i += 1;
                    }
                    if let Some(ch) = self.peek(0) {
                        value.push(ch);
                    }
                    self.i += 1;
                }
                if self.i >= self.chars.len() {
                    return Err(self.fail("an unterminated string"));
                }
                self.i += 1;
                value
            }
            _ => self.name()?,
        };
        self.skip_space();
        if self.peek(0) != Some(']') {
            return Err(self.fail(&format!("`]` expected at {}", self.i)));
        }
        self.i += 1;
        Ok(AttrTest { name, op, value })
    }

    /// Reads one compound selector.
    ///
    /// # Errors
    ///
    /// Returns [`SelectorError`] when a part of the compound is malformed or
    /// the compound is empty.
    fn compound(&mut self) -> Result<Compound, SelectorError> {
        let mut c = Compound {
            tag: None,
            classes: Vec::new(),
            ids: Vec::new(),
            attrs: Vec::new(),
        };
        let mut any = false;
        if self.peek(0) == Some('*') {
            self.i += 1;
            any = true;
        } else if self.peek(0).is_some_and(is_name_char) {
            c.tag = Some(self.name()?.to_ascii_lowercase());
            any = true;
        }
        loop {
            match self.peek(0) {
                Some('.') => {
                    self.i += 1;
                    let class = self.name()?;
                    c.classes.push(class);
                }
                Some('#') => {
                    self.i += 1;
                    let id = self.name()?;
                    c.ids.push(id);
                }
                Some('[') => {
                    let test = self.attr_test()?;
                    c.attrs.push(test);
                }
                _ => break,
            }
            any = true;
        }
        if !any {
            return Err(self.fail(&format!("a selector expected at {}", self.i)));
        }
        Ok(c)
    }
}

/// Parses a selector list in the supported subset (see [`Selector`]).
///
/// # Arguments
///
/// * `text` - The selector.
///
/// # Errors
///
/// [`SelectorError`] when it is empty or outside the subset.
pub fn parse_selector(text: &str) -> Result<Selector, SelectorError> {
    let mut p = SelectorParser {
        text,
        chars: text.chars().collect(),
        i: 0,
    };
    let mut alternatives = Vec::new();
    let mut steps = Vec::new();
    let mut combinator = None;
    p.skip_space();
    loop {
        let compound = p.compound()?;
        steps.push(Step {
            compound,
            combinator,
        });
        let spaced = p.skip_space();
        let Some(ch) = p.peek(0) else {
            break;
        };
        if ch == ',' {
            p.i += 1;
            alternatives.push(std::mem::take(&mut steps));
            combinator = None;
            p.skip_space();
            continue;
        }
        if ch == '>' {
            p.i += 1;
            p.skip_space();
            combinator = Some(Combinator::Child);
        } else if spaced {
            combinator = Some(Combinator::Descendant);
        } else {
            let quoted = serde_json::to_string(&ch.to_string()).unwrap_or_default();
            return Err(p.fail(&format!("unexpected {quoted} at {}", p.i)));
        }
    }
    alternatives.push(steps);
    Ok(Selector { alternatives })
}

#[cfg(test)]
// Test code: a failed assertion is the test failing, not a documented panic.
#[allow(clippy::missing_panics_doc, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_element_api_reads_what_the_page_holds() {
        let doc = parse_html(r#"<div class="a b"><p id=x>one <b>two</b></p>tail</div>"#);
        let root = doc.root();
        let p = root.select_first("#x").expect("selector").expect("found");
        assert_eq!(p.text(), "one two");
        let names: Vec<_> = p.ancestors().iter().map(|a| a.name()).collect();
        assert_eq!(names, ["div", "#document"]);
        let div = root.select_first("div").expect("selector").expect("div");
        assert_eq!(div.classes(), ["a", "b"]);
        let kids: Vec<_> = div.elements().iter().map(|e| e.name()).collect();
        assert_eq!(kids, ["p"]);
        assert_eq!(p.attr("ID"), Some("x"));
        assert_eq!(root.select_first("nope").expect("selector"), None);
        let reusable = parse_selector("b").expect("selector");
        let bold = root.select_with(&reusable);
        assert_eq!(bold.len(), 1);
        assert!(reusable.matches(bold[0]));
        assert_eq!(root.select_first_with(&reusable), Some(bold[0]));
        let HtmlNode::Text(tail) = div.children()[1] else {
            panic!("tail text");
        };
        assert_eq!(tail.text(), "tail");
        assert_eq!(tail.parent(), div);
        assert!(format!("{div:?} {tail:?}").contains("tail"));
        assert!(root.select("a,").is_err());
    }

    #[test]
    fn deep_wide_and_rescanning_pages_parse_in_linear_time() {
        let deep = parse_html(&format!("{}x", "<div>".repeat(200_000)));
        assert_eq!(deep.root().select("div").expect("selector").len(), 200_000);
        assert_eq!(deep.root().text(), "x");
        let wide = parse_html(&"<br>".repeat(200_000));
        assert_eq!(wide.root().select("br").expect("selector").len(), 200_000);
        let page = format!(
            "<p><button>{}{}",
            "<b>".repeat(50_000),
            "<div>".repeat(50_000)
        );
        assert_eq!(
            parse_html(&page)
                .root()
                .select("div")
                .expect("selector")
                .len(),
            50_000
        );
        assert_eq!(
            parse_html(&"a<!---->".repeat(200_000)).root().text().len(),
            200_000
        );
        let runs = format!("<i>{}", "a</x>".repeat(200_000));
        assert_eq!(parse_html(&runs).root().text().len(), 200_000);
        let names: String = (0..100_000).map(|k| format!(" a{k}")).collect();
        let many = parse_html(&format!("<p{names} a0=late>"));
        let p = many.root().elements()[0];
        assert_eq!(p.attrs().len(), 100_000);
        assert_eq!(p.attr("a0"), Some(""));
        let nested = parse_html(&"<div>".repeat(400));
        let chain = nested
            .root()
            .select(".missing div div div div div div div div")
            .expect("selector");
        assert!(chain.is_empty());
        let long = vec!["div"; 500].join(" > ");
        let deep500 = parse_html(&"<div>".repeat(500));
        assert_eq!(deep500.root().select(&long).expect("selector").len(), 1);
    }

    #[test]
    fn the_depth_cap_makes_the_next_element_a_sibling() {
        let doc = parse_html(&"<div>".repeat(600));
        let capped = doc.root().select("div").expect("selector");
        assert_eq!(capped[510].ancestors().len(), 511);
        assert_eq!(capped[511].parent(), Some(capped[509]));
    }

    #[test]
    fn a_list_closed_by_the_depth_cap_no_longer_shields_its_outer_item() {
        // 507 wrappers, an item, then two more: the `ul` opens at the cap,
        // and the next `li` closes it, so that `li` ends the outer item as
        // it would had the page closed the list itself.
        let page = format!("{}<li><i><b><b><ul><li>x", "<s>".repeat(507));
        let doc = parse_html(&page);
        let items = doc.root().select("li").expect("selector");
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].parent(), items[0].parent());
        assert_eq!(items[1].text(), "x");
    }

    #[test]
    fn non_ascii_names_and_values_are_kept() {
        let doc = parse_html("<p é=ü data-x='&amp;é'>ö</p><x\u{e9}y>");
        let p = doc.root().select_first("p").expect("selector").expect("p");
        assert_eq!(p.attr("é"), Some("ü"));
        assert_eq!(p.attr("data-x"), Some("&é"));
        assert_eq!(p.text(), "ö");
        assert_eq!(doc.root().elements()[1].name(), "x\u{e9}y");
        let found = doc.root().select("[data-x*=\"é\"]").expect("selector");
        assert_eq!(found, [p]);
    }
}
