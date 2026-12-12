//! `macro_rules!` expansion, as far as finding items and calls needs it.
//!
//! A rule's matcher is matched against the invocation's tokens: literal
//! tokens and delimited groups must be equal, `$x:ident`/`tt`/`literal`/
//! `lifetime` take one token, `$x:expr` and the other fragments take a run
//! of tokens up to a `,`, `;` or `=>`, and `$( ... ) sep op` repeats. The
//! first rule that matches the whole input is transcribed, metavariables
//! replaced by their tokens. Hygiene is ignored.

use super::cfg;
use crate::syntax::text;
use std::collections::HashMap;
use tree_sitter::{Node, Tree};

/// More partial matches than this per matcher step are dropped.
const MAX_MATCHES: usize = 64;

/// A parsed `macro_rules!` definition.
pub(super) struct MacroDef {
    /// The definition's source text, `macro_rules! name { ... }`.
    text: String,
    tree: Tree,
    /// The crate it is defined in.
    pub krate: usize,
}

impl MacroDef {
    pub(super) fn new(text: String, krate: usize) -> Option<Self> {
        let tree = super::parse(&text)?;
        Some(MacroDef { text, tree, krate })
    }

    /// Expand an invocation whose arguments are `args` (a token tree in
    /// `args_src`). `dollar_crate` replaces `$crate`. `None` when no rule
    /// matches.
    pub(super) fn expand(
        &self,
        args: Node,
        args_src: &str,
        dollar_crate: &str,
    ) -> Option<String> {
        let def = self.tree.root_node().named_child(0)?;
        if def.kind() != "macro_definition" {
            return None;
        }
        let input = inputs(&inner(args), args_src);
        let mut cursor = def.walk();
        for rule in def.named_children(&mut cursor) {
            if rule.kind() != "macro_rule" {
                continue;
            }
            let (Some(left), Some(right)) = (
                rule.child_by_field_name("left"),
                rule.child_by_field_name("right"),
            ) else {
                continue;
            };
            let pats = patterns(&inner(left), &self.text);
            let found = match_seq(&pats, &input, 0)
                .into_iter()
                .find(|(end, _)| *end == input.len());
            if let Some((_, binds)) = found {
                let mut out = Vec::new();
                transcribe(
                    &inner(right),
                    &self.text,
                    &binds,
                    dollar_crate,
                    &mut out,
                );
                return Some(join(&out));
            }
        }
        None
    }
}

/// The items of the active branch of a `cfg_if! { if #[cfg(..)] { .. } else
/// .. }` invocation, as source text.
pub(super) fn cfg_if_branch(args: Node, src: &str) -> Option<String> {
    let tokens = inner(args);
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        if text(t, src) == "#" {
            let attr = tokens.get(i + 1)?;
            let block = tokens.get(i + 2)?;
            let attr_inner = inner(*attr);
            let holds = match attr_inner.as_slice() {
                [name, pred] if text(*name, src) == "cfg" => {
                    cfg::eval_tree(*pred, src)
                }
                _ => false,
            };
            if holds {
                return Some(inner_text(*block, src).to_string());
            }
            i += 3;
            continue;
        }
        if text(t, src) == "else"
            && let Some(block) = tokens.get(i + 1)
            && block.kind() == "token_tree"
        {
            return Some(inner_text(*block, src).to_string());
        }
        i += 1;
    }
    None
}

/// A token tree's text without its delimiters.
pub(super) fn inner_text<'a>(tree: Node, src: &'a str) -> &'a str {
    let t = text(tree, src);
    if t.len() < 2 {
        return "";
    }
    &t[1..t.len() - 1]
}

/// The children of a delimited node without its first and last token, and
/// without comments.
fn inner(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    let children: Vec<Node> = node.children(&mut cursor).collect();
    if children.len() < 2 {
        return Vec::new();
    }
    children[1..children.len() - 1]
        .iter()
        .copied()
        .filter(|c| !matches!(c.kind(), "line_comment" | "block_comment"))
        .collect()
}

enum Pat<'a> {
    Tok(&'a str),
    Bind { name: &'a str, frag: &'a str },
    Rep { inner: Vec<Pat<'a>>, sep: Option<&'a str>, at_least_one: bool },
    Group { open: char, inner: Vec<Pat<'a>> },
}

enum In<'a> {
    Tok(&'a str),
    Group { open: char, inner: Vec<In<'a>>, text: &'a str },
}

impl In<'_> {
    fn text(&self) -> &str {
        match self {
            In::Tok(t) => t,
            In::Group { text, .. } => text,
        }
    }
}

fn patterns<'a>(nodes: &[Node], src: &'a str) -> Vec<Pat<'a>> {
    let mut out = Vec::new();
    for &n in nodes {
        match n.kind() {
            "token_binding_pattern" => {
                let name = n
                    .child_by_field_name("name")
                    .map(|v| text(v, src))
                    .unwrap_or("$");
                let frag = n
                    .child_by_field_name("type")
                    .map(|v| text(v, src))
                    .unwrap_or("tt");
                out.push(Pat::Bind {
                    name: name.trim_start_matches('$'),
                    frag,
                });
            }
            "token_repetition_pattern" => {
                let mut cursor = n.walk();
                let children: Vec<Node> = n.children(&mut cursor).collect();
                let close = children
                    .iter()
                    .rposition(|c| !c.is_named() && text(*c, src) == ")");
                let Some(close) = close else { continue };
                let body = &children[2.min(close)..close];
                let tail: Vec<&str> = children[close + 1..]
                    .iter()
                    .map(|c| text(*c, src))
                    .collect();
                let (sep, op) = match tail.as_slice() {
                    [op] => (None, *op),
                    [sep, op] => (Some(*sep), *op),
                    _ => (None, "*"),
                };
                out.push(Pat::Rep {
                    inner: patterns(body, src),
                    sep,
                    at_least_one: op == "+",
                });
            }
            "token_tree_pattern" => {
                let open = text(n, src).chars().next().unwrap_or('(');
                out.push(Pat::Group { open, inner: patterns(&inner(n), src) });
            }
            _ => out.push(Pat::Tok(text(n, src))),
        }
    }
    out
}

fn inputs<'a>(nodes: &[Node], src: &'a str) -> Vec<In<'a>> {
    nodes
        .iter()
        .map(|&n| match n.kind() {
            "token_tree" => In::Group {
                open: text(n, src).chars().next().unwrap_or('('),
                inner: inputs(&inner(n), src),
                text: text(n, src),
            },
            _ => In::Tok(text(n, src)),
        })
        .collect()
}

#[derive(Clone, Debug)]
enum Frag {
    One(String),
    Many(Vec<Binds>),
}

type Binds = HashMap<String, Frag>;

/// Every way `pats` can match a prefix of `input[start..]`: (end, bindings).
fn match_seq(pats: &[Pat], input: &[In], start: usize) -> Vec<(usize, Binds)> {
    let Some((first, rest)) = pats.split_first() else {
        return vec![(start, Binds::new())];
    };
    let mut out = Vec::new();
    for (mid, b1) in match_one(first, input, start) {
        for (end, b2) in match_seq(rest, input, mid) {
            let mut b = b1.clone();
            b.extend(b2);
            out.push((end, b));
            if out.len() >= MAX_MATCHES {
                return out;
            }
        }
    }
    out
}

fn match_one(pat: &Pat, input: &[In], at: usize) -> Vec<(usize, Binds)> {
    match pat {
        Pat::Tok(t) => match input.get(at) {
            Some(In::Tok(x)) if x == t => vec![(at + 1, Binds::new())],
            _ => Vec::new(),
        },
        Pat::Group { open, inner } => match input.get(at) {
            Some(In::Group { open: o, inner: items, .. }) if o == open => {
                match_seq(inner, items, 0)
                    .into_iter()
                    .find(|(end, _)| *end == items.len())
                    .map(|(_, b)| vec![(at + 1, b)])
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        },
        Pat::Bind { name, frag } => fragment_lengths(frag, input, at)
            .into_iter()
            .map(|len| {
                let toks: Vec<&str> =
                    input[at..at + len].iter().map(In::text).collect();
                let mut b = Binds::new();
                b.insert(name.to_string(), Frag::One(join(&toks)));
                (at + len, b)
            })
            .collect(),
        Pat::Rep { inner, sep, at_least_one } => {
            let mut out = Vec::new();
            if !at_least_one {
                let mut b = Binds::new();
                for var in vars(inner) {
                    b.insert(var.to_string(), Frag::Many(Vec::new()));
                }
                out.push((at, b));
            }
            let mut frontier: Vec<(usize, Vec<Binds>)> =
                vec![(at, Vec::new())];
            while let Some((pos, iters)) = frontier.pop() {
                let mut start = pos;
                if !iters.is_empty()
                    && let Some(sep) = sep
                {
                    match input.get(pos) {
                        Some(In::Tok(t)) if t == sep => start = pos + 1,
                        _ => continue,
                    }
                }
                for (end, b) in match_seq(inner, input, start) {
                    if end == start {
                        continue;
                    }
                    let mut next = iters.clone();
                    next.push(b);
                    let mut binds = Binds::new();
                    for var in vars(inner) {
                        binds
                            .insert(var.to_string(), Frag::Many(next.clone()));
                    }
                    out.push((end, binds));
                    if out.len() >= MAX_MATCHES {
                        return out;
                    }
                    frontier.push((end, next));
                }
            }
            out
        }
    }
}

/// Metavariables bound inside a pattern.
fn vars<'a>(pats: &[Pat<'a>]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for p in pats {
        match p {
            Pat::Bind { name, .. } => out.push(*name),
            Pat::Rep { inner, .. } | Pat::Group { inner, .. } => {
                out.extend(vars(inner))
            }
            Pat::Tok(_) => {}
        }
    }
    out
}

/// The token counts a fragment may take at `at`, longest first.
fn fragment_lengths(frag: &str, input: &[In], at: usize) -> Vec<usize> {
    if at >= input.len() {
        return match frag {
            "vis" => vec![0],
            _ => Vec::new(),
        };
    }
    match frag {
        "tt" => vec![1],
        "ident" | "literal" | "lifetime" => match input[at] {
            In::Tok(_) => vec![1],
            In::Group { .. } => Vec::new(),
        },
        "block" => match input[at] {
            In::Group { open: '{', .. } => vec![1],
            _ => Vec::new(),
        },
        "vis" => match input[at].text() {
            "pub" => match input.get(at + 1) {
                Some(In::Group { open: '(', .. }) => vec![2, 1],
                _ => vec![1],
            },
            _ => vec![0],
        },
        _ => {
            let stop = input[at..]
                .iter()
                .position(|t| {
                    matches!(t, In::Tok(",") | In::Tok(";") | In::Tok("=>"))
                })
                .unwrap_or(input.len() - at);
            (1..=stop).rev().collect()
        }
    }
}

fn transcribe(
    nodes: &[Node],
    src: &str,
    binds: &Binds,
    dollar_crate: &str,
    out: &mut Vec<String>,
) {
    for &n in nodes {
        match n.kind() {
            "metavariable" => {
                let name = text(n, src).trim_start_matches('$');
                if name == "crate" {
                    out.push(dollar_crate.to_string());
                    continue;
                }
                match binds.get(name) {
                    Some(Frag::One(t)) => out.push(t.clone()),
                    _ => out.push(text(n, src).to_string()),
                }
            }
            "token_repetition" => {
                let mut cursor = n.walk();
                let children: Vec<Node> = n.children(&mut cursor).collect();
                let close = children
                    .iter()
                    .rposition(|c| !c.is_named() && text(*c, src) == ")");
                let Some(close) = close else { continue };
                let body = &children[2.min(close)..close];
                let tail: Vec<&str> = children[close + 1..]
                    .iter()
                    .map(|c| text(*c, src))
                    .collect();
                let sep = match tail.as_slice() {
                    [sep, _op] => Some(*sep),
                    _ => None,
                };
                let used = used_vars(body, src);
                let count = used.iter().find_map(|v| match binds.get(*v) {
                    Some(Frag::Many(items)) => Some(items.len()),
                    _ => None,
                });
                let Some(count) = count else { continue };
                for i in 0..count {
                    if i > 0
                        && let Some(sep) = sep
                    {
                        out.push(sep.to_string());
                    }
                    let mut scoped = binds.clone();
                    for v in &used {
                        if let Some(Frag::Many(items)) = binds.get(*v)
                            && let Some(item) = items.get(i)
                        {
                            scoped.extend(item.clone());
                        }
                    }
                    transcribe(body, src, &scoped, dollar_crate, out);
                }
            }
            "token_tree" => {
                let t = text(n, src);
                let (open, close) = (&t[..1], &t[t.len() - 1..]);
                out.push(open.to_string());
                transcribe(&inner(n), src, binds, dollar_crate, out);
                out.push(close.to_string());
            }
            _ => out.push(text(n, src).to_string()),
        }
    }
}

fn used_vars<'a>(nodes: &[Node], src: &'a str) -> Vec<&'a str> {
    let mut out = Vec::new();
    for &n in nodes {
        if n.kind() == "metavariable" {
            out.push(text(n, src).trim_start_matches('$'));
        } else {
            let mut cursor = n.walk();
            let children: Vec<Node> = n.children(&mut cursor).collect();
            out.extend(used_vars(&children, src));
        }
    }
    out
}

/// Join tokens with spaces, keeping lifetimes (`'` + name) and
/// `macro_rules!` together.
fn join<S: AsRef<str>>(tokens: &[S]) -> String {
    let mut out = String::new();
    let mut prev = "";
    for t in tokens {
        let t = t.as_ref();
        let glued = prev == "'" || prev == "macro_rules" && t == "!";
        if !out.is_empty() && !glued {
            out.push(' ');
        }
        out.push_str(t);
        prev = t;
    }
    out
}
