//! `plume.toml` parsing, validation, merging, matching and discovery.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use plume_config::{
    ConfigFile, Resolver, Settings, find_project_config, parse_config, user_config_path,
};
use plume_lint::Mode;

fn parse(text: &str) -> ConfigFile {
    parse_config(text, Path::new("/proj/plume.toml")).expect("valid config")
}

fn error(text: &str) -> String {
    parse_config(text, Path::new("plume.toml"))
        .expect_err("invalid config")
        .to_string()
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn parses_every_key() {
    let c = parse(
        r#"
line-length = 120
exclude = ["build/"]
extensions = [".inc", "tcl"]
select = ["unknown-command"]
ignore = ["line-length"]
extend-ignore = ["unused-variable"]

[per-file-ignores]
"tests/**" = ["unused-parameter"]

[project]
package-paths = ["lib"]
signatures = ["sigs/a.toml"]
known-globals = ["env_var"]
tclsh = "tools/tclsh8.6"
"#,
    );
    assert_eq!(c.path, Path::new("/proj/plume.toml"));
    assert_eq!(c.base, Path::new("/proj"));
    assert_eq!(c.line_length, Some(120));
    assert_eq!(c.exclude, Some(vec!["build/".to_owned()]));
    assert_eq!(c.extensions, Some(vec!["inc".to_owned(), "tcl".to_owned()]));
    assert_eq!(c.select, Some(vec!["unknown-command".to_owned()]));
    assert_eq!(c.ignore, Some(vec!["line-length".to_owned()]));
    assert_eq!(c.extend_ignore, ["unused-variable"]);
    assert_eq!(
        c.per_file_ignores,
        Some(vec![(
            "tests/**".to_owned(),
            vec!["unused-parameter".to_owned()]
        )])
    );
    assert_eq!(c.package_paths, Some(vec![PathBuf::from("/proj/lib")]));
    assert_eq!(c.signatures, Some(vec![PathBuf::from("/proj/sigs/a.toml")]));
    assert_eq!(c.known_globals, Some(vec!["env_var".to_owned()]));
    // A `tclsh` with a `/` is a path, relative to the config.
    assert_eq!(c.tclsh.as_deref(), Some("/proj/tools/tclsh8.6"));
    // Nothing set.
    let empty = parse("");
    assert_eq!(empty.line_length, None);
    assert_eq!(empty.ignore, None);
    assert_eq!(empty.extend_ignore, [] as [&str; 0]);
}

const CONFIG_ERRORS: &[(&str, &str)] = &[
    (
        "line-lenght = 1\n",
        "plume.toml:1: unknown key \"line-lenght\" (did you mean \"line-length\"?)",
    ),
    ("bogus = 1\n", "plume.toml:1: unknown key \"bogus\""),
    (
        "[projct]\nsignatures = []\n",
        "plume.toml:1: unknown key \"projct\" (did you mean \"project\"?)",
    ),
    (
        "[project]\nsignature = []\n",
        "plume.toml:2: unknown key \"project.signature\" (did you mean \"project.signatures\"?)",
    ),
    (
        "select = []\nignore = [\"unused-variabel\"]\n",
        "plume.toml:2: unknown rule \"unused-variabel\" in ignore (did you mean \"unused-variable\"?)",
    ),
    (
        "select = [\"nothing-like-a-rule\"]\n",
        "plume.toml:1: unknown rule \"nothing-like-a-rule\" in select",
    ),
    (
        "[per-file-ignores]\n\"a.tcl\" = [\"line-lenth\"]\n",
        "plume.toml:2: unknown rule \"line-lenth\" in per-file-ignores (did you mean \"line-length\"?)",
    ),
    (
        "ignore = [\"syntax-error\"]\n",
        "plume.toml:1: syntax-error can't be ignored",
    ),
    (
        "extend-ignore = [\"syntax-error\"]\n",
        "plume.toml:1: syntax-error can't be ignored",
    ),
    (
        "[per-file-ignores]\n\"*\" = [\"syntax-error\"]\n",
        "plume.toml:2: syntax-error can't be ignored",
    ),
    (
        "line-length = 0\n",
        "plume.toml:1: line-length must be at least 1",
    ),
    (
        "line-length = -3\n",
        "plume.toml:1: line-length must be at least 1",
    ),
    // Several unknown keys: the first in the file.
    ("zzz = 1\naaa = 2\n", "plume.toml:1: unknown key \"zzz\""),
    (
        "zzz = 1\n[project]\nbad = 2\n",
        "plume.toml:1: unknown key \"zzz\"",
    ),
    (
        "project = 1\n",
        "plume.toml:1: invalid type: integer `1`, expected a table",
    ),
    // Serde's type names read as TOML's.
    (
        "line-length = \"x\"\n",
        "plume.toml:1: invalid type: string \"x\", expected an integer",
    ),
    (
        "line-length = 1.5\n",
        "plume.toml:1: invalid type: floating point `1.5`, expected an integer",
    ),
    (
        "line-length = 99999999999999999999\n",
        "plume.toml:1: integer `99999999999999999999` is out of range",
    ),
    (
        "select = \"x\"\n",
        "plume.toml:1: invalid type: string \"x\", expected an array",
    ),
    (
        "[project]\ntclshh = \"x\"\n",
        "plume.toml:2: unknown key \"project.tclshh\" (did you mean \"project.tclsh\"?)",
    ),
    (
        "[project]\ntclsh = 1\n",
        "plume.toml:2: invalid type: integer `1`, expected a string",
    ),
    (
        "[project]\nknown-globals = {a = 1}\n",
        "plume.toml:2: invalid type: table, expected an array",
    ),
    (
        "exclude = [[\"a\"]]\n",
        "plume.toml:1: invalid type: array, expected a string",
    ),
    (
        "exclude = [\"a[\"]\n",
        "plume.toml:1: invalid pattern \"a[\" in exclude: unclosed character class; missing ']'",
    ),
    (
        "exclude = [\n  \"ok/\",\n  \"b[\",\n]\n",
        "plume.toml:3: invalid pattern \"b[\" in exclude: unclosed character class; missing ']'",
    ),
    (
        "[per-file-ignores]\n\"a[\" = [\"line-length\"]\n",
        "plume.toml:2: invalid pattern \"a[\" in per-file-ignores: unclosed character class; missing ']'",
    ),
];

#[test]
fn error_table() {
    for &(text, expected) in CONFIG_ERRORS {
        assert_eq!(error(text), expected, "config: {text:?}");
    }
    // `select` may name syntax-error.
    assert!(parse_config("select = [\"syntax-error\"]\n", Path::new("plume.toml")).is_ok());
    // An escaped `[` is a literal one.
    let s = settings(None, Some("exclude = ['a\\[']\n"));
    assert!(s.is_excluded(Path::new("/proj/a["), false));
}

#[test]
fn toml_errors_have_lines() {
    let e = parse_config("line-length = 1\nexclude = [\n", Path::new("plume.toml")).unwrap_err();
    assert_eq!(e.line, Some(2), "{e}");
    let e = parse_config("\nline-length = \"wide\"\n", Path::new("plume.toml")).unwrap_err();
    assert_eq!(e.line, Some(2), "{e}");
    assert!(e.message.contains("invalid type"), "{e}");
}

#[test]
fn rule_names_from_plan4_accepted() {
    for name in [
        "package-not-found",
        "source-not-found",
        "command-before-require",
        "unknown-method",
    ] {
        parse(&format!("ignore = [\"{name}\"]\n"));
    }
}

fn settings(user: Option<&str>, project: Option<&str>) -> Settings {
    let user =
        user.map(|t| parse_config(t, Path::new("/home/u/.config/plume/plume.toml")).unwrap());
    let project = project.map(parse);
    Settings::merge(user.as_ref(), project.as_ref(), Path::new("/cwd"))
}

/// `[project] tclsh` as `Settings::merge` reads it: a command on `PATH`
/// without a `/`, a path relative to its config with one, and `""` turns
/// the interpreter off. Discovery drops a project config's path first
/// (`project_tclsh_is_a_command_name`).
#[test]
fn tclsh() {
    for (project, want) in [
        ("[project]\ntclsh = \"tclsh8.6\"\n", Some("tclsh8.6")),
        (
            "[project]\ntclsh = \"./bin/tclsh\"\n",
            Some("/proj/./bin/tclsh"),
        ),
        (
            "[project]\ntclsh = \"/opt/tcl/bin/tclsh\"\n",
            Some("/opt/tcl/bin/tclsh"),
        ),
        ("[project]\ntclsh = \"\"\n", None),
        ("", Some("tclsh")),
    ] {
        assert_eq!(
            settings(None, Some(project)).tclsh.as_deref(),
            want,
            "{project}"
        );
    }
    // The user config's value, against its own directory, unless the project
    // sets one.
    let user = "[project]\ntclsh = \"bin/tclsh\"\n";
    assert_eq!(
        settings(Some(user), None).tclsh.as_deref(),
        Some("/home/u/.config/plume/bin/tclsh")
    );
    assert_eq!(
        settings(Some(user), Some("[project]\ntclsh = \"\"\n")).tclsh,
        None
    );
}

#[test]
fn merge_table() {
    let user = r#"line-length = 80
ignore = ["line-length"]
extend-ignore = ["unused-variable"]
"#;
    let s = settings(
        Some(user),
        Some("extend-ignore = [\"trailing-whitespace\"]\n"),
    );
    assert_eq!(s.line_length, 80);
    assert_eq!(
        s.ignore,
        ["line-length", "unused-variable", "trailing-whitespace"]
    );
    assert_eq!(s.root, Path::new("/proj"));
    let s = settings(
        Some(user),
        Some("ignore = [\"misplaced-comment\"]\nextend-ignore = [\"dynamic-code\"]\n"),
    );
    assert_eq!(s.ignore, ["misplaced-comment", "dynamic-code"]);
    // The project's value of a key wins over the user's.
    let s = settings(Some(user), Some("line-length = 90\n"));
    assert_eq!(s.line_length, 90);
    // No configs: the defaults, rooted at the cwd.
    let s = settings(None, None);
    assert_eq!(s.root, Path::new("/cwd"));
    assert_eq!(s.line_length, 100);
    assert_eq!(s.extensions, ["tcl", "tm", "sdc", "upf"]);
    assert!(s.select.is_empty() && s.ignore.is_empty());
    assert!(s.signatures.is_empty() && s.package_paths.is_empty() && s.known_globals.is_empty());
    assert_eq!(s.tclsh.as_deref(), Some("tclsh"));
    // User paths resolve against the user config's directory.
    let s = settings(Some("[project]\nsignatures = [\"s.toml\"]\n"), None);
    assert_eq!(
        s.signatures,
        [PathBuf::from("/home/u/.config/plume/s.toml")]
    );
}

#[test]
fn per_file_ignores_are_replaced() {
    let user = "[per-file-ignores]\n\"*.tcl\" = [\"line-length\"]\n";
    let project = "[per-file-ignores]\n\"gen/**\" = [\"unused-variable\"]\n";
    let s = settings(Some(user), Some(project));
    assert_eq!(s.ignored_for(Path::new("/proj/a.tcl")), [] as [&str; 0]);
    assert_eq!(
        s.ignored_for(Path::new("/proj/gen/a.tcl")),
        ["unused-variable"]
    );
    // The user's patterns are anchored at the project root too.
    let s = settings(
        Some("[per-file-ignores]\n\"gen/**\" = [\"line-length\"]\n"),
        Some(""),
    );
    assert_eq!(s.ignored_for(Path::new("/proj/gen/a.tcl")), ["line-length"]);
}

#[test]
fn exclude_semantics() {
    let s = settings(None, Some("exclude = [\"build/\", \"gen/**\"]\n"));
    let root = Path::new("/proj");
    assert!(s.is_excluded(&root.join("build"), true));
    assert!(s.is_excluded(&root.join("build/x.tcl"), false));
    assert!(s.is_excluded(&root.join("a/build"), true));
    // `build/` names a directory, not a file.
    assert!(!s.is_excluded(&root.join("a/build"), false));
    assert!(s.is_excluded(&root.join("gen/a/b.tcl"), false));
    assert!(!s.is_excluded(&root.join("x/gen/a.tcl"), false));
    assert!(!s.is_excluded(Path::new("/elsewhere/build/x.tcl"), false));
    assert!(!s.is_excluded(root, true));
    assert!(s.is_excluded(Path::new("/proj/./sub/../build/x.tcl"), false));
}

#[test]
fn per_file_ignores_semantics() {
    let s = settings(
        None,
        Some(
            "[per-file-ignores]\n\"tests/**\" = [\"unused-variable\"]\n\"*_gen.tcl\" = [\"line-length\"]\n",
        ),
    );
    let root = Path::new("/proj");
    assert_eq!(
        s.ignored_for(&root.join("tests/a.tcl")),
        ["unused-variable"]
    );
    assert_eq!(
        s.ignored_for(&root.join("tests/s/b.tcl")),
        ["unused-variable"]
    );
    assert_eq!(s.ignored_for(&root.join("src/tests.tcl")), [] as [&str; 0]);
    assert_eq!(s.ignored_for(&root.join("a/x_gen.tcl")), ["line-length"]);
    assert_eq!(
        s.ignored_for(&root.join("tests/y_gen.tcl")),
        ["line-length", "unused-variable"]
    );
}

#[test]
fn per_file_ignores_leading_and_trailing_slashes() {
    let s = settings(
        None,
        Some(
            "[per-file-ignores]\n\"./src/*.tcl\" = [\"line-length\"]\n\"/top.tcl\" = [\"unused-variable\"]\n\"docs/\" = [\"dynamic-code\"]\n",
        ),
    );
    let root = Path::new("/proj");
    // A leading `./` or `/` anchors at the root, as without it.
    assert_eq!(s.ignored_for(&root.join("src/a.tcl")), ["line-length"]);
    assert_eq!(s.ignored_for(&root.join("x/src/a.tcl")), [] as [&str; 0]);
    assert_eq!(s.ignored_for(&root.join("top.tcl")), ["unused-variable"]);
    // `/top.tcl` names the root's file, not any file named `top.tcl`.
    assert_eq!(s.ignored_for(&root.join("sub/top.tcl")), [] as [&str; 0]);
    // A trailing `/` matches everything below the directory.
    assert_eq!(s.ignored_for(&root.join("docs/a.tcl")), ["dynamic-code"]);
    assert_eq!(s.ignored_for(&root.join("docs/x/b.tcl")), ["dynamic-code"]);
    assert_eq!(s.ignored_for(&root.join("a/docs/c.tcl")), [] as [&str; 0]);
    assert_eq!(s.ignored_for(&root.join("docs.tcl")), [] as [&str; 0]);
}

#[test]
fn excluded_below_a_named_directory() {
    let s = settings(None, Some("exclude = [\"gen/\", \"keep/sub/\"]\n"));
    let root = Path::new("/proj");
    // Walking from the root, `gen` and everything in it is excluded.
    assert!(s.is_excluded_below(&root.join("gen/a.tcl"), false, root));
    // Walking from `gen` itself, only entries below it count.
    let gen_dir = root.join("gen");
    assert!(!s.is_excluded_below(&root.join("gen/a.tcl"), false, &gen_dir));
    assert!(!s.is_excluded_below(&root.join("gen/x/a.tcl"), false, &gen_dir));
    assert!(s.is_excluded_below(&root.join("gen/gen"), true, &gen_dir));
    assert!(s.is_excluded_below(&root.join("gen/gen/a.tcl"), false, &gen_dir));
    let keep = root.join("keep");
    assert!(s.is_excluded_below(&root.join("keep/sub"), true, &keep));
    assert!(s.is_excluded_below(&root.join("keep/sub/a.tcl"), false, &keep));
    assert!(!s.is_excluded_below(&root.join("keep/a.tcl"), false, &keep));
    // Walking from inside an excluded directory.
    let sub = root.join("keep/sub");
    assert!(!s.is_excluded_below(&root.join("keep/sub/a.tcl"), false, &sub));
}

#[test]
fn source_files() {
    let s = settings(None, Some("extensions = [\"inc\"]\n"));
    assert!(s.is_source_file(Path::new("a.inc")));
    assert!(s.is_source_file(Path::new("lib/pkgIndex.tcl")));
    assert!(!s.is_source_file(Path::new("a.tcl")));
    let defaults = settings(None, None);
    for name in ["a.tcl", "b.tm", "c.sdc", "d.upf"] {
        assert!(defaults.is_source_file(Path::new(name)), "{name}");
    }
    assert!(!defaults.is_source_file(Path::new("e.txt")));
    assert!(!defaults.is_source_file(Path::new("tcl")));
}

#[test]
fn discovery() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "plume.toml", "line-length = 50\n");
    let sub = write(root, "sub/plume.toml", "ignore = [\"line-length\"]\n");
    fs::create_dir_all(root.join("sub/deep")).unwrap();
    fs::create_dir_all(root.join("other")).unwrap();
    assert_eq!(
        find_project_config(&root.join("sub/deep")),
        Some(sub.clone())
    );
    assert_eq!(
        find_project_config(&root.join("other")),
        Some(root.join("plume.toml"))
    );
    let user = write(
        root,
        "user/plume.toml",
        "line-length = 70\nextend-ignore = [\"dynamic-code\"]\n",
    );
    let mut r = Resolver::new(root.to_owned(), Some(user.clone()), None).unwrap();
    // The nearest config alone, on top of the user's: no parent merge.
    let s = r.settings_for(Path::new("sub/deep")).unwrap();
    assert_eq!(s.root, root.join("sub"));
    assert_eq!(s.line_length, 70);
    assert_eq!(s.ignore, ["line-length"]);
    let s = r.settings_for(&root.join("other")).unwrap();
    assert_eq!(s.line_length, 50);
    assert_eq!(s.ignore, ["dynamic-code"]);
    // An explicit config governs every directory, rooted at the cwd.
    let explicit = write(root, "cfg/other.toml", "line-length = 33\n");
    let mut r = Resolver::new(root.to_owned(), None, Some(explicit)).unwrap();
    for dir in ["sub/deep", "other", "."] {
        let s = r.settings_for(Path::new(dir)).unwrap();
        assert_eq!(s.line_length, 33, "{dir}");
        assert_eq!(s.root, root);
    }
    // A user config that doesn't exist is no config; an explicit one is an
    // error.
    assert!(Resolver::new(root.to_owned(), Some(root.join("nope.toml")), None).is_ok());
    assert!(Resolver::new(root.to_owned(), None, Some(root.join("nope.toml"))).is_err());
}

#[test]
fn explicit_config_paths_are_relative_to_the_cwd() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(
        root,
        "shared/x.toml",
        "exclude = [\"src/skip/\"]\n[per-file-ignores]\n\"src/gen/**\" = [\"line-length\"]\n[project]\nsignatures = [\"sigs.toml\"]\npackage-paths = [\"lib\"]\n",
    );
    let user = write(
        root,
        "user/plume.toml",
        "[project]\nknown-globals = [\"g\"]\n",
    );
    let proj = root.join("proj");
    fs::create_dir_all(proj.join("src")).unwrap();
    let mut r = Resolver::new(
        proj.clone(),
        Some(user),
        Some(PathBuf::from("../shared/x.toml")),
    )
    .unwrap();
    let s = r.settings_for(Path::new("src")).unwrap();
    assert_eq!(s.root, proj);
    assert_eq!(s.signatures, [proj.join("sigs.toml")]);
    assert_eq!(s.package_paths, [proj.join("lib")]);
    assert!(s.is_excluded(&proj.join("src/skip"), true));
    assert!(!s.is_excluded(&root.join("shared/src/skip"), true));
    assert_eq!(s.ignored_for(&proj.join("src/gen/a.tcl")), ["line-length"]);
    // A discovered config's paths stay relative to the file.
    write(
        root,
        "proj/plume.toml",
        "[project]\nsignatures = [\"s.toml\"]\n",
    );
    let mut r = Resolver::new(root.to_owned(), None, None).unwrap();
    let s = r.settings_for(Path::new("proj/src")).unwrap();
    assert_eq!(s.root, proj);
    assert_eq!(s.signatures, [proj.join("s.toml")]);
}

/// A project config found by discovery names the interpreter
/// only as `tclsh` or `tclshX.Y` on `PATH`, or as an absolute path to one
/// outside the project (or turns it off); anything else
/// there (a path, or another command such as `make`, which runs the
/// repository's Makefile) is ignored, with no interpreter at all, and
/// recorded so `check` can warn. The user config and a `--config` file may
/// give any command or path.
#[test]
fn project_tclsh_is_a_command_name() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let project = |tclsh: &str, user: Option<&PathBuf>| {
        let config = write(
            root,
            "proj/plume.toml",
            &format!("[project]\ntclsh = \"{tclsh}\"\n"),
        );
        let mut r = Resolver::new(root.to_owned(), user.cloned(), None).unwrap();
        (r.settings_for(Path::new("proj")).unwrap(), config)
    };
    for name in ["tclsh", "tclsh8.6", "tclsh86", "tclsh9.0"] {
        let (s, _) = project(name, None);
        assert_eq!(s.tclsh.as_deref(), Some(name));
        assert_eq!(s.ignored_tclsh, None);
    }
    for path in [
        "./fake",
        "bin/tclsh",
        "make",
        "pytest",
        "yes",
        "wish",
        "tclsh-wrapper",
        "tclsh8.6 -x",
        "mytclsh",
        // An absolute path must end in `tclsh` or `tclshX.Y`.
        "/opt/tcl/bin/make",
        "/usr/bin/tclsh-wrapper",
        "/opt/tcl/bin/",
        // And must not lie inside the project (CI checkouts have
        // predictable locations), lexically or through `..`.
        "/PROJ/tclsh",
        "/PROJ/bin/tclsh8.6",
        "/PROJ/sub/../tclsh",
    ] {
        let path = &path.replace("/PROJ", &root.join("proj").to_string_lossy());
        let (s, config) = project(path, None);
        assert_eq!(s.tclsh, None, "{path}");
        assert_eq!(s.ignored_tclsh, Some(config), "{path}");
    }
    // An absolute path to a `tclsh` outside the project is kept, whether or
    // not the file exists.
    for path in [
        "/opt/tcl/bin/tclsh",
        "/opt/tcl/bin/tclsh8.6",
        "/usr/bin/tclsh9.0",
    ] {
        let (s, _) = project(path, None);
        assert_eq!(s.tclsh.as_deref(), Some(path), "{path}");
        assert_eq!(s.ignored_tclsh, None, "{path}");
    }
    // A symlink outside the project that points into it is refused.
    #[cfg(unix)]
    {
        let inside = root.join("proj/shipped");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::write(inside.join("tclsh"), "").unwrap();
        let outside = root.join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&inside, outside.join("link")).unwrap();
        let path = outside.join("link/tclsh").to_string_lossy().into_owned();
        let (s, config) = project(&path, None);
        assert_eq!(s.tclsh, None);
        assert_eq!(s.ignored_tclsh, Some(config));
    }
    let (s, _) = project("", None);
    assert_eq!(s.tclsh, None);
    assert_eq!(s.ignored_tclsh, None);

    // The user config's path is kept, unless the project sets one: that is
    // ignored, not replaced by the user's.
    let user = write(
        root,
        "user/plume.toml",
        "[project]\ntclsh = \"bin/tclsh\"\n",
    );
    let user_tclsh = root.join("user/bin/tclsh").to_string_lossy().into_owned();
    write(root, "proj/plume.toml", "");
    let mut r = Resolver::new(root.to_owned(), Some(user.clone()), None).unwrap();
    let s = r.settings_for(Path::new("proj")).unwrap();
    assert_eq!(s.tclsh.as_deref(), Some(user_tclsh.as_str()));
    assert_eq!(s.ignored_tclsh, None);
    let (s, config) = project("./fake", Some(&user));
    assert_eq!(s.tclsh, None);
    assert_eq!(s.ignored_tclsh, Some(config));
    let (s, _) = project("tclsh8.6", Some(&user));
    assert_eq!(s.tclsh.as_deref(), Some("tclsh8.6"));

    // A `--config` file's path is kept, relative to the cwd.
    let explicit = write(root, "cfg/x.toml", "[project]\ntclsh = \"./fake\"\n");
    let proj = root.join("proj");
    let mut r = Resolver::new(proj.clone(), None, Some(explicit)).unwrap();
    let s = r.settings_for(Path::new(".")).unwrap();
    let want = proj.join("./fake").to_string_lossy().into_owned();
    assert_eq!(s.tclsh.as_deref(), Some(want.as_str()));
    assert_eq!(s.ignored_tclsh, None);
}

#[test]
fn broken_config_fails_only_its_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "bad/plume.toml", "line-lenght = 1\n");
    fs::create_dir_all(root.join("good")).unwrap();
    let mut r = Resolver::new(root.to_owned(), None, None).unwrap();
    let e = r.settings_for(Path::new("bad")).unwrap_err();
    assert!(
        e.to_string()
            .ends_with("plume.toml:1: unknown key \"line-lenght\" (did you mean \"line-length\"?)"),
        "{e}"
    );
    assert!(r.settings_for(Path::new("good")).is_ok());
    // Cached, and still an error.
    assert!(r.settings_for(Path::new("bad")).is_err());
}

#[test]
fn user_config_path_table() {
    let os = |s: &'static str| Some(OsStr::new(s));
    assert_eq!(
        user_config_path(os("/x"), os("/h")),
        Some(PathBuf::from("/x/plume/plume.toml"))
    );
    assert_eq!(
        user_config_path(None, os("/h")),
        Some(PathBuf::from("/h/.config/plume/plume.toml"))
    );
    assert_eq!(
        user_config_path(os(""), os("/h")),
        Some(PathBuf::from("/h/.config/plume/plume.toml"))
    );
    // A relative `XDG_CONFIG_HOME` is ignored too (XDG Base Directory spec).
    assert_eq!(
        user_config_path(os("rel/cfg"), os("/h")),
        Some(PathBuf::from("/h/.config/plume/plume.toml"))
    );
    assert_eq!(user_config_path(None, None), None);
    assert_eq!(user_config_path(os(""), os("")), None);
}

#[test]
fn a_folder_is_the_root_of_the_directories_it_holds_that_have_no_project_config() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (cwd, outer, inner) = (
        root.join("cwd"),
        root.join("outer"),
        root.join("outer/inner"),
    );
    for dir in [&cwd, &outer, &inner, &root.join("elsewhere")] {
        fs::create_dir_all(dir).unwrap();
    }
    write(root, "outer/inner/proj/plume.toml", "line-length = 33\n");
    let mut r = Resolver::new(cwd.clone(), None, None)
        .unwrap()
        .with_folders(vec![outer.clone(), inner.clone()]);
    let roots = [
        // Under the inner folder, which is the innermost.
        (inner.join("deep/er"), &inner),
        (inner.clone(), &inner),
        // Under only the outer folder.
        (outer.join("lib"), &outer),
        (outer.clone(), &outer),
        // Under neither: the cwd.
        (root.join("elsewhere"), &cwd),
        (cwd.clone(), &cwd),
    ];
    for (dir, expected) in roots {
        assert_eq!(r.settings_for(&dir).unwrap().root, *expected, "{dir:?}");
    }
    // A project config still wins, and its directory is the root.
    let s = r.settings_for(&inner.join("proj/src")).unwrap();
    assert_eq!((s.root.clone(), s.line_length), (inner.join("proj"), 33));
    // A folder that merely shares a name prefix doesn't hold the directory.
    fs::create_dir_all(root.join("outer-two")).unwrap();
    assert_eq!(r.settings_for(&root.join("outer-two")).unwrap().root, cwd);
    // Without folders the cwd is the root, as before.
    let mut plain = Resolver::new(cwd.clone(), None, None).unwrap();
    assert_eq!(plain.settings_for(&inner).unwrap().root, cwd);
}

#[test]
fn mode() {
    // The project's value, else the user's, else `standard`.
    for (user, project, want) in [
        (None, None, Mode::Standard),
        (None, Some("mode = \"minimal\"\n"), Mode::Minimal),
        (Some("mode = \"strict\"\n"), None, Mode::Strict),
        (Some("mode = \"strict\"\n"), Some(""), Mode::Strict),
        (
            Some("mode = \"strict\"\n"),
            Some("mode = \"standard\"\n"),
            Mode::Standard,
        ),
    ] {
        assert_eq!(settings(user, project).mode, want, "{user:?} {project:?}");
    }
    assert_eq!(
        error("\nmode = \"strit\"\n"),
        "plume.toml:2: unknown mode \"strit\" (did you mean \"strict\"?)"
    );
    assert_eq!(
        error("mode = \"none-of-them\"\n"),
        "plume.toml:1: unknown mode \"none-of-them\""
    );
    assert_eq!(
        error("mode = 1\n"),
        "plume.toml:1: invalid type: integer `1`, expected a string"
    );
}

/// `[project.env]`: a value that starts with `./` or `../`, or is `.` or
/// `..`, is a path relative to the config file.
#[test]
fn project_env() {
    let table = |s: &Settings| -> Vec<(String, String)> {
        s.env
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    };
    let pairs = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
        rows.iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    };
    let text = "[project.env]\nPDK = \"sky130A\"\nSCRIPTS_DIR = \"./scripts\"\nUP = \"../x\"\nHERE = \".\"\nPARENT = \"..\"\nABS = \"/a/b\"\nDOT = \".x\"\nEMPTY = \"\"\n";
    assert_eq!(
        table(&settings(None, Some(text))),
        pairs(&[
            ("ABS", "/a/b"),
            ("DOT", ".x"),
            ("EMPTY", ""),
            ("HERE", "/proj"),
            ("PARENT", "/"),
            ("PDK", "sky130A"),
            ("SCRIPTS_DIR", "/proj/scripts"),
            ("UP", "/x"),
        ])
    );
    assert!(settings(None, None).env.is_empty());
    // The project's table replaces the user's.
    let user = "[project.env]\nA = \"1\"\nB = \"2\"\n";
    assert_eq!(
        table(&settings(Some(user), Some("[project.env]\nB = \"3\"\n"))),
        pairs(&[("B", "3")])
    );
    assert_eq!(
        table(&settings(Some(user), Some(""))),
        pairs(&[("A", "1"), ("B", "2")])
    );
    assert_eq!(
        error("[project.env]\nA = 1\n"),
        "plume.toml:2: invalid type: integer `1`, expected a string"
    );
    assert_eq!(
        error("[project]\nenv = \"x\"\n"),
        "plume.toml:2: invalid type: string \"x\", expected a table"
    );
}
