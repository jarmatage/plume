//! TOML schema to model, with validation.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use serde::Deserialize;
use toml::Spanned;

use crate::model::{
    Arg, ArgType, Arity, Choices, CommandSig, Form, Handler, LiteralKind, OptionSpec,
    ScriptContext, SigBody, VarAccess, VarRef,
};

/// A problem in a signature file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureError {
    /// The file, as the caller named it.
    pub origin: String,
    /// The 1-based line, when the problem has one.
    pub line: Option<u32>,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{}: {}", self.origin, line, self.message),
            None => write!(f, "{}: {}", self.origin, self.message),
        }
    }
}

impl std::error::Error for SignatureError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawFile {
    #[serde(default)]
    command: Vec<RawCommand>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawCommand {
    name: Spanned<String>,
    synopsis: Option<String>,
    summary: Option<String>,
    exact: Option<bool>,
    default_subcommand: Option<String>,
    end_of_options: Option<bool>,
    options_after: Option<usize>,
    options: Option<Vec<RawOption>>,
    args: Option<Vec<RawArg>>,
    form: Option<Vec<RawForm>>,
    subcommand: Option<Vec<RawCommand>>,
    handler: Option<RawHandler>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawForm {
    end_of_options: Option<bool>,
    options_after: Option<usize>,
    options: Option<Vec<RawOption>>,
    args: Option<Vec<RawArg>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawOption {
    name: Spanned<String>,
    value: Option<RawKind>,
    access: Option<RawAccess>,
    creates: Option<bool>,
    context: Option<RawContext>,
    choices: Option<Vec<String>>,
    exact_choices: Option<bool>,
    noun: Option<String>,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    repeatable: bool,
    #[serde(default)]
    exact: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct RawArg {
    name: Spanned<String>,
    kind: Option<RawKind>,
    access: Option<RawAccess>,
    creates: Option<bool>,
    context: Option<RawContext>,
    choices: Option<Vec<String>>,
    exact_choices: Option<bool>,
    noun: Option<String>,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    variadic: bool,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum RawKind {
    Value,
    Script,
    Expr,
    Var,
    VarList,
    ParamList,
    Lambda,
    SwitchArms,
    OoDefine,
    #[serde(rename = "oo-objdefine")]
    OoObjDefine,
    PackageName,
    PackageVersion,
    Integer,
    Index,
    IndexList,
    Boolean,
    Dict,
    EvenList,
    CharMap,
    Choice,
    Keyword,
    AccessMode,
    CompletionCode,
    ReturnOptions,
    ChannelOptions,
    FormatString,
    ScanFormat,
    Regexp,
    Encoding,
    SortList,
}

impl RawKind {
    /// The name of a kind that says something about the words around it, so
    /// that an option's value can't have it.
    fn arguments_only(self) -> Option<&'static str> {
        match self {
            RawKind::Keyword => Some("keyword"),
            RawKind::ReturnOptions => Some("return-options"),
            RawKind::ChannelOptions => Some("channel-options"),
            RawKind::FormatString => Some("format-string"),
            RawKind::ScanFormat => Some("scan-format"),
            RawKind::SortList => Some("sort-list"),
            _ => None,
        }
    }
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum RawAccess {
    Read,
    Write,
    Readwrite,
    Name,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum RawContext {
    Same,
    Global,
    Namespace,
    Proc,
    Caller,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum RawHandler {
    If,
    Switch,
    Try,
    Foreach,
    Lmap,
    Variable,
    Upvar,
    NamespaceUpvar,
    Uplevel,
    DictUpdate,
    DictFilter,
    After,
    OoDefine,
    #[serde(rename = "oo-objdefine")]
    OoObjDefine,
    OoDefineSelf,
}

/// The keys that say more about a kind, and the noun a `choice` without one
/// gets.
struct Details<'a> {
    access: Option<RawAccess>,
    creates: Option<bool>,
    context: Option<RawContext>,
    choices: Option<Vec<String>>,
    exact_choices: Option<bool>,
    noun: Option<String>,
    default_noun: &'a str,
}

impl Details<'_> {
    /// Whether any of them is set.
    fn any(&self) -> bool {
        self.access.is_some()
            || self.creates.is_some()
            || self.context.is_some()
            || self.choices.is_some()
            || self.exact_choices.is_some()
            || self.noun.is_some()
    }
}

struct Ctx<'a> {
    text: &'a str,
    origin: &'a str,
}

impl Ctx<'_> {
    fn err(&self, offset: usize, message: String) -> SignatureError {
        SignatureError {
            origin: self.origin.to_string(),
            line: Some(self.line_of(offset)),
            message,
        }
    }

    fn line_of(&self, offset: usize) -> u32 {
        let end = offset.min(self.text.len());
        // One line more than the newlines before the offset.
        let line = self.text.as_bytes()[..end].split(|&b| b == b'\n').count();
        u32::try_from(line).unwrap_or(u32::MAX)
    }
}

/// Parses and validates one signature file. `origin` names it in errors.
///
/// # Errors
///
/// The first problem found: invalid TOML, an unknown key, a duplicate
/// command, option or subcommand, or a field that contradicts another.
pub fn parse_signatures(text: &str, origin: &str) -> Result<Vec<CommandSig>, SignatureError> {
    let cx = Ctx { text, origin };
    let raw: RawFile = toml::from_str(text).map_err(|e| SignatureError {
        origin: origin.to_string(),
        line: e.span().map(|s| cx.line_of(s.start)),
        message: e.message().to_string(),
    })?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cmd in raw.command {
        if !seen.insert(cmd.name.get_ref().clone()) {
            return Err(cx.err(
                cmd.name.span().start,
                format!("duplicate command \"{}\"", cmd.name.get_ref()),
            ));
        }
        out.push(convert_command(&cx, cmd, None)?);
    }
    Ok(out)
}

/// Rejects a command, named `path` in messages, whose fields don't go
/// together.
fn check_command(
    cx: &Ctx,
    cmd: &RawCommand,
    path: &str,
    parent: Option<&str>,
) -> Result<(), SignatureError> {
    let at = cmd.name.span().start;
    if cmd.name.get_ref().starts_with("::") {
        return Err(cx.err(
            at,
            format!("command \"{path}\": name must not start with \"::\""),
        ));
    }
    if parent.is_none() && cmd.exact == Some(true) {
        return Err(cx.err(
            at,
            format!("command \"{path}\": exact is only allowed on subcommands"),
        ));
    }
    if let Some(default) = &cmd.default_subcommand {
        match &cmd.subcommand {
            None => {
                return Err(cx.err(
                    at,
                    format!("command \"{path}\": default-subcommand needs subcommands"),
                ));
            }
            Some(subs) if !subs.iter().any(|s| s.name.get_ref() == default) => {
                return Err(cx.err(
                    at,
                    format!(
                        "command \"{path}\": default-subcommand \"{default}\" is not a subcommand"
                    ),
                ));
            }
            Some(_) => {}
        }
    }
    if cmd.form.as_ref().is_some_and(Vec::is_empty) {
        return Err(cx.err(at, format!("command \"{path}\": form is empty")));
    }
    if cmd.subcommand.as_ref().is_some_and(Vec::is_empty) {
        return Err(cx.err(at, format!("command \"{path}\": subcommand is empty")));
    }
    let inline = cmd.end_of_options.is_some()
        || cmd.options_after.is_some()
        || cmd.options.is_some()
        || cmd.args.is_some();
    let bodies = usize::from(inline)
        + usize::from(cmd.form.is_some())
        + usize::from(cmd.subcommand.is_some())
        + usize::from(cmd.handler.is_some());
    if bodies > 1 {
        return Err(cx.err(
            at,
            format!(
                "command \"{path}\": more than one body (args/options, form, subcommand, handler)"
            ),
        ));
    }
    Ok(())
}

fn convert_command(
    cx: &Ctx,
    cmd: RawCommand,
    parent: Option<&str>,
) -> Result<CommandSig, SignatureError> {
    let name = cmd.name.get_ref().clone();
    let at = cmd.name.span().start;
    let path = match parent {
        Some(p) => format!("{p} {name}"),
        None => name.clone(),
    };
    check_command(cx, &cmd, &path, parent)?;
    let body = if let Some(h) = cmd.handler {
        SigBody::Handler(convert_handler(h))
    } else if let Some(subs) = cmd.subcommand {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for s in subs {
            if !seen.insert(s.name.get_ref().clone()) {
                return Err(cx.err(
                    s.name.span().start,
                    format!(
                        "command \"{path}\": duplicate subcommand \"{}\"",
                        s.name.get_ref()
                    ),
                ));
            }
            out.push(convert_command(cx, s, Some(&path))?);
        }
        SigBody::Subcommands(out)
    } else if let Some(forms) = cmd.form {
        let mut out = Vec::new();
        for f in forms {
            out.push(convert_form(
                cx,
                &path,
                at,
                f.end_of_options,
                f.options_after,
                f.options,
                f.args,
            )?);
        }
        SigBody::Forms(out)
    } else {
        SigBody::Forms(vec![convert_form(
            cx,
            &path,
            at,
            cmd.end_of_options,
            cmd.options_after,
            cmd.options,
            cmd.args,
        )?])
    };
    Ok(CommandSig {
        name,
        synopsis: cmd.synopsis,
        summary: cmd.summary,
        exact: cmd.exact.unwrap_or(false),
        default_subcommand: cmd.default_subcommand,
        body,
    })
}

fn convert_form(
    cx: &Ctx,
    path: &str,
    at: usize,
    end_of_options: Option<bool>,
    options_after: Option<usize>,
    options: Option<Vec<RawOption>>,
    args: Option<Vec<RawArg>>,
) -> Result<Form, SignatureError> {
    let mut form = Form {
        end_of_options: end_of_options.unwrap_or(false),
        options_after: options_after.unwrap_or(0),
        ..Form::default()
    };
    let mut seen = HashSet::new();
    for option in options.unwrap_or_default() {
        let oat = option.name.span().start;
        let option = convert_option(cx, path, option)?;
        if !seen.insert(option.name.clone()) {
            return Err(cx.err(
                oat,
                format!("command \"{path}\": duplicate option \"{}\"", option.name),
            ));
        }
        form.options.push(option);
    }
    for arg in args.unwrap_or_default() {
        form.args.push(convert_arg(cx, path, arg)?);
    }
    if form
        .args
        .iter()
        .filter(|a| a.arity == Arity::Variadic)
        .count()
        > 1
    {
        return Err(cx.err(
            at,
            format!("command \"{path}\": more than one variadic argument"),
        ));
    }
    if form
        .args
        .iter()
        .take(form.options_after)
        .filter(|a| a.arity == Arity::Required)
        .count()
        < form.options_after
    {
        return Err(cx.err(
            at,
            format!("command \"{path}\": options-after counts past the required arguments"),
        ));
    }
    Ok(form)
}

fn convert_option(cx: &Ctx, path: &str, o: RawOption) -> Result<OptionSpec, SignatureError> {
    let oat = o.name.span().start;
    let oname = o.name.into_inner();
    let what = format!("command \"{path}\", option \"{oname}\"");
    if !oname.starts_with('-') {
        return Err(cx.err(
            oat,
            format!("command \"{path}\": option \"{oname}\" must start with \"-\""),
        ));
    }
    let details = Details {
        access: o.access,
        creates: o.creates,
        context: o.context,
        choices: o.choices,
        exact_choices: o.exact_choices,
        noun: o.noun,
        default_noun: "value",
    };
    let value = match o.value {
        Some(kind) if let Some(name) = kind.arguments_only() => {
            return Err(cx.err(oat, format!("{what}: kind {name} is only allowed for args")));
        }
        Some(kind) => Some(arg_type(cx, oat, &what, kind, details)?),
        None if details.any() => {
            return Err(cx.err(
                oat,
                format!(
                    "{what}: access, creates, context, choices, exact-choices and noun need a value kind"
                ),
            ));
        }
        None => None,
    };
    Ok(OptionSpec {
        name: oname,
        value,
        required: o.required,
        repeatable: o.repeatable,
        exact: o.exact,
    })
}

fn convert_arg(cx: &Ctx, path: &str, a: RawArg) -> Result<Arg, SignatureError> {
    let aat = a.name.span().start;
    let aname = a.name.into_inner();
    let what = format!("command \"{path}\", argument \"{aname}\"");
    if a.optional && a.variadic {
        return Err(cx.err(aat, format!("{what}: optional and variadic are both set")));
    }
    let ty = arg_type(
        cx,
        aat,
        &what,
        a.kind.unwrap_or(RawKind::Value),
        Details {
            access: a.access,
            creates: a.creates,
            context: a.context,
            choices: a.choices,
            exact_choices: a.exact_choices,
            noun: a.noun,
            default_noun: &aname,
        },
    )?;
    // Their pairs are found by counting words from the first.
    if let ArgType::Literal(LiteralKind::ReturnOptions | LiteralKind::ChannelOptions) = ty
        && !a.variadic
    {
        return Err(cx.err(
            aat,
            format!("{what}: return-options and channel-options must be variadic"),
        ));
    }
    let arity = if a.variadic {
        Arity::Variadic
    } else if a.optional {
        Arity::Optional
    } else {
        Arity::Required
    };
    Ok(Arg {
        name: aname,
        ty,
        arity,
    })
}

fn arg_type(
    cx: &Ctx,
    at: usize,
    what: &str,
    kind: RawKind,
    details: Details,
) -> Result<ArgType, SignatureError> {
    check_kind(cx, at, what, kind, &details)?;
    let var_ref = || {
        let access = match details.access {
            Some(RawAccess::Read) | None => VarAccess::Read,
            Some(RawAccess::Write) => VarAccess::Write,
            Some(RawAccess::Readwrite) => VarAccess::ReadWrite,
            Some(RawAccess::Name) => VarAccess::Name,
        };
        let default = matches!(access, VarAccess::Write | VarAccess::ReadWrite);
        VarRef {
            access,
            creates: details.creates.unwrap_or(default),
        }
    };
    Ok(match kind {
        RawKind::Value => ArgType::Value,
        RawKind::Script => ArgType::Script(match details.context {
            None | Some(RawContext::Same) => ScriptContext::Same,
            Some(RawContext::Global) => ScriptContext::Global,
            Some(RawContext::Namespace) => ScriptContext::Namespace,
            Some(RawContext::Proc) => ScriptContext::Proc,
            Some(RawContext::Caller) => ScriptContext::Caller,
        }),
        RawKind::Expr => ArgType::Expr,
        RawKind::Var => ArgType::Var(var_ref()),
        RawKind::VarList => ArgType::VarList(var_ref()),
        RawKind::ParamList => ArgType::ParamList,
        RawKind::Lambda => ArgType::Lambda,
        RawKind::SwitchArms => ArgType::SwitchArms,
        RawKind::OoDefine => ArgType::OoDefineScript,
        RawKind::OoObjDefine => ArgType::OoObjDefineScript,
        RawKind::PackageName => ArgType::PackageName,
        RawKind::PackageVersion => ArgType::PackageVersion,
        RawKind::Integer => ArgType::Literal(LiteralKind::Integer),
        RawKind::Index => ArgType::Literal(LiteralKind::Index),
        RawKind::IndexList => ArgType::Literal(LiteralKind::IndexList),
        RawKind::Boolean => ArgType::Literal(LiteralKind::Boolean),
        RawKind::Dict => ArgType::Literal(LiteralKind::Dict),
        RawKind::EvenList => ArgType::Literal(LiteralKind::EvenList),
        RawKind::CharMap => ArgType::Literal(LiteralKind::CharMap),
        RawKind::Choice => ArgType::Literal(LiteralKind::Choice(choices(cx, at, what, details)?)),
        RawKind::Keyword => ArgType::Keyword(choices(cx, at, what, details)?),
        RawKind::AccessMode => ArgType::Literal(LiteralKind::AccessMode),
        RawKind::CompletionCode => ArgType::Literal(LiteralKind::CompletionCode),
        RawKind::ReturnOptions => ArgType::Literal(LiteralKind::ReturnOptions),
        RawKind::ChannelOptions => ArgType::Literal(LiteralKind::ChannelOptions),
        RawKind::FormatString => ArgType::Literal(LiteralKind::FormatString),
        RawKind::ScanFormat => ArgType::Literal(LiteralKind::ScanFormat),
        RawKind::Regexp => ArgType::Literal(LiteralKind::Regexp),
        RawKind::Encoding => ArgType::Literal(LiteralKind::Encoding),
        RawKind::SortList => ArgType::Literal(LiteralKind::SortList),
    })
}

/// Rejects a key that `kind` doesn't take, or takes and lacks.
fn check_kind(
    cx: &Ctx,
    at: usize,
    what: &str,
    kind: RawKind,
    details: &Details,
) -> Result<(), SignatureError> {
    let is_var = matches!(kind, RawKind::Var | RawKind::VarList);
    if is_var && details.access.is_none() {
        let k = if kind == RawKind::Var {
            "var"
        } else {
            "var-list"
        };
        return Err(cx.err(at, format!("{what}: access is required for kind {k}")));
    }
    if !is_var && details.access.is_some() {
        return Err(cx.err(
            at,
            format!("{what}: access is only allowed for var and var-list"),
        ));
    }
    if !is_var && details.creates.is_some() {
        return Err(cx.err(
            at,
            format!("{what}: creates is only allowed for var and var-list"),
        ));
    }
    if kind != RawKind::Script && details.context.is_some() {
        return Err(cx.err(at, format!("{what}: context is only allowed for script")));
    }
    let chooses = matches!(kind, RawKind::Choice | RawKind::Keyword);
    if chooses && details.choices.is_none() {
        let k = if kind == RawKind::Choice {
            "choice"
        } else {
            "keyword"
        };
        return Err(cx.err(at, format!("{what}: choices is required for kind {k}")));
    }
    if !chooses && details.choices.is_some() {
        return Err(cx.err(
            at,
            format!("{what}: choices is only allowed for choice and keyword"),
        ));
    }
    if !chooses && details.exact_choices.is_some() {
        return Err(cx.err(
            at,
            format!("{what}: exact-choices is only allowed for choice and keyword"),
        ));
    }
    if kind != RawKind::Choice && details.noun.is_some() {
        return Err(cx.err(at, format!("{what}: noun is only allowed for choice")));
    }
    Ok(())
}

/// The words of a `choice` or a `keyword`.
fn choices(
    cx: &Ctx,
    at: usize,
    what: &str,
    details: Details,
) -> Result<Arc<Choices>, SignatureError> {
    let words = details.choices.unwrap_or_default();
    if words.is_empty() {
        return Err(cx.err(at, format!("{what}: choices is empty")));
    }
    let mut seen = HashSet::new();
    if let Some(word) = words.iter().find(|w| !seen.insert(w.as_str())) {
        return Err(cx.err(at, format!("{what}: duplicate choice \"{word}\"")));
    }
    Ok(Arc::new(Choices {
        noun: details
            .noun
            .unwrap_or_else(|| details.default_noun.to_owned()),
        exact: details.exact_choices.unwrap_or(false),
        words,
    }))
}

fn convert_handler(h: RawHandler) -> Handler {
    match h {
        RawHandler::If => Handler::If,
        RawHandler::Switch => Handler::Switch,
        RawHandler::Try => Handler::Try,
        RawHandler::Foreach => Handler::Foreach,
        RawHandler::Lmap => Handler::Lmap,
        RawHandler::Variable => Handler::Variable,
        RawHandler::Upvar => Handler::Upvar,
        RawHandler::NamespaceUpvar => Handler::NamespaceUpvar,
        RawHandler::Uplevel => Handler::Uplevel,
        RawHandler::DictUpdate => Handler::DictUpdate,
        RawHandler::DictFilter => Handler::DictFilter,
        RawHandler::After => Handler::After,
        RawHandler::OoDefine => Handler::OoDefine,
        RawHandler::OoObjDefine => Handler::OoObjDefine,
        RawHandler::OoDefineSelf => Handler::OoDefineSelf,
    }
}
