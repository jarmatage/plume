//! `plume.toml`: parsing and validation, discovery, and merging into the
//! settings that apply to one file.
//!
//! A file's settings come from at most two config files: the user config
//! (`$XDG_CONFIG_HOME/plume/plume.toml`) and the nearest project config
//! (`plume.toml` in the file's directory or an ancestor), or an explicit
//! `--config` file instead of the project one.
//!
//! ```
//! use std::path::Path;
//!
//! let text = "line-length = 80\n";
//! let file = plume_config::parse_config(text, Path::new("/w/plume.toml"))?;
//! let settings = plume_config::Settings::merge(None, Some(&file), Path::new("/w"));
//! assert_eq!(settings.line_length, 80);
//! # Ok::<(), plume_config::ConfigError>(())
//! ```

mod discover;
mod file;
mod settings;
mod suggest;

pub use discover::{Resolver, find_project_config, user_config_path};
pub use file::{ConfigError, ConfigFile, load_config, parse_config};
pub use settings::Settings;
pub use suggest::suggest;
