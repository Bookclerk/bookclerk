//! Oracle for the store-page HTML reader (`bookclerk_plugin_sdk::html`),
//! shared by the `html_parse` fuzz target and the plugin SDK's replay test.
//!
//! The same oracle the TypeScript and Python SDKs run over
//! `fuzz/corpus/html_parse/` (`packages/plugin-sdk/scripts/test-html.mjs`):
//!
//! - reading never panics; every node's parent is the element that lists it;
//!   void elements hold nothing; text runs are never empty or adjacent; tag
//!   and attribute names hold no ASCII capitals, and tag names are non-empty
//!   without white space, `/` or `>`;
//! - writing the tree back out (text escaped, attributes quoted, every
//!   element closed) and reading it again gives the same tree;
//! - a single-compound selector built from the page selects exactly the
//!   elements an independent check of tag, class and attribute picks, in
//!   document order; a selector list selects each element at most once, in
//!   document order.

use bookclerk_plugin_sdk::html::{parse_html, HtmlElement, HtmlNode};

/// Elements that never hold children.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "meta", "param",
    "source", "track", "wbr",
];

/// Elements whose content is text up to their own end tag.
const RAW: &[&str] = &[
    "iframe", "noembed", "noframes", "noscript", "script", "style", "textarea", "title", "xmp",
];

/// Raw text elements whose text decodes references.
const RCDATA: &[&str] = &["textarea", "title"];

/// One node as the shared vectors write it: `name{k="v"}(children)` for an
/// element, the JSON string for text.
#[must_use]
pub fn outline(node: HtmlNode<'_>) -> String {
    match node {
        HtmlNode::Text(text) => json(text.text()),
        HtmlNode::Element(el) => {
            let attrs: Vec<String> = el
                .attrs()
                .iter()
                .map(|(k, v)| format!("{k}={}", json(v)))
                .collect();
            let children: Vec<String> = el.children().into_iter().map(outline).collect();
            let braces = if attrs.is_empty() {
                String::new()
            } else {
                format!("{{{}}}", attrs.join(","))
            };
            format!("{}{braces}({})", el.name(), children.join(","))
        }
    }
}

/// The root's children, outlined and joined with `,`.
#[must_use]
pub fn outline_children(root: HtmlElement<'_>) -> String {
    let parts: Vec<String> = root.children().into_iter().map(outline).collect();
    parts.join(",")
}

/// `JSON.stringify` of a string.
fn json(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// Checks the structural invariants of the subtree under `el`.
fn check_tree(el: HtmlElement<'_>) {
    let mut stack = vec![el];
    while let Some(el) = stack.pop() {
        if VOID.contains(&el.name()) {
            assert!(
                el.children().is_empty(),
                "void {} holds children",
                el.name()
            );
        }
        for (name, _) in el.attrs() {
            assert!(
                !name.bytes().any(|b| b.is_ascii_uppercase()),
                "attribute name {name} not lower-cased"
            );
        }
        let mut prev_text = false;
        for child in el.children() {
            match child {
                HtmlNode::Text(text) => {
                    assert_eq!(text.parent(), el, "a text's parent is not its holder");
                    assert!(!text.text().is_empty(), "empty text");
                    assert!(!prev_text, "adjacent text runs");
                    prev_text = true;
                }
                HtmlNode::Element(child) => {
                    prev_text = false;
                    assert_eq!(
                        child.parent(),
                        Some(el),
                        "a child's parent is not its holder"
                    );
                    let name = child.name();
                    assert!(
                        !name.is_empty()
                            && !name.bytes().any(|b| {
                                b.is_ascii_uppercase()
                                    || matches!(
                                        b,
                                        b'\t' | b'\n' | 0x0c | b'\r' | b' ' | b'/' | b'>'
                                    )
                            }),
                        "tag {name:?}"
                    );
                    stack.push(child);
                }
            }
        }
    }
}

/// Escapes text for the serializer.
fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// Writes a node back out with every element closed.
fn serialize(node: HtmlNode<'_>, out: &mut String) {
    match node {
        HtmlNode::Text(text) => out.push_str(&escape_text(text.text())),
        HtmlNode::Element(el) => {
            out.push('<');
            out.push_str(el.name());
            for (k, v) in el.attrs() {
                out.push_str(&format!(
                    " {k}=\"{}\"",
                    v.replace('&', "&amp;").replace('"', "&quot;")
                ));
            }
            out.push('>');
            if VOID.contains(&el.name()) {
                return;
            }
            if RAW.contains(&el.name()) {
                let text: String = el
                    .children()
                    .into_iter()
                    .filter_map(|c| match c {
                        HtmlNode::Text(t) => Some(t.text()),
                        HtmlNode::Element(_) => None,
                    })
                    .collect();
                if RCDATA.contains(&el.name()) {
                    out.push_str(&escape_text(&text));
                } else {
                    out.push_str(&text);
                }
            } else {
                for child in el.children() {
                    serialize(child, out);
                }
            }
            out.push_str("</");
            out.push_str(el.name());
            out.push('>');
        }
    }
}

/// Every element under `root`, in document order.
fn all_elements<'a>(root: HtmlElement<'a>) -> Vec<HtmlElement<'a>> {
    let mut out = Vec::new();
    let mut stack: Vec<HtmlElement<'a>> = root.elements().into_iter().rev().collect();
    while let Some(el) = stack.pop() {
        out.push(el);
        stack.extend(el.elements().into_iter().rev());
    }
    out
}

/// Whether `v` is a plain selector identifier.
fn ident(v: &str) -> bool {
    let mut chars = v.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A compound written as data: tag, class and one attribute test.
#[derive(Default)]
struct Compound {
    /// The tag, if any.
    tag: Option<String>,
    /// A class, if any.
    class: Option<String>,
    /// An attribute name, operator (`None` for presence, `=` or `*=`) and
    /// value.
    attr: Option<(String, Option<&'static str>, String)>,
}

/// Whether `el` passes `c`, checked without the reader's selector code.
fn passes(el: HtmlElement<'_>, c: &Compound) -> bool {
    if c.tag.as_deref().is_some_and(|tag| el.name() != tag) {
        return false;
    }
    let get = |name: &str| {
        el.attrs()
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    if let Some(class) = &c.class {
        let classes = get("class").unwrap_or("");
        if !classes
            .split(['\t', '\n', '\u{c}', '\r', ' '])
            .any(|piece| piece == class)
        {
            return false;
        }
    }
    if let Some((name, op, value)) = &c.attr {
        let Some(have) = get(name) else {
            return false;
        };
        match op {
            Some("=") if have != value => return false,
            Some("*=") if value.is_empty() || !have.contains(value.as_str()) => return false,
            _ => {}
        }
    }
    true
}

/// Writes a compound as selector text.
fn compound_text(c: &Compound) -> String {
    let mut s = match &c.tag {
        Some(tag) => tag.clone(),
        None if c.class.is_none() && c.attr.is_none() => "*".to_string(),
        None => String::new(),
    };
    if let Some(class) = &c.class {
        s.push('.');
        s.push_str(class);
    }
    if let Some((name, op, value)) = &c.attr {
        match op {
            Some(op) => s.push_str(&format!("[{name}{op}\"{value}\"]")),
            None => s.push_str(&format!("[{name}]")),
        }
    }
    s
}

/// A small deterministic generator seeded from the input, so a crash
/// reproduces from its bytes alone.
struct Picks(u64);

impl Picks {
    /// The next number below `n` (0 when `n` is 0).
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let n = u64::try_from(n).unwrap_or(u64::MAX);
        if n == 0 {
            0
        } else {
            usize::try_from((self.0 >> 33) % n).unwrap_or(0)
        }
    }

    /// True about `per_ten` times in ten.
    fn chance(&mut self, per_ten: usize) -> bool {
        self.below(10) < per_ten
    }
}

/// Checks one input against the oracle.
// A broken invariant is the finding: the oracle panics on it.
#[allow(clippy::expect_used)]
pub fn check(data: &[u8]) {
    let html = String::from_utf8_lossy(data);
    let doc = parse_html(&html);
    let root = doc.root();
    check_tree(root);

    let mut out = String::new();
    for child in root.children() {
        serialize(child, &mut out);
    }
    let again = parse_html(&out);
    assert_eq!(
        outline_children(again.root()),
        outline_children(root),
        "round trip through {out:?}"
    );

    let elements = all_elements(root);
    let seed = data.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let mut picks = Picks(seed);
    let sample = (!elements.is_empty()).then(|| elements[picks.below(elements.len())]);
    let mut c = Compound::default();
    if let Some(sample) = sample {
        if picks.chance(6) && ident(sample.name()) {
            c.tag = Some(sample.name().to_string());
        }
        let classes = sample.classes();
        let at = picks.below(classes.len() + 1);
        if let Some(class) = classes.get(at).filter(|class| ident(class)) {
            if picks.chance(5) {
                c.class = Some((*class).to_string());
            }
        }
        if picks.chance(4) {
            let names: Vec<&(String, String)> =
                sample.attrs().iter().filter(|(k, _)| ident(k)).collect();
            if !names.is_empty() {
                let (name, value) = names[picks.below(names.len())];
                if !value.contains(['"', '\\', '\n', '\r', '\u{c}']) {
                    let op = [None, Some("="), Some("*=")][picks.below(3)];
                    let value = if op == Some("*=") {
                        value.chars().take(3).collect()
                    } else {
                        value.clone()
                    };
                    c.attr = Some((name.clone(), op, value));
                }
            }
        }
    }
    let text = compound_text(&c);
    let got = root
        .select(&text)
        .expect("the oracle writes supported selectors");
    let want: Vec<HtmlElement<'_>> = elements
        .iter()
        .copied()
        .filter(|el| passes(*el, &c))
        .collect();
    assert_eq!(got, want, "selector {text}");

    let list = format!(
        "{text} {}, {text}",
        ["*", "div", "a", "span"][picks.below(4)]
    );
    let many = root
        .select(&list)
        .expect("the oracle writes supported selectors");
    let order: Vec<usize> = many
        .iter()
        .map(|el| {
            elements
                .iter()
                .position(|e| e == el)
                .expect("a selected element is in the page")
        })
        .collect();
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "{list} selected an element twice or out of document order"
    );
}
