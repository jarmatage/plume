//! Syntax kinds for the Tcl concrete syntax tree.

/// Every token and node kind in the tree.
#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum SyntaxKind {
    // Tokens
    /// Spaces and tabs between words (any Tcl white space but a newline).
    WHITESPACE,
    /// A newline that ends a command.
    NEWLINE,
    /// A `;` that ends a command.
    SEMICOLON,
    /// A backslash-newline with the white space after it.
    CONTINUATION,
    /// A `#` comment, up to its newline.
    COMMENT,
    /// Literal text of a word, a list element or a string.
    TEXT,
    /// A backslash escape such as `\n` or `\u00e9`.
    ESCAPE,
    /// The `$` of a variable substitution.
    DOLLAR,
    /// The name after `$`, without braces or array index.
    VAR_NAME,
    /// `{`
    L_BRACE,
    /// `}`
    R_BRACE,
    /// `[`
    L_BRACKET,
    /// `]`
    R_BRACKET,
    /// `(`
    L_PAREN,
    /// `)`
    R_PAREN,
    /// `"`
    QUOTE,
    /// The `{*}` prefix of an expanded word.
    EXPAND,
    /// The uninterpreted interior of a braced word.
    BRACED_TEXT,
    /// A numeric literal in an expression.
    NUMBER,
    /// A function name, a boolean literal or another bare name in an
    /// expression.
    IDENT,
    /// An expression operator.
    OP,
    /// The `,` between function arguments in an expression.
    COMMA,
    /// Text the parser could not place; a syntax error covers it.
    ERROR,
    // Nodes
    /// A sequence of commands: a file, a `[...]` interior or a braced body.
    SCRIPT,
    /// One command: its words and the trivia between them.
    COMMAND,
    /// A word without delimiters.
    BARE_WORD,
    /// A `{...}` word.
    BRACED_WORD,
    /// A `"..."` word.
    QUOTED_WORD,
    /// A variable substitution: `$name`, `${name}` or `$name(index)`.
    VAR_SUBST,
    /// The `(index)` of an array variable substitution.
    ARRAY_INDEX,
    /// A `[...]` command substitution.
    CMD_SUBST,
    /// An expression: a braced word re-parsed as one.
    EXPR,
    /// A binary operation in an expression.
    BINARY_EXPR,
    /// A unary operation in an expression.
    UNARY_EXPR,
    /// A `cond ? a : b` operation in an expression.
    TERNARY_EXPR,
    /// A parenthesized expression.
    PAREN_EXPR,
    /// A function call in an expression: `name(args)`.
    FUNC_CALL,
    /// A list: a braced word re-parsed as one, or a braced element of one.
    LIST,
    /// The arms of a `switch`: alternating patterns and bodies.
    ARM_LIST,
    #[doc(hidden)]
    __LAST,
}

/// Every kind in declaration order, so that `KINDS[kind as usize] == kind`.
///
/// The length is tied to `__LAST`, so a variant added to [`SyntaxKind`]
/// without an entry here does not compile; the test `kind_from_raw_round_trips`
/// pins the order.
const KINDS: [SyntaxKind; SyntaxKind::__LAST as usize] = {
    use SyntaxKind::{
        ARM_LIST, ARRAY_INDEX, BARE_WORD, BINARY_EXPR, BRACED_TEXT, BRACED_WORD, CMD_SUBST, COMMA,
        COMMAND, COMMENT, CONTINUATION, DOLLAR, ERROR, ESCAPE, EXPAND, EXPR, FUNC_CALL, IDENT,
        L_BRACE, L_BRACKET, L_PAREN, LIST, NEWLINE, NUMBER, OP, PAREN_EXPR, QUOTE, QUOTED_WORD,
        R_BRACE, R_BRACKET, R_PAREN, SCRIPT, SEMICOLON, TERNARY_EXPR, TEXT, UNARY_EXPR, VAR_NAME,
        VAR_SUBST, WHITESPACE,
    };
    [
        // Tokens
        WHITESPACE,
        NEWLINE,
        SEMICOLON,
        CONTINUATION,
        COMMENT,
        TEXT,
        ESCAPE,
        DOLLAR,
        VAR_NAME,
        L_BRACE,
        R_BRACE,
        L_BRACKET,
        R_BRACKET,
        L_PAREN,
        R_PAREN,
        QUOTE,
        EXPAND,
        BRACED_TEXT,
        NUMBER,
        IDENT,
        OP,
        COMMA,
        ERROR,
        // Nodes
        SCRIPT,
        COMMAND,
        BARE_WORD,
        BRACED_WORD,
        QUOTED_WORD,
        VAR_SUBST,
        ARRAY_INDEX,
        CMD_SUBST,
        EXPR,
        BINARY_EXPR,
        UNARY_EXPR,
        TERNARY_EXPR,
        PAREN_EXPR,
        FUNC_CALL,
        LIST,
        ARM_LIST,
    ]
};

impl From<SyntaxKind> for rowan::SyntaxKind {
    fn from(kind: SyntaxKind) -> Self {
        rowan::SyntaxKind(kind as u16)
    }
}

/// The rowan `Language` for Tcl.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TclLanguage {}

impl rowan::Language for TclLanguage {
    type Kind = SyntaxKind;

    fn kind_from_raw(raw: rowan::SyntaxKind) -> SyntaxKind {
        assert!(raw.0 < SyntaxKind::__LAST as u16);
        KINDS[usize::from(raw.0)]
    }

    fn kind_to_raw(kind: SyntaxKind) -> rowan::SyntaxKind {
        kind.into()
    }
}

/// A node of the Tcl syntax tree.
pub type SyntaxNode = rowan::SyntaxNode<TclLanguage>;
/// A token of the Tcl syntax tree.
pub type SyntaxToken = rowan::SyntaxToken<TclLanguage>;
/// A node or a token of the Tcl syntax tree.
pub type SyntaxElement = rowan::SyntaxElement<TclLanguage>;
