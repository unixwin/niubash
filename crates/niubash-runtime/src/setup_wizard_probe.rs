/// A curated setup preset: an alias-comfort level for `niu setup --preset`.
/// The plugin/theme parts of presets retired with the built-in stack
/// (niubash#145); what remains is aliases plus display preferences.
#[derive(Debug, Clone)]
pub struct Preset {
    pub name: String,
    pub summary: String,
    pub cwd_style: String,
    pub completion_style: String,
    /// Aliases always written into the rc.
    pub aliases: BTreeMap<String, String>,
    /// Binary -> aliases written only when the binary is on PATH.
    pub conditional_aliases: BTreeMap<String, BTreeMap<String, String>>,
}

impl Preset {
    /// Look up a built-in preset by name; panics only on a programmer error.
    fn builtin(name: &str) -> Preset {
        builtin_presets()
            .into_iter()
            .find(|p| p.name == name)
            .expect("built-in preset exists")
    }

    /// Expand this preset into a `WizardConfig` for the probed environment.
    /// Human-readable notes about skipped aliases go to `notes`.
    fn to_config(&self, probe: &EnvProbe, notes: &mut Vec<String>, lang: Lang) -> WizardConfig {
        let mut aliases: Vec<(String, String)> = self
            .aliases
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (bin, map) in &self.conditional_aliases {
            if probe.on_path(bin) {
                aliases.extend(map.iter().map(|(k, v)| (k.clone(), v.clone())));
            } else {
                notes.push(fill(
                    lang.tr("aliases for '{}' skipped (not found on PATH)"),
                    &[bin],
                ));
            }
        }

        WizardConfig {
            cwd_style: self.cwd_style.clone(),
            completion_style: self.completion_style.clone(),
            aliases,
            ..WizardConfig::default()
        }
    }
}

/// The presets compiled into niubash, kept as alias-comfort levels.
fn builtin_presets() -> Vec<Preset> {
    let recommended_aliases: BTreeMap<String, String> = [
        ("ll", "ls -la"),
        ("la", "ls -a"),
        ("l", "ls -F"),
        ("..", "cd .."),
        ("...", "cd ../.."),
        ("cls", "clear"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();

    let mut recommended_cond_aliases: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let eza: BTreeMap<String, String> = [
        ("ls", "eza --icons --git --group-directories-first"),
        ("ll", "eza -lh --icons --git --group-directories-first"),
        ("la", "eza -la --icons --git --group-directories-first"),
        ("lt", "eza --tree --level=2 --icons"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    recommended_cond_aliases.insert("eza".to_string(), eza);
    for (bin, alias, cmd) in [
        ("bat", "cat", "bat -pp"),
        ("dust", "du", "dust"),
        ("duf", "df", "duf"),
        ("fd", "files", "fd"),
        ("erd", "tree", "erd --icons"),
    ] {
        recommended_cond_aliases.insert(
            bin.to_string(),
            [(alias.to_string(), cmd.to_string())].into_iter().collect(),
        );
    }
    // Command-layer entry alias (kept per the 2026-10-03 wpm retraction
    // ruling): `apt` opens the bundled Unix command layer for users who
    // actually have wpm — it is an entry point, never a tool-install
    // recommendation (application tools install through the plugin driver).
    // Conditional on the probe, and Windows-only at compile time: the `wpm`
    // string must never surface in non-Windows builds.
    #[cfg(windows)]
    recommended_cond_aliases.insert(
        "wpm".to_string(),
        [("apt".to_string(), "wpm".to_string())]
            .into_iter()
            .collect(),
    );

    vec![
        Preset {
            name: "recommended".into(),
            summary: "curated daily driver: smart aliases".into(),
            cwd_style: "home".into(),
            completion_style: "column".into(),
            aliases: recommended_aliases,
            conditional_aliases: recommended_cond_aliases,
        },
        Preset {
            name: "poweruser".into(),
            summary: "same aliases plus every tool-conditioned extra".into(),
            cwd_style: "home".into(),
            completion_style: "list".into(),
            aliases: BTreeMap::new(),
            conditional_aliases: BTreeMap::new(),
        },
        Preset {
            name: "minimal".into(),
            summary: "safe everywhere: no extra aliases".into(),
            cwd_style: "home".into(),
            // The non-interactive fallback preset: it follows the product
            // default (column, owner ruling 2026-10-14).
            completion_style: "column".into(),
            aliases: BTreeMap::new(),
            conditional_aliases: BTreeMap::new(),
        },
    ]
}

fn load_presets() -> Vec<Preset> {
    builtin_presets()
}

/// Environment facts collected once, before any question is asked.
struct EnvProbe {
    windows_terminal: bool,
    mintty_hint: bool,
    nerd_font: bool,
    command_links: bool,
    /// Names from `PROBED_TOOLS` that resolved on PATH.
    tools: BTreeSet<String>,
    /// Release-bundle components found under the winuxcmd opt/ tree (#230):
    /// `BUNDLED_COMPONENTS` package names. Their tool names count as present
    /// even when nothing resolves on PATH yet, so the wizard neither
    /// recommends re-installing them nor skips aliases conditioned on them.
    bundled: Vec<&'static str>,
}

impl EnvProbe {
    /// Probed for the running installation; testable form below.
    fn collect() -> Self {
        Self::from_parts(Self::probe_tools(), bundled_components())
    }

    /// The tools that resolve on PATH right now.
    fn probe_tools() -> BTreeSet<String> {
        let tools: BTreeSet<String> = PROBED_TOOLS
            .iter()
            .chain(PLATFORM_PROBED_TOOLS.iter())
            .filter(|tool| on_path(tool))
            .map(|tool| tool.to_string())
            .collect();
        // Windows-only: wpm is also usable through `winuxcmd.exe wpm`
        // without a command link. The name must never surface elsewhere.
        #[cfg(windows)]
        let mut tools = tools;
        #[cfg(windows)]
        if wpm_available() {
            tools.insert("wpm".to_string());
        }
        tools
    }

    /// Test seam: build a probe from explicit facts instead of probing the
    /// live machine.
    fn from_parts(tools: BTreeSet<String>, bundled: Vec<&'static str>) -> Self {
        EnvProbe {
            windows_terminal: std::env::var_os("WT_SESSION").is_some(),
            mintty_hint: std::env::var_os("MSYSTEM").is_some()
                || std::env::var("TERM_PROGRAM")
                    .map(|v| v.eq_ignore_ascii_case("mintty"))
                    .unwrap_or(false),
            nerd_font: crate::fonts::nerd_font_installed(),
            command_links: crate::winuxcmd::command_links_ready(),
            tools,
            bundled,
        }
    }

    fn on_path(&self, tool: &str) -> bool {
        self.tools.contains(tool)
            || self.bundled.iter().any(|pkg| {
                BUNDLED_COMPONENTS
                    .iter()
                    .find(|c| c.package == *pkg)
                    .is_some_and(|c| c.tools.contains(&tool))
            })
    }

    fn print_summary(&self, lang: Lang) {
        let terminal = if self.windows_terminal {
            "Windows Terminal"
        } else {
            lang.tr("classic console")
        };
        // Source annotation: a tool satisfied by the release bundle is
        // labeled "bundled" so the summary never passes a shipped component
        // off as a system install (#230 follow-up). A name that also
        // resolves on PATH prints unannotated — PATH is what actually runs.
        let bundled_names = self.bundled_tool_names();
        let tools = if self.tools.is_empty() && bundled_names.is_empty() {
            lang.tr("none detected").to_string()
        } else {
            let mut names: Vec<String> = self
                .tools
                .union(&bundled_names)
                .map(|tool| {
                    if bundled_names.contains(tool) {
                        format!("{tool} (bundled)")
                    } else {
                        tool.clone()
                    }
                })
                .collect();
            names.sort();
            names.join(" ")
        };
        let bundle = if self.bundled.is_empty() {
            lang.tr("none").to_string()
        } else {
            format!(
                "{} ({})",
                self.bundled.join(" "),
                lang.tr("shipped with the release")
            )
        };
        let label = |en: &str| pad_display(lang.tr(en), 14);
        println!();
        println!("  \u{1f50d}  {}", lang.tr("Environment"));
        println!("  \u{2502}  {} {}", label("terminal"), terminal);
        println!(
            "  \u{2502}  {} {}",
            label("nerd font"),
            if self.nerd_font {
                lang.tr("detected")
            } else {
                lang.tr("not found")
            }
        );
        println!(
            "  \u{2502}  {} {}",
            label("command links"),
            if self.command_links {
                lang.tr("ready")
            } else {
                lang.tr("missing")
            }
        );
        println!("  \u{2502}  {} {}", label("tools"), tools);
        println!("  \u{2502}  {} {}", label("bundle"), bundle);
    }

    /// The `PROBED_TOOLS` names covered by the detected bundle, excluding the
    /// ones already resolved on PATH (those print unannotated as system).
    fn bundled_tool_names(&self) -> BTreeSet<String> {
        self.bundled
            .iter()
            .filter_map(|pkg| BUNDLED_COMPONENTS.iter().find(|c| c.package == *pkg))
            .flat_map(|c| c.tools.iter())
            .filter(|tool| !self.tools.contains(**tool))
            .map(|tool| tool.to_string())
            .collect()
    }
}
