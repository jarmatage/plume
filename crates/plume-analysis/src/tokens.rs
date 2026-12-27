//! The names of a file by what plume resolves each to, and its comments: what
//! an editor colours them by. A name plume doesn't resolve has no token, so
//! the editor's grammar keeps it.

use std::collections::{HashMap, HashSet};

use plume_signatures::{ArgType, Role, VarAccess};
use plume_syntax::{
    Dialect, SyntaxKind, SyntaxNode, TextRange, TextSize, command_words, word_shape,
};

use crate::build::class_key;
use crate::model::{CommandId, ScopeId, Target, VarEventKind, value_at};
use crate::navigate::{Facts, Navigation, Reachable, Unreached};

/// The commands that steer control or make names.
const KEYWORDS: &[&str] = &[
    "break",
    "catch",
    "constructor",
    "continue",
    "destructor",
    "error",
    "export",
    "filter",
    "for",
    "foreach",
    "forward",
    "global",
    "if",
    "lmap",
    "method",
    "mixin",
    "namespace",
    "next",
    "nextto",
    "oo::class",
    "oo::define",
    "oo::objdefine",
    "proc",
    "return",
    "superclass",
    "switch",
    "tailcall",
    "throw",
    "try",
    "unexport",
    "uplevel",
    "upvar",
    "variable",
    "while",
];

/// What a token is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// A namespace name, or the qualifiers of a name.
    Namespace,
    /// A `TclOO` class.
    Class,
    /// A parameter of a proc, method or lambda.
    Parameter,
    /// A variable, or a command made by `create`.
    Variable,
    /// An option of a command.
    Property,
    /// A proc or command.
    Function,
    /// A method, or a subcommand.
    Method,
    /// A command or clause word that steers control or makes names.
    Keyword,
    /// A comment.
    Comment,
}

/// A name or comment of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// Where it is; no token crosses a line end.
    pub range: TextRange,
    /// What it is.
    pub kind: TokenKind,
    /// [`Token::DEFINITION`] and the other bits.
    pub modifiers: u32,
}

impl Token {
    /// The token defines the name.
    pub const DEFINITION: u32 = 1;
    /// The token changes the variable.
    pub const MODIFICATION: u32 = 2;
    /// The name is a bundled or signature file's.
    pub const DEFAULT_LIBRARY: u32 = 4;
}

/// How a command word 0 that is no bundled command was resolved.
#[derive(Clone, Copy)]
enum Called {
    Proc,
    Class,
    Object,
    Nothing,
}

/// The walk over one model.
struct Walk<'a, 'n> {
    navigation: &'a Navigation<'n>,
    facts: Facts<'a>,
    /// The file's text.
    text: String,
    /// What each command name in each namespace calls.
    called: HashMap<(String, String), Called>,
    reachable: Reachable,
    out: Vec<Token>,
}

impl Walk<'_, '_> {
    fn push(&mut self, range: TextRange, kind: TokenKind, modifiers: u32) {
        self.out.push(Token {
            range,
            kind,
            modifiers,
        });
    }

    /// A token for `name` as written in the word or substitution at `word`,
    /// its namespace qualifiers as a token of their own. Nothing when the
    /// word doesn't spell the name.
    fn name(&mut self, word: TextRange, name: &str, kind: TokenKind, modifiers: u32) {
        let Some(range) = spelled(&self.text, word, name) else {
            return;
        };
        let tail = name.rfind("::").map_or(0, |at| at + 2);
        let split = range.start() + TextSize::of(&name[..tail]);
        if tail > 0 {
            self.push(
                TextRange::new(range.start(), split),
                TokenKind::Namespace,
                0,
            );
        }
        if split < range.end() {
            self.push(TextRange::new(split, range.end()), kind, modifiers);
        }
    }

    /// The names that definitions give: procs, classes, methods, namespaces
    /// and class variables.
    fn definitions(&mut self) {
        let model = self.navigation.model;
        for p in &model.procs {
            let word = model.commands.get(p.command).and_then(|c| c.words.get(1));
            if let (Some(word), Some(name)) = (word, p.name.as_deref()) {
                self.name(
                    word.text_range(),
                    name,
                    TokenKind::Function,
                    Token::DEFINITION,
                );
            }
        }
        for c in &model.commands {
            if c.path == ["namespace", "eval"]
                && let (Some(word), Some(name)) = (c.words.get(2), value_at(&c.shapes, 2))
                && let Some(range) = spelled(&self.text, word.text_range(), name)
            {
                self.push(range, TokenKind::Namespace, Token::DEFINITION);
            }
        }
        for class in &model.classes {
            for &range in &class.created_at {
                let written = written(&self.text, range);
                self.name(range, &written, TokenKind::Class, Token::DEFINITION);
            }
            for (name, range) in &class.variable_words {
                self.name(*range, name, TokenKind::Variable, Token::DEFINITION);
            }
        }
        let methods = model.classes.iter().flat_map(|c| &c.methods);
        let of_objects = model.object_methods.iter().flat_map(|o| &o.methods);
        for m in methods.chain(of_objects) {
            if let Some(range) = spelled(&self.text, m.word, &m.name) {
                self.push(range, TokenKind::Method, Token::DEFINITION);
            }
        }
    }

    /// What a call of `name` in `namespace` runs, when no bundled command
    /// has the name.
    fn called(&mut self, namespace: &str, name: &str) -> Called {
        let key = (namespace.to_owned(), name.to_owned());
        if let Some(&called) = self.called.get(&key) {
            return called;
        }
        let facts = &self.facts;
        let object = || {
            class_key(namespace, name)
                .is_some_and(|key| !facts.classes().object_classes(&key).is_empty())
        };
        let elsewhere = || {
            facts.workspace.is_some_and(|(workspace, _)| {
                !workspace
                    .own_procs_named(facts.table(), namespace, name)
                    .is_empty()
            })
        };
        let called = if !facts.table().definitions(namespace, name).is_empty() {
            Called::Proc
        } else if facts.classes().class(namespace, name).is_some() {
            Called::Class
        } else if object() {
            Called::Object
        } else if elsewhere() {
            Called::Proc
        } else {
            Called::Nothing
        };
        self.called.insert(key, called);
        called
    }

    /// Word 0 of a call: `bundled` when a signature binds it.
    fn command_word(&mut self, word: TextRange, namespace: &str, name: &str, bundled: bool) {
        if bundled {
            let bare = name.strip_prefix("::").unwrap_or(name);
            if KEYWORDS.contains(&bare) {
                if let Some(range) = spelled(&self.text, word, name) {
                    self.push(range, TokenKind::Keyword, 0);
                }
            } else {
                self.name(word, name, TokenKind::Function, Token::DEFAULT_LIBRARY);
            }
            return;
        }
        match self.called(namespace, name) {
            Called::Proc => self.name(word, name, TokenKind::Function, 0),
            Called::Class => self.name(word, name, TokenKind::Class, 0),
            Called::Object => self.name(word, name, TokenKind::Variable, 0),
            Called::Nothing => {}
        }
    }

    /// The words of command `id` of the model.
    fn command(&mut self, id: CommandId) {
        let navigation = self.navigation;
        let c = &navigation.model.commands[id];
        let Some(first) = c.words.first() else {
            return;
        };
        if let Some(name) = c.name.as_deref() {
            let bundled = c.target == Target::Signature;
            if matches!(c.target, Target::Proc(_)) {
                self.name(first.text_range(), name, TokenKind::Function, 0);
            } else {
                self.command_word(first.text_range(), &c.namespace, name, bundled);
            }
        }
        let mut from = 1;
        if let (Some(word), Some(method)) = (c.words.get(1), value_at(&c.shapes, 1))
            && let Some(range) = spelled(&self.text, word.text_range(), method)
        {
            if navigation.names_method(&self.facts, id, &mut self.reachable) {
                self.push(range, TokenKind::Method, 0);
                from = 2;
            } else if c.target == Target::Unknown
                && matches!(method, "new" | "create" | "destroy")
                && c.name.as_deref().is_some_and(|name| {
                    matches!(
                        self.called(&c.namespace, name),
                        Called::Class | Called::Object
                    )
                })
            {
                self.push(range, TokenKind::Method, Token::DEFAULT_LIBRARY);
                from = 2;
            }
        }
        for (i, word) in c.words.iter().enumerate().skip(from) {
            let role = c.binding.as_ref().and_then(|b| b.roles.get(i));
            let (kind, modifiers) = match role {
                Some(Role::Subcommand) => (TokenKind::Method, Token::DEFAULT_LIBRARY),
                Some(Role::Option) => (TokenKind::Property, 0),
                Some(Role::Keyword) => (TokenKind::Keyword, 0),
                _ => continue,
            };
            if let Some(value) = value_at(&c.shapes, i)
                && let Some(range) = spelled(&self.text, word.text_range(), value)
            {
                self.push(range, kind, modifiers);
            }
        }
        self.class_words(id);
        self.object_word(id);
    }

    /// `NAME` of `C create NAME`, which makes the command `NAME`.
    fn object_word(&mut self, id: CommandId) {
        let c = &self.navigation.model.commands[id];
        if c.target == Target::Unknown
            && value_at(&c.shapes, 1) == Some("create")
            && let (Some(class), Some(word), Some(name)) =
                (c.name.as_deref(), c.words.get(2), value_at(&c.shapes, 2))
            && matches!(self.called(&c.namespace, class), Called::Class)
        {
            self.name(
                word.text_range(),
                name,
                TokenKind::Variable,
                Token::DEFINITION,
            );
        }
    }

    /// The words of command `id` that name a class.
    fn class_words(&mut self, id: CommandId) {
        let c = &self.navigation.model.commands[id];
        let Some(name) = c.name.as_deref() else {
            return;
        };
        let name = name.strip_prefix("::").unwrap_or(name);
        let words = match (c.dialect, name) {
            (Dialect::Tcl, "oo::define") => {
                if matches!(value_at(&c.shapes, 2), Some("superclass" | "mixin")) {
                    (1..c.words.len()).filter(|&i| i != 2).collect()
                } else {
                    vec![1]
                }
            }
            (Dialect::Tcl, "nextto") => vec![1],
            (Dialect::OoDefine, "superclass" | "mixin") => (1..c.words.len()).collect(),
            _ => return,
        };
        for i in words {
            if let (Some(word), Some(written)) = (c.words.get(i), value_at(&c.shapes, i))
                && self.facts.classes().class(&c.namespace, written).is_some()
            {
                self.name(word.text_range(), written, TokenKind::Class, 0);
            }
        }
    }

    /// The words of the commands of the scripts plume guesses at.
    fn possible_commands(&mut self) {
        let model = self.navigation.model;
        for c in &model.possible_commands {
            let (Some(first), Some(name)) = (c.words.first(), value_at(&c.shapes, 0)) else {
                continue;
            };
            let Some(parsed) = first.parent().map(|n| n.text_range().start()) else {
                continue;
            };
            let place = |word: &SyntaxNode| word.text_range() - parsed + c.range.start();
            let namespace = model
                .commands
                .get(c.holder)
                .map_or("", |holder| holder.namespace.as_str());
            self.command_word(place(first), namespace, name, !c.path.is_empty());
            for i in 1..c.path.len() {
                if let (Some(word), Some(value)) = (c.words.get(i), value_at(&c.shapes, i)) {
                    self.name(
                        place(word),
                        value,
                        TokenKind::Method,
                        Token::DEFAULT_LIBRARY,
                    );
                }
            }
        }
    }

    /// The names of variables, by the events of the model.
    fn variables(&mut self) {
        let model = self.navigation.model;
        let params: HashSet<(ScopeId, &str)> = model
            .events
            .iter()
            .filter(|e| e.kind == VarEventKind::Param)
            .map(|e| (e.scope, e.name.as_str()))
            .collect();
        for e in &model.events {
            if e.range.is_empty() {
                continue;
            }
            // A bare word of a command plume can't see into may be data.
            if e.guessed
                && matches!(e.kind, VarEventKind::PossibleWrite | VarEventKind::Mention)
                && !self.text[usize::from(e.range.start())..].starts_with('$')
            {
                continue;
            }
            let kind = if params.contains(&(e.scope, e.name.as_str())) {
                TokenKind::Parameter
            } else {
                TokenKind::Variable
            };
            let modifiers = match e.kind {
                VarEventKind::Param | VarEventKind::Link => Token::DEFINITION,
                VarEventKind::Write { .. } | VarEventKind::PossibleWrite | VarEventKind::Unset => {
                    Token::MODIFICATION
                }
                VarEventKind::Read | VarEventKind::Mention | VarEventKind::Exists => 0,
            };
            self.name(e.range, &e.name, kind, modifiers);
        }
        // What has no event, a qualified name above all.
        for o in self.navigation.variable_words() {
            let kind = if params.contains(&(o.scope, o.name.as_str())) {
                TokenKind::Parameter
            } else {
                TokenKind::Variable
            };
            self.name(o.range, &o.name, kind, 0);
        }
    }

    /// The qualified names a command writes, which have no event.
    fn qualified_writes(&mut self, id: CommandId) {
        let c = &self.navigation.model.commands[id];
        let Some(binding) = &c.binding else {
            return;
        };
        for (i, role) in binding.roles.iter().enumerate() {
            if let Role::Arg(ArgType::Var(var)) | Role::OptionValue(ArgType::Var(var)) = role
                && matches!(var.access, VarAccess::Write | VarAccess::ReadWrite)
                && let (Some(word), Some(name)) = (c.words.get(i), value_at(&c.shapes, i))
                && name.contains("::")
            {
                let name = name.split_once('(').map_or(name, |(base, _)| base);
                self.name(
                    word.text_range(),
                    name,
                    TokenKind::Variable,
                    Token::MODIFICATION,
                );
            }
        }
    }

    /// The comments of the tree at `root`, which starts at `offset`.
    fn comments(&mut self, root: &SyntaxNode, offset: TextSize) {
        let comments = root
            .descendants_with_tokens()
            .filter(|e| e.kind() == SyntaxKind::COMMENT);
        for comment in comments {
            self.push(comment.text_range() + offset, TokenKind::Comment, 0);
        }
    }

    /// The tokens of the model, in no order; of two that overlap, the one
    /// that says more comes first.
    fn run(mut self) -> Vec<Token> {
        let model = self.navigation.model;
        if let Some(file) = model.scopes.first() {
            self.comments(&file.body, TextSize::default());
        }
        for script in &model.possible_scripts {
            self.comments(&script.node, script.offset);
        }
        self.definitions();
        for id in 0..model.commands.len() {
            self.command(id);
            self.qualified_writes(id);
        }
        self.possible_commands();
        self.variables();
        self.out
    }
}

/// Where `name` is written in the word or substitution at `word`, after an
/// optional `$`, `${`, brace or quote.
fn spelled(text: &str, word: TextRange, name: &str) -> Option<TextRange> {
    let slice = text.get(usize::from(word.start())..usize::from(word.end()))?;
    ["", "{", "\"", "$", "${"].iter().find_map(|prefix| {
        slice
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(name))
            .then(|| TextRange::at(word.start() + TextSize::of(*prefix), TextSize::of(name)))
    })
}

/// The literal of the word at `word`.
fn written(text: &str, word: TextRange) -> String {
    let slice = &text[usize::from(word.start())..usize::from(word.end())];
    let wrapped = format!("x {slice}");
    let parsed = plume_syntax::parse(&wrapped, &plume_syntax::NullClassifier);
    parsed
        .syntax_node()
        .descendants()
        .find(|n| n.kind() == SyntaxKind::COMMAND)
        .and_then(|command| {
            let shape = word_shape(command_words(&command).get(1)?);
            shape.value().map(str::to_owned)
        })
        .unwrap_or_default()
}

/// `tokens` in order, cut at line ends, the first of two that overlap kept.
fn laid_out(text: &str, mut tokens: Vec<Token>) -> Vec<Token> {
    // Stable: of two at one start, the first pushed stays first.
    tokens.sort_by_key(|t| t.range.start());
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut end = TextSize::default();
    for token in tokens {
        if token.range.start() < end || token.range.is_empty() {
            continue;
        }
        end = token.range.end();
        let mut at = token.range.start();
        let written = &text[usize::from(at)..usize::from(end)];
        for line in written.split('\n') {
            let trimmed = line.trim_start();
            let start = at + TextSize::of(&line[..line.len() - trimmed.len()]);
            if !trimmed.is_empty() {
                out.push(Token {
                    range: TextRange::at(start, TextSize::of(trimmed)),
                    ..token
                });
            }
            at += TextSize::of(line) + TextSize::of('\n');
        }
    }
    out
}

impl Navigation<'_> {
    /// The tokens of the file, sorted, none overlapping and none over a line
    /// end; with `range`, those that touch it.
    #[must_use]
    pub fn tokens(&self, range: Option<TextRange>) -> Vec<Token> {
        let text = self
            .model
            .scopes
            .first()
            .map(|s| s.body.text().to_string())
            .unwrap_or_default();
        let mut tokens = self.walk(&text);
        if !self.model.never_run.is_empty() {
            let second = Unreached::of(self);
            let dead = second.navigation(self).walk(&text);
            tokens.retain(|t| !self.model.never_runs(t.range));
            tokens.extend(dead.into_iter().filter(|t| self.model.never_runs(t.range)));
        }
        let mut tokens = laid_out(&text, tokens);
        if let Some(range) = range {
            tokens.retain(|t| t.range.start() < range.end() && range.start() < t.range.end());
        }
        tokens
    }

    /// The tokens this model gives.
    fn walk(&self, text: &str) -> Vec<Token> {
        Walk {
            navigation: self,
            facts: self.facts_now(),
            text: text.to_owned(),
            called: HashMap::new(),
            reachable: Reachable::new(),
            out: Vec::new(),
        }
        .run()
    }
}
