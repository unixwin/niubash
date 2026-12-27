// Package manager recommendation metadata and formatting for plugin recipes.
// Included from `recipes.rs` (niubash#894 split).

/// Package-manager spellings for the known executable-tool recipes
/// (download retraction, owner ruling 2026-10-04 + correction 2026-10-03):
/// niu never fetches binaries, so these rows install through the user's
/// real package managers. On Windows **wpm is the first-class
/// recommendation** for executable command-layer tools (owner correction:
/// the shell stopped downloading; wpm stays the primary tool channel) —
/// winget/scoop appear only as alternatives for what wpm does not carry
/// (GUI apps, fonts). Non-Windows platforms recommend native package
/// managers only; wpm strings compile out there (`cfg(windows)`, the
/// niubash 688f224 red line). The upstream URL is always printed so no
/// row can dead-end.
struct ToolPackages {
    winget: Option<&'static str>,
    scoop: Option<&'static str>,
    apt: Option<&'static str>,
    dnf: Option<&'static str>,
    brew: Option<&'static str>,
}

const fn pkgs(
    winget: Option<&'static str>,
    scoop: Option<&'static str>,
    apt: Option<&'static str>,
    dnf: Option<&'static str>,
    brew: Option<&'static str>,
) -> ToolPackages {
    ToolPackages {
        winget,
        scoop,
        apt,
        dnf,
        brew,
    }
}

fn tool_packages(id: &str) -> Option<ToolPackages> {
    Some(match id {
        "fzf" => pkgs(
            Some("junegunn.fzf"),
            Some("fzf"),
            Some("fzf"),
            Some("fzf"),
            Some("fzf"),
        ),
        "starship" => pkgs(
            Some("Starship.Starship"),
            Some("starship"),
            None,
            None,
            Some("starship"),
        ),
        "ripgrep" => pkgs(
            Some("BurntSushi.ripgrep.MSVC"),
            Some("ripgrep"),
            Some("ripgrep"),
            Some("ripgrep"),
            Some("ripgrep"),
        ),
        "fd" => pkgs(
            Some("sharkdp.fd"),
            Some("fd"),
            Some("fd-find"),
            Some("fd-find"),
            Some("fd"),
        ),
        "bat" => pkgs(
            Some("sharkdp.bat"),
            Some("bat"),
            Some("bat"),
            Some("bat"),
            Some("bat"),
        ),
        "eza" => pkgs(
            Some("eza-community.eza"),
            Some("eza"),
            Some("eza"),
            None,
            Some("eza"),
        ),
        "zoxide" => pkgs(
            Some("ajeetdsouza.zoxide"),
            Some("zoxide"),
            Some("zoxide"),
            Some("zoxide"),
            Some("zoxide"),
        ),
        "dust" => pkgs(
            Some("bootandy.dust"),
            Some("dust"),
            None,
            None,
            Some("dust"),
        ),
        "duf" => pkgs(
            Some("muesli.duf"),
            Some("duf"),
            Some("duf"),
            Some("duf"),
            Some("duf"),
        ),
        "erdtree" => pkgs(None, None, None, None, Some("erdtree")),
        "direnv" => pkgs(
            Some("direnv.direnv"),
            Some("direnv"),
            Some("direnv"),
            Some("direnv"),
            Some("direnv"),
        ),
        // niu-git ships in the wpm index (wpm/niugit.json upstream) but no
        // public package manager carries it: wpm first, releases page as
        // the machine-independent fallback.
        "niugit" => pkgs(None, None, None, None, None),
        _ => return None,
    })
}

/// The install commands one executable-tool recipe recommends, in a fixed
/// platform order. Windows leads with wpm (owner correction 2026-10-03:
/// wpm is the first-class executable-tool channel on Windows — the shell
/// stopped downloading, wpm was not demoted); winget/scoop follow as
/// alternatives. Each line is a complete, copy-pasteable command.
fn recommendation_lines(id: &str) -> Vec<String> {
    let mut lines = Vec::new();
    match tool_packages(id) {
        Some(ToolPackages {
            winget,
            scoop,
            apt,
            dnf,
            brew,
        }) => {
            // Windows: wpm first (cfg-gated: the wpm surface must not exist
            // in non-Windows builds at all — niubash 688f224 red line).
            #[cfg(windows)]
            lines.push(format!(
                "wpm install {id}                      # Windows — first choice"
            ));
            if let Some(pkg) = winget {
                lines.push(format!(
                    "winget install --id {pkg}    # Windows (alternative)"
                ));
            }
            if let Some(pkg) = scoop {
                lines.push(format!(
                    "scoop install {pkg}               # Windows (alternative)"
                ));
            }
            if let Some(pkg) = apt {
                lines.push(format!("sudo apt install {pkg}          # Debian / Ubuntu"));
            }
            if let Some(pkg) = dnf {
                lines.push(format!(
                    "sudo dnf install {pkg}          # Fedora / RHEL (yum on older)"
                ));
            }
            if let Some(pkg) = brew {
                lines.push(format!(
                    "brew install {pkg}               # macOS / Linuxbrew"
                ));
            }
        }
        None => {
            #[cfg(windows)]
            lines.push(format!(
                "wpm install {id}                      # Windows — first choice"
            ));
            lines.push(format!(
                "winget search {id}                  # Windows (alternative; then install --id)"
            ));
            lines.push(format!(
                "sudo apt install {id}             # Debian / Ubuntu (if packaged)"
            ));
            lines.push(format!(
                "brew install {id}                  # macOS / Linuxbrew (if packaged)"
            ));
        }
    }
    lines
}

/// The most specific one-line recommendation for surfaces that print a
/// single hint (the shell's command-not-found advice): the *current
/// platform's* primary install command — wpm on Windows, the first native
/// package manager elsewhere (Windows-only lines are skipped there).
pub fn first_recommendation(id: &str) -> Option<String> {
    let lines = recommendation_lines(id);
    let pick = lines.iter().find(|line| {
        #[cfg(windows)]
        {
            line.contains("wpm install")
        }
        #[cfg(not(windows))]
        {
            !line.contains("winget") && !line.contains("scoop") && !line.contains("wpm")
        }
    });
    let line = pick.or_else(|| lines.first())?;
    Some(line.split('#').next().unwrap_or(line).trim().to_string())
}

/// `niu plugin add <download-recipe>` after the download retraction (owner
/// ruling 2026-10-04 + wpm-first correction): the row stays as catalog
/// metadata, but niu never fetches executables — the install action is a
/// recommendation pointing at the platform's real package manager (wpm
/// first on Windows), plus the upstream release page.
fn recommend_package_manager(
    found: &Recipe,
    version: &str,
    downloads: &BTreeMap<String, DownloadAssetInfo>,
) -> anyhow::Result<RecipeInstall> {
    let mut next = recommendation_lines(&found.id);
    // The upstream URL is always present, so even a row with no curated
    // spelling cannot dead-end. Prefer the current platform's release URL,
    // else the recipe's project page.
    let platform_url = downloads
        .get(platform_key())
        .map(|asset| asset.url.clone())
        .or_else(|| downloads.values().next().map(|asset| asset.url.clone()));
    let upstream = platform_url.unwrap_or_else(|| found.url.clone());
    next.push(upstream);
    Ok(RecipeInstall {
        recipe_id: found.id.clone(),
        summary: format!(
            "'{}' ({version}) is an executable tool — niu does not download binaries; \
             install it with your system package manager",
            found.id
        ),
        next,
    })
}

/// Platform key matching the recipe asset table (mason `target` naming,
/// dash-joined os-arch). Used only to pick which catalog URL to show.
fn platform_key() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-x64",
        ("windows", "aarch64") => "windows-arm64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("macos", "x86_64") => "darwin-x64",
        ("macos", "aarch64") => "darwin-arm64",
        _ => "unknown-platform",
    }
}
