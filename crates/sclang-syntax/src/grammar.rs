//! The grammar, transcribed from `lang/LangSource/Bison/lang11d`.
//!
//! Each function corresponds to a production or a small group of them, and
//! names them in its doc comment so the two can be read side by side. The
//! shape is recursive descent rather than LR, which is what lets error
//! recovery be placed deliberately — sclang's own parser has no `error`
//! productions at all and stops at the first syntax error.
//!
//! One thing makes SuperCollider unusually easy here: **there is no operator
//! precedence**. `lang11d:10` puts every binary operator on a single `%left`
//! level, so `1 + 2 * 3` is 9, not 7, and binary expressions are a flat
//! left-associative chain with no precedence climbing.

use crate::kind::SyntaxKind::{self, *};
use crate::parser::{CompletedMarker, Parser};

/// Tokens that can begin an expression. Used both to decide whether to parse
/// one and as a recovery target.
const EXPR_START: &[SyntaxKind] = &[
    Ident,
    // `name : NAME | WHILE` (lang11d:378)
    WhileKw,
    ClassName,
    Integer,
    Float,
    RadixInteger,
    HexInteger,
    Accidental,
    String,
    Symbol,
    Char,
    TrueKw,
    FalseKw,
    NilKw,
    PiKw,
    CurryArg,
    PrimitiveName,
    LParen,
    LBrace,
    LBracket,
    BeginClosedFunc,
    Hash,
    Tilde,
    Backtick,
    Caret,
    Minus,
    KeywordBinop,
];

/// `root : classes | classextensions | INTERPRET cmdlinecode`
///
/// A file is either class definitions or loose code, and the parser does not
/// need to be told which: a `ClassName {` or `+ ClassName {` at the top level
/// is a class, anything else is an expression.
/// Which of `root`'s alternatives is being parsed.
///
/// ```text
/// root : classes | classextensions | INTERPRET cmdlinecode
/// ```
///
/// sclang decides this before parsing — its lexer injects `INTERPRET` for code
/// that arrives to be interpreted rather than compiled as a class file — and
/// the two readings genuinely differ. `Routine { … }` is a class definition in
/// a `.sc` file and a call in a script, and nothing in the text says which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A `.sc` file: class definitions and extensions.
    ClassFile,
    /// A `.scd` file or anything else interpreted: `cmdlinecode`.
    Script,
}

impl Mode {
    /// The mode a file's name implies: `.sc` is a class file, anything else is
    /// interpreted.
    ///
    /// Takes a name rather than a path so that a URI works too — an unsaved
    /// buffer has a `untitled:Untitled-1` and no path at all. Every caller
    /// that decides a mode from a file name goes through here, because the two
    /// readings are not interchangeable: read as a class file, the `Routine
    /// { … }.play` at the top of a scratch buffer defines a class called
    /// `Routine`, and indexing that replaces the real one.
    pub fn for_file_name(name: &str) -> Mode {
        if name.ends_with(".sc") {
            Mode::ClassFile
        } else {
            Mode::Script
        }
    }
}

pub(crate) fn source_file(p: &mut Parser, mode: Mode) {
    let m = p.start();
    while !p.at_end() {
        if !p.progressing() {
            p.error_and_bump("parser stalled");
            continue;
        }
        if mode == Mode::ClassFile && at_class_def(p) {
            class_def(p);
        } else if mode == Mode::ClassFile && p.at(Plus) && p.nth(1) == ClassName {
            class_extension(p);
        } else if p.at(ArgKw) {
            // `cmdlinecode : argdecls1 funcvardecls1 funcbody` — a script may
            // declare arguments and variables before its body, with no block
            // around them at all.
            arg_decls(p);
        } else if p.at(VarKw) {
            var_decls(p);
        } else if p.at_any(EXPR_START) {
            expr_statement(p);
        } else {
            p.error_and_bump(format!("unexpected {:?} at top level", p.current()));
        }
    }
    m.complete(p, SourceFile);
}

/// A class definition starts with a class name followed by `{` or `:`, or by
/// the indexed form's `[ optname ]`. Anything else beginning with a class name
/// is an expression (`SinOsc.ar`).
///
/// The bracket needs looking through. `classdef` is
/// `classname '[' optname ']' superclass '{' … '}'`, where `optname` is at most
/// one identifier — so a `[` must be followed by `]` or by an identifier and
/// `]`, and then by the `:` or `{` that a class definition requires. Without
/// that check every literal collection at the start of a statement was read as
/// a class definition: `Set[1, 2, 3]`, `Bag["a"]`, `List[1, 2]` all begin
/// exactly like one.
fn at_class_def(p: &Parser) -> bool {
    if !p.at(ClassName) {
        return false;
    }
    match p.nth(1) {
        LBrace | Colon => true,
        LBracket => {
            // `Foo[]` or `Foo[name]`, then what follows the `]`.
            let after = match (p.nth(2), p.nth(3)) {
                (RBracket, next) => next,
                (Ident, RBracket) => p.nth(4),
                _ => return false,
            };
            matches!(after, LBrace | Colon)
        }
        _ => false,
    }
}

/// ```text
/// classdef : classname superclass '{' classvardecls methods '}'
///          | classname '[' optname ']' superclass '{' classvardecls methods '}'
/// ```
fn class_def(p: &mut Parser) {
    let m = p.start();
    p.expect(ClassName);

    // The indexed form: `Array[slot] : ArrayedCollection`.
    if p.at(LBracket) {
        let slot = p.start();
        p.bump();
        p.eat(Ident); // `optname` is optional
        p.expect(RBracket);
        slot.complete(p, IndexedSlot);
    }

    if p.at(Colon) {
        let sup = p.start();
        p.bump();
        p.expect(ClassName);
        sup.complete(p, SuperClass);
    }

    class_body(p);
    m.complete(p, ClassDef);
}

/// `classextension : '+' classname '{' methods '}'`
fn class_extension(p: &mut Parser) {
    let m = p.start();
    p.expect(Plus);
    p.expect(ClassName);
    class_body(p);
    m.complete(p, ClassExtension);
}

/// `'{' classvardecls methods '}'`, shared by definitions and extensions.
fn class_body(p: &mut Parser) {
    if !p.expect(LBrace) {
        return;
    }
    while !p.at_end() && !p.at(RBrace) {
        if !p.progressing() {
            p.error_and_bump("parser stalled in class body");
            continue;
        }
        match p.current() {
            ClassvarKw | VarKw | ConstKw => class_var_decl(p),
            _ if at_method_def(p) => method_def(p),
            _ => {
                p.error(format!("expected a member, found {:?}", p.current()));
                // Recover at the next member or the closing brace. A stray
                // `)` or `]` is neither, and the depth tracking will not step
                // over a closer at depth zero, so recovery can leave the
                // cursor exactly where it was — take that token here or the
                // loop reports the same error 256 times before its fuel runs
                // out and one of them finally moves.
                if !p.recover_until(&[ClassvarKw, VarKw, ConstKw, RBrace]) {
                    let stray = p.start();
                    p.bump();
                    stray.complete(p, ErrorNode);
                }
            }
        }
    }
    p.expect(RBrace);
}

/// A method definition is a name, or `*` and a name, followed by `{`. The name
/// may be an operator (`lang11d:107`, `binop '{' ...`), which is why `++ { }`
/// and `< { }` are legal.
fn at_method_def(p: &Parser) -> bool {
    fn is_method_name(k: SyntaxKind) -> bool {
        matches!(
            k,
            Ident
                | WhileKw
                | BinOp
                | Lt
                | Gt
                | Plus
                | Minus
                | Star
                | Pipe
                | Eq
                | ReadWriteVar
                | LeftArrow
        )
    }
    // `* { ... }` is an *instance* method named `*` (Float.sc, Symbol.sc),
    // not a class method with a missing name — so only treat a leading `*` as
    // the class-method marker when a name follows it.
    if p.current() == Star && p.nth(1) != LBrace {
        return is_method_name(p.nth(1)) && p.nth(2) == LBrace;
    }
    is_method_name(p.current()) && p.nth(1) == LBrace
}

/// ```text
/// methoddef : name  '{' argdecls funcvardecls primitive methbody '}'
///           | '*' name '{' ... '}'
///           | binop '{' ... '}'
///           | '*' binop '{' ... '}'
/// ```
fn method_def(p: &mut Parser) {
    let m = p.start();
    // Only a `*` with a name after it is the class-method marker; a bare
    // `* { ... }` is an instance method whose name is `*`.
    if p.at(Star) && p.nth(1) != LBrace {
        p.bump();
    }
    p.bump(); // the name, ordinary or operator
    if p.expect(LBrace) {
        function_body(p, &[RBrace]);
        p.expect(RBrace);
    }
    m.complete(p, MethodDef);
}

/// `classvardecl : CLASSVAR rwslotdeflist ';' | VAR ... | SC_CONST ...`
fn class_var_decl(p: &mut Parser) {
    let m = p.start();
    p.bump(); // classvar | var | const
    loop {
        if !p.progressing() {
            break;
        }
        slot_def(p);
        if !p.eat(Comma) {
            break;
        }
    }
    if !p.eat(Semicolon) {
        p.error("expected ';' after declaration");
        p.recover_until(&[Semicolon, ClassvarKw, VarKw, ConstKw, RBrace]);
        p.eat(Semicolon);
    }
    m.complete(p, ClassVarDecl);
}

/// `rwslotdef : rwspec name | rwspec name '=' slotliteral`
///
/// `rwspec` is the `<`, `>` or `<>` getter/setter marker.
fn slot_def(p: &mut Parser) {
    let m = p.start();
    if p.at_any(&[Lt, Gt, ReadWriteVar]) {
        let spec = p.start();
        p.bump();
        spec.complete(p, RwSpec);
    }
    if !p.eat(Ident) {
        p.error("expected a variable name");
        m.abandon(p);
        return;
    }
    if p.eat(Eq) {
        expr(p);
    }
    m.complete(p, SlotDef);
}

/// `argdecls funcvardecls primitive methbody` — the inside of any `{ }`.
fn function_body(p: &mut Parser, end: &[SyntaxKind]) {
    arg_decls(p);
    while p.at(VarKw) {
        if !p.progressing() {
            break;
        }
        var_decls(p);
    }
    // `primitive : | primname optsemi`
    if p.at(PrimitiveName) {
        let m = p.start();
        p.bump();
        p.eat(Semicolon);
        m.complete(p, Primitive);
    }
    expr_seq(p, end);
}

/// ```text
/// argdecls : | ARG vardeflist ';' | ARG vardeflist0 ELLIPSIS name ';'
///          | '|' slotdeflist '|' | '|' slotdeflist0 ELLIPSIS name '|'
/// ```
fn arg_decls(p: &mut Parser) {
    if p.at(ArgKw) {
        let m = p.start();
        p.bump();
        var_def_list(p, &[Semicolon]);
        if !p.eat(Semicolon) {
            p.error("expected ';' after argument list");
            p.recover_until(&[Semicolon, RBrace]);
            p.eat(Semicolon);
        }
        m.complete(p, ArgDecls);
    } else if p.at(Pipe) {
        let m = p.start();
        p.bump();
        var_def_list(p, &[Pipe]);
        if !p.eat(Pipe) {
            p.error("expected '|' to close argument list");
            p.recover_until(&[Pipe, RBrace]);
            p.eat(Pipe);
        }
        m.complete(p, ArgDecls);
    }
}

/// `slotdef : name optequal slotliteral` — `optequal` really is optional, so
/// `|range -1|` declares `range` with a default of `-1`.
///
/// Only a literal (optionally negated) counts, which is what keeps `|a b|`
/// reading as two argument names rather than a name and a default.
fn at_bare_default(p: &Parser) -> bool {
    let k = if p.current() == Minus {
        p.nth(1)
    } else {
        p.current()
    };
    matches!(
        k,
        Integer
            | Float
            | RadixInteger
            | HexInteger
            | Accidental
            | String
            | Symbol
            | Char
            | TrueKw
            | FalseKw
            | NilKw
            | PiKw
            | Hash
    )
}

/// `funcvardecl : VAR vardeflist ';'`
fn var_decls(p: &mut Parser) {
    let m = p.start();
    p.expect(VarKw);
    var_def_list(p, &[Semicolon]);
    if !p.eat(Semicolon) {
        p.error("expected ';' after variable declaration");
        p.recover_until(&[Semicolon, RBrace]);
        p.eat(Semicolon);
    }
    m.complete(p, VarDecls);
}

/// A comma-separated list of `name` or `name = default`, optionally ending
/// with `...rest`.
fn var_def_list(p: &mut Parser, terminators: &[SyntaxKind]) {
    loop {
        if !p.progressing() || p.at_end() || p.at_any(terminators) {
            break;
        }
        if p.at(Ellipsis) {
            let m = p.start();
            p.bump();
            p.expect(Ident);
            m.complete(p, RestArg);
            break;
        }
        let pipe_form = terminators.contains(&Pipe);
        let m = p.start();
        if !p.eat(Ident) {
            p.error("expected an argument name");
            m.abandon(p);
            p.recover_until(terminators);
            break;
        }
        // `slotdef : name | name optequal slotliteral | name optequal '(' exprseq ')'`
        // The `=` is optional, and a default may be parenthesised —
        // `arg dir, overwrite(true);` is the same as `overwrite = true`.
        if p.at(LParen) {
            p.bump();
            expr(p);
            p.expect(RParen);
        } else if p.eat(Eq) || (pipe_form && at_bare_default(p)) {
            // Inside `| ... |` a bare binary expression would swallow the
            // closing pipe, since `|` is also an operator. Take only a primary
            // there, which is how sclang's grammar scopes it too.
            if pipe_form {
                // `min = -90` is common, so a leading unary minus still has to
                // be taken even though a full binary expression cannot be.
                if p.at(Minus) {
                    let neg = p.start();
                    p.bump();
                    primary_expr(p);
                    neg.complete(p, UnaryExpr);
                } else {
                    primary_expr(p);
                }
            } else {
                expr(p);
            }
        }
        m.complete(p, VarDef);
        // `arg a ...rest;` has no comma before the ellipsis.
        if p.at(Ellipsis) {
            continue;
        }
        // `slotdeflist : slotdef | slotdeflist optcomma slotdef` — in the pipe
        // form the comma is optional, so `|a b|` is as valid as `|a, b|`.
        if !p.eat(Comma) && !(pipe_form && p.at(Ident)) {
            break;
        }
    }
}

/// `exprseq : exprn optsemi`, i.e. `;`-separated expressions.
fn expr_seq(p: &mut Parser, terminators: &[SyntaxKind]) {
    let m = p.start();
    while !p.at_end() && !p.at_any(terminators) {
        if !p.progressing() {
            p.error_and_bump("parser stalled in expression sequence");
            continue;
        }
        let before = p.current_range();
        expr_statement(p);
        // If nothing was consumed, force progress rather than spin.
        if p.current_range() == before && !p.at_end() {
            p.error_and_bump(format!("unexpected {:?}", p.current()));
        }
    }
    m.complete(p, ExprSeq);
}

/// One expression, plus its optional `;`. `^expr` is a return.
fn expr_statement(p: &mut Parser) {
    if p.at(Caret) {
        let m = p.start();
        p.bump();
        if expr(p).is_none() {
            p.error(format!(
                "expected an expression after '^', found {:?}",
                p.current()
            ));
        }
        p.eat(Semicolon);
        m.complete(p, ReturnStmt);
        return;
    }
    if !p.at_any(EXPR_START) {
        p.error_and_bump(format!("expected an expression, found {:?}", p.current()));
        return;
    }
    expr(p);
    p.eat(Semicolon);
}

/// ```text
/// expr : expr1 | expr binop2 adverb expr | name '=' expr | ...
/// ```
///
/// A flat left-associative chain, since every binary operator shares one
/// precedence level.
pub(crate) fn expr(p: &mut Parser) -> Option<CompletedMarker> {
    if !p.enter() {
        p.skip_too_deep();
        return None;
    }
    let result = binary_chain(p);
    p.leave();
    result
}

fn binary_chain(p: &mut Parser) -> Option<CompletedMarker> {
    let mut lhs = unary_expr(p)?;

    loop {
        if !p.progressing() {
            break;
        }
        match p.current() {
            // Assignment. `%right '='` in lang11d:9, so recurse on the right.
            Eq => {
                let m = lhs.precede(p);
                p.bump();
                expr(p);
                lhs = m.complete(p, AssignExpr);
            }
            // Any binary operator, with an optional adverb (`a +.x b`).
            k if is_binary_op(k) => {
                let m = lhs.precede(p);
                p.bump();
                adverb(p);
                if unary_expr(p).is_none() {
                    p.error("expected an expression after operator");
                }
                lhs = m.complete(p, BinaryExpr);
            }
            // `key: value` in argument position is handled by arg_list; at
            // expression level it is a binary selector call.
            //
            // `expr binop2 adverb expr`, and `binop2 : binop | keybinop` — so
            // the adverb is as available here as after any other operator.
            // `a foo: .x b` compiles.
            KeywordBinop => {
                let m = lhs.precede(p);
                p.bump();
                adverb(p);
                if unary_expr(p).is_none() {
                    p.error("expected an expression after selector");
                }
                lhs = m.complete(p, BinaryExpr);
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn is_binary_op(k: SyntaxKind) -> bool {
    matches!(
        k,
        BinOp | Plus | Minus | Star | Lt | Gt | Pipe | ReadWriteVar | LeftArrow
    )
}

/// `adverb : | '.' name | '.' integer | '.' '(' exprseq ')'` (`lang11d:1134`).
///
/// Only valid directly after a binary operator, which is why it lives here and
/// not in the postfix chain.
fn adverb(p: &mut Parser) {
    if !p.at(Dot) {
        return;
    }
    // `integer : INTEGER | '-' INTEGER %prec UMINUS`, so the adverb's numeric
    // form may be negative: `z +.-1 y` shifts the other way from `z +.1 y`.
    let negative_integer = p.nth(1) == Minus && p.nth(2) == Integer;
    if !matches!(p.nth(1), Ident | Integer | LParen) && !negative_integer {
        return;
    }
    let m = p.start();
    p.bump(); // '.'
    match p.current() {
        Ident | Integer => p.bump(),
        Minus => {
            p.bump();
            p.expect(Integer);
        }
        LParen => {
            p.bump();
            expr(p);
            p.expect(RParen);
        }
        _ => {}
    }
    m.complete(p, Adverb);
}

/// `'-' expr %prec UMINUS`, and `` '`' expr ``.
fn unary_expr(p: &mut Parser) -> Option<CompletedMarker> {
    if !p.enter() {
        p.skip_too_deep();
        return None;
    }
    let result = unary_or_postfix(p);
    p.leave();
    result
}

fn unary_or_postfix(p: &mut Parser) -> Option<CompletedMarker> {
    match p.current() {
        Minus => {
            let m = p.start();
            p.bump();
            unary_expr(p);
            Some(m.complete(p, UnaryExpr))
        }
        Backtick => {
            let m = p.start();
            p.bump();
            unary_expr(p);
            Some(m.complete(p, RefExpr))
        }
        _ => postfix_expr(p),
    }
}

/// A primary expression followed by any number of `.name(...)`, `[i]`, `(...)`
/// or trailing blocks.
/// Whether an expression may be followed by a parenthesised argument list.
///
/// `name '(' … ')'` and `classname '(' … ')'` are the only call forms in
/// `lang11d` whose callee is not reached through a `.`.
fn takes_arguments(kind: SyntaxKind) -> bool {
    matches!(kind, NameRef | ClassRef)
}

/// Whether an expression may be followed by a trailing `{ }` block.
///
/// The same callees, plus a call that already has one: the grammar puts the
/// `blocklist` on the whole production, so `if(a) { } { }` attaches both blocks
/// to the call rather than to `if`.
fn takes_block(kind: SyntaxKind) -> bool {
    matches!(kind, NameRef | ClassRef | CallExpr | MethodCall)
}

fn postfix_expr(p: &mut Parser) -> Option<CompletedMarker> {
    let mut expr = primary_expr(p)?;
    loop {
        if !p.progressing() {
            break;
        }
        match p.current() {
            // `.name`, `.name(args)`, or `.[i]`
            Dot => {
                let m = expr.precede(p);
                p.bump();
                if p.at(LBracket) {
                    p.bump();
                    index_args(p);
                    p.expect(RBracket);
                    expr = m.complete(p, DotIndexExpr);
                } else if p.at(LParen) {
                    // `f.(args)` is shorthand for `f.value(args)`.
                    arg_list(p);
                    expr = m.complete(p, MethodCall);
                } else {
                    if !p.eat(Ident) && !p.eat(WhileKw) {
                        p.error("expected a method name after '.'");
                    }
                    if p.at(LParen) || p.at(LBrace) {
                        arg_list(p);
                    }
                    expr = m.complete(p, MethodCall);
                }
            }
            // `foo(args)`. `lang11d` has no `expr '(' arglist ')'` production:
            // a call's callee is a `name` or a `classname`, never an arbitrary
            // expression. Allowing it here merged two adjacent top-level
            // blocks — `( … )` then `( … )` on the next line — into a single
            // call, which is exactly what sclang rejects with "unexpected '('".
            //
            // The one form the grammar does allow, `'(' binop2 ')' '(' … ')'`,
            // is not parsed here anyway: `(+)` does not get past `paren_expr`.
            LParen if takes_arguments(expr.kind()) => {
                let m = expr.precede(p);
                arg_list(p);
                expr = m.complete(p, CallExpr);
            }
            // `foo { }`, and the trailing blocks that follow a call —
            // `if(a) { } { }`, where the grammar attaches a `blocklist` to the
            // whole `name '(' … ')'` production rather than to the name.
            LBrace | BeginClosedFunc if takes_block(expr.kind()) => {
                let m = expr.precede(p);
                arg_list(p);
                expr = m.complete(p, CallExpr);
            }
            // `a[i]`, and the subrange forms `a[i..j]`, `a[i..]`, `a[..j]`.
            LBracket => {
                let m = expr.precede(p);
                p.bump();
                // `msgsend : classname '[' arrayelems ']'` is a typed
                // collection literal, and `arrayelems` is not `arglist1`: it
                // takes `key: value` pairs and has no `..` form. So
                // `Set[0: 1]` is valid where `a[0: 1]` is not, and `Set[1..3]`
                // is not where `a[1..3]` is — exactly the opposite pair, and
                // sclang agrees on all four.
                if expr.kind() == ClassRef {
                    array_elems(p);
                } else {
                    index_args(p);
                }
                if !p.eat(RBracket) {
                    p.error("expected ']'");
                    p.recover_until(&[RBracket, Semicolon, RBrace]);
                    p.eat(RBracket);
                }
                expr = m.complete(p, IndexExpr);
            }
            _ => break,
        }
    }
    Some(expr)
}

/// `'(' arglist1 optkeyarglist ')'` and/or one or more trailing blocks.
fn arg_list(p: &mut Parser) {
    let m = p.start();
    if p.at(LParen) {
        p.bump();
        arg_list_items(p, RParen);
        if !p.eat(RParen) {
            p.error("expected ')'");
            p.recover_until(&[RParen, Semicolon, RBrace]);
            p.eat(RParen);
        }
    }
    // `SomeClass { }` and `foo(1) { } { }` are both legal.
    while p.at(LBrace) || p.at(BeginClosedFunc) {
        if !p.progressing() {
            break;
        }
        function_block(p);
    }
    m.complete(p, ArgList);
}

/// The inside of `[ ... ]` in an index position.
///
/// ```text
/// valrangex1 : expr1 '[' arglist1 DOTDOT ']'
///            | expr1 '[' DOTDOT exprseq ']'
///            | expr1 '[' arglist1 DOTDOT exprseq ']'
/// ```
///
/// So `a[1..]`, `a[..2]` and `a[1..2]` are all subranges, and anything without
/// a `..` is an ordinary index list.
fn index_args(p: &mut Parser) {
    // `a[..n]`
    if p.at(DotDot) {
        let m = p.start();
        p.bump();
        if p.at_any(EXPR_START) {
            expr(p);
        }
        m.complete(p, IndexRange);
        return;
    }
    if p.at(RBracket) {
        return;
    }

    let m = p.start();
    arg_list_items_until(p, &[RBracket, DotDot]);
    if p.at(DotDot) {
        p.bump();
        // `a[1..]` has no upper bound.
        if p.at_any(EXPR_START) {
            expr(p);
        }
        m.complete(p, IndexRange);
    } else {
        m.abandon(p);
    }
}

/// Comma-separated arguments, stopping at any of `terminators`.
/// ```text
/// exprseq : exprn optsemi
/// exprn   : expr | exprn ';' expr
/// ```
///
/// Several expressions separated by `;`, of which the last is the value. An
/// argument is an `exprseq`, which is why `max(b = a * 2; b + 5, 10)` is a
/// two-argument call rather than a syntax error.
fn expr_n(p: &mut Parser) {
    expr(p);
    // `optsemi` allows a trailing `;`, so only continue when something that
    // can start an expression actually follows it.
    while p.at(Semicolon) && EXPR_START.contains(&p.nth(1)) {
        p.bump();
        expr(p);
    }
}

/// ```text
/// arrayelems1 : exprseq
///             | exprseq ':' exprseq
///             | keybinop exprseq
///             | arrayelems1 ',' …
/// ```
///
/// Array literals take key/value pairs in two spellings. `name:` is one token
/// and is shared with argument lists; the general form lets the key be any
/// expression, which is how `#[freq, sustain]: Ptuple(…)` names a pair of keys
/// at once.
fn array_elems(p: &mut Parser) {
    while !p.at_end() && !p.at(RBracket) {
        if !p.progressing() {
            break;
        }

        if p.at(KeywordBinop) {
            let m = p.start();
            p.bump();
            expr_n(p);
            m.complete(p, KeywordArg);
        } else if p.at(Star) {
            let m = p.start();
            p.bump();
            expr_n(p);
            m.complete(p, SplatArg);
        } else if p.at_any(EXPR_START) {
            let m = p.start();
            expr_n(p);
            if p.eat(Colon) {
                expr_n(p);
                m.complete(p, KeywordArg);
            } else {
                m.abandon(p);
            }
        } else {
            p.error(format!("unexpected {:?} in array literal", p.current()));
            p.recover_until(&[RBracket, Comma]);
            if !p.at(Comma) {
                break;
            }
        }

        // `arrayelems1 : exprseq` and `exprseq : exprn optsemi`, so an element
        // may end with a `;`. [`expr_n`] takes one only when another
        // expression follows it, which leaves the trailing case — and that is
        // not a curiosity: `ScIDE.sc` in the stock class library ends an array
        // element with one, so six of its lines did not parse. Argument lists
        // and event literals already do this.
        p.eat(Semicolon);

        if !p.eat(Comma) {
            break;
        }
    }
}

fn arg_list_items_until(p: &mut Parser, terminators: &[SyntaxKind]) {
    while !p.at_end() && !p.at_any(terminators) {
        if !p.progressing() {
            break;
        }
        if p.at(Star) {
            let m = p.start();
            p.bump();
            expr(p);
            m.complete(p, SplatArg);
        } else if p.at(KeywordBinop) {
            let m = p.start();
            p.bump();
            expr(p);
            m.complete(p, KeywordArg);
        } else if p.at_any(EXPR_START) {
            expr(p);
        } else {
            p.error(format!("unexpected {:?} in index", p.current()));
            p.recover_until(terminators);
            break;
        }
        if !p.eat(Comma) {
            break;
        }
    }
}

/// Comma-separated arguments, each optionally `key: value`.
///
/// `arglist1 : exprseq | arglist1 ',' exprseq`, and an `exprseq` may contain
/// `;` — so each argument is an [`expr_n`] rather than a single expression.
fn arg_list_items(p: &mut Parser, terminator: SyntaxKind) {
    while !p.at_end() && !p.at(terminator) {
        if !p.progressing() {
            break;
        }
        if p.at(KeywordBinop) {
            let m = p.start();
            p.bump();
            expr_n(p);
            m.complete(p, KeywordArg);
        } else if p.at(Star) {
            // `arglistv1 : '*' exprseq` — array expansion, as in `f(*args)`.
            let m = p.start();
            p.bump();
            expr_n(p);
            m.complete(p, SplatArg);
        } else if p.at_any(EXPR_START) {
            expr_n(p);
        } else {
            p.error(format!("unexpected {:?} in argument list", p.current()));
            p.recover_until(&[Comma, terminator]);
        }
        // A trailing `;` shows up inside call parentheses in real code.
        p.eat(Semicolon);
        if !p.eat(Comma) {
            break;
        }
    }
}

/// `block : '{' argdecls funcvardecls funcbody '}'`, and the `#{ }` closed
/// form.
/// ```text
/// valrange3 : DOTDOT exprseq
///           | exprseq DOTDOT
///           | exprseq DOTDOT exprseq
///           | exprseq ',' exprseq DOTDOT
///           | exprseq ',' exprseq DOTDOT exprseq
/// ```
///
/// The contents of a series, with every bound optional. The comma form carries
/// the second element rather than a step: `(1, 3 .. 9)` counts in twos.
fn val_range(p: &mut Parser) {
    if p.at(DotDot) {
        p.bump();
        if p.at_any(EXPR_START) {
            expr(p);
        }
        return;
    }

    expr(p);
    if p.eat(Comma) {
        expr(p);
    }
    if p.eat(DotDot) && p.at_any(EXPR_START) {
        expr(p);
    }
}

fn function_block(p: &mut Parser) -> CompletedMarker {
    let m = p.start();
    p.bump(); // '{' or '#{'

    // ```text
    // generator : '{' ':' exprseq ',' qual '}'
    //           | '{' ';' exprseq ',' qual '}'
    // ```
    //
    // A list comprehension. The `:` form collects into an Array and the `;`
    // form yields a Routine; they differ in nothing else, and neither can be
    // confused with a function body, which cannot begin with either token.
    if p.at(Colon) || p.at(Semicolon) {
        p.bump();
        expr_seq(p, &[Comma, RBrace]);
        while p.eat(Comma) {
            if !p.progressing() {
                break;
            }
            qualifier(p);
        }
        p.expect(RBrace);
        return m.complete(p, Generator);
    }

    function_body(p, &[RBrace]);
    p.expect(RBrace);
    m.complete(p, FunctionBlock)
}

/// ```text
/// qual : name LEFTARROW exprseq nextqual
///      | name name LEFTARROW exprseq nextqual
///      | VAR name '=' exprseq nextqual
///      | exprseq nextqual
///      | ':' ':' exprseq nextqual
///      | ':' WHILE exprseq nextqual
/// ```
///
/// One clause of a list comprehension: a generator (`x <- xs`), a binding, a
/// guard, or one of the two `:`-led forms — `::` for a side effect and
/// `:while` for early termination.
fn qualifier(p: &mut Parser) {
    let m = p.start();

    if p.at(VarKw) {
        p.bump();
        p.expect(Ident);
        if p.eat(Eq) {
            expr(p);
        }
        m.complete(p, Qualifier);
        return;
    }

    if p.at(Colon) {
        p.bump();
        // `::` or `:while`, then the expression either takes.
        if !p.eat(Colon) {
            p.expect(WhileKw);
        }
        expr(p);
        m.complete(p, Qualifier);
        return;
    }

    // `name <- xs` and `name name <- xs`, the second naming the index. A bare
    // expression is a guard, and is the fallback.
    if p.at(Ident) && (p.nth(1) == LeftArrow || (p.nth(1) == Ident && p.nth(2) == LeftArrow)) {
        p.bump();
        p.eat(Ident);
        p.expect(LeftArrow);
        expr(p);
        m.complete(p, Qualifier);
        return;
    }

    expr(p);
    m.complete(p, Qualifier);
}

/// Literals, names, and the bracketed forms.
fn primary_expr(p: &mut Parser) -> Option<CompletedMarker> {
    let kind = p.current();
    let done = match kind {
        Integer | Float | RadixInteger | HexInteger | Accidental | String | Symbol | Char
        | TrueKw | FalseKw | NilKw | PiKw => {
            let m = p.start();
            p.bump();
            // Adjacent string literals concatenate; the lexer emits one token
            // per segment, so the join happens here.
            if kind == String {
                while p.at(String) {
                    if !p.progressing() {
                        break;
                    }
                    p.bump();
                }
            }
            // `floatp : floatr pie | integer pie | pie` — `0.5pi` and `2pi`
            // are single literals, lexed as two tokens.
            if matches!(kind, Integer | Float | RadixInteger | HexInteger) {
                p.eat(PiKw);
            }
            m.complete(p, Literal)
        }
        // `name : NAME | WHILE` — `while` is only a distinct token for the
        // generator syntax; everywhere else it is an ordinary identifier.
        Ident | WhileKw => {
            let m = p.start();
            p.bump();
            m.complete(p, NameRef)
        }
        ClassName => {
            let m = p.start();
            p.bump();
            m.complete(p, ClassRef)
        }
        CurryArg | PrimitiveName => {
            let m = p.start();
            p.bump();
            m.complete(p, NameRef)
        }
        // `~name`
        Tilde => {
            let m = p.start();
            p.bump();
            if !p.eat(Ident) {
                p.error("expected a name after '~'");
            }
            m.complete(p, EnvVarRef)
        }
        LBrace | BeginClosedFunc => function_block(p),
        LParen => paren_or_series(p),
        LBracket => collection(p),
        // `#[1, 2]` literal array, or `#a, b = c` destructuring.
        //
        // `listlit : '#' '[' literallistc ']' | '#' classname '[' … ']'`, so
        // the array may name the class to build: `#Set[1, 2]`.
        Hash => {
            let literal_list =
                p.nth(1) == LBracket || (p.nth(1) == ClassName && p.nth(2) == LBracket);
            if literal_list {
                let m = p.start();
                p.bump(); // '#'
                p.eat(ClassName);
                p.bump(); // '['
                arg_list_items(p, RBracket);
                p.expect(RBracket);
                m.complete(p, LiteralList)
            } else {
                multi_assign(p)
            }
        }
        _ => return None,
    };
    Some(done)
}

/// `'#' mavars '=' expr` — destructuring assignment.
fn multi_assign(p: &mut Parser) -> CompletedMarker {
    let m = p.start();
    p.bump(); // '#'
    let targets = p.start();
    loop {
        if !p.progressing() {
            break;
        }
        if p.at(Ellipsis) {
            p.bump();
            p.expect(Ident);
            break;
        }
        if !p.eat(Ident) {
            p.error("expected a name in destructuring assignment");
            break;
        }
        // `#a ...rest = x` — no comma before the rest element.
        if p.at(Ellipsis) {
            continue;
        }
        if !p.eat(Comma) {
            break;
        }
    }
    targets.complete(p, MultiAssignTargets);
    p.expect(Eq);
    expr(p);
    m.complete(p, MultiAssignExpr)
}

/// `( ... )` is a parenthesised expression, an arithmetic series, or an event
/// literal, distinguished by what is inside.
fn paren_or_series(p: &mut Parser) -> CompletedMarker {
    let m = p.start();
    p.bump(); // '('

    // ```text
    // cmdlinecode : '(' argdecls1 funcvardecls1 funcbody ')'
    //             | '(' argdecls1 funcbody ')'
    //             | '(' funcvardecls1 funcbody ')'
    // ```
    //
    // A block that declares its own variables, which is how most of a `.scd`
    // file is written. Nothing else parenthesised can begin with `var`, `arg`
    // or `|`, so one token of lookahead settles it — `|` in particular cannot
    // be a binary operator here, having nothing on its left.
    if p.at_any(&[VarKw, ArgKw, Pipe]) {
        function_body(p, &[RParen]);
        p.expect(RParen);
        return m.complete(p, ParenExpr);
    }

    // `(..n)` — a series with no lower bound.
    if p.at(DotDot) {
        p.bump();
        expr(p);
        p.expect(RParen);
        return m.complete(p, ArithSeries);
    }

    // `'(' ':' valrange3 ')'` — the lazy form, `(:2..5)`, which yields a
    // Routine where `(2..5)` yields an Array. Same range shapes either way.
    if p.at(Colon) {
        p.bump();
        val_range(p);
        p.expect(RParen);
        return m.complete(p, ArithSeries);
    }

    // `(key: value, ...)` — an event literal.
    if p.at(KeywordBinop) {
        while !p.at_end() && !p.at(RParen) {
            if !p.progressing() {
                break;
            }
            if p.at(KeywordBinop) {
                let kv = p.start();
                p.bump();
                expr(p);
                p.eat(Semicolon);
                kv.complete(p, KeywordArg);
            } else if p.at_any(EXPR_START) {
                // `dictslotdef : exprseq ':' exprseq` — the key may be any
                // expression, as in `(0: 0, 1: 1)`.
                let kv = p.start();
                expr(p);
                if p.eat(Colon) {
                    expr(p);
                    // `exprseq : exprn optsemi` — the value may end with `;`.
                    p.eat(Semicolon);
                    kv.complete(p, KeywordArg);
                } else {
                    kv.abandon(p);
                }
            } else {
                p.error(format!("unexpected {:?} in event literal", p.current()));
                p.recover_until(&[Comma, RParen]);
            }
            if !p.eat(Comma) {
                break;
            }
        }
        p.expect(RParen);
        return m.complete(p, EventLiteral);
    }

    if p.at(RParen) {
        p.bump();
        return m.complete(p, ParenExpr);
    }

    let first = expr(p);

    // `(a, b .. c)` — the step form.
    if p.at(Comma) {
        p.bump();
        expr(p);
        if p.eat(DotDot) {
            if p.at_any(EXPR_START) {
                expr(p);
            }
            p.expect(RParen);
            return m.complete(p, ArithSeries);
        }
        // Not a series after all: a parenthesised sequence.
        while p.eat(Comma) {
            if !p.progressing() {
                break;
            }
            expr(p);
        }
        p.expect(RParen);
        return m.complete(p, ParenExpr);
    }

    // `(0: 0, ...)` — an event literal whose first key is not an identifier.
    if p.at(Colon) {
        // The key was parsed before we knew it was one, so wrap it and the
        // value together retroactively.
        if let Some(key) = first {
            let kv = key.precede(p);
            p.bump();
            expr(p);
            // `exprseq : exprn optsemi` — the value may end with `;`.
            p.eat(Semicolon);
            kv.complete(p, KeywordArg);
        } else {
            p.bump();
            expr(p);
            p.eat(Semicolon);
        }
        while p.eat(Comma) {
            if !p.progressing() {
                break;
            }
            if p.at(KeywordBinop) {
                let kv = p.start();
                p.bump();
                expr(p);
                p.eat(Semicolon);
                kv.complete(p, KeywordArg);
            } else if p.at_any(EXPR_START) {
                let kv = p.start();
                expr(p);
                if p.eat(Colon) {
                    expr(p);
                    // `exprseq : exprn optsemi` — the value may end with `;`.
                    p.eat(Semicolon);
                    kv.complete(p, KeywordArg);
                } else {
                    kv.abandon(p);
                }
            } else {
                break;
            }
        }
        p.expect(RParen);
        return m.complete(p, EventLiteral);
    }

    // `(a .. b)`
    if p.eat(DotDot) {
        if p.at_any(EXPR_START) {
            expr(p);
        }
        p.expect(RParen);
        return m.complete(p, ArithSeries);
    }

    // A plain parenthesised expression, possibly a `;`-separated block.
    while p.at(Semicolon) {
        if !p.progressing() {
            break;
        }
        p.bump();
        if p.at_any(EXPR_START) {
            expr(p);
        }
    }
    if !p.eat(RParen) {
        p.error("expected ')'");
        p.recover_until(&[RParen, Semicolon, RBrace]);
        p.eat(RParen);
    }
    m.complete(p, ParenExpr)
}

/// `[a, b, c]`. A preceding class name (`Set[...]`) is handled by the postfix
/// chain, which sees it as an index on a class reference.
fn collection(p: &mut Parser) -> CompletedMarker {
    let m = p.start();
    p.bump(); // '['
    array_elems(p);
    if !p.eat(RBracket) {
        p.error("expected ']'");
        p.recover_until(&[RBracket, Semicolon, RBrace]);
        p.eat(RBracket);
    }
    m.complete(p, Collection)
}
