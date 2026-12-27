//! Renders the embedded WinuxCmd applet completion tables as static Rust
//! data (`$OUT_DIR/winuxcmd_embedded_defs.rs`, included by
//! `src/completion/winuxcmd_assets.rs`): integer tables over one shared,
//! de-duplicated text blob, so the data needs no load-time relocations.
//!
//! The tables are the TOML files `WINUXCMD_COMPLETION_TOMLS` embeds; this
//! script reads the same list, in the same order, out of that module's
//! `include_str!` entries. Parsing them with serde/toml at every
//! interactive start was 56% of its instructions; parsing them here moves
//! that work to compile time.
//!
//! Only shapes that map one-to-one onto the runtime's serde types are
//! pre-parsed (see `Command::parse`). Anything else (an unknown key, a
//! `values_from_command` source, subcommand flags, a TOML syntax error)
//! is emitted as its TOML text, which the runtime parses with serde
//! exactly as before, so no table can change meaning here.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const ASSET_MODULE: &str = "src/completion/winuxcmd_assets.rs";
const INCLUDE_PREFIX: &str = "include_str!(\"../../assets/completions/winuxcmd/";
const ASSET_DIR: &str = "assets/completions/winuxcmd";

fn main() {
    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ASSET_MODULE}");

    let module = std::fs::read_to_string(manifest_dir.join(ASSET_MODULE))
        .unwrap_or_else(|e| panic!("cannot read {ASSET_MODULE}: {e}"));

    let mut tables = Tables::default();
    for file_name in included_files(&module) {
        let path = manifest_dir.join(ASSET_DIR).join(file_name);
        println!("cargo:rerun-if-changed={}", path.display());
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let table = source.parse::<toml::Table>().ok();
        match table.as_ref().and_then(Command::parse) {
            Some(command) => tables.push_command(&command),
            None => {
                // Left to the runtime serde parse: still correct, just not
                // pre-parsed. Visible in build output so it gets noticed.
                println!(
                    "cargo:warning=winuxcmd completion {file_name} is parsed at runtime \
                     (shape not modeled by build.rs)"
                );
                let stem = file_name.strip_suffix(".toml").unwrap_or(file_name);
                tables.push_toml(stem, &source);
            }
        }
    }

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    write_if_changed(&out_dir.join("winuxcmd_embedded_defs.rs"), &tables.render());
}

/// File names of the `include_str!` entries, in module order.
fn included_files(module: &str) -> Vec<&str> {
    module
        .match_indices(INCLUDE_PREFIX)
        .map(|(at, _)| {
            let rest = &module[at + INCLUDE_PREFIX.len()..];
            let end = rest
                .find("\")")
                .unwrap_or_else(|| panic!("unterminated include_str! in {ASSET_MODULE}"));
            &rest[..end]
        })
        .collect()
}

fn write_if_changed(path: &Path, contents: &str) {
    if std::fs::read_to_string(path).is_ok_and(|old| old == contents) {
        return;
    }
    std::fs::write(path, contents)
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
}

/// One pre-parsed table, mirroring the serde types field for field.
struct Command<'a> {
    command: &'a str,
    description: Option<&'a str>,
    flags: Vec<Flag<'a>>,
    subcommands: Vec<Subcommand<'a>>,
}

struct Flag<'a> {
    short: Option<&'a str>,
    long: Option<&'a str>,
    description: Option<&'a str>,
    takes_value: bool,
    values: Values<'a>,
}

enum Values<'a> {
    Opaque,
    List(Vec<&'a str>),
    Path,
}

struct Subcommand<'a> {
    name: &'a str,
    description: Option<&'a str>,
}

impl<'a> Command<'a> {
    /// `None` unless the table is exactly a shape the serde types read the
    /// same way:
    ///   command      = string (required)
    ///   description  = string
    ///   flags        = array of flag tables (`Flag::parse`)
    ///   subcommands  = array of { name = string (required), description = string }
    fn parse(table: &'a toml::Table) -> Option<Self> {
        let mut command = None;
        let mut description = None;
        let mut flags = Vec::new();
        let mut subcommands = Vec::new();
        for (key, value) in table {
            match key.as_str() {
                "command" => command = Some(value.as_str()?),
                "description" => description = Some(value.as_str()?),
                "flags" => {
                    for flag in value.as_array()? {
                        flags.push(Flag::parse(flag.as_table()?)?);
                    }
                }
                "subcommands" => {
                    for subcommand in value.as_array()? {
                        subcommands.push(Subcommand::parse(subcommand.as_table()?)?);
                    }
                }
                _ => return None,
            }
        }
        Some(Command {
            command: command?,
            description,
            flags,
            subcommands,
        })
    }
}

impl<'a> Flag<'a> {
    /// Keys: `short`, `long`, `description` (strings), `takes_value`
    /// (bool), and at most one value source: `values` (array of strings)
    /// or `values_from = "path"`.
    fn parse(table: &'a toml::Table) -> Option<Self> {
        let mut flag = Flag {
            short: None,
            long: None,
            description: None,
            takes_value: false,
            values: Values::Opaque,
        };
        for (key, value) in table {
            match key.as_str() {
                "short" => flag.short = Some(value.as_str()?),
                "long" => flag.long = Some(value.as_str()?),
                "description" => flag.description = Some(value.as_str()?),
                "takes_value" => flag.takes_value = value.as_bool()?,
                "values" => {
                    if !matches!(flag.values, Values::Opaque) {
                        return None;
                    }
                    let items = value.as_array()?;
                    let list = items
                        .iter()
                        .map(toml::Value::as_str)
                        .collect::<Option<_>>()?;
                    flag.values = Values::List(list);
                }
                "values_from" => {
                    if !matches!(flag.values, Values::Opaque) || value.as_str()? != "path" {
                        return None;
                    }
                    flag.values = Values::Path;
                }
                _ => return None,
            }
        }
        Some(flag)
    }
}

impl<'a> Subcommand<'a> {
    /// Keys: `name` (required) and `description`.
    fn parse(table: &'a toml::Table) -> Option<Self> {
        let mut name = None;
        let mut description = None;
        for (key, value) in table {
            match key.as_str() {
                "name" => name = Some(value.as_str()?),
                "description" => description = Some(value.as_str()?),
                _ => return None,
            }
        }
        Some(Subcommand {
            name: name?,
            description,
        })
    }
}

/// The emitted tables, as Rust source fragments, plus the shared text.
#[derive(Default)]
struct Tables {
    text: String,
    interned: HashMap<String, (usize, usize)>,
    defs: Vec<String>,
    flags: Vec<String>,
    values: Vec<String>,
    subcommands: Vec<String>,
}

impl Tables {
    /// `Span { .. }` of `value` in the shared text (identical strings share
    /// one copy).
    fn span(&mut self, value: &str) -> String {
        let (start, len) = match self.interned.get(value) {
            Some(span) => *span,
            None => {
                let span = (self.text.len(), value.len());
                self.text.push_str(value);
                self.interned.insert(value.to_owned(), span);
                span
            }
        };
        assert!(
            u32::try_from(start + len).is_ok(),
            "embedded completion text exceeds u32"
        );
        format!("Span {{ start: {start}, len: {len} }}")
    }

    fn opt_span(&mut self, value: Option<&str>) -> String {
        match value {
            Some(value) => format!("Some({})", self.span(value)),
            None => "None".to_string(),
        }
    }

    fn push_command(&mut self, command: &Command<'_>) {
        let name = self.span(command.command);
        let description = self.opt_span(command.description);
        let flags_start = self.flags.len();
        for flag in &command.flags {
            let short = self.opt_span(flag.short);
            let long = self.opt_span(flag.long);
            let description = self.opt_span(flag.description);
            let values = match &flag.values {
                Values::Opaque => "EmbeddedValues::Opaque".to_string(),
                Values::Path => "EmbeddedValues::Path".to_string(),
                Values::List(list) => {
                    let start = self.values.len();
                    for value in list {
                        let span = self.span(value);
                        self.values.push(span);
                    }
                    format!(
                        "EmbeddedValues::List {{ start: {start}, count: {} }}",
                        list.len()
                    )
                }
            };
            self.flags.push(format!(
                "EmbeddedFlag {{ short: {short}, long: {long}, description: {description}, \
                 takes_value: {}, values: {values} }}",
                flag.takes_value
            ));
        }
        let subcommands_start = self.subcommands.len();
        for subcommand in &command.subcommands {
            let name = self.span(subcommand.name);
            let description = self.opt_span(subcommand.description);
            self.subcommands.push(format!(
                "EmbeddedSubcommand {{ name: {name}, description: {description} }}"
            ));
        }
        self.defs.push(format!(
            "EmbeddedDef {{ toml: None, command: {name}, description: {description}, \
             flags: ({flags_start}, {}), subcommands: ({subcommands_start}, {}) }}",
            command.flags.len(),
            command.subcommands.len()
        ));
    }

    /// A table left to the runtime parse: its TOML text, and its file stem
    /// as the name its parse warning uses.
    fn push_toml(&mut self, stem: &str, source: &str) {
        let toml = self.span(source);
        let name = self.span(stem);
        self.defs.push(format!(
            "EmbeddedDef {{ toml: Some({toml}), command: {name}, description: None, \
             flags: (0, 0), subcommands: (0, 0) }}"
        ));
    }

    fn render(&self) -> String {
        let mut out = String::from("// Generated by niubash-runtime/build.rs; do not edit.\n");
        writeln!(
            out,
            "static WINUXCMD_EMBEDDED_TEXT: &str = {:?};",
            self.text
        )
        .unwrap();
        for (name, ty, items) in [
            ("WINUXCMD_EMBEDDED_DEFS", "EmbeddedDef", &self.defs),
            ("WINUXCMD_EMBEDDED_FLAGS", "EmbeddedFlag", &self.flags),
            ("WINUXCMD_EMBEDDED_VALUES", "Span", &self.values),
            (
                "WINUXCMD_EMBEDDED_SUBCOMMANDS",
                "EmbeddedSubcommand",
                &self.subcommands,
            ),
        ] {
            writeln!(out, "static {name}: [{ty}; {}] = [", items.len()).unwrap();
            for item in items {
                writeln!(out, "    {item},").unwrap();
            }
            out.push_str("];\n");
        }
        out
    }
}
