//! Loading signature files: the TOML schema, its defaults and its errors.

use plume_signatures::*;
use plume_syntax::Dialect;

fn one(text: &str) -> CommandSig {
    let mut v = parse_signatures(text, "test.toml").unwrap();
    assert_eq!(v.len(), 1);
    v.remove(0)
}

fn forms(sig: &CommandSig) -> &[Form] {
    match &sig.body {
        SigBody::Forms(f) => f,
        other => panic!("not forms: {other:?}"),
    }
}

#[test]
fn parses_every_key() {
    let text = r#"
[[command]]
name = "regexp"
synopsis = "regexp ?switches? exp string"
summary = "Match"
end-of-options = true
options-after = 0
options = [
  { name = "-nocase" },
  { name = "-start", value = "value" },
  { name = "-var", value = "var", access = "write" },
  { name = "-file", value = "value", required = true, repeatable = true },
]
args = [
  { name = "exp" },
  { name = "string" },
  { name = "matchVar", kind = "var", access = "write", optional = true },
  { name = "subMatchVar", kind = "var-list", access = "read", variadic = true },
]

[[command]]
name = "multi"
[[command.form]]
args = [ { name = "body", kind = "script", context = "global" } ]
[[command.form]]
args = [ { name = "e", kind = "expr" }, { name = "p", kind = "param-list" } ]

[[command]]
name = "string"
[[command.subcommand]]
name = "length"
args = [ { name = "string" } ]
[[command.subcommand]]
name = "x"
[[command.subcommand.subcommand]]
name = "y"

[[command]]
name = "if"
handler = "if"
"#;
    let v = parse_signatures(text, "test.toml").unwrap();
    assert_eq!(v.len(), 4);
    let re = &v[0];
    assert_eq!(re.name, "regexp");
    assert_eq!(re.synopsis.as_deref(), Some("regexp ?switches? exp string"));
    assert_eq!(re.summary.as_deref(), Some("Match"));
    let f = &forms(re)[0];
    assert!(f.end_of_options);
    assert_eq!(f.options_after, 0);
    assert_eq!(f.options.len(), 4);
    assert_eq!(
        f.options[0],
        OptionSpec {
            name: "-nocase".into(),
            value: None,
            required: false,
            repeatable: false,
            exact: false
        }
    );
    assert_eq!(f.options[1].value, Some(ArgType::Value));
    assert_eq!(
        f.options[2].value,
        Some(ArgType::Var(VarRef {
            access: VarAccess::Write,
            creates: true
        }))
    );
    assert!(f.options[3].required && f.options[3].repeatable);
    assert_eq!(f.args.len(), 4);
    assert_eq!(f.args[2].arity, Arity::Optional);
    assert_eq!(
        f.args[3].ty,
        ArgType::VarList(VarRef {
            access: VarAccess::Read,
            creates: false
        })
    );
    assert_eq!(f.args[3].arity, Arity::Variadic);

    let m = forms(&v[1]);
    assert_eq!(m.len(), 2);
    assert_eq!(m[0].args[0].ty, ArgType::Script(ScriptContext::Global));
    assert_eq!(m[1].args[0].ty, ArgType::Expr);
    assert_eq!(m[1].args[1].ty, ArgType::ParamList);

    let SigBody::Subcommands(subs) = &v[2].body else {
        panic!()
    };
    assert_eq!(subs[0].name, "length");
    assert_eq!(forms(&subs[0])[0].args[0].name, "string");
    let SigBody::Subcommands(inner) = &subs[1].body else {
        panic!()
    };
    assert_eq!(inner[0].name, "y");

    assert_eq!(v[3].body, SigBody::Handler(Handler::If));
}

#[test]
fn all_kinds_parse() {
    for (k, ty) in [
        ("lambda", ArgType::Lambda),
        ("switch-arms", ArgType::SwitchArms),
        ("oo-define", ArgType::OoDefineScript),
        ("oo-objdefine", ArgType::OoObjDefineScript),
        ("package-name", ArgType::PackageName),
        ("package-version", ArgType::PackageVersion),
        ("integer", ArgType::Literal(LiteralKind::Integer)),
        ("index", ArgType::Literal(LiteralKind::Index)),
        ("index-list", ArgType::Literal(LiteralKind::IndexList)),
        ("boolean", ArgType::Literal(LiteralKind::Boolean)),
        ("dict", ArgType::Literal(LiteralKind::Dict)),
        ("even-list", ArgType::Literal(LiteralKind::EvenList)),
        ("char-map", ArgType::Literal(LiteralKind::CharMap)),
        ("access-mode", ArgType::Literal(LiteralKind::AccessMode)),
        (
            "completion-code",
            ArgType::Literal(LiteralKind::CompletionCode),
        ),
        ("format-string", ArgType::Literal(LiteralKind::FormatString)),
        ("scan-format", ArgType::Literal(LiteralKind::ScanFormat)),
        ("regexp", ArgType::Literal(LiteralKind::Regexp)),
        ("encoding", ArgType::Literal(LiteralKind::Encoding)),
        ("sort-list", ArgType::Literal(LiteralKind::SortList)),
    ] {
        let s = one(&format!(
            "[[command]]\nname = \"x\"\nargs = [{{ name = \"a\", kind = \"{k}\" }}]\n"
        ));
        assert_eq!(forms(&s)[0].args[0].ty, ty, "{k}");
    }
    for h in [
        "if",
        "switch",
        "try",
        "foreach",
        "lmap",
        "variable",
        "upvar",
        "uplevel",
        "dict-update",
        "dict-filter",
        "after",
        "oo-define",
        "oo-objdefine",
        "oo-define-self",
    ] {
        let s = one(&format!("[[command]]\nname = \"x\"\nhandler = \"{h}\"\n"));
        assert!(matches!(s.body, SigBody::Handler(_)), "{h}");
    }
}

#[test]
fn defaults() {
    let s = one("[[command]]\nname = \"c\"\nargs = [{ name = \"x\" }]\n");
    let a = &forms(&s)[0].args[0];
    assert_eq!(a.ty, ArgType::Value);
    assert_eq!(a.arity, Arity::Required);
    let s = one(
        "[[command]]\nname = \"c\"\nargs = [{ name = \"x\", kind = \"var\", access = \"write\" }]\n",
    );
    assert_eq!(
        forms(&s)[0].args[0].ty,
        ArgType::Var(VarRef {
            access: VarAccess::Write,
            creates: true
        })
    );
    let s = one(
        "[[command]]\nname = \"c\"\nargs = [{ name = \"x\", kind = \"var\", access = \"read\" }]\n",
    );
    assert_eq!(
        forms(&s)[0].args[0].ty,
        ArgType::Var(VarRef {
            access: VarAccess::Read,
            creates: false
        })
    );
    let s = one(
        "[[command]]\nname = \"c\"\nargs = [{ name = \"x\", kind = \"var\", access = \"name\", creates = true }]\n",
    );
    assert_eq!(
        forms(&s)[0].args[0].ty,
        ArgType::Var(VarRef {
            access: VarAccess::Name,
            creates: true
        })
    );
    let s = one("[[command]]\nname = \"c\"\nargs = [{ name = \"x\", kind = \"script\" }]\n");
    assert_eq!(
        forms(&s)[0].args[0].ty,
        ArgType::Script(ScriptContext::Same)
    );
    let s = one("[[command]]\nname = \"c\"\n");
    assert_eq!(s.body, SigBody::Forms(vec![Form::default()]));
}

const VALIDATION_ERRORS: &[(&str, &str, u32)] = &[
    (
        "[[command]]\nname = \"p\"\nargs = []\nhandler = \"if\"\n",
        "command \"p\": more than one body (args/options, form, subcommand, handler)",
        2,
    ),
    (
        "\n[[command]]\nname = \"p\"\nhandler = \"if\"\n[[command.subcommand]]\nname = \"s\"\n",
        "more than one body",
        3,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"var\" },\n]\n",
        "command \"p\", argument \"a\": access is required for kind var",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"var-list\" },\n]\n",
        "access is required for kind var-list",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\" },\n{ name = \"b\", access = \"read\" },\n]\n",
        "command \"p\", argument \"b\": access is only allowed for var and var-list",
        5,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"b\", creates = true },\n]\n",
        "creates is only allowed for var and var-list",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"b\", context = \"global\" },\n]\n",
        "context is only allowed for script",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"b\", optional = true, variadic = true },\n]\n",
        "optional and variadic are both set",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", variadic = true },\n{ name = \"b\", variadic = true },\n]\n",
        "command \"p\": more than one variadic argument",
        2,
    ),
    (
        "[[command]]\nname = \"p\"\noptions-after = 1\nargs = [\n{ name = \"a\", optional = true },\n]\n",
        "command \"p\": options-after counts past the required arguments",
        2,
    ),
    (
        "[[command]]\nname = \"p\"\noptions-after = 2\nargs = [\n{ name = \"a\" },\n]\n",
        "options-after counts past the required arguments",
        2,
    ),
    (
        "[[command]]\nname = \"p\"\n[[command.subcommand]]\nname = \"s\"\n[[command.subcommand]]\nname = \"s\"\n",
        "command \"p\": duplicate subcommand \"s\"",
        6,
    ),
    (
        "[[command]]\nname = \"p\"\noptions = [\n{ name = \"-a\" },\n{ name = \"-a\" },\n]\n",
        "command \"p\": duplicate option \"-a\"",
        5,
    ),
    (
        "[[command]]\nname = \"p\"\n[[command]]\nname = \"p\"\n",
        "duplicate command \"p\"",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\noptions = [\n{ name = \"a\" },\n]\n",
        "command \"p\": option \"a\" must start with \"-\"",
        4,
    ),
    (
        "[[command]]\nname = \"::p\"\n",
        "command \"::p\": name must not start with \"::\"",
        2,
    ),
    (
        "[[command]]\nname = \"string\"\n[[command.subcommand]]\nname = \"length\"\nargs = [{ name = \"a\", kind = \"var\" }]\n",
        "command \"string length\", argument \"a\": access is required",
        5,
    ),
    (
        "[[command]]\nname = \"string\"\n[[command.subcommand]]\nname = \"length\"\nargs = [{ name = \"a\", variadic = true }, { name = \"b\", variadic = true }]\n",
        "command \"string length\": more than one variadic argument",
        4,
    ),
    (
        "\n[[command]]\nname = \"p\"\nexact = true\n",
        "command \"p\": exact is only allowed on subcommands",
        3,
    ),
    (
        "[[command]]\nname = \"p\"\ndefault-subcommand = \"s\"\nargs = []\n",
        "command \"p\": default-subcommand needs subcommands",
        2,
    ),
    (
        "[[command]]\nname = \"p\"\ndefault-subcommand = \"x\"\n[[command.subcommand]]\nname = \"s\"\n",
        "command \"p\": default-subcommand \"x\" is not a subcommand",
        2,
    ),
    (
        "[[command]]\nname = \"q\"\n[[command.subcommand]]\nname = \"p\"\ndefault-subcommand = \"x\"\n[[command.subcommand.subcommand]]\nname = \"s\"\n",
        "command \"q p\": default-subcommand \"x\" is not a subcommand",
        4,
    ),
    (
        "\n[[command]]\nname = \"p\"\nform = []\n",
        "command \"p\": form is empty",
        3,
    ),
    (
        "[[command]]\nname = \"p\"\nsubcommand = []\n",
        "command \"p\": subcommand is empty",
        2,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"choice\" },\n]\n",
        "argument \"a\": choices is required for kind choice",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"keyword\" },\n]\n",
        "choices is required for kind keyword",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"choice\", choices = [] },\n]\n",
        "argument \"a\": choices is empty",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"choice\", choices = [\"x\", \"y\", \"x\"] },\n]\n",
        "argument \"a\": duplicate choice \"x\"",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"integer\", choices = [\"x\"] },\n]\n",
        "choices is only allowed for choice and keyword",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", exact-choices = true },\n]\n",
        "exact-choices is only allowed for choice and keyword",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"keyword\", choices = [\"x\"], noun = \"y\" },\n]\n",
        "noun is only allowed for choice",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"integer\", access = \"read\" },\n]\n",
        "access is only allowed for var and var-list",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"return-options\" },\n]\n",
        "return-options and channel-options must be variadic",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\noptions = [\n{ name = \"-a\", value = \"keyword\", choices = [\"x\"] },\n]\n",
        "command \"p\", option \"-a\": kind keyword is only allowed for args",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\noptions = [\n{ name = \"-a\", value = \"format-string\" },\n]\n",
        "kind format-string is only allowed for args",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\noptions = [\n{ name = \"-a\", choices = [\"x\"] },\n]\n",
        "choices, exact-choices and noun need a value kind",
        4,
    ),
    (
        "[[command]]\nname = \"p\"\nargs = [\n{ name = \"a\", kind = \"intger\" },\n]\n",
        "unknown variant `intger`",
        4,
    ),
];

#[test]
fn validation_errors() {
    // (toml, message fragment, expected line)
    for (text, msg, line) in VALIDATION_ERRORS {
        let err = parse_signatures(text, "test.toml").unwrap_err();
        assert!(err.to_string().contains(msg), "{text:?}: {err}");
        assert_eq!(err.line, Some(*line), "{text:?}: {err}");
        assert_eq!(err.origin, "test.toml");
    }
}

#[test]
fn toml_syntax_error_has_line() {
    let err = parse_signatures("[[command]]\nname = \"x\"\nargs = = 1\n", "test.toml").unwrap_err();
    assert_eq!(err.line, Some(3));
    assert!(err.to_string().starts_with("test.toml:3: "), "{err}");
}

#[test]
fn unknown_key_rejected() {
    let err =
        parse_signatures("[[command]]\nname = \"x\"\nkidn = \"value\"\n", "t.toml").unwrap_err();
    assert!(err.to_string().contains("kidn"), "{err}");
    assert_eq!(err.line, Some(3));
}

#[test]
fn replaces_existing() {
    let mut r = Registry::empty();
    r.add_toml(
        "[[command]]\nname = \"foo\"\nargs = [{ name = \"a\" }]\n",
        "1",
    )
    .unwrap();
    r.add_toml(
        "[[command]]\nname = \"foo\"\nargs = [{ name = \"b\" }, { name = \"c\" }]\n",
        "2",
    )
    .unwrap();
    let SigBody::Forms(f) = &r.get("foo").unwrap().body else {
        panic!()
    };
    assert_eq!(f[0].args.len(), 2);
    assert_eq!(f[0].args[0].name, "b");
    assert_eq!(r.names().count(), 1);
}

#[test]
fn failed_file_adds_nothing() {
    let mut r = Registry::empty();
    let text = "[[command]]\nname = \"good\"\n[[command]]\nname = \"bad\"\nargs = [{ name = \"a\", kind = \"var\" }]\n";
    assert!(r.add_toml(text, "t").is_err());
    assert!(r.get("good").is_none());
    assert!(r.get("bad").is_none());
}

#[test]
fn get_strips_leading_colons() {
    let mut r = Registry::empty();
    r.add_toml("[[command]]\nname = \"set\"\n", "t").unwrap();
    assert!(r.get("::set").is_some());
    assert!(r.get("set").is_some());
    assert!(r.get("::::set").is_none());
}

#[test]
fn lookup_dialects() {
    let mut r = Registry::empty();
    r.add_toml(
        "[[command]]\nname = \"oo::define::method\"\n[[command]]\nname = \"oo::objdefine::method\"\n[[command]]\nname = \"set\"\n",
        "t",
    )
    .unwrap();
    assert_eq!(
        r.lookup(Dialect::OoDefine, "method").unwrap().name,
        "oo::define::method"
    );
    assert_eq!(
        r.lookup(Dialect::OoObjDefine, "method").unwrap().name,
        "oo::objdefine::method"
    );
    assert_eq!(r.lookup(Dialect::OoDefine, "set").unwrap().name, "set");
    assert!(r.lookup(Dialect::Tcl, "method").is_none());
    assert_eq!(r.lookup(Dialect::Tcl, "::set").unwrap().name, "set");
}

#[test]
fn load_file_io_error() {
    let mut r = Registry::empty();
    let err = r
        .load_file(std::path::Path::new("/nonexistent/dir/sigs.toml"))
        .unwrap_err();
    assert!(
        err.to_string().contains("/nonexistent/dir/sigs.toml"),
        "{err}"
    );
    assert_eq!(err.line, None);
}

#[test]
fn load_file_reads_and_names_origin() {
    let dir = std::env::temp_dir().join(format!("plume-sig-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("bad.toml");
    std::fs::write(&p, "[[command]]\nname = \"::x\"\n").unwrap();
    let mut r = Registry::empty();
    let err = r.load_file(&p).unwrap_err();
    assert_eq!(err.origin, p.display().to_string());
    std::fs::write(&p, "[[command]]\nname = \"ok\"\n").unwrap();
    r.load_file(&p).unwrap();
    assert!(r.get("ok").is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn bundled_loads() {
    assert!(Registry::bundled().get("set").is_some());
}

#[test]
fn exact_and_default_subcommand_parse() {
    let s = one(r#"
[[command]]
name = "hist"
default-subcommand = "info"
[[command.subcommand]]
name = "info"
[[command.subcommand]]
name = "add"
exact = true
[[command.subcommand.subcommand]]
name = "deep"
exact = true
"#);
    assert_eq!(s.default_subcommand.as_deref(), Some("info"));
    assert!(!s.exact);
    let SigBody::Subcommands(subs) = &s.body else {
        panic!("not subcommands");
    };
    assert!(!subs[0].exact);
    assert!(subs[1].exact);
    let SigBody::Subcommands(deep) = &subs[1].body else {
        panic!("not subcommands");
    };
    assert!(deep[0].exact);
    assert_eq!(subs[0].default_subcommand, None);

    let s = one(
        "[[command]]\nname = \"p\"\noptions = [{ name = \"-a\", exact = true }, { name = \"-b\" }]\n",
    );
    let opts = &forms(&s)[0].options;
    assert!(opts[0].exact);
    assert!(!opts[1].exact);
}
