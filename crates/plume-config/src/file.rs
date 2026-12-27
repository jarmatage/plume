//! One `plume.toml`: parsing and validation.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use plume_lint::{Mode, RULES, rule};
use serde::Deserialize;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::settings::{exclude_pattern_error, normalize, per_file_glob};
use crate::suggest::suggest;

/// A config file that can't be read or isn't valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    /// The config file.
    pub path: PathBuf,
    /// 1-based.
    pub line: Option<u32>,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{}: {}", self.path.display(), line, self.message),
            None => write!(f, "{}: {}", self.path.display(), self.message),
        }
    }
}

impl std::error::Error for ConfigError {}

/// One parsed config file. Every path is absolute; `signatures` and
/// `package_paths` are resolved against `base`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFile {
    /// The file itself.
    pub path: PathBuf,
    /// The directory relative paths in the file are relative to: the
    /// file's own directory, or the cwd for a `--config` file. A project
    /// config's `exclude` and `per-file-ignores` patterns are anchored
    /// here too.
    pub base: PathBuf,
    /// `line-length`: the longest line `line-length` accepts.
    pub line_length: Option<usize>,
    /// `exclude`: glob patterns of files and directories to skip.
    pub exclude: Option<Vec<String>>,
    /// `respect-gitignore`: whether a walk skips what `.gitignore` ignores.
    pub respect_gitignore: Option<bool>,
    /// Without leading dots.
    pub extensions: Option<Vec<String>>,
    /// `mode`: which rules a check starts from.
    pub mode: Option<Mode>,
    /// `cache`: whether `check` keeps summaries on disk between runs.
    pub cache: Option<bool>,
    /// `select`: rules to turn on beside the mode's.
    pub select: Option<Vec<String>>,
    /// `ignore`: rules to turn off.
    pub ignore: Option<Vec<String>>,
    /// `extend-ignore`: rules to turn off on top of an inherited `ignore`.
    pub extend_ignore: Vec<String>,
    /// `(glob, rules)`, by glob.
    pub per_file_ignores: Option<Vec<(String, Vec<String>)>>,
    /// `[project] package-paths`: directories to search for packages.
    pub package_paths: Option<Vec<PathBuf>>,
    /// `[project] signatures`: signature files to load.
    pub signatures: Option<Vec<PathBuf>>,
    /// `[project] known-globals`: global variables the tool defines.
    pub known_globals: Option<Vec<String>>,
    /// The Tcl interpreter asked for its `auto_path`: a command looked up on
    /// `PATH`, a path resolved against `base` when it has a `/`, or `""`
    /// for none.
    pub tclsh: Option<String>,
    /// `[project.env]`: environment variables and their values, a path
    /// relative to `base` already resolved.
    pub env: Option<BTreeMap<String, String>>,
}

const KEYS: &[&str] = &[
    "line-length",
    "exclude",
    "respect-gitignore",
    "extensions",
    "mode",
    "cache",
    "select",
    "ignore",
    "extend-ignore",
    "per-file-ignores",
    "project",
];

const PROJECT_KEYS: &[&str] = &[
    "package-paths",
    "signatures",
    "known-globals",
    "tclsh",
    "env",
];

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", expecting = "a table")]
struct RawConfig {
    line_length: Option<Spanned<i64>>,
    exclude: Option<Vec<Spanned<String>>>,
    respect_gitignore: Option<bool>,
    extensions: Option<Vec<String>>,
    mode: Option<Spanned<String>>,
    cache: Option<bool>,
    select: Option<Vec<Spanned<String>>>,
    ignore: Option<Vec<Spanned<String>>>,
    extend_ignore: Option<Vec<Spanned<String>>>,
    per_file_ignores: Option<BTreeMap<Spanned<String>, Vec<Spanned<String>>>>,
    project: Option<RawProject>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", expecting = "a table")]
struct RawProject {
    package_paths: Option<Vec<String>>,
    signatures: Option<Vec<String>>,
    known_globals: Option<Vec<String>>,
    tclsh: Option<String>,
    env: Option<BTreeMap<String, String>>,
}

/// Read and parse the config file at `path`.
///
/// # Errors
///
/// The file can't be read, or [`parse_config`] rejects its text.
pub fn load_config(path: &Path) -> Result<ConfigFile, ConfigError> {
    load(path, None)
}

/// Read and parse the config file at `path`, with its relative paths
/// relative to `base` instead of the file's directory.
pub(crate) fn load_config_relative_to(path: &Path, base: &Path) -> Result<ConfigFile, ConfigError> {
    load(path, Some(base))
}

fn load(path: &Path, base: Option<&Path>) -> Result<ConfigFile, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|e| ConfigError {
        path: path.to_owned(),
        line: None,
        message: e.to_string(),
    })?;
    parse(&text, path, base)
}

/// Parse and validate the text of the config file at `path`.
///
/// # Errors
///
/// The first problem found: invalid TOML, an unknown key (with the nearest
/// known one as a suggestion), or a value of the wrong type.
pub fn parse_config(text: &str, path: &Path) -> Result<ConfigFile, ConfigError> {
    parse(text, path, None)
}

fn parse(text: &str, path: &Path, base: Option<&Path>) -> Result<ConfigFile, ConfigError> {
    let cx = Cx { text, path };
    let table = DeTable::parse(text).map_err(|e| cx.toml_error(&e))?;
    cx.check_keys(table.get_ref())?;
    let raw: RawConfig = toml::from_str(text).map_err(|e| cx.toml_error(&e))?;
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let base = match base {
        Some(base) => base.to_owned(),
        None => absolute
            .parent()
            .map_or_else(|| PathBuf::from("/"), Path::to_owned),
    };
    let line_length = match raw.line_length {
        None => None,
        Some(n) => match usize::try_from(*n.get_ref()) {
            Ok(n) if n >= 1 => Some(n),
            _ => return Err(cx.err(n.span().start, "line-length must be at least 1".into())),
        },
    };
    let mode = raw.mode.map(|name| cx.mode(&name)).transpose()?;
    let rules = |list: Option<Vec<Spanned<String>>>, key: &str, ignores: bool| {
        list.map(|names| cx.rules(names, key, ignores)).transpose()
    };
    let select = rules(raw.select, "select", false)?;
    let ignore = rules(raw.ignore, "ignore", true)?;
    let extend_ignore = rules(raw.extend_ignore, "extend-ignore", true)?.unwrap_or_default();
    let exclude = raw.exclude.map(|p| cx.exclude(p)).transpose()?;
    let per_file_ignores = raw
        .per_file_ignores
        .map(|table| cx.per_file_ignores(table))
        .transpose()?;
    let project = raw.project;
    let paths = |list: Option<Vec<String>>| {
        list.map(|l| l.into_iter().map(|p| base.join(p)).collect::<Vec<_>>())
    };
    // A command name stays as it is, to be looked up on `PATH`.
    let tclsh = |value: Option<String>| {
        value.map(|v| {
            if v.contains('/') {
                base.join(v).to_string_lossy().into_owned()
            } else {
                v
            }
        })
    };
    let env = |table: Option<BTreeMap<String, String>>| {
        table.map(|t| {
            t.into_iter()
                .map(|(name, value)| (name, env_value(value, &base)))
                .collect()
        })
    };
    let (package_paths, signatures, known_globals, tclsh, env) = match project {
        Some(p) => (
            paths(p.package_paths),
            paths(p.signatures),
            p.known_globals,
            tclsh(p.tclsh),
            env(p.env),
        ),
        None => (None, None, None, None, None),
    };
    Ok(ConfigFile {
        path: absolute,
        base: base.clone(),
        line_length,
        exclude,
        respect_gitignore: raw.respect_gitignore,
        extensions: raw.extensions.map(|exts| {
            exts.into_iter()
                .map(|e| e.strip_prefix('.').map(str::to_owned).unwrap_or(e))
                .collect()
        }),
        mode,
        cache: raw.cache,
        select,
        ignore,
        extend_ignore,
        per_file_ignores,
        package_paths,
        signatures,
        known_globals,
        tclsh,
        env,
    })
}

/// A value of `[project.env]`: one that is `.` or `..`, or starts with `./`
/// or `../`, is a path relative to `base`; any other is used as written.
fn env_value(value: String, base: &Path) -> String {
    let relative =
        matches!(value.as_str(), "." | "..") || value.starts_with("./") || value.starts_with("../");
    if relative {
        normalize(&base.join(value)).to_string_lossy().into_owned()
    } else {
        value
    }
}

/// A deserializer message in TOML's terms: serde says `i64`, `sequence`
/// and `map` where TOML says integer, array and table.
fn toml_terms(message: &str) -> String {
    let Some((found, expected)) = message
        .strip_prefix("invalid type: ")
        .and_then(|m| m.split_once(", expected "))
    else {
        return message.to_owned();
    };
    // An integer beyond TOML's 64 bits.
    if let Some(integer) = found.strip_suffix(" as i128") {
        return format!("{integer} is out of range");
    }
    let found = match found {
        "map" => "table",
        "sequence" => "array",
        other => other,
    };
    let expected = match expected {
        "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" | "usize" | "isize" => {
            "an integer"
        }
        "f32" | "f64" => "a float",
        "a sequence" => "an array",
        "a map" => "a table",
        "bool" => "a boolean",
        other => other,
    };
    format!("invalid type: {found}, expected {expected}")
}

struct Cx<'a> {
    text: &'a str,
    path: &'a Path,
}

impl Cx<'_> {
    fn err(&self, offset: usize, message: String) -> ConfigError {
        ConfigError {
            path: self.path.to_owned(),
            line: Some(self.line_of(offset)),
            message,
        }
    }

    fn toml_error(&self, e: &toml::de::Error) -> ConfigError {
        ConfigError {
            path: self.path.to_owned(),
            line: e.span().map(|s| self.line_of(s.start)),
            message: toml_terms(e.message().trim_end()),
        }
    }

    fn line_of(&self, offset: usize) -> u32 {
        let end = offset.min(self.text.len());
        // One line more than the newlines before the offset.
        let line = self.text.as_bytes()[..end].split(|&b| b == b'\n').count();
        u32::try_from(line).unwrap_or(u32::MAX)
    }

    /// Unknown keys, at the top level and in `[project]`; of several, the
    /// first in the file.
    fn check_keys(&self, table: &DeTable) -> Result<(), ConfigError> {
        let mut first: Option<(usize, ConfigError)> = None;
        let mut unknown = |key: &Spanned<_>, name: &str, known: &[&str], prefix: &str| {
            let at = key.span().start;
            if first.as_ref().is_none_or(|(start, _)| at < *start) {
                first = Some((at, self.unknown_key(key, name, known, prefix)));
            }
        };
        for (key, value) in table {
            let name = key.get_ref().as_ref();
            if !KEYS.contains(&name) {
                unknown(key, name, KEYS, "");
            }
            if name == "project"
                && let DeValue::Table(project) = value.get_ref()
            {
                for (key, _) in project {
                    let name = key.get_ref().as_ref();
                    if !PROJECT_KEYS.contains(&name) {
                        unknown(key, name, PROJECT_KEYS, "project.");
                    }
                }
            }
        }
        match first {
            Some((_, e)) => Err(e),
            None => Ok(()),
        }
    }

    fn invalid_pattern(&self, pattern: &Spanned<String>, key: &str, why: &str) -> ConfigError {
        let message = format!("invalid pattern \"{}\" in {key}: {why}", pattern.get_ref());
        self.err(pattern.span().start, message)
    }

    fn unknown_key<T>(
        &self,
        key: &Spanned<T>,
        name: &str,
        known: &[&str],
        prefix: &str,
    ) -> ConfigError {
        let message = match suggest(name, known.iter().copied()) {
            Some(s) => format!("unknown key \"{prefix}{name}\" (did you mean \"{prefix}{s}\"?)"),
            None => format!("unknown key \"{prefix}{name}\""),
        };
        self.err(key.span().start, message)
    }

    /// The mode `name` names.
    fn mode(&self, name: &Spanned<String>) -> Result<Mode, ConfigError> {
        let text = name.get_ref();
        Mode::parse(text).ok_or_else(|| {
            let message = match suggest(text, Mode::ALL.map(Mode::name)) {
                Some(s) => format!("unknown mode \"{text}\" (did you mean \"{s}\"?)"),
                None => format!("unknown mode \"{text}\""),
            };
            self.err(name.span().start, message)
        })
    }

    /// The rule names of a list, each known; `syntax-error` can't be in an
    /// ignore list.
    fn rules(
        &self,
        names: Vec<Spanned<String>>,
        key: &str,
        ignores: bool,
    ) -> Result<Vec<String>, ConfigError> {
        names
            .into_iter()
            .map(|name| {
                let at = name.span().start;
                let name = name.into_inner();
                if rule(&name).is_none() {
                    let message = match suggest(&name, RULES.iter().map(|r| r.name)) {
                        Some(s) => {
                            format!("unknown rule \"{name}\" in {key} (did you mean \"{s}\"?)")
                        }
                        None => format!("unknown rule \"{name}\" in {key}"),
                    };
                    return Err(self.err(at, message));
                }
                if ignores && name == "syntax-error" {
                    return Err(self.err(at, "syntax-error can't be ignored".into()));
                }
                Ok(name)
            })
            .collect()
    }

    /// The patterns of `exclude`, each checked.
    fn exclude(&self, patterns: Vec<Spanned<String>>) -> Result<Vec<String>, ConfigError> {
        patterns
            .into_iter()
            .map(|pattern| {
                if let Some(e) = exclude_pattern_error(pattern.get_ref()) {
                    return Err(self.invalid_pattern(&pattern, "exclude", &e));
                }
                Ok(pattern.into_inner())
            })
            .collect()
    }

    /// The globs of `[per-file-ignores]`, each with its rules, all checked.
    fn per_file_ignores(
        &self,
        table: BTreeMap<Spanned<String>, Vec<Spanned<String>>>,
    ) -> Result<Vec<(String, Vec<String>)>, ConfigError> {
        table
            .into_iter()
            .map(|(glob, names)| {
                if let Err(e) = per_file_glob(glob.get_ref()) {
                    let e = e.kind().to_string();
                    return Err(self.invalid_pattern(&glob, "per-file-ignores", &e));
                }
                Ok((
                    glob.into_inner(),
                    self.rules(names, "per-file-ignores", true)?,
                ))
            })
            .collect()
    }
}
