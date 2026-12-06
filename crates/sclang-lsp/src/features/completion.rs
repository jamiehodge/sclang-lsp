//! Completion.
//!
//! Two questions decide everything here: what is the user typing, and is the
//! receiver a class name? Only the second admits an exact answer. When it does
//! not, this returns every class that defines the selector rather than
//! guessing — see "Deliberately not done" in ARCHITECTURE.md.

use crate::analysis::{
    call_at, enclosing_class_at, resolve_selector, token_at, Bias, Receiver, ReceiverContext,
};
use crate::docs;
use crate::documents::Document;
use crate::scope::{class_slots, locals_at, Local, LocalKind, Slot};
use sclang_index::{Method, MethodKind, SymbolIndex};
use sclang_syntax::{SyntaxKind, SyntaxNode};

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionList, CompletionResponse, Documentation,
    MarkupContent, MarkupKind,
};

/// How many items to return before giving up and asking the client to come
/// back with a longer prefix.
///
/// A bare `.` on an unknown receiver matches every selector in the class
/// library — some thousands. Truncating with `is_incomplete` set is the
/// protocol's own answer to this: the client re-requests on the next
/// keystroke, so the list narrows as the user types.
const LIMIT: usize = 1000;

/// What the cursor is asking for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Context {
    /// After a `.`, with a possibly-empty prefix typed so far.
    Selector {
        prefix: String,
        receiver: Receiver,
    },
    /// An uppercase-initial word: a class name.
    ClassName {
        prefix: String,
    },
    /// A bare lowercase word. It could be a variable this server does not
    /// track or a unary message send, so selectors are the useful offer.
    Bare {
        prefix: String,
    },
    Nothing,
}

/// Work out what is being completed at `offset`.
pub fn context_at(root: &SyntaxNode, source: &str, offset: u32) -> Context {
    // `Before` is the right bias throughout: the cursor sits after the
    // characters typed so far.
    let Some(path) = token_at(root, offset, Bias::Before) else {
        return Context::Nothing;
    };
    let token = path.token;
    // Only the part of the token to the left of the cursor has been typed.
    let prefix = |token: &sclang_syntax::Token| {
        source[token.start as usize..offset.min(token.end) as usize].to_string()
    };
    // What a receiver needs beyond its own node, from the path already in hand.
    let ctx = ReceiverContext::from_path(root, &path.ancestors, source);

    match token.kind {
        SyntaxKind::Dot => match path.parent() {
            Some(parent) if parent.kind == SyntaxKind::MethodCall => Context::Selector {
                prefix: String::new(),
                receiver: receiver_before(parent, token.start, source, &ctx),
            },
            _ => Context::Nothing,
        },
        SyntaxKind::ClassName => Context::ClassName {
            prefix: prefix(&token),
        },
        SyntaxKind::Ident => {
            let dot = path
                .parent()
                .filter(|p| p.kind == SyntaxKind::MethodCall)
                .and_then(|p| {
                    p.child_tokens()
                        .filter(|t| t.kind == SyntaxKind::Dot && t.end <= token.start)
                        .last()
                });
            match (dot, path.parent()) {
                (Some(dot), Some(parent)) => Context::Selector {
                    prefix: prefix(&token),
                    receiver: receiver_before(parent, dot.start, source, &ctx),
                },
                _ => Context::Bare {
                    prefix: prefix(&token),
                },
            }
        }
        _ => Context::Nothing,
    }
}

/// The receiver node immediately left of an offset within a call.
fn receiver_before(
    call: &SyntaxNode,
    before: u32,
    source: &str,
    ctx: &ReceiverContext<'_>,
) -> Receiver {
    let node = call.children.iter().rev().find(|c| c.range().1 <= before);
    crate::analysis::receiver_from(node, source, ctx)
}

pub fn completion(doc: &Document, index: &SymbolIndex, offset: u32) -> CompletionResponse {
    let context = context_at(&doc.parse().root, &doc.text, offset);
    let mut items = Vec::new();
    let mut truncated = false;

    match context {
        Context::ClassName { prefix } => {
            let (classes, cut) = best_matches(index.classes(), |c| &c.name, &prefix, LIMIT);
            items.extend(classes.into_iter().map(|c| {
                let mut item = class_item(c);
                item.sort_text = Some(ranked(&c.name, &prefix, &c.name));
                item
            }));
            truncated = cut;
        }
        Context::Selector { prefix, receiver } => match receiver {
            Receiver::Class(name) => {
                // A class object answers its own class-side methods, and also
                // the instance methods of `Class` and `Object` above it —
                // which is why `SinOsc.dumpInterface` works. The borrowed
                // instance methods rank below every class-side one, however
                // near the chain puts them.
                let own = index.methods_visible_on(&name, MethodKind::Class);
                let chain = chain_of(index, &name);
                let borrowed = index.methods_visible_on("Class", MethodKind::Instance);
                let groups = [(own, &chain[..], 0), (borrowed, &[][..], chain.len())];
                let candidates = groups.into_iter().flat_map(|(methods, chain, base)| {
                    methods
                        .into_iter()
                        .map(move |m| (m, base + depth(chain, &m.owner)))
                });
                let (methods, cut) = best_matches(candidates, |(m, _)| &m.name, &prefix, LIMIT);
                for (m, depth) in methods {
                    let mut item = method_item(m, Some(&name));
                    item.sort_text = Some(ranked(&m.name, &prefix, &rank(depth, &m.name)));
                    items.push(item);
                }
                truncated = cut;
            }
            // An instance answers instance-side methods, its superclasses'
            // included. This is the difference between `Pbind(...).p` offering
            // Pbind's own `play`, and offering every `play` in the image.
            Receiver::Instance { class: name, .. } => {
                let chain = chain_of(index, &name);
                let visible = index.methods_visible_on(&name, MethodKind::Instance);
                let (methods, cut) = best_matches(visible, |m| &m.name, &prefix, LIMIT);
                for m in methods {
                    let mut item = method_item(m, Some(&name));
                    let depth = rank(depth(&chain, &m.owner), &m.name);
                    item.sort_text = Some(ranked(&m.name, &prefix, &depth));
                    items.push(item);
                }
                truncated = cut;
            }
            Receiver::Unknown => {
                truncated = push_selectors_by_name(index, &prefix, LIMIT, &mut items);
                // With nothing typed every name matches equally, and the
                // client's own ordering stands.
                if !prefix.is_empty() {
                    for item in &mut items {
                        item.sort_text = Some(ranked(&item.label, &prefix, &item.label));
                    }
                }
            }
        },
        Context::Bare { prefix } => {
            push_keyword_args(doc, index, offset, &prefix, &mut items);
            // Names the user wrote themselves come first. Before this, typing
            // `fr` inside a method that declares `freq` offered sixty global
            // selectors and not the one name actually in scope.
            let root = &doc.parse().root;
            let locals = locals_at(root, &doc.text, offset);
            for local in &locals {
                if matches(&local.name, &prefix) {
                    items.push(local_item(local));
                }
            }
            // Slots the class inherits are in scope just as its own are, and
            // a `var` with no `<` marker generates no accessor, so this is the
            // only way they are offered at all.
            if let Some(owner) = enclosing_class_at(root, &doc.text, offset) {
                for slot in class_slots(index, &owner) {
                    if matches(&slot.var.name, &prefix)
                        && !locals.iter().any(|l| l.name == slot.var.name)
                    {
                        items.push(slot_item(&slot));
                    }
                }
            }
            let before = items.len();
            let room = LIMIT.saturating_sub(before);
            truncated = push_selectors_and_classes(index, &prefix, room, &mut items);
            // Rank the two groups rather than letting the client interleave
            // them alphabetically, which would bury a local among globals.
            for (i, item) in items.iter_mut().enumerate() {
                if item.sort_text.is_some() {
                    continue; // a keyword argument, already ranked
                }
                let group = if i < before { 1 } else { 2 };
                let key = ranked(&item.label, &prefix, &item.label);
                item.sort_text = Some(format!("{group}{key}"));
            }
        }
        // Directly after `(`, with nothing typed. Not a token the classifier
        // has anything to say about, but the call around it does.
        Context::Nothing => {
            push_keyword_args(doc, index, offset, "", &mut items);
        }
    }

    CompletionResponse::List(CompletionList {
        is_incomplete: truncated,
        items,
    })
}

/// How well a name matches what has been typed. Lower is better.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    /// `Sin` in `SinOsc`
    Prefix,
    /// `sin` in `SinOsc`
    PrefixIgnoringCase,
    /// `osc` in `SinOsc`, `lowpass` in `BLowPass4`: a word inside the name
    Word,
}

/// Whether `typed` matches `name`, and how well.
///
/// Case is ignored, and the typed text may also start at a word inside a
/// camelCase name, so typing `lowpass` finds `BLowPass4` without knowing that
/// it starts with a `B`.
/// Clients filter fuzzily, but only among the items they were sent: whatever
/// is filtered out here, the user can never see.
///
/// Matching mid-word (`p` in `stop`) would offer most of the library for every
/// letter typed, so it is not done.
fn match_quality(name: &str, typed: &str) -> Option<Match> {
    if name.starts_with(typed) {
        return Some(Match::Prefix);
    }
    let (name, typed) = (name.as_bytes(), typed.as_bytes());
    if name.len() < typed.len() {
        return None;
    }
    let at = |i: usize| name[i..i + typed.len()].eq_ignore_ascii_case(typed);
    if at(0) {
        return Some(Match::PrefixIgnoringCase);
    }
    (1..=name.len() - typed.len())
        .any(|i| starts_word(name, i) && at(i))
        .then_some(Match::Word)
}

fn matches(name: &str, typed: &str) -> bool {
    match_quality(name, typed).is_some()
}

/// A sort key that puts better matches first, then orders by `rest`.
///
/// The ranking has to reach the client, not just decide what survives the
/// cut: an editor that orders by `sortText` would otherwise list `BLowPass4`
/// above `lowFreq` for `low`, because `B` sorts before `l`.
fn ranked(name: &str, typed: &str, rest: &str) -> String {
    let quality = match_quality(name, typed).map_or(9, |q| q as u8);
    format!("{quality}{rest}")
}

/// Whether a word starts at byte `i` of a camelCase name: `Osc` in `SinOsc`,
/// `Low` in `BLowPass` (the last capital before lowercase ends an acronym),
/// `Noise` in `LFNoise0`, `0` in `LFNoise0`, `freq` in `my_freq`.
fn starts_word(name: &[u8], i: usize) -> bool {
    let (prev, cur) = (name[i - 1], name[i]);
    let next_lower = name.get(i + 1).is_some_and(u8::is_ascii_lowercase);
    if cur.is_ascii_uppercase() {
        !prev.is_ascii_uppercase() || next_lower
    } else if cur.is_ascii_digit() {
        !prev.is_ascii_digit()
    } else {
        cur.is_ascii_alphabetic() && !prev.is_ascii_alphanumeric()
    }
}

/// The candidates whose name matches `typed`, best matches first and otherwise
/// in the order given, at most `limit` of them, and whether any were left out.
fn best_matches<T>(
    candidates: impl IntoIterator<Item = T>,
    name: impl Fn(&T) -> &str,
    typed: &str,
    limit: usize,
) -> (Vec<T>, bool) {
    let mut found: Vec<_> = candidates
        .into_iter()
        .filter_map(|c| Some((match_quality(name(&c), typed)?, c)))
        .collect();
    // Stable, so equal matches keep the index's order.
    found.sort_by_key(|(quality, _)| *quality);
    let truncated = found.len() > limit;
    found.truncate(limit);
    (found.into_iter().map(|(_, c)| c).collect(), truncated)
}

/// Offer one item per distinct selector name, not one per implementor.
///
/// `postln` is defined on dozens of classes; a user choosing it does not want
/// to choose which class's copy.
fn push_selectors_by_name(
    index: &SymbolIndex,
    typed: &str,
    limit: usize,
    items: &mut Vec<CompletionItem>,
) -> bool {
    let (names, truncated) = best_matches(index.method_names(), |n| n, typed, limit);
    items.extend(names.into_iter().filter_map(|n| selector_item(index, n)));
    truncated
}

/// Selectors by name, and class names: a bare word can start either. Both are
/// ranked together, so a good class match is not crowded out by thousands of
/// selectors, or the other way round.
fn push_selectors_and_classes(
    index: &SymbolIndex,
    typed: &str,
    limit: usize,
    items: &mut Vec<CompletionItem>,
) -> bool {
    enum Global<'a> {
        Selector(&'a str),
        Class(&'a sclang_index::Class),
    }
    impl Global<'_> {
        fn name(&self) -> &str {
            match self {
                Global::Selector(name) => name,
                Global::Class(class) => &class.name,
            }
        }
    }
    let candidates =
        (index.method_names().map(Global::Selector)).chain(index.classes().map(Global::Class));
    let (globals, truncated) = best_matches(candidates, Global::name, typed, limit);
    for global in globals {
        match global {
            Global::Selector(name) => items.extend(selector_item(index, name)),
            Global::Class(class) => items.push(class_item(class)),
        }
    }
    truncated
}

fn selector_item(index: &SymbolIndex, name: &str) -> Option<CompletionItem> {
    let implementors = index.implementors(name);
    let first = implementors.first()?;
    let mut item = method_item(first, None);
    if implementors.len() > 1 {
        item.detail = Some(format!(
            "{}  (+{} more)",
            first.signature(),
            implementors.len() - 1
        ));
        // Which implementor's help to show is a guess, so none is.
        item.data = None;
    }
    Some(item)
}

/// Offer `name:` for each parameter of the call the cursor is inside.
///
/// Only when dispatch resolves to one method *and* the receiver's class is a
/// fact of the grammar. With an unknown receiver the selector may be defined
/// on dozens of classes with different parameter names, and inventing one set
/// would be a guess dressed as knowledge; with a conventional receiver like
/// `Foo.new` the class is very probably right, which is not the same as right,
/// and a parameter name completes into the buffer as though it were.
fn push_keyword_args(
    doc: &Document,
    index: &SymbolIndex,
    offset: u32,
    prefix: &str,
    items: &mut Vec<CompletionItem>,
) {
    let Some(call) = call_at(&doc.parse().root, &doc.text, offset) else {
        return;
    };
    if !call.receiver.is_certain() {
        return;
    }
    let Some(method) = resolve_selector(index, &call.selector, &call.receiver).single() else {
        return;
    };

    for arg in &method.args {
        // A `...rest` parameter cannot be passed by name.
        if arg.is_rest || !matches(&arg.name, prefix) {
            continue;
        }
        items.push(CompletionItem {
            label: format!("{}:", arg.name),
            kind: Some(CompletionItemKind::PROPERTY),
            detail: Some(match &arg.default {
                Some(default) => format!("{} — default {}", method.signature(), default),
                None => method.signature(),
            }),
            // Sorts above both locals and selectors: inside a call, naming a
            // parameter is usually what was meant.
            sort_text: Some(format!("0{}", arg.name)),
            ..Default::default()
        });
    }
}

/// An inherited class slot, labelled with the class it comes from.
fn slot_item(slot: &Slot<'_>) -> CompletionItem {
    let kind = slot.kind();
    let mut detail = format!("{} of {}", kind.describe(), slot.owner);
    if let Some(default) = &slot.var.default {
        detail.push_str(&format!(" = {default}"));
    }
    CompletionItem {
        label: slot.var.name.clone(),
        kind: Some(match kind {
            LocalKind::Constant => CompletionItemKind::CONSTANT,
            _ => CompletionItemKind::FIELD,
        }),
        detail: Some(detail),
        ..Default::default()
    }
}

fn local_item(local: &Local) -> CompletionItem {
    let detail = match &local.default {
        Some(default) => format!("{} = {}", local.kind.describe(), default),
        None => local.kind.describe().to_string(),
    };
    CompletionItem {
        label: local.name.clone(),
        kind: Some(match local.kind {
            LocalKind::Argument | LocalKind::Variable => CompletionItemKind::VARIABLE,
            LocalKind::InstanceVar | LocalKind::ClassVar => CompletionItemKind::FIELD,
            LocalKind::Constant => CompletionItemKind::CONSTANT,
        }),
        detail: Some(detail),
        ..Default::default()
    }
}

/// A receiver's superclass chain, nearest first, by name.
fn chain_of(index: &SymbolIndex, class: &str) -> Vec<String> {
    index
        .superclass_chain(class)
        .into_iter()
        .map(|c| c.name.clone())
        .collect()
}

/// How far up the chain a method was found. Off the chain sorts last.
fn depth(chain: &[String], owner: &str) -> usize {
    chain.iter().position(|c| c == owner).unwrap_or(chain.len())
}

/// A sort key that puts the receiver's own methods above the ones it inherits.
///
/// `methods_visible_on` already walks the chain nearest-first, but a client
/// sorts by `sortText` and throws that order away. Without this, the four
/// methods `Pbind` declares are alphabetised in among the 272 it inherits from
/// `Object`, and a correctly narrowed list of 441 is indistinguishable from an
/// unnarrowed one at a glance.
///
/// With nothing typed, it decides the order alone. Once there is a prefix,
/// `ranked` puts match quality in front of it, so depth orders only among
/// equally good matches; a client that scores matches itself, as VS Code and
/// Helix do, may reorder those again, and `play` beating `pause` on quality is
/// what you want.
fn rank(depth: usize, name: &str) -> String {
    format!("{:02}{name}", depth.min(99))
}

fn method_item(m: &Method, on_class: Option<&str>) -> CompletionItem {
    let detail = match on_class {
        // The defining class is the useful half when it is not the one typed.
        Some(receiver) if receiver != m.owner => {
            format!("{}  — {}", m.signature(), m.owner)
        }
        _ => m.signature(),
    };
    CompletionItem {
        label: m.name.clone(),
        kind: Some(CompletionItemKind::METHOD),
        detail: Some(detail),
        documentation: m.doc.as_deref().map(markdown),
        data: serde_json::to_value(Resolve::Method {
            owner: m.owner.clone(),
            name: m.name.clone(),
            class_side: m.kind == MethodKind::Class,
        })
        .ok(),
        ..Default::default()
    }
}

fn class_item(c: &sclang_index::Class) -> CompletionItem {
    CompletionItem {
        label: c.name.clone(),
        kind: Some(CompletionItemKind::CLASS),
        detail: c.superclass.as_ref().map(|s| format!(": {s}")),
        documentation: c.doc.as_deref().map(markdown),
        data: serde_json::to_value(Resolve::Class {
            name: c.name.clone(),
        })
        .ok(),
        ..Default::default()
    }
}

/// What a completion item needs to find its documentation again.
///
/// Help text is looked up only for the item the user is looking at, through
/// `completionItem/resolve`. Attached to every item it would be the whole
/// class library's help in one response when completing a class name. The
/// comment above a definition is still attached up front, as before, for a
/// client that never resolves.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "resolve", rename_all = "camelCase")]
enum Resolve {
    Class {
        name: String,
    },
    #[serde(rename_all = "camelCase")]
    Method {
        owner: String,
        name: String,
        class_side: bool,
    },
}

/// Fill in an item's documentation from its help, if it has any.
pub fn resolve(index: &SymbolIndex, mut item: CompletionItem) -> CompletionItem {
    let Some(data) = item.data.clone() else {
        return item;
    };
    let doc = match serde_json::from_value(data) {
        Ok(Resolve::Class { name }) => match index.class(&name) {
            Some(class) => docs::class(index, class),
            None => docs::class_by_name(index, &name),
        },
        Ok(Resolve::Method {
            owner,
            name,
            class_side,
        }) => {
            let kind = if class_side {
                MethodKind::Class
            } else {
                MethodKind::Instance
            };
            index
                .method(&owner, &name, kind)
                .and_then(|m| docs::method(index, m))
        }
        Err(_) => None,
    };
    if let Some(doc) = doc {
        item.documentation = Some(markdown(&doc));
    }
    item
}

fn markdown(text: &str) -> Documentation {
    Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value: text.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sclang_syntax::parse;
    use std::path::Path;

    fn ctx(source: &str, offset: u32) -> Context {
        let parse = parse(source);
        context_at(&parse.root, source, offset)
    }

    fn index_of(files: &[(&str, &str)]) -> SymbolIndex {
        let mut index = SymbolIndex::default();
        for (name, source) in files {
            index.index_file(Path::new(name), source);
        }
        index
    }

    fn labels(r: &CompletionResponse) -> Vec<String> {
        match r {
            CompletionResponse::List(l) => l.items.iter().map(|i| i.label.clone()).collect(),
            CompletionResponse::Array(a) => a.iter().map(|i| i.label.clone()).collect(),
        }
    }

    #[test]
    fn after_a_dot_on_a_class() {
        assert_eq!(
            ctx("SinOsc.", 7),
            Context::Selector {
                prefix: String::new(),
                receiver: Receiver::Class("SinOsc".into()),
            }
        );
    }

    #[test]
    fn partial_selector_keeps_only_what_is_typed() {
        // Cursor between `a` and `r`: the prefix is `a`, not `ar`.
        assert_eq!(
            ctx("SinOsc.ar", 8),
            Context::Selector {
                prefix: "a".into(),
                receiver: Receiver::Class("SinOsc".into()),
            }
        );
    }

    #[test]
    fn partial_class_name() {
        assert_eq!(
            ctx("Sin", 3),
            Context::ClassName {
                prefix: "Sin".into()
            }
        );
    }

    #[test]
    fn class_side_completion_includes_inherited() {
        let index = index_of(&[(
            "lib.sc",
            "Object { }
             UGen : Object { *multiNew { |a| ^a } }
             SinOsc : UGen { *ar { |freq = 440| ^freq } }",
        )]);
        let doc = Document::new("SinOsc.".into(), 1);
        let got = labels(&completion(&doc, &index, 7));
        assert!(got.contains(&"ar".to_string()));
        // Inherited from UGen, which is the point of walking the chain.
        assert!(got.contains(&"multiNew".to_string()));
    }

    #[test]
    fn unknown_receiver_offers_every_selector_once() {
        let index = index_of(&[(
            "lib.sc",
            "A { play { ^1 } } B { play { ^2 } } C { stop { ^3 } }",
        )]);
        let doc = Document::new("x.p".into(), 1);
        let got = labels(&completion(&doc, &index, 3));
        // `play` is defined twice but offered once.
        assert_eq!(got, vec!["play".to_string()]);
    }

    #[test]
    fn class_name_completion_filters_by_prefix() {
        let index = index_of(
            &["lib.sc"]
                .iter()
                .map(|n| (*n, "SinOsc { } Saw { } LFNoise0 { }"))
                .collect::<Vec<_>>(),
        );
        let doc = Document::new("S".into(), 1);
        let got = labels(&completion(&doc, &index, 1));
        assert_eq!(got, vec!["Saw".to_string(), "SinOsc".to_string()]);
    }

    #[test]
    fn matching_ignores_case_and_finds_words_inside_names() {
        use Match::*;
        let cases = [
            ("SinOsc", "Sin", Some(Prefix)),
            ("SinOsc", "", Some(Prefix)),
            ("SinOsc", "sin", Some(PrefixIgnoringCase)),
            ("SinOsc", "osc", Some(Word)),
            ("SinOsc", "Osc", Some(Word)),
            ("BLowPass4", "lowpass", Some(Word)),
            ("BLowPass4", "pass", Some(Word)),
            ("BLowPass4", "4", Some(Word)),
            ("LFNoise0", "noise", Some(Word)),
            ("LPF", "lpf", Some(PrefixIgnoringCase)),
            ("my_freq", "freq", Some(Word)),
            // inside a word: too loose to be useful
            ("stop", "p", None),
            ("SinOsc", "nos", None),
            ("LFNoise0", "fnoise", None),
            ("Saw", "SawDPW", None),
        ];
        for (name, typed, want) in cases {
            assert_eq!(match_quality(name, typed), want, "{typed:?} in {name:?}");
        }
    }

    #[test]
    fn class_names_match_without_their_first_letter_or_case() {
        let index = index_of(&[(
            "lib.sc",
            "Object { } BLowPass4 : Object { } LowPassFilter : Object { } Saw : Object { }",
        )]);
        let doc = Document::new("LowPass".into(), 1);
        let got = labels(&completion(&doc, &index, 7));
        // The prefix match first, in the list and in its sort text.
        assert_eq!(got, ["LowPassFilter", "BLowPass4"]);

        let doc = Document::new("Lowpass".into(), 1);
        let got = labels(&completion(&doc, &index, 7));
        assert_eq!(got, ["LowPassFilter", "BLowPass4"]);
    }

    /// Labels in the order a client that sorts by `sortText` shows them.
    fn by_sort_text(r: &CompletionResponse) -> Vec<String> {
        let CompletionResponse::List(list) = r else {
            panic!("expected a list");
        };
        let mut items: Vec<_> = list.items.iter().collect();
        items.sort_by_key(|i| i.sort_text.as_deref().unwrap_or(&i.label));
        items.iter().map(|i| i.label.clone()).collect()
    }

    #[test]
    fn prefix_matches_sort_above_word_matches() {
        let index = index_of(&[(
            "lib.sc",
            "Object { lowFreq { ^1 } passAll { ^1 } } \
             BLowPass4 : Object { bandPass { ^1 } } LowPassFilter : Object { }",
        )]);
        let cases = [
            // a bare word: selectors and classes together
            ("low", 3, vec!["lowFreq", "LowPassFilter", "BLowPass4"]),
            // a class name
            ("LowPass", 7, vec!["LowPassFilter", "BLowPass4"]),
            // a known receiver: an inherited prefix match beats an own word match
            ("BLowPass4.new.pass", 18, vec!["passAll", "bandPass"]),
            // an unknown receiver
            ("x.pass", 6, vec!["passAll", "bandPass"]),
        ];
        for (text, offset, want) in cases {
            let doc = Document::new(text.into(), 1);
            assert_eq!(
                by_sort_text(&completion(&doc, &index, offset)),
                want,
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_lowercase_word_also_offers_classes() {
        // `lowpass` lexes as an identifier, not a class name, but a class is
        // what someone typing it is looking for.
        let index = index_of(&[(
            "lib.sc",
            "Object { lowFreq { ^1 } } BLowPass4 : Object { } Saw : Object { }",
        )]);
        let doc = Document::new("lowpass".into(), 1);
        assert_eq!(labels(&completion(&doc, &index, 7)), ["BLowPass4"]);

        let doc = Document::new("low".into(), 1);
        let got = labels(&completion(&doc, &index, 3));
        assert!(got.contains(&"lowFreq".to_string()), "{got:?}");
        assert!(got.contains(&"BLowPass4".to_string()), "{got:?}");
        assert!(!got.contains(&"Saw".to_string()), "{got:?}");
    }

    #[test]
    fn selectors_match_ignoring_case() {
        let index = index_of(&[("lib.sc", "A { postln { ^1 } plotTree { ^2 } }")]);
        let doc = Document::new("x.tree".into(), 1);
        assert_eq!(labels(&completion(&doc, &index, 6)), ["plotTree"]);
    }

    #[test]
    fn truncation_keeps_the_best_matches() {
        let names: Vec<String> = (0..LIMIT + 5).map(|i| format!("AFoo{i}")).collect();
        let (kept, truncated) = best_matches(
            names.iter().map(String::as_str).chain(["FooLast"]),
            |n| n,
            "foo",
            LIMIT,
        );
        assert!(truncated);
        assert_eq!(kept.len(), LIMIT);
        // The one prefix match is kept although it comes last.
        assert_eq!(kept[0], "FooLast");
    }

    #[test]
    fn no_completion_in_empty_space() {
        let index = index_of(&[("lib.sc", "A { }")]);
        let doc = Document::new("   ".into(), 1);
        assert!(labels(&completion(&doc, &index, 2)).is_empty());
    }

    #[test]
    fn locals_come_before_globals() {
        let index = index_of(&[("lib.sc", "A { frac { ^1 } fragment { ^2 } }")]);
        let doc = Document::new("T { m { |freq = 440| ^fr } }".into(), 1);
        let offset = doc.text.find("^fr").unwrap() as u32 + 3;
        let response = completion(&doc, &index, offset);
        let CompletionResponse::List(list) = response else {
            panic!("expected a list");
        };

        let freq = list
            .items
            .iter()
            .find(|i| i.label == "freq")
            .expect("the argument in scope");
        assert_eq!(freq.detail.as_deref(), Some("argument = 440"));

        // Sorted, the argument must land above the global selectors that
        // merely share its prefix.
        let mut sorted = list.items.clone();
        sorted.sort_by_key(|i| i.sort_text.clone().unwrap_or_else(|| i.label.clone()));
        assert_eq!(sorted[0].label, "freq");
        assert!(sorted.iter().any(|i| i.label == "frac"));
    }

    #[test]
    fn locals_are_not_offered_after_a_dot() {
        // `x.fr` is a message send; a local named `freq` is not a candidate.
        let index = index_of(&[("lib.sc", "A { frac { ^1 } }")]);
        let doc = Document::new("T { m { |freq| ^x.fr } }".into(), 1);
        let offset = doc.text.find("x.fr").unwrap() as u32 + 4;
        let CompletionResponse::List(list) = completion(&doc, &index, offset) else {
            panic!("expected a list");
        };
        let got = list
            .items
            .iter()
            .map(|i| i.label.as_str())
            .collect::<Vec<_>>();
        assert!(got.contains(&"frac"), "{got:?}");
        assert!(!got.contains(&"freq"), "{got:?}");
    }
}
