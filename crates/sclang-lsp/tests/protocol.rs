//! End-to-end tests over a real LSP transport.

mod harness;

use harness::{animal_library, documented_library, mini_library, Harness};
use lsp_types::*;

#[test]
fn initialize_advertises_what_it_implements() {
    let mut h = Harness::start("caps", &mini_library());
    // Re-asking is not possible after the handshake, so check the capabilities
    // through behaviour instead: every advertised request must answer.
    let uri = h.open("Test.scd", "SinOsc.ar(440)");

    let _: Option<Hover> = h.request_at("textDocument/hover", &uri, 0, 2);
    let _: Option<GotoDefinitionResponse> = h.request_at("textDocument/definition", &uri, 0, 2);
    let _: Option<CompletionResponse> = h.request_at("textDocument/completion", &uri, 0, 9);
    let _: Option<DocumentSymbolResponse> = h.request(
        "textDocument/documentSymbol",
        serde_json::json!({ "textDocument": { "uri": uri } }),
    );
    let _: Option<WorkspaceSymbolResponse> =
        h.request("workspace/symbol", serde_json::json!({ "query": "Sin" }));
    let _: Option<Vec<TextEdit>> = h.request(
        "textDocument/formatting",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "options": { "tabSize": 4, "insertSpaces": true },
        }),
    );
    let _: Option<Vec<TextEdit>> = h.request(
        "textDocument/rangeFormatting",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "range": { "start": { "line": 0, "character": 0 },
                       "end": { "line": 0, "character": 0 } },
            "options": { "tabSize": 4, "insertSpaces": true },
        }),
    );
}

#[test]
fn diagnostics_arrive_on_open_and_clear_on_fix() {
    let mut h = Harness::start("diag", &mini_library());
    let uri = h.open("Broken.scd", "SinOsc.");

    let first = h.await_diagnostics(&uri);
    assert_eq!(first.diagnostics.len(), 1);
    assert!(
        first.diagnostics[0].message.contains("method name"),
        "unexpected message: {}",
        first.diagnostics[0].message
    );

    // Complete the expression; the error must go away.
    h.change(
        &uri,
        2,
        Range::new(Position::new(0, 7), Position::new(0, 7)),
        "ar",
    );
    let second = h.await_diagnostics(&uri);
    assert!(second.diagnostics.is_empty(), "{:?}", second.diagnostics);
    assert_eq!(second.version, Some(2));
}

#[test]
fn completion_after_a_dot_on_a_class_is_class_side_and_inherited() {
    let mut h = Harness::start("complete", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.");

    let response: CompletionResponse = h.request_at("textDocument/completion", &uri, 0, 7);
    let CompletionResponse::List(list) = response else {
        panic!("expected a completion list");
    };
    let labels: Vec<_> = list.items.iter().map(|i| i.label.as_str()).collect();

    assert!(labels.contains(&"ar"), "{labels:?}");
    assert!(labels.contains(&"kr"), "{labels:?}");
    // Inherited from UGen.
    assert!(labels.contains(&"multiNew"), "{labels:?}");
    // Instance methods of the *receiver* are not class-side sends.
    assert!(!labels.contains(&"postln"), "{labels:?}");

    let ar = list.items.iter().find(|i| i.label == "ar").unwrap();
    assert_eq!(
        ar.detail.as_deref(),
        Some("*ar(freq = 440, phase = 0, mul = 1, add = 0)")
    );
}

#[test]
fn completion_narrows_as_the_prefix_grows() {
    let mut h = Harness::start("prefix", &mini_library());
    let uri = h.open("Test.scd", "S");

    let response: CompletionResponse = h.request_at("textDocument/completion", &uri, 0, 1);
    let CompletionResponse::List(list) = response else {
        panic!("expected a list");
    };
    let labels: Vec<_> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, vec!["Saw", "SinOsc"]);
}

#[test]
fn goto_definition_on_a_class_name() {
    let mut h = Harness::start("goto-class", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");

    let response: GotoDefinitionResponse = h.request_at("textDocument/definition", &uri, 0, 2);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition");
    };
    assert!(location.uri.path().as_str().ends_with("SinOsc.sc"));
    // The name, not the doc comment above it.
    assert_eq!(location.range.start, Position::new(1, 0));
}

#[test]
fn goto_definition_on_a_class_side_selector_resolves_through_the_chain() {
    let mut h = Harness::start("goto-method", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.multiNew(1)");

    // `multiNew` is defined on UGen, not SinOsc.
    let response: GotoDefinitionResponse = h.request_at("textDocument/definition", &uri, 0, 9);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition");
    };
    assert!(
        location.uri.path().as_str().ends_with("UGen.sc"),
        "{:?}",
        location.uri
    );
}

#[test]
fn goto_definition_on_an_unknown_receiver_offers_every_implementor() {
    let mut h = Harness::start("goto-many", &mini_library());
    let uri = h.open("Test.scd", "x.ar");

    // `ar` is on both SinOsc and Saw, and nothing says which `x` is.
    let response: GotoDefinitionResponse = h.request_at("textDocument/definition", &uri, 0, 2);
    let GotoDefinitionResponse::Array(locations) = response else {
        panic!("expected several definitions");
    };
    assert_eq!(locations.len(), 2);
}

#[test]
fn hover_shows_the_signature_and_the_comment() {
    let mut h = Harness::start("hover", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");

    let hover: Hover = h.request_at("textDocument/hover", &uri, 0, 8);
    let HoverContents::Markup(markup) = hover.contents else {
        panic!("expected markup");
    };
    assert!(markup.value.contains("*ar(freq = 440"), "{}", markup.value);
    assert!(markup.value.contains("SinOsc"), "{}", markup.value);
    // The comment above the method, not the one above the class.
    assert!(markup.value.contains("Audio rate"), "{}", markup.value);
    assert!(
        !markup.value.contains("sine oscillator"),
        "{}",
        markup.value
    );
}

#[test]
fn hover_on_a_class_shows_its_superclass_chain() {
    let mut h = Harness::start("hover-class", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");

    let hover: Hover = h.request_at("textDocument/hover", &uri, 0, 2);
    let HoverContents::Markup(markup) = hover.contents else {
        panic!("expected markup");
    };
    assert!(markup.value.contains("SinOsc : UGen"), "{}", markup.value);
    assert!(markup.value.contains("UGen → Object"), "{}", markup.value);
    assert!(
        markup.value.contains("A sine oscillator"),
        "{}",
        markup.value
    );
}

#[test]
fn document_symbols_nest_methods_under_their_class() {
    let mut h = Harness::start("docsym", &mini_library());
    let uri = h.open(
        "Mine.sc",
        "Mine : Object {\n\tvar <count;\n\t*new { ^super.new }\n\trun { ^1 }\n}\n",
    );

    let response: DocumentSymbolResponse = h.request(
        "textDocument/documentSymbol",
        serde_json::json!({ "textDocument": { "uri": uri } }),
    );
    let DocumentSymbolResponse::Nested(symbols) = response else {
        panic!("expected nested symbols");
    };
    assert_eq!(symbols.len(), 1);
    assert_eq!(symbols[0].name, "Mine");
    assert_eq!(symbols[0].kind, SymbolKind::CLASS);

    let children = symbols[0].children.as_ref().unwrap();
    let names: Vec<_> = children.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"new"), "{names:?}");
    assert!(names.contains(&"run"), "{names:?}");
    // `var <count` generates a getter, which is a real method.
    assert!(names.contains(&"count"), "{names:?}");
}

#[test]
fn a_script_buffer_does_not_declare_classes() {
    // `Routine { … }` is a class definition in a `.sc` file and a call in a
    // script. Opening a scratch buffer used to index the first line as a class
    // named `Routine`, which both showed up here as a symbol and replaced
    // whatever the class library had said about the real one.
    let mut h = Harness::start("scriptmode", &mini_library());
    let uri = h.open("scratch.scd", "Routine { 1.rand }.play;\n");

    let response: DocumentSymbolResponse = h.request(
        "textDocument/documentSymbol",
        serde_json::json!({ "textDocument": { "uri": uri } }),
    );
    // An empty array decodes as either variant, so name what is in it rather
    // than which shape it arrived in.
    let names: Vec<String> = match response {
        DocumentSymbolResponse::Nested(s) => s.into_iter().map(|s| s.name).collect(),
        DocumentSymbolResponse::Flat(s) => s.into_iter().map(|s| s.name).collect(),
    };
    assert!(names.is_empty(), "a script declares no symbols: {names:?}");
}

#[test]
fn workspace_symbols_find_classes_and_methods() {
    let mut h = Harness::start("worksym", &mini_library());

    let response: WorkspaceSymbolResponse =
        h.request("workspace/symbol", serde_json::json!({ "query": "SinOsc" }));
    let WorkspaceSymbolResponse::Flat(symbols) = response else {
        panic!("expected flat symbols");
    };
    assert!(symbols
        .iter()
        .any(|s| s.name == "SinOsc" && s.kind == SymbolKind::CLASS));

    let response: WorkspaceSymbolResponse = h.request(
        "workspace/symbol",
        serde_json::json!({ "query": "multiNew" }),
    );
    let WorkspaceSymbolResponse::Flat(symbols) = response else {
        panic!("expected flat symbols");
    };
    assert!(symbols
        .iter()
        .any(|s| s.name == "*multiNew" && s.container_name.as_deref() == Some("UGen")));
}

#[test]
fn an_unsaved_edit_is_visible_to_the_index_immediately() {
    let mut h = Harness::start("unsaved", &mini_library());
    // A class that exists only in the buffer — never written to disk.
    let uri = h.open("Fresh.sc", "Fresh : Object { boom { ^1 } }");
    let _ = h.await_diagnostics(&uri);

    let response: WorkspaceSymbolResponse =
        h.request("workspace/symbol", serde_json::json!({ "query": "Fresh" }));
    let WorkspaceSymbolResponse::Flat(symbols) = response else {
        panic!("expected flat symbols");
    };
    assert!(
        symbols.iter().any(|s| s.name == "Fresh"),
        "buffer-only class missing from the index: {symbols:?}"
    );
}

#[test]
fn closing_a_buffer_falls_back_to_what_is_on_disk() {
    let mut h = Harness::start("close", &mini_library());
    // Edit SinOsc.sc in the buffer to remove `kr`, then close without saving.
    let uri = h.open("SinOsc.sc", "SinOsc : UGen { *ar { ^1 } }");
    let _ = h.await_diagnostics(&uri);
    h.close(&uri);
    // didClose clears diagnostics, which is also the signal that it landed.
    let cleared = h.await_diagnostics(&uri);
    assert!(cleared.diagnostics.is_empty());

    let doc = h.open("Test.scd", "SinOsc.");
    let _ = h.await_diagnostics(&doc);
    let response: CompletionResponse = h.request_at("textDocument/completion", &doc, 0, 7);
    let CompletionResponse::List(list) = response else {
        panic!("expected a list");
    };
    let labels: Vec<_> = list.items.iter().map(|i| i.label.as_str()).collect();
    // `kr` is back, because the on-disk file has it.
    assert!(labels.contains(&"kr"), "{labels:?}");
}

#[test]
fn an_unknown_request_is_an_error_not_a_crash() {
    let mut h = Harness::start("unknown", &mini_library());
    // Deliberately not implemented: on-type formatting has to run on a tree
    // that is mid-edit and therefore broken. `textDocument/formatting` is
    // handled, so it cannot stand in here.
    let id = h.send_request("textDocument/onTypeFormatting", serde_json::json!({}));
    let response = h.await_response(id);
    assert!(response.response_result.is_err());

    // The server is still alive and answering.
    let uri = h.open("Test.scd", "SinOsc.ar");
    let hover: Option<Hover> = h.request_at("textDocument/hover", &uri, 0, 2);
    assert!(hover.is_some());
}

#[test]
fn signature_help_describes_the_call_being_typed() {
    let mut h = Harness::start("sighelp", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440, ");

    // Character 15 is the end of the line, in the space after the comma.
    let help: SignatureHelp = h.request_at("textDocument/signatureHelp", &uri, 0, 15);
    assert_eq!(help.signatures.len(), 1);
    assert_eq!(
        help.signatures[0].label,
        "SinOsc.*ar(freq = 440, phase = 0, mul = 1, add = 0)"
    );
    // One comma behind the cursor, so the second parameter is active.
    assert_eq!(help.active_parameter, Some(1));
}

#[test]
fn completion_offers_names_declared_in_the_enclosing_method() {
    let mut h = Harness::start("locals", &mini_library());
    let uri = h.open(
        "Mine.sc",
        "Mine : Object {\n\tvar <count;\n\trun { |freq = 440|\n\t\tvar scaled = 1;\n\t\t^f\n\t}\n}\n",
    );
    let _ = h.await_diagnostics(&uri);

    // Line 4 is `\t\t^f`; the cursor sits after the `f`.
    let response: CompletionResponse = h.request_at("textDocument/completion", &uri, 4, 4);
    let CompletionResponse::List(list) = response else {
        panic!("expected a list");
    };
    let labels: Vec<&str> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert!(
        labels.contains(&"freq"),
        "the argument in scope: {labels:?}"
    );

    // And it outranks anything global that merely shares the prefix.
    let mut sorted = list.items.clone();
    sorted.sort_by_key(|i| i.sort_text.clone().unwrap_or_else(|| i.label.clone()));
    assert_eq!(sorted[0].label, "freq");

    let freq = list.items.iter().find(|i| i.label == "freq").unwrap();
    assert_eq!(freq.detail.as_deref(), Some("argument = 440"));
}

#[test]
fn goto_definition_on_a_local_variable() {
    let mut h = Harness::start("goto-local", &mini_library());
    let uri = h.open("Test.scd", "{\n\tvar foo = 1;\n\n\tfoo.postln;\n}\n");
    let _ = h.await_diagnostics(&uri);

    // Line 3 is `\tfoo.postln;` — the cursor sits on the use of `foo`.
    let response: GotoDefinitionResponse = h.request_at("textDocument/definition", &uri, 3, 2);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition");
    };
    // Line 1 is `\tvar foo = 1;`, and `foo` starts at character 5.
    assert_eq!(location.uri, uri);
    assert_eq!(location.range.start, Position::new(1, 5));
    assert_eq!(location.range.end, Position::new(1, 8));
}

#[test]
fn goto_definition_on_an_argument_from_inside_the_body() {
    let mut h = Harness::start("goto-arg", &mini_library());
    let uri = h.open(
        "Mine.sc",
        "Mine : Object {\n\trun { |freq = 440|\n\t\t^freq\n\t}\n}\n",
    );
    let _ = h.await_diagnostics(&uri);

    let response: GotoDefinitionResponse = h.request_at("textDocument/definition", &uri, 2, 4);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition");
    };
    assert_eq!(location.range.start, Position::new(1, 8));
}

#[test]
fn an_inner_declaration_wins_over_an_outer_one() {
    let mut h = Harness::start("goto-shadow", &mini_library());
    // Two bindings called `v`; the use must resolve to the inner one.
    let uri = h.open("Test.scd", "{ |v|\n\t{ |v|\n\t\tv.postln;\n\t};\n}\n");
    let _ = h.await_diagnostics(&uri);

    let response: GotoDefinitionResponse = h.request_at("textDocument/definition", &uri, 2, 2);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition");
    };
    assert_eq!(
        location.range.start.line, 1,
        "should resolve to the inner `v`"
    );
}

#[test]
fn hover_on_a_local_describes_the_binding() {
    let mut h = Harness::start("hover-local", &mini_library());
    let uri = h.open("Test.scd", "{\n\tvar foo = 1 + 2;\n\n\tfoo.postln;\n}\n");
    let _ = h.await_diagnostics(&uri);

    let hover: Hover = h.request_at("textDocument/hover", &uri, 3, 2);
    let HoverContents::Markup(markup) = hover.contents else {
        panic!("expected markup");
    };
    assert!(markup.value.contains("var foo = 1 + 2"), "{}", markup.value);
    assert!(markup.value.contains("variable"), "{}", markup.value);
}

#[test]
fn completion_offers_parameter_names_inside_a_call() {
    let mut h = Harness::start("kwargs", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(");

    let response: CompletionResponse = h.request_at("textDocument/completion", &uri, 0, 10);
    let CompletionResponse::List(list) = response else {
        panic!("expected a list");
    };
    let labels: Vec<&str> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"freq:"), "{labels:?}");
    assert!(labels.contains(&"phase:"), "{labels:?}");
}

#[test]
fn inlay_hints_name_positional_arguments() {
    let mut h = Harness::start("inlay", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440, 0)\n");
    let _ = h.await_diagnostics(&uri);

    let hints: Vec<InlayHint> = h.request(
        "textDocument/inlayHint",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 1, "character": 0 },
            },
        }),
    );
    let labels: Vec<String> = hints
        .iter()
        .map(|h| match &h.label {
            InlayHintLabel::String(s) => s.clone(),
            _ => panic!("expected a string label"),
        })
        .collect();
    assert_eq!(labels, vec!["freq:", "phase:"]);
    assert_eq!(hints[0].position, Position::new(0, 10));
}

#[test]
fn no_inlay_hints_when_the_receiver_is_unknown() {
    let mut h = Harness::start("inlay-unknown", &mini_library());
    let uri = h.open("Test.scd", "x.ar(440, 0)\n");
    let _ = h.await_diagnostics(&uri);

    let hints: Vec<InlayHint> = h.request(
        "textDocument/inlayHint",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 1, "character": 0 },
            },
        }),
    );
    assert!(
        hints.is_empty(),
        "labelling these would be a guess: {hints:?}"
    );
}

#[test]
fn semantic_tokens_describe_a_document_over_the_wire() {
    let mut h = Harness::start("semtok", &mini_library());
    let uri = h.open("Test.scd", "// osc\nSinOsc.ar(freq: 440)\n");
    let _ = h.await_diagnostics(&uri);

    let tokens: SemanticTokens = h.request(
        "textDocument/semanticTokens/full",
        serde_json::json!({ "textDocument": { "uri": uri } }),
    );

    assert_eq!(
        decode_tokens(&h, &tokens),
        vec![
            (0, 0, 6, "comment"),
            (1, 0, 6, "class"),
            (1, 7, 2, "method"),
            // The keyword argument names a parameter; a grammar matching on
            // shape alone has nothing to tell it from a variable.
            (1, 10, 5, "parameter"),
            (1, 16, 3, "number"),
        ]
    );
}

#[test]
fn semantic_tokens_can_be_asked_for_one_range() {
    let mut h = Harness::start("semtok-range", &mini_library());
    let uri = h.open("Two.sc", "Foo : Object { }\nBar : Object { }\n");
    let _ = h.await_diagnostics(&uri);

    let tokens: SemanticTokens = h.request(
        "textDocument/semanticTokens/range",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "range": {
                "start": { "line": 1, "character": 0 },
                "end": { "line": 2, "character": 0 },
            },
        }),
    );

    assert_eq!(
        decode_tokens(&h, &tokens),
        vec![(1, 0, 3, "class"), (1, 6, 6, "class")]
    );
}

#[test]
fn a_delta_carries_only_what_changed() {
    let mut h = Harness::start("semtok-delta", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440);\nSaw.ar(220);\n");
    let _ = h.await_diagnostics(&uri);

    // Advertised, or no client will ever ask for one.
    let full = match &h.capabilities.semantic_tokens_provider {
        Some(SemanticTokensServerCapabilities::SemanticTokensOptions(options)) => {
            options.full.clone()
        }
        other => panic!("semantic tokens were not advertised: {other:?}"),
    };
    assert!(
        matches!(
            full,
            Some(SemanticTokensFullOptions::Delta { delta: Some(true) })
        ),
        "{full:?}"
    );

    let first: SemanticTokens = h.request(
        "textDocument/semanticTokens/full",
        serde_json::json!({ "textDocument": { "uri": uri } }),
    );
    let previous = first
        .result_id
        .clone()
        .expect("a full response has to be labelled or nothing can diff against it");

    // Rename the class on the second line. The first line is untouched, and
    // the relative encoding means its tokens are byte-identical after.
    h.change(
        &uri,
        2,
        Range::new(Position::new(1, 0), Position::new(1, 3)),
        "SinOsc",
    );

    let response: SemanticTokensFullDeltaResult = h.request(
        "textDocument/semanticTokens/full/delta",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "previousResultId": previous,
        }),
    );
    let SemanticTokensFullDeltaResult::TokensDelta(delta) = response else {
        panic!("expected edits against a live result id: {response:?}");
    };

    // What the client is left holding must be what a full request would have
    // given it. Anything else is colour quietly disagreeing with the buffer.
    let rebuilt = apply_edits(&first.data, &delta.edits);
    let fresh: SemanticTokens = h.request(
        "textDocument/semanticTokens/full",
        serde_json::json!({ "textDocument": { "uri": uri } }),
    );
    assert_eq!(rebuilt, fresh.data);

    let sent: usize = delta
        .edits
        .iter()
        .map(|e| e.data.as_ref().map_or(0, |d| d.len()))
        .sum();
    assert!(
        sent < fresh.data.len(),
        "resent {sent} of {} tokens",
        fresh.data.len()
    );
}

#[test]
fn a_stale_result_id_gets_the_whole_array() {
    let mut h = Harness::start("semtok-stale", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440);\n");
    let _ = h.await_diagnostics(&uri);

    // An id from a server that has since restarted. The protocol's answer is
    // a full response, not an error — the client cannot tell the difference
    // and must not be left with no colour.
    let response: SemanticTokensFullDeltaResult = h.request(
        "textDocument/semanticTokens/full/delta",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "previousResultId": "from-a-previous-life",
        }),
    );
    let SemanticTokensFullDeltaResult::Tokens(tokens) = response else {
        panic!("expected a full response: {response:?}");
    };
    assert!(!tokens.data.is_empty());
    assert!(tokens.result_id.is_some());
}

/// Apply edits to a token array the way a client does, on the flat array of
/// integers the protocol actually indexes.
fn apply_edits(previous: &[SemanticToken], edits: &[SemanticTokensEdit]) -> Vec<SemanticToken> {
    let five = |t: &SemanticToken| {
        [
            t.delta_line,
            t.delta_start,
            t.length,
            t.token_type,
            t.token_modifiers_bitset,
        ]
    };
    let mut flat: Vec<u32> = previous.iter().flat_map(five).collect();
    // Backwards, so each edit's indices still refer to the array it was
    // measured against.
    for edit in edits.iter().rev() {
        let start = edit.start as usize;
        let end = start + edit.delete_count as usize;
        let data: Vec<u32> = edit.data.iter().flatten().flat_map(five).collect();
        flat.splice(start..end, data);
    }
    // The flat array is always a whole number of tokens.
    flat.as_chunks::<5>()
        .0
        .iter()
        .map(|c| SemanticToken {
            delta_line: c[0],
            delta_start: c[1],
            length: c[2],
            token_type: c[3],
            token_modifiers_bitset: c[4],
        })
        .collect()
}

/// Undo the delta encoding the way a client does: against the legend the
/// server advertised, not against anything this crate knows privately.
fn decode_tokens<'a>(h: &'a Harness, tokens: &SemanticTokens) -> Vec<(u32, u32, u32, &'a str)> {
    let legend = match &h.capabilities.semantic_tokens_provider {
        Some(SemanticTokensServerCapabilities::SemanticTokensOptions(options)) => &options.legend,
        other => panic!("semantic tokens were not advertised: {other:?}"),
    };

    let (mut line, mut character) = (0, 0);
    tokens
        .data
        .iter()
        .map(|t| {
            line += t.delta_line;
            character = if t.delta_line == 0 {
                character + t.delta_start
            } else {
                t.delta_start
            };
            (
                line,
                character,
                t.length,
                legend.token_types[t.token_type as usize].as_str(),
            )
        })
        .collect()
}

#[test]
fn document_highlight_marks_a_local_and_its_declaration() {
    let mut h = Harness::start("highlight-local", &mini_library());
    let uri = h.open("Test.scd", "{ |freq| freq + freq }\n");
    let _ = h.await_diagnostics(&uri);

    // On the second `freq`, a use.
    let found: Vec<DocumentHighlight> = h.request_at("textDocument/documentHighlight", &uri, 0, 9);

    let marks: Vec<_> = found
        .iter()
        .map(|d| (d.range.start.character, d.kind.unwrap()))
        .collect();
    assert_eq!(
        marks,
        vec![
            (3, DocumentHighlightKind::WRITE),
            (9, DocumentHighlightKind::READ),
            (16, DocumentHighlightKind::READ),
        ],
        "the declaration is written, the uses are read"
    );
}

#[test]
fn document_highlight_respects_shadowing() {
    let mut h = Harness::start("highlight-shadow", &mini_library());
    let uri = h.open("Test.scd", "{ |v| { |v| v } }\n");
    let _ = h.await_diagnostics(&uri);

    // The inner `v` at the end belongs to the inner binding, and the outer
    // declaration must not be swept in on a name match.
    let found: Vec<DocumentHighlight> = h.request_at("textDocument/documentHighlight", &uri, 0, 12);
    let columns: Vec<_> = found.iter().map(|d| d.range.start.character).collect();
    assert_eq!(columns, vec![9, 12], "only the inner binding: {found:?}");
}

#[test]
fn document_highlight_on_a_class_stays_in_this_file() {
    let mut h = Harness::start("highlight-class", &mini_library());
    // `SinOsc` is all over the class library; a highlight is about this file.
    let uri = h.open("Test.scd", "SinOsc.ar(440);\nSinOsc.kr(1);\n");
    let _ = h.await_diagnostics(&uri);

    let found: Vec<DocumentHighlight> = h.request_at("textDocument/documentHighlight", &uri, 0, 2);
    let lines: Vec<_> = found.iter().map(|d| d.range.start.line).collect();
    assert_eq!(lines, vec![0, 1]);
}

#[test]
fn document_highlight_says_nothing_about_whitespace() {
    let mut h = Harness::start("highlight-none", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440);   \n");
    let _ = h.await_diagnostics(&uri);

    let found: Option<Vec<DocumentHighlight>> =
        h.request_at("textDocument/documentHighlight", &uri, 0, 17);
    assert!(
        found.is_none_or(|f| f.is_empty()),
        "nothing is under the cursor"
    );
}

#[test]
fn a_file_watch_is_registered_when_the_client_can_honour_one() {
    let h = Harness::start("watch-register", &mini_library());

    // Without this the index only ever hears about open buffers, and nothing
    // says so — the answers are just stale.
    let params = h.await_server_request("client/registerCapability");
    let params: RegistrationParams = serde_json::from_value(params).unwrap();

    let registration = params
        .registrations
        .iter()
        .find(|r| r.method == "workspace/didChangeWatchedFiles")
        .expect("a watch registration");
    let options: DidChangeWatchedFilesRegistrationOptions =
        serde_json::from_value(registration.register_options.clone().unwrap()).unwrap();
    let globs: Vec<_> = options.watchers.iter().map(|w| &w.glob_pattern).collect();
    assert_eq!(
        globs,
        [
            &GlobPattern::String("**/*.sc".to_string()),
            &GlobPattern::String("**/*.schelp".to_string()),
        ],
        "class files and help files: a .scd is a script, not a file of definitions"
    );
}

#[test]
fn a_class_added_on_disk_is_indexed_without_being_opened() {
    let mut h = Harness::start("watch-create", &mini_library());
    let path = h.dir.join("Late.sc");
    std::fs::write(&path, "Late : Object {\n\tready { ^true }\n}\n").unwrap();
    let uri = sclang_lsp::uri::from_path(&path).unwrap();

    h.send_notification(
        "workspace/didChangeWatchedFiles",
        serde_json::json!({ "changes": [{ "uri": uri, "type": 1 }] }),
    );

    let found: Option<WorkspaceSymbolResponse> =
        h.request("workspace/symbol", serde_json::json!({ "query": "Late" }));
    let Some(WorkspaceSymbolResponse::Flat(symbols)) = found else {
        panic!("expected symbols");
    };
    assert!(
        symbols.iter().any(|s| s.name == "Late"),
        "a file created on disk should reach the index: {symbols:?}"
    );
}

#[test]
fn a_class_deleted_on_disk_leaves_the_index() {
    let mut h = Harness::start("watch-delete", &mini_library());
    let path = h.dir.join("Saw.sc");
    std::fs::remove_file(&path).unwrap();
    let uri = sclang_lsp::uri::from_path(&path).unwrap();

    h.send_notification(
        "workspace/didChangeWatchedFiles",
        serde_json::json!({ "changes": [{ "uri": uri, "type": 3 }] }),
    );

    let found: Option<WorkspaceSymbolResponse> =
        h.request("workspace/symbol", serde_json::json!({ "query": "Saw" }));
    let Some(WorkspaceSymbolResponse::Flat(symbols)) = found else {
        panic!("expected a response");
    };
    assert!(
        !symbols.iter().any(|s| s.name == "Saw"),
        "a deleted file should take its symbols with it: {symbols:?}"
    );
}

#[test]
fn an_open_buffer_outranks_what_the_watcher_reports() {
    // The server owns document text. What is on disk beneath an unsaved edit
    // is the stale copy, so a watch event for an open file must not overwrite
    // the buffer's symbols with it.
    let mut h = Harness::start("watch-open", &mini_library());
    let path = h.dir.join("Held.sc");
    std::fs::write(&path, "Held : Object { fromDisk { ^1 } }\n").unwrap();

    let uri = h.open("Held.sc", "Held : Object { fromBuffer { ^1 } }\n");
    let _ = h.await_diagnostics(&uri);

    h.send_notification(
        "workspace/didChangeWatchedFiles",
        serde_json::json!({ "changes": [{ "uri": uri, "type": 2 }] }),
    );

    let found: Option<WorkspaceSymbolResponse> =
        h.request("workspace/symbol", serde_json::json!({ "query": "from" }));
    let Some(WorkspaceSymbolResponse::Flat(symbols)) = found else {
        panic!("expected symbols");
    };
    let names: Vec<_> = symbols.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"fromBuffer"), "{names:?}");
    assert!(!names.contains(&"fromDisk"), "{names:?}");
}

#[test]
fn folding_ranges_cover_a_region_that_has_no_indentation() {
    let mut h = Harness::start("folding", &mini_library());
    // The idiom indentation folding cannot see: the region's contents start
    // at column 0, exactly as the opening parenthesis does.
    let uri = h.open(
        "Test.scd",
        "(\nPdef(\\a,\n\tPbind(\\b, 1)\n)\n)\n\n(\n2;\n)\n",
    );
    let _ = h.await_diagnostics(&uri);

    let folds: Vec<FoldingRange> = h.request(
        "textDocument/foldingRange",
        serde_json::json!({ "textDocument": { "uri": uri } }),
    );
    let lines: Vec<_> = folds.iter().map(|f| (f.start_line, f.end_line)).collect();
    assert!(lines.contains(&(0, 4)), "the first region: {lines:?}");
    assert!(lines.contains(&(6, 8)), "the second region: {lines:?}");
}

#[test]
fn formatting_indents_a_region() {
    let mut h = Harness::start("format", &mini_library());
    let source = "(\nvar x = 1;\nSinOsc.ar(\n440\n);\n)\n";
    let uri = h.open("Test.scd", source);
    let _ = h.await_diagnostics(&uri);

    let edits: Vec<TextEdit> = h.request(
        "textDocument/formatting",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "options": { "tabSize": 4, "insertSpaces": true },
        }),
    );
    assert_eq!(
        apply_text_edits(source, &edits),
        "(\n    var x = 1;\n    SinOsc.ar(\n        440\n    );\n)\n",
        "{edits:?}"
    );
}

#[test]
fn formatting_leaves_a_file_with_syntax_errors_alone() {
    let mut h = Harness::start("format-broken", &mini_library());
    let uri = h.open("Test.scd", "(\nvar x = {{{ ;\n)\n");
    let _ = h.await_diagnostics(&uri);

    // Silence rather than a guess: the tree cannot say where anything belongs,
    // and the diagnostics already report why.
    let edits: Option<Vec<TextEdit>> = h.request(
        "textDocument/formatting",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "options": { "tabSize": 4, "insertSpaces": true },
        }),
    );
    assert_eq!(edits, None, "{edits:?}");
}

#[test]
fn range_formatting_only_touches_the_selected_lines() {
    let mut h = Harness::start("format-range", &mini_library());
    let source = "(\nvar x = 1;\nvar y = 2;\nvar z = 3;\n)\n";
    let uri = h.open("Test.scd", source);
    let _ = h.await_diagnostics(&uri);

    let edits: Vec<TextEdit> = h.request(
        "textDocument/rangeFormatting",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "range": { "start": { "line": 2, "character": 0 },
                       "end": { "line": 2, "character": 10 } },
            "options": { "tabSize": 4, "insertSpaces": true },
        }),
    );
    assert_eq!(
        apply_text_edits(source, &edits),
        "(\nvar x = 1;\n    var y = 2;\nvar z = 3;\n)\n",
        "{edits:?}"
    );
}

/// Apply text edits the way a client does. The server never sends overlapping
/// edits, so applying them back to front keeps every offset valid.
fn apply_text_edits(source: &str, edits: &[TextEdit]) -> String {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let offset = |p: Position| starts[p.line as usize] + p.character as usize;

    let mut out = source.to_string();
    let mut edits = edits.to_vec();
    edits.sort_by_key(|e| (e.range.start.line, e.range.start.character));
    for edit in edits.iter().rev() {
        out.replace_range(
            offset(edit.range.start)..offset(edit.range.end),
            &edit.new_text,
        );
    }
    out
}

#[test]
fn malformed_params_are_answered_rather_than_ignored() {
    // A request must always get a response. Dropping one leaves the client
    // waiting on an id that never comes, which is a hang rather than a
    // failure and much harder to diagnose from the other end.
    let mut h = Harness::start("bad-params", &mini_library());
    let id = h.send_request("textDocument/rename", serde_json::json!({}));
    let response = h.await_response(id);
    assert!(response.response_result.is_err(), "{response:?}");
}

#[test]
fn references_to_a_class_span_the_workspace() {
    let mut h = Harness::start("refs-class", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");

    let found: Vec<Location> = h.request(
        "textDocument/references",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": 0, "character": 2 },
            "context": { "includeDeclaration": true },
        }),
    );
    // The definition in SinOsc.sc and the use in the open buffer.
    assert!(found.len() >= 2, "{found:?}");
    assert!(found
        .iter()
        .any(|l| l.uri.path().as_str().ends_with("SinOsc.sc")));
    assert!(found.iter().any(|l| l.uri == uri));
}

#[test]
fn references_to_a_local_stay_in_its_scope() {
    let mut h = Harness::start("refs-local", &mini_library());
    let uri = h.open("Test.scd", "{\n\tvar foo = 1;\n\tfoo + foo;\n}\n");
    let _ = h.await_diagnostics(&uri);

    let found: Vec<Location> = h.request(
        "textDocument/references",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": 2, "character": 2 },
            "context": { "includeDeclaration": true },
        }),
    );
    // The declaration and both uses, all in this buffer.
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(found.iter().all(|l| l.uri == uri));
}

#[test]
fn rename_rewrites_a_local_and_only_it() {
    let mut h = Harness::start("rename-local", &mini_library());
    let uri = h.open("Test.scd", "{\n\tvar foo = 1;\n\tfoo + foo;\n}\n");
    let _ = h.await_diagnostics(&uri);

    let edit: WorkspaceEdit = h.request(
        "textDocument/rename",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": 2, "character": 2 },
            "newName": "bar",
        }),
    );
    let changes = edit.changes.expect("changes");
    let edits = changes.get(&uri).expect("edits for this file");
    assert_eq!(edits.len(), 3);
    assert!(edits.iter().all(|e| e.new_text == "bar"));
}

#[test]
fn renaming_a_method_is_refused_with_a_reason() {
    let mut h = Harness::start("rename-method", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");

    let id = h.send_request(
        "textDocument/rename",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": 0, "character": 8 },
            "newName": "audioRate",
        }),
    );
    let response = h.await_response(id);
    let error = response
        .response_result
        .expect_err("a refusal, not a silent null");
    assert!(
        error.message.contains("dispatches at run time"),
        "{}",
        error.message
    );
}

#[test]
fn prepare_rename_refuses_before_the_box_opens() {
    let mut h = Harness::start("prepare-rename", &mini_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");

    // On the method: refused, with the reason.
    let id = h.send_request(
        "textDocument/prepareRename",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": 0, "character": 8 },
        }),
    );
    assert!(h.await_response(id).response_result.is_err());

    // On the class: allowed, and it offers the current name.
    let response: PrepareRenameResponse = h.request(
        "textDocument/prepareRename",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": 0, "character": 2 },
        }),
    );
    match response {
        PrepareRenameResponse::RangeWithPlaceholder { placeholder, .. } => {
            assert_eq!(placeholder, "SinOsc");
        }
        other => panic!("expected a placeholder: {other:?}"),
    }
}

/// The chain that expand-selection walks, and that anything evaluating a
/// block has to ask for. Counting parentheses is the alternative, and the
/// second case here is the one it gets wrong.
#[test]
fn selection_range_widens_to_the_enclosing_block() {
    let mut h = Harness::start("selrange", &mini_library());
    let source = "(\n\tSinOsc.ar(440);\n)\n";
    let uri = h.open("Block.scd", source);

    // On `440`, inside the argument list, inside the call, inside the block.
    let ranges: Vec<SelectionRange> = h.request(
        "textDocument/selectionRange",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "positions": [{ "line": 1, "character": 11 }],
        }),
    );

    let widths = chain(&ranges[0]);
    // Innermost is the literal itself.
    assert_eq!(
        widths[0],
        Range::new(Position::new(1, 11), Position::new(1, 14)),
        "innermost should be `440`: {widths:?}"
    );
    // Outermost is the `( … )` block. The file itself is not a step: it is a
    // sequence of expressions rather than one, and a step covering it is
    // indistinguishable from a region to anything reading the chain back.
    let block = widths[widths.len() - 1];
    assert_eq!(
        block,
        Range::new(Position::new(0, 0), Position::new(2, 1)),
        "should widen to the parenthesised block: {widths:?}"
    );
}

/// A parenthesis inside a string is text, not structure. This is where brace
/// matching produces a block that stops in the wrong place.
#[test]
fn selection_range_ignores_parens_inside_strings_and_comments() {
    let mut h = Harness::start("selrange-str", &mini_library());
    let source = "(\n\t\"a ( b\".postln; // ) not structure\n\tSinOsc.ar(440);\n)\n";
    let uri = h.open("Tricky.scd", source);

    let ranges: Vec<SelectionRange> = h.request(
        "textDocument/selectionRange",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "positions": [{ "line": 2, "character": 11 }],
        }),
    );

    let widths = chain(&ranges[0]);
    let block = widths[widths.len() - 1];
    assert_eq!(
        block,
        Range::new(Position::new(0, 0), Position::new(3, 1)),
        "the block runs to the real `)`, not the one in the string: {widths:?}"
    );
}

#[test]
fn a_file_that_merely_begins_and_ends_with_parens_is_not_one_block() {
    // Two regions and no trailing newline, so the file's own text starts with
    // `(` and ends with `)` — but they are not a pair, and the block a user
    // means to evaluate is the one the cursor is in. Offering a step for the
    // file made the outermost `( … )` in the chain the whole buffer, so ⌘⏎
    // ran every region at once.
    let mut h = Harness::start("selrange-whole", &mini_library());
    let uri = h.open("Two.scd", "(\na;\n)\n\n(\nb;\n)");

    let ranges: Vec<SelectionRange> = h.request(
        "textDocument/selectionRange",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "positions": [{ "line": 5, "character": 0 }],
        }),
    );

    let widths = chain(&ranges[0]);
    assert_eq!(
        widths[widths.len() - 1],
        Range::new(Position::new(4, 0), Position::new(6, 1)),
        "the outermost step should be the second region, not the file: {widths:?}"
    );
}

#[test]
fn a_file_that_is_exactly_one_block_still_offers_it() {
    // The other side of the same rule. Here the file's range and the block's
    // range are the same bytes, so dropping one would drop the other — and
    // there would be no region to evaluate at all.
    let mut h = Harness::start("selrange-only", &mini_library());
    let uri = h.open("One.scd", "(\n\tSinOsc.ar(440);\n)");

    let ranges: Vec<SelectionRange> = h.request(
        "textDocument/selectionRange",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "positions": [{ "line": 1, "character": 11 }],
        }),
    );

    let widths = chain(&ranges[0]);
    assert_eq!(
        widths[widths.len() - 1],
        Range::new(Position::new(0, 0), Position::new(2, 1)),
        "the block fills the file, so it is still the outermost step: {widths:?}"
    );
}

#[test]
fn an_expression_filling_the_file_is_still_selectable() {
    // Not a region, but still one expression, and expand-selection should
    // reach all of it. This is the case a fix in the extension would have
    // broken: it cannot tell this range from the one above.
    let mut h = Harness::start("selrange-expr", &mini_library());
    let uri = h.open("Call.scd", "SinOsc.ar(\n\t440\n)");

    let ranges: Vec<SelectionRange> = h.request(
        "textDocument/selectionRange",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "positions": [{ "line": 1, "character": 2 }],
        }),
    );

    let widths = chain(&ranges[0]);
    assert_eq!(
        widths[widths.len() - 1],
        Range::new(Position::new(0, 0), Position::new(2, 1)),
        "the whole call should still be reachable: {widths:?}"
    );
}

/// Every step must select more than the one before it, or a keypress appears
/// to do nothing.
#[test]
fn selection_range_never_repeats_a_range() {
    let mut h = Harness::start("selrange-dedup", &mini_library());
    let uri = h.open("Nested.scd", "((((1))))\n");

    let ranges: Vec<SelectionRange> = h.request(
        "textDocument/selectionRange",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "positions": [{ "line": 0, "character": 4 }],
        }),
    );

    let widths = chain(&ranges[0]);
    for pair in widths.windows(2) {
        assert_ne!(pair[0], pair[1], "duplicate step in {widths:?}");
    }
}

/// Innermost first, following the `parent` links outward.
fn chain(range: &SelectionRange) -> Vec<Range> {
    let mut out = vec![range.range];
    let mut node = range.parent.as_deref();
    while let Some(parent) = node {
        out.push(parent.range);
        node = parent.parent.as_deref();
    }
    out
}

/// A buffer that has never been saved has no path — the editor gives it a URI
/// like `untitled:Untitled-1`. Everything has to keep working on one, because
/// that is where SuperCollider tends to get written.
///
/// It is read as a script, not a class file. A class has to live in a `.sc`
/// file on disk before sclang will compile it at all, so a class definition in
/// an unsaved buffer could never be real.
#[test]
fn an_unsaved_buffer_is_a_document_like_any_other() {
    let mut h = Harness::start("untitled", &mini_library());

    let uri = "untitled:Untitled-1".parse::<Uri>().unwrap();
    h.send_notification(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {
                "uri": uri, "languageId": "supercollider", "version": 1,
                "text": "(\nvar freq = 440;\nSinOsc.ar(freq);\n)\n",
            }
        }),
    );

    // Diagnostics arrive for it, and a top-level block is valid script.
    let diagnostics = h.await_diagnostics(&uri);
    assert!(
        diagnostics.diagnostics.is_empty(),
        "unexpected errors: {:?}",
        diagnostics.diagnostics
    );

    // Completion works inside it.
    let response: Option<CompletionResponse> = h.request_at("textDocument/completion", &uri, 2, 9);
    let items = match response {
        Some(CompletionResponse::Array(items)) => items,
        Some(CompletionResponse::List(list)) => list.items,
        None => Vec::new(),
    };
    assert!(
        items.iter().any(|i| i.label == "ar"),
        "expected `ar` from an unsaved buffer"
    );

    // And a local declared in it resolves back to it, which is the part that
    // fails when a URI cannot be turned back from its synthetic path.
    let definition: Option<GotoDefinitionResponse> =
        h.request_at("textDocument/definition", &uri, 2, 12);
    match definition {
        Some(GotoDefinitionResponse::Scalar(location)) => assert_eq!(location.uri, uri),
        other => panic!("expected the unsaved buffer, got {other:?}"),
    }
}

/// An edit to a `.sc` file that has not been saved must still be visible to
/// the rest of the workspace, or a class being written is invisible until it
/// reaches disk.
#[test]
fn an_unsaved_edit_to_a_class_file_contributes_to_completion_elsewhere() {
    let mut h = Harness::start("untitled-index", &mini_library());

    let uri = h.open("Wobbler.sc", "Wobbler : Object {\n\t*wobble { ^1 }\n}\n");
    h.await_diagnostics(&uri);

    let other = h.open("Other.scd", "Wobb");
    let response: Option<CompletionResponse> =
        h.request_at("textDocument/completion", &other, 0, 4);
    let items = match response {
        Some(CompletionResponse::Array(items)) => items,
        Some(CompletionResponse::List(list)) => list.items,
        None => Vec::new(),
    };

    assert!(
        items.iter().any(|i| i.label == "Wobbler"),
        "a class in an unsaved edit should still be offered"
    );
}

/// `cmdlinecode` lets a script declare variables in a top-level `( … )` block,
/// which is how most `.scd` files are written. They have to parse, and they
/// have to be visible to completion in the block they belong to.
#[test]
fn variables_declared_in_a_top_level_block() {
    let mut h = Harness::start("cmdline-vars", &mini_library());
    let uri = h.open(
        "Block.scd",
        "(\nvar freq = 440;\nvar amp = 0.1;\nSinOsc.ar(fr);\n)\n",
    );

    // No complaint about the declarations themselves.
    let diagnostics = h.await_diagnostics(&uri);
    assert!(
        diagnostics.diagnostics.is_empty(),
        "`var` in a top-level block is valid SuperCollider: {:?}",
        diagnostics.diagnostics
    );

    // And they are in scope inside it.
    let response: Option<CompletionResponse> = h.request_at("textDocument/completion", &uri, 3, 12);
    let items = match response {
        Some(CompletionResponse::Array(items)) => items,
        Some(CompletionResponse::List(list)) => list.items,
        None => Vec::new(),
    };
    assert!(
        items.iter().any(|i| i.label == "freq"),
        "a local declared in the block should be offered: {:?}",
        items.iter().map(|i| &i.label).take(10).collect::<Vec<_>>()
    );
}

/// The same declarations with no block around them at all, which
/// `cmdlinecode` also allows.
#[test]
fn variables_declared_bare_at_the_top_of_a_script() {
    let mut h = Harness::start("cmdline-bare-vars", &mini_library());
    let uri = h.open("Bare.scd", "var freq = 440;\nSinOsc.ar(fr);\n");

    let diagnostics = h.await_diagnostics(&uri);
    assert!(
        diagnostics.diagnostics.is_empty(),
        "a bare `var` at the top of a script is valid: {:?}",
        diagnostics.diagnostics
    );

    let response: Option<CompletionResponse> = h.request_at("textDocument/completion", &uri, 1, 12);
    let items = match response {
        Some(CompletionResponse::Array(items)) => items,
        Some(CompletionResponse::List(list)) => list.items,
        None => Vec::new(),
    };
    assert!(items.iter().any(|i| i.label == "freq"), "got {items:?}");
}

/// `Routine { … }` is a call in a script and a class definition in a `.sc`
/// file. Nothing in the text says which, so the extension does — the same
/// split sclang makes between its two start symbols.
#[test]
fn a_block_after_a_class_name_depends_on_the_file() {
    let mut h = Harness::start("file-mode", &mini_library());

    // In a script it is a call, and parses.
    let script = h.open("Play.scd", "Routine { 1.rand }.play;\n");
    let in_script = h.await_diagnostics(&script);
    assert!(
        in_script.diagnostics.is_empty(),
        "`Routine {{ }}` is a call in a script: {:?}",
        in_script.diagnostics
    );

    // In a class file the same text opens a class body, and `1.rand` is not a
    // member — which is the correct complaint there.
    let class = h.open("Routine.sc", "Routine { 1.rand }\n");
    let in_class = h.await_diagnostics(&class);
    assert!(
        !in_class.diagnostics.is_empty(),
        "in a .sc file that is a class definition with a bad body"
    );
}

// ---------------------------------------------------------------------------
// `this` and `super`
// ---------------------------------------------------------------------------

/// The line and column of `needle` in `text`, so a test never hand-counts a
/// tab. Points one character in, which every bias treats as inside the token.
fn at(text: &str, needle: &str) -> (u32, u32) {
    let offset = text.find(needle).unwrap_or_else(|| panic!("no {needle:?}"));
    let line = text[..offset].matches('\n').count() as u32;
    let column = offset - text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0);
    (line, column as u32 + 1)
}

/// The buffer defines `Dog`; `Animal`, `Cat` and `Object` are in the library.
fn dog(h: &mut Harness, body: &str) -> (Uri, String) {
    let text = format!("Dog : Animal {{\n\t{body}\n}}\n");
    (h.open("Dog.sc", &text), text)
}

#[test]
fn this_resolves_to_the_class_the_send_is_written_in() {
    let mut h = Harness::start("this-goto", &animal_library());
    // Animal, Cat and Dog all define `sound`. `this` says which one this is.
    let (uri, text) = dog(&mut h, "sound { ^1 }\n\tbark { ^this.sound }");
    let (line, column) = at(&text, "sound }");

    let response: GotoDefinitionResponse =
        h.request_at("textDocument/definition", &uri, line, column);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition, got {response:?}");
    };
    assert!(
        location.uri.path().as_str().ends_with("Dog.sc"),
        "{:?}",
        location.uri
    );
}

#[test]
fn this_walks_up_to_the_superclass_when_the_class_does_not_define_it() {
    let mut h = Harness::start("this-inherited", &animal_library());
    let (uri, text) = dog(&mut h, "bark { ^this.sound }");
    let (line, column) = at(&text, "sound }");

    let response: GotoDefinitionResponse =
        h.request_at("textDocument/definition", &uri, line, column);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition, got {response:?}");
    };
    assert!(
        location.uri.path().as_str().ends_with("Animal.sc"),
        "{:?}",
        location.uri
    );
}

#[test]
fn super_starts_one_class_up() {
    let mut h = Harness::start("super-goto", &animal_library());
    // Dog overrides `sound`, so `super.sound` is Animal's and not its own.
    let (uri, text) = dog(&mut h, "sound { ^super.sound }");
    let (line, column) = at(&text, "sound }");

    let response: GotoDefinitionResponse =
        h.request_at("textDocument/definition", &uri, line, column);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition, got {response:?}");
    };
    assert!(
        location.uri.path().as_str().ends_with("Animal.sc"),
        "{:?}",
        location.uri
    );
}

#[test]
fn a_selector_the_chain_misses_still_lists_every_implementor() {
    let mut h = Harness::start("this-fallback", &animal_library());
    // `Plant` inherits nothing that defines `sound`, but three classes do —
    // a superclass calling a method only its subclasses define is the ordinary
    // shape of a template method, and narrowing must not answer "nothing".
    let text = "Plant : Object {\n\tgrow { ^this.sound }\n}\n";
    let uri = h.open("Plant.sc", text);
    let (line, column) = at(text, "sound }");

    let response: GotoDefinitionResponse =
        h.request_at("textDocument/definition", &uri, line, column);
    let locations = match response {
        GotoDefinitionResponse::Array(l) => l,
        GotoDefinitionResponse::Scalar(l) => vec![l],
        other => panic!("expected definitions, got {other:?}"),
    };
    assert!(
        !locations.is_empty(),
        "a chain miss must fall back to implementors rather than to nothing"
    );
}

#[test]
fn completion_after_this_offers_the_chain_rather_than_the_world() {
    let mut h = Harness::start("this-complete", &animal_library());
    let (uri, text) = dog(&mut h, "bark { ^this. }");
    let (line, dot) = at(&text, ". }");

    let response: CompletionResponse = h.request_at("textDocument/completion", &uri, line, dot);
    let items = match response {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
    assert!(labels.contains(&"sound"), "{labels:?}");
    assert!(labels.contains(&"speak"), "{labels:?}");
    // Inherited from Object, two classes up.
    assert!(labels.contains(&"postln"), "{labels:?}");
    // `Cat` is a sibling, so nothing of its own is reachable through `this`.
    assert!(!labels.contains(&"meow"), "{labels:?}");
}

// ---------------------------------------------------------------------------
// Inherited class slots
// ---------------------------------------------------------------------------

#[test]
fn hover_names_the_class_an_inherited_slot_comes_from() {
    let mut h = Harness::start("slot-hover", &animal_library());
    // `legs` carries no accessor marker, so it exists only as a slot — there
    // is no generated method for it to be found as instead.
    let (uri, text) = dog(&mut h, "count { ^legs }");
    let (line, column) = at(&text, "legs }");

    let hover: Hover = h.request_at("textDocument/hover", &uri, line, column);
    let HoverContents::Markup(markup) = hover.contents else {
        panic!("expected markup");
    };
    assert!(markup.value.contains("legs"), "{}", markup.value);
    assert!(
        markup.value.contains("instance variable of Animal"),
        "{}",
        markup.value
    );
}

#[test]
fn goto_definition_follows_an_inherited_slot_into_its_own_file() {
    let mut h = Harness::start("slot-goto", &animal_library());
    let (uri, text) = dog(&mut h, "count { ^legs }");
    let (line, column) = at(&text, "legs }");

    let response: GotoDefinitionResponse =
        h.request_at("textDocument/definition", &uri, line, column);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition, got {response:?}");
    };
    assert!(
        location.uri.path().as_str().ends_with("Animal.sc"),
        "{:?}",
        location.uri
    );
}

#[test]
fn completion_offers_inherited_slots() {
    let mut h = Harness::start("slot-complete", &animal_library());
    let (uri, text) = dog(&mut h, "count { ^le }");
    let (line, column) = at(&text, "le }");

    let response: CompletionResponse =
        h.request_at("textDocument/completion", &uri, line, column + 1);
    let items = match response {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    let legs = items
        .iter()
        .find(|i| i.label == "legs")
        .unwrap_or_else(|| panic!("no `legs` in {items:?}"));
    assert_eq!(legs.detail.as_deref(), Some("instance variable of Animal"));
}

#[test]
fn a_local_shadows_an_inherited_slot() {
    let mut h = Harness::start("slot-shadow", &animal_library());
    let (uri, text) = dog(&mut h, "count { |legs| ^legs }");
    let (line, column) = at(&text, "legs }");

    let hover: Hover = h.request_at("textDocument/hover", &uri, line, column);
    let HoverContents::Markup(markup) = hover.contents else {
        panic!("expected markup");
    };
    assert!(markup.value.contains("argument"), "{}", markup.value);
    assert!(!markup.value.contains("Animal"), "{}", markup.value);
}

// ---------------------------------------------------------------------------
// Certainty: what may be rendered as though it were in the source
// ---------------------------------------------------------------------------

fn hints(h: &mut Harness, uri: &Uri) -> Vec<InlayHint> {
    h.request(
        "textDocument/inlayHint",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "range": { "start": { "line": 0, "character": 0 },
                       "end": { "line": 2, "character": 0 } },
        }),
    )
}

#[test]
fn inlay_hints_label_a_literal_receivers_arguments() {
    let mut h = Harness::start("inlay-literal", &mini_library());
    // A string literal's class is a fact of the grammar, so the parameter name
    // may be stated as one. Before this, only a bare class name qualified.
    h.open(
        "String.sc",
        "String : Object {\n\tcopyRange { |start, end| ^this }\n}\n",
    );
    let uri = h.open("Use.scd", "\"abc\".copyRange(0, 2)\n");

    let labels: Vec<_> = hints(&mut h, &uri)
        .into_iter()
        .map(|hint| match hint.label {
            InlayHintLabel::String(s) => s,
            other => panic!("unexpected label {other:?}"),
        })
        .collect();
    assert_eq!(labels, vec!["start:", "end:"], "{labels:?}");
}

#[test]
fn inlay_hints_stay_silent_for_a_conventional_receiver() {
    let mut h = Harness::start("inlay-conventional", &mini_library());
    // `Foo.new` returning a Foo is a convention a class is free to break, and
    // a hint renders as though it were written in the source.
    h.open(
        "Thing.sc",
        "Thing : Object {\n\tat { |index, default| ^index }\n}\n",
    );
    let uri = h.open("Use.scd", "Thing.new.at(1, 2)\n");

    assert!(hints(&mut h, &uri).is_empty());
}

// ---------------------------------------------------------------------------
// A variable carries the class it was initialised with
// ---------------------------------------------------------------------------

#[test]
fn a_variable_carries_the_class_it_was_initialised_with() {
    let mut h = Harness::start("var-init", &animal_library());
    let text = "(\nvar pet = Cat.new;\npet.sound;\n)\n";
    let uri = h.open("Use.scd", text);
    let (line, column) = at(text, "sound;");

    let response: GotoDefinitionResponse =
        h.request_at("textDocument/definition", &uri, line, column);
    let GotoDefinitionResponse::Scalar(location) = response else {
        panic!("expected exactly one definition, got {response:?}");
    };
    assert!(
        location.uri.path().as_str().ends_with("Cat.sc"),
        "{:?}",
        location.uri
    );
}

#[test]
fn an_argument_default_does_not_give_the_argument_a_class() {
    let mut h = Harness::start("arg-default", &animal_library());
    // Every caller is free to pass anything, so the default says nothing about
    // what `pet` is — all three implementors stay on the list.
    let text = "Plant : Object {\n\tfeed { |pet = Cat.new| ^pet.sound }\n}\n";
    let uri = h.open("Plant.sc", text);
    let (line, column) = at(text, "sound }");

    let response: GotoDefinitionResponse =
        h.request_at("textDocument/definition", &uri, line, column);
    let GotoDefinitionResponse::Array(locations) = response else {
        panic!("expected every implementor, got {response:?}");
    };
    let files: Vec<_> = locations
        .iter()
        .map(|l| {
            l.uri
                .path()
                .as_str()
                .rsplit('/')
                .next()
                .unwrap()
                .to_string()
        })
        .collect();
    assert!(files.contains(&"Animal.sc".to_string()), "{files:?}");
    assert!(files.contains(&"Cat.sc".to_string()), "{files:?}");
}

// ---------------------------------------------------------------------------
// Ranking: a narrowed list has to look narrowed
// ---------------------------------------------------------------------------

/// Completion labels in the order a client with nothing typed would show them.
fn ranked(h: &mut Harness, uri: &Uri, line: u32, column: u32) -> Vec<String> {
    let response: CompletionResponse = h.request_at("textDocument/completion", uri, line, column);
    let mut items = match response {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    items.sort_by(|a, b| {
        let key = |i: &CompletionItem| i.sort_text.clone().unwrap_or_else(|| i.label.clone());
        key(a).cmp(&key(b))
    });
    items.into_iter().map(|i| i.label).collect()
}

#[test]
fn a_class_side_list_leads_with_the_classs_own_methods() {
    let mut h = Harness::start("rank-class", &mini_library());
    let text = "SinOsc.\n";
    let uri = h.open("Use.scd", text);

    let labels = ranked(&mut h, &uri, 0, 7);
    // `ar` and `kr` are SinOsc's; `multiNew` is UGen's, one class further up.
    let position = |name: &str| labels.iter().position(|l| l == name).expect(name);
    assert!(position("ar") < position("multiNew"), "{labels:?}");
    assert!(position("kr") < position("multiNew"), "{labels:?}");
}

#[test]
fn an_instance_list_ranks_by_distance_up_the_chain() {
    let mut h = Harness::start("rank-instance", &animal_library());
    let (uri, text) = dog(&mut h, "bark { ^1 }\n\tgo { ^this. }");
    let (line, dot) = at(&text, ". }");

    let labels = ranked(&mut h, &uri, line, dot);
    let position = |name: &str| labels.iter().position(|l| l == name).expect(name);
    // Dog's own, then Animal's, then Object's.
    assert!(position("bark") < position("speak"), "{labels:?}");
    assert!(position("speak") < position("postln"), "{labels:?}");
}

#[test]
fn an_unknown_receiver_is_not_ranked_by_a_chain_it_does_not_have() {
    let mut h = Harness::start("rank-unknown", &animal_library());
    let uri = h.open("Use.scd", "x.\n");

    let response: CompletionResponse = h.request_at("textDocument/completion", &uri, 0, 2);
    let items = match response {
        CompletionResponse::Array(items) => items,
        CompletionResponse::List(list) => list.items,
    };
    assert!(!items.is_empty());
    // Nothing to rank against, so the client's own ordering stands.
    assert!(items.iter().all(|i| i.sort_text.is_none()), "{items:?}");
}

fn hover_text(h: &mut Harness, uri: &Uri, line: u32, character: u32) -> String {
    let hover: Hover = h.request_at("textDocument/hover", uri, line, character);
    let HoverContents::Markup(markup) = hover.contents else {
        panic!("expected markup");
    };
    markup.value
}

#[test]
fn hover_on_a_class_reads_its_help_page() {
    let mut h = Harness::start("help-class", &documented_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");

    let text = hover_text(&mut h, &uri, 0, 2);
    assert!(text.contains("SinOsc : UGen"), "{text}");
    assert!(
        text.contains("Interpolating sine wavetable oscillator.\n\nGenerates a sine wave."),
        "{text}"
    );
    // The help page wins over the comment above the class.
    assert!(!text.contains("A sine oscillator."), "{text}");
}

#[test]
fn hover_on_a_method_reads_its_entry_without_the_examples() {
    let mut h = Harness::start("help-method", &documented_library());
    let uri = h.open("Test.scd", "SinOsc.kr(440)");

    // `kr` shares `ar`'s entry: `method:: ar, kr`.
    let text = hover_text(&mut h, &uri, 0, 8);
    assert!(text.contains("Makes one."), "{text}");
    assert!(text.contains("- `freq` — Frequency in Hertz."), "{text}");
    assert!(text.contains("**Returns** A UGen."), "{text}");
    assert!(
        !text.contains(".play"),
        "examples stay out of a hover: {text}"
    );
}

#[test]
fn a_method_with_no_help_falls_back_to_its_comment() {
    let mut h = Harness::start("help-fallback", &documented_library());
    let uri = h.open("Test.scd", "SinOsc.multiNew(1)");

    let text = hover_text(&mut h, &uri, 0, 9);
    assert!(text.contains("Base class for unit generators."), "{text}");
}

#[test]
fn signature_help_describes_each_parameter_from_help() {
    let mut h = Harness::start("help-signature", &documented_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440, ");

    let help: SignatureHelp = h.request_at("textDocument/signatureHelp", &uri, 0, 15);
    let signature = &help.signatures[0];
    let doc = |d: &Option<Documentation>| match d {
        Some(Documentation::MarkupContent(m)) => m.value.clone(),
        other => panic!("expected markdown, got {other:?}"),
    };
    assert_eq!(doc(&signature.documentation), "Makes one.");
    let params = signature.parameters.as_ref().unwrap();
    assert_eq!(doc(&params[1].documentation), "Phase in radians.");
    // Documented by nobody.
    assert!(params[3].documentation.is_none());
}

#[test]
fn completion_fills_in_help_when_an_item_is_resolved() {
    let mut h = Harness::start("help-resolve", &documented_library());
    let uri = h.open("Test.scd", "SinOsc.");

    let response: CompletionResponse = h.request_at("textDocument/completion", &uri, 0, 7);
    let CompletionResponse::List(list) = response else {
        panic!("expected a completion list");
    };
    let ar = list.items.into_iter().find(|i| i.label == "ar").unwrap();

    let resolved: CompletionItem =
        h.request("completionItem/resolve", serde_json::to_value(&ar).unwrap());
    let Some(Documentation::MarkupContent(doc)) = resolved.documentation else {
        panic!("expected documentation");
    };
    assert!(doc.value.starts_with("Makes one."), "{}", doc.value);
}

#[test]
fn a_help_page_changed_on_disk_is_read_again() {
    let mut h = Harness::start("help-watch", &documented_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");
    let path = h.dir.join("HelpSource/Classes/SinOsc.schelp");
    std::fs::write(&path, "class:: SinOsc\nsummary:: Rewritten.\n").unwrap();

    h.send_notification(
        "workspace/didChangeWatchedFiles",
        serde_json::json!({ "changes": [{ "uri": sclang_lsp::uri::from_path(&path).unwrap(), "type": 2 }] }),
    );

    let text = hover_text(&mut h, &uri, 0, 2);
    assert!(text.contains("Rewritten."), "{text}");
    assert!(!text.contains("Generates a sine wave."), "{text}");
}

#[test]
fn a_class_with_a_help_page_offers_to_open_it() {
    let mut h = Harness::start("help-action", &documented_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440); Saw.ar(1)");
    let range = |c| Range::new(Position::new(0, c), Position::new(0, c));

    let actions: Option<CodeActionResponse> = h.request(
        "textDocument/codeAction",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "range": range(2),
            "context": { "diagnostics": [] },
        }),
    );
    let actions = actions.expect("an action on SinOsc");
    let [CodeActionOrCommand::CodeAction(action)] = actions.as_slice() else {
        panic!("expected one code action: {actions:?}");
    };
    assert_eq!(action.title, "Open help for SinOsc");
    assert_eq!(action.command.as_ref().unwrap().command, "sclang.showHelp");

    // Saw has no page, so there is nothing to offer.
    let none: Option<CodeActionResponse> = h.request(
        "textDocument/codeAction",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "range": range(17),
            "context": { "diagnostics": [] },
        }),
    );
    assert!(none.as_ref().is_none_or(|a| a.is_empty()), "{none:?}");
}

#[test]
fn opening_help_writes_a_runnable_page_and_shows_it_at_the_entry() {
    let mut h = Harness::start("help-page", &documented_library());
    let result: Option<String> = h.request(
        "workspace/executeCommand",
        serde_json::json!({
            "command": "sclang.showHelp",
            "arguments": [{ "class": "SinOsc", "method": "kr", "classSide": true }],
        }),
    );
    let uri = result.expect("the page's uri").parse::<Uri>().unwrap();
    let path = sclang_lsp::uri::to_path(&uri).unwrap();
    assert!(path.starts_with(h.dir.join("help-pages")), "{path:?}");

    let page = std::fs::read_to_string(&path).unwrap();
    assert!(
        page.starts_with("// SinOsc: Interpolating sine wavetable oscillator."),
        "{page}"
    );
    // Prose is commented; the example is code.
    assert!(page.contains("\n// Generates a sine wave.\n"), "{page}");
    assert!(page.contains("\n{ SinOsc.ar(440) }.play;\n"), "{page}");
    // The page as a whole is something an editor can parse.
    assert!(sclang_syntax::parse_script(&page).is_ok(), "{page}");

    let params: ShowDocumentParams =
        serde_json::from_value(h.await_server_request("window/showDocument")).unwrap();
    assert_eq!(params.uri, uri);
    assert_eq!(params.take_focus, Some(true));
    // `kr` is documented with `ar`; the entry starts at its first signature.
    let line = params.selection.unwrap().start.line as usize;
    assert!(
        page.lines().nth(line).unwrap().starts_with("// SinOsc.ar("),
        "line {line} of\n{page}"
    );
}

#[test]
fn opening_help_from_a_position_finds_the_word_there() {
    let mut h = Harness::start("help-position", &documented_library());
    let uri = h.open("Test.scd", "SinOsc.ar(440)");
    let result: Option<String> = h.request(
        "workspace/executeCommand",
        serde_json::json!({
            "command": "sclang.showHelp",
            "arguments": [{ "textDocument": { "uri": uri }, "position": { "line": 0, "character": 8 } }],
        }),
    );
    assert!(result.expect("a page").ends_with("Classes/SinOsc.scd"));
}

#[test]
fn no_page_is_said_rather_than_opened() {
    let mut h = Harness::start("help-missing", &documented_library());
    let id = h.send_request(
        "workspace/executeCommand",
        serde_json::json!({
            "command": "sclang.showHelp",
            "arguments": [{ "class": "Saw" }],
        }),
    );
    // The message goes out before the answer does.
    let message: ShowMessageParams =
        serde_json::from_value(h.await_notification("window/showMessage")).unwrap();
    assert_eq!(message.message, "No help page for Saw.");
    let response = h.await_response(id);
    assert_eq!(response.response_result.ok(), Some(serde_json::Value::Null));
}
