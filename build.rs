use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Checked-in inventory of the ruline `readline-abi` C surface that `niu`
/// must publish from its executable (niubash#775, ruline#8).
///
/// One entry per line, `F <name>` for a function or `D <name>` for a data
/// symbol (`rl_line_buffer`, `rl_point`, history globals, keymaps). Generated
/// from the built ruline `libreadline` with `nm -D --defined-only`; see
/// `scripts/gen-readline-abi-exports.sh`. `scripts/check-readline-abi-exports.sh`
/// and `tests/readline_abi_exports.rs` audit the built binary against it.
const READLINE_ABI_EXPORTS: &str = "scripts/readline-abi-exports.txt";

#[derive(Clone, Copy, PartialEq, Eq)]
enum AbiKind {
    Function,
    Data,
}

struct AbiExport {
    kind: AbiKind,
    name: String,
}

/// Parse [`READLINE_ABI_EXPORTS`]. Comments (`# ...`) and blank lines are
/// ignored. A malformed or duplicated entry is a hard error: silently
/// skipping one would leave a symbol neither anchored nor exported, which is
/// exactly the failure this file exists to prevent.
fn readline_abi_exports() -> Vec<AbiExport> {
    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let path = manifest_dir.join(READLINE_ABI_EXPORTS);
    println!("cargo:rerun-if-changed={}", path.display());

    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let mut exports = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line_number = index + 1;
        let mut fields = line.split_whitespace();
        let kind = match fields.next() {
            Some("F") => AbiKind::Function,
            Some("D") => AbiKind::Data,
            other => panic!(
                "{}:{line_number}: expected `F` or `D`, found {other:?}",
                path.display()
            ),
        };
        let name = fields.next().unwrap_or_else(|| {
            panic!(
                "{}:{line_number}: missing symbol name after the kind",
                path.display()
            )
        });
        if fields.next().is_some() {
            panic!(
                "{}:{line_number}: expected two fields (`kind name`)",
                path.display()
            );
        }
        let valid = name
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            panic!(
                "{}:{line_number}: {name:?} is not a C identifier",
                path.display()
            );
        }
        if !seen.insert(name.to_string()) {
            panic!(
                "{}:{line_number}: duplicate entry for {name}",
                path.display()
            );
        }
        exports.push(AbiExport {
            kind,
            name: name.to_string(),
        });
    }

    assert!(!exports.is_empty(), "{}: no exports listed", path.display());
    exports
}

fn main() {
    emit_rubash_revision();
    export_readline_abi();
    delay_load_feature_dlls();

    // Gate on the TARGET OS, not the host: the .res only links into PE
    // binaries. `#[cfg(windows)]` here would describe the host and make
    // `cargo check --target aarch64-linux-android` on a Windows dev box try
    // to run the SDK's arm64 rc.exe, which is an arm64 binary and cannot
    // launch on x64 (os error 216). Cross-building a gnu-target windows
    // binary from a non-windows host IS supported since niubash#1007:
    // `compile_resource_script()` emits resources via a windres-family tool
    // as a COFF object (the windows-gnu-link CI leg pins it). The msvc target
    // still needs rc.exe from the SDK (or llvm-rc); a missing tool fails
    // loudly instead of silently skipping the resource.
    if std::env::var_os("CARGO_CFG_TARGET_OS").as_deref() == Some(std::ffi::OsStr::new("windows")) {
        embed_windows_icon();
        embed_windows_version_info();
    }
}

/// Publish the in-process readline symbols from the `niu` executable
/// (niubash#775, ruline#8).
///
/// A bash loadable builtin (`enable -f ./mybuiltin.so mybuiltin`) is a shared
/// object `dlopen`ed into niu. Its undefined `rl_*` / `history_*` references
/// are resolved by the dynamic loader against the *global* symbol table of the
/// images already in the process; a normal executable only exposes symbols for
/// its own runtime needs, so the ABI would not be found. Each platform needs a
/// different switch for that, and no single flag works everywhere:
///
/// * **ELF (Linux, Android/Termux, *BSD, musl)** — `-rdynamic` (gcc/clang
///   driver spelling of `--export-dynamic`) adds every global symbol to the
///   dynamic symbol table. Termux's clang/lld accepts the driver flag and
///   expands it to `--export-dynamic`, verified by the export check in
///   `scripts/check-readline-abi-exports.sh`.
/// * **Mach-O (macOS)** — `-rdynamic` is not an ld64 option; the documented
///   equivalent is `-export_dynamic` ("preserves all global symbols in main
///   executables during LTO ... used when a main executable may load a plug-in
///   which requires certain symbols from the main executable", ld(1)).
/// * **Windows MSVC** — link.exe has no "export everything": an executable
///   exports only what a module-definition file or `__declspec(dllexport)`
///   names. `build.rs` writes a `.def` listing the ABI symbols (the C ABI
///   needs a curated list anyway — `--export-all-symbols` would publish every
///   Rust internal too) and passes it with `/DEF:`.
/// * **Windows MinGW/LLVM-GNU** — GNU ld/lld accept the same curated `.def`
///   as a link input. They also support `--export-all-symbols`, but that
///   publishes every global symbol, and once the binary passed ~65k of them
///   the PE 16-bit export-ordinal limit broke the link (niubash#999:
///   `export ordinal too large: 87895`), so the curated list is the only
///   export mechanism here — matching MSVC.
///
/// A second problem is retention, not just visibility: `#[no_mangle]` puts the
/// definition in a static-library member, but a member is only extracted when
/// something references it, and the ABI is reached at runtime by `dlsym`, not
/// by Rust code. `-Wl,--undefined=<sym>` / `-Wl,-u,_<sym>` / `/INCLUDE:<sym>`
/// enters every name from [`READLINE_ABI_EXPORTS`] as an undefined reference,
/// so the rlib member defining it is linked in even with thin LTO and
/// `--gc-sections` (ruline's definitions carry `#[no_mangle]`; anchoring is
/// what makes them survive a "nobody calls this from Rust" build).
///
/// Data and function symbols are tracked separately because MSVC's `.def`
/// needs the `DATA` attribute for globals (`rl_line_buffer`, `rl_point`,
/// `rl_readline_version`, history/keymap globals) and rejects it for code.
///
/// Scoped to the `niu` binary: the `bash` binary is a forwarding shim that
/// re-execs niu and never hosts the editor.
/// Write the curated readline ABI export list as a module-definition file
/// and return its path. Both Windows linkers consume the same file: MSVC
/// via `/DEF:`, GNU ld/lld (MinGW) as a plain link input. No `LIBRARY niu`
/// line: that names a DLL image, while this .def is the export list of an
/// executable. Only EXPORTS is meaningful here.
/// ASCII only: link.exe reads the .def with the host code page.
fn write_readline_abi_def(exports: &[AbiExport]) -> PathBuf {
    let out_dir = PathBuf::from(
        std::env::var_os("OUT_DIR").expect("cargo always sets OUT_DIR for build scripts"),
    );
    let def_file = out_dir.join("niubash-readline-abi.def");
    let mut def = String::from(
        "; Generated by build.rs -- exports the in-process readline C ABI\n\
         ; (niubash#775, ruline#8). Generated from\n\
         ; scripts/readline-abi-exports.txt; do not edit by hand.\n\
         EXPORTS\n",
    );
    for export in exports {
        def.push_str("    ");
        def.push_str(&export.name);
        if export.kind == AbiKind::Data {
            // A globals export must say `DATA`; link.exe treats a
            // bare name as code and the plugin's dlsym read fails.
            // GNU ld honors the same attribute for its export table.
            def.push_str(" DATA");
        }
        def.push('\n');
    }
    fs::write(&def_file, def).expect("write readline ABI module-definition file");
    def_file
}

fn export_readline_abi() {
    let exports = readline_abi_exports();
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let static_crt = std::env::var("CARGO_CFG_TARGET_FEATURE")
        .unwrap_or_default()
        .split(',')
        .any(|feature| feature == "crt-static");

    if target_os == "windows" {
        if target_env == "msvc" {
            let def_file = write_readline_abi_def(&exports);
            println!("cargo:rustc-link-arg-bin=niu=/DEF:{}", def_file.display());
            for export in &exports {
                println!("cargo:rustc-link-arg-bin=niu=/INCLUDE:{}", export.name);
            }
        } else {
            // GNU ld/lld take the same curated .def as a link input. Do NOT
            // use `--export-all-symbols` here (niubash#999): it publishes
            // every global symbol, and once the binary grew past ~65k of
            // them the PE 16-bit export-ordinal limit broke the link
            // (`export ordinal too large: 87895`). The .def exports exactly
            // the curated ABI surface (~274 symbols), matching MSVC.
            // The anchors below are still needed for retention: an exported
            // name that never got linked is not exported.
            let def_file = write_readline_abi_def(&exports);
            println!("cargo:rustc-link-arg-bin=niu={}", def_file.display());
            for export in &exports {
                println!(
                    "cargo:rustc-link-arg-bin=niu=-Wl,--undefined={}",
                    export.name
                );
            }
        }
    } else if static_crt {
        // Fully static ELF (the default for `*-unknown-linux-musl`) has no
        // dynamic symbol table and cannot `dlopen` shared objects at all, so
        // there is no plugin host to export to. Passing --export-dynamic
        // there ranges from a no-op warning to a GNU ld error depending on
        // the linker; skip the whole export setup instead. The standalone
        // `libreadline.so.8` path (ruline readline-abi) covers embedders
        // that cannot use a static niu.
    } else if target_os == "macos" || target_os == "ios" {
        println!("cargo:rustc-link-arg-bin=niu=-Wl,-export_dynamic");
        for export in &exports {
            // Mach-O C symbols carry a leading underscore.
            println!("cargo:rustc-link-arg-bin=niu=-Wl,-u,_{}", export.name);
        }
    } else {
        println!("cargo:rustc-link-arg-bin=niu=-rdynamic");
        for export in &exports {
            println!(
                "cargo:rustc-link-arg-bin=niu=-Wl,--undefined={}",
                export.name
            );
        }
    }
}

/// System DLLs `niu.exe` imports only for network, installer or
/// diagnostic features (niubash#352). The loader maps and initializes
/// every static import before `main` runs, whether or not the invocation
/// ever calls into it, and `niu -c` — the per-command face agents, CI and
/// git hooks spawn — calls none of these:
///
/// * `ole32.dll` — COM for `.lnk` shortcuts and rubash's
///   `/proc/<pid>/cmdline` view;
/// * `winhttp.dll` — self-update and plugin downloads;
/// * `iphlpapi.dll` — rubash's `/proc/net/dev` view.
///
/// A stand-alone probe importing exactly this set measured 19.2 ms per
/// process start against 10.6 ms with the set delay-loaded (hyperfine, 80
/// runs, Windows 10 x64), so the static imports alone cost every start
/// ~8 ms. The set imports functions only (delay-loading cannot bind data
/// imports).
///
/// `user32.dll`, `shell32.dll` and `ws2_32.dll` used to be in this set
/// and are deliberately NOT any more (niubash#1199). Delay-loading is only sound
/// when the linker emits exactly one import-name/thunk group per DLL,
/// whose slots all live inside the single registered `ImgDelayDescr`
/// IAT range: `__delayLoadHelper2` turns the called thunk's address into
/// an index into that range. For `user32.dll` and `shell32.dll` the
/// MSVC link of the shipped 1.5.4 binary emitted a second, disjoint stub
/// group (the clipboard and keyboard-layout calls the vendored
/// crossterm line editor and `arboard` pull in, and `ShellExecuteExW`),
/// whose slots sit *outside* the descriptor's IAT range. The first call
/// through such a stub computed a negative index and read far outside
/// the import name table — an access violation that killed the process
/// the first time a key record fell through to `get_char_for_key`
/// (Caps Lock, Num Lock, Scroll Lock, Pause, …) or the clipboard was
/// touched. `ws2_32.dll` split the same way in the post-fix link: the
/// Winsock functions Rust `std` imports (`WSAStartup`, `getaddrinfo`,
/// `connect`, `bind`, `recv`, `send`, `WSASocketW`, `WSAGetLastError`,
/// `WSADuplicateSocketW`, `freeaddrinfo`) landed in a second block while
/// only the `closesocket`/`select` block — imported by name through
/// windows-sys — was registered, so the first `/dev/tcp` or `/dev/udp`
/// redirection crashed identically. user32/shell32 are mapped into
/// every interactive Windows session anyway; all three go back to
/// plain static imports; the delay-load audit
/// in `tests/readline_abi_exports.rs` now also fails the build if a
/// delay-load stub ever lands outside its descriptor's IAT range again.
/// (`pub` only so that `#[path]`-included test reaches this list.)
pub const DELAY_LOADED_DLLS: [&str; 3] = ["ole32.dll", "winhttp.dll", "iphlpapi.dll"];

/// Delay-load [`DELAY_LOADED_DLLS`] into the `niu` executable. MSVC only:
/// `/DELAYLOAD` is a link.exe (and lld-link) switch with no GNU ld
/// counterpart, so the windows-gnu leg keeps static imports.
fn delay_load_feature_dlls() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }
    for dll in DELAY_LOADED_DLLS {
        println!("cargo:rustc-link-arg-bin=niu=/DELAYLOAD:{dll}");
    }
    // The helper (`__delayLoadHelper2`) that resolves a delay-loaded import
    // on its first call.
    println!("cargo:rustc-link-arg-bin=niu=delayimp.lib");
}

/// Locate a sibling `rubash` checkout. Only consulted when rubash is a path
/// dependency; while it is a `git = "..."` dependency nothing here is compiled
/// and `Cargo.lock` decides the revision.
fn rubash_checkout_dir() -> Option<PathBuf> {
    let manifest_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
    let sibling = manifest_dir.parent()?.join("rubash");
    sibling.is_dir().then_some(sibling)
}

/// Embed the rubash revision that is actually compiled into this binary.
///
/// `Cargo.lock` is the only source that names the commit Cargo resolves for a
/// `git = "..."` dependency, so it decides. It used to be the fallback, which
/// let a sibling `../rubash` checkout win even though nothing in the build
/// reads that tree: a developer whose local rubash sat on an unrelated commit
/// saw its HEAD printed in the version banner, and the reported revision did
/// not reach the binary at all.
///
/// The checkout stays as the fallback for the path-dependency case, where the
/// lock carries no `source =` line and the local tree really is the build.
fn emit_rubash_revision() {
    println!("cargo:rerun-if-changed=Cargo.lock");

    let revision = rubash_revision_from_lock()
        .or_else(rubash_revision_from_checkout)
        .unwrap_or_else(|| "unknown".to_string());

    println!("cargo:rustc-env=NIU_RUBASH_REV={revision}");
}

/// Ask the sibling checkout for the commit being compiled, marking it dirty
/// when the tree carries uncommitted changes. The dirty marker matters more
/// than the hash here: a tree with uncommitted edits is not reproducible, and
/// the version banner is the only place a user can see that. This describes
/// the build only while rubash is a path dependency.
///
/// A bare `-dirty` is honest but not verifiable (the rubash#827 blind spot:
/// two machines building "the same" dirty tree can compile different bytes
/// while printing identical banners), so the marker also carries a digest of
/// the uncommitted diff: `<rev>-dirty-<8 hex>`. Same edits, same digest;
/// anything else changes the banner. rubash#827 recommendation 3.
fn rubash_revision_from_checkout() -> Option<String> {
    let dir = rubash_checkout_dir()?;
    revision_label_for_checkout(&dir)
}

/// The stamp for one explicit checkout directory: `<short rev>` when the
/// tracked tree matches HEAD, `<short rev>-dirty-<digest>` when it does not.
/// Split from [`rubash_revision_from_checkout`] so tests can drive it against
/// a fixture repo instead of whatever sits beside this crate (`pub` only so
/// the `#[path]`-included tests reach it; a build script has no API surface).
pub fn revision_label_for_checkout(dir: &Path) -> Option<String> {
    watch_rubash_refs(dir);

    let head = git(dir, &["rev-parse", "--short=12", "HEAD"])?;
    if !head.status.success() {
        return None;
    }
    let mut revision = String::from_utf8_lossy(&head.stdout).trim().to_string();
    if revision.is_empty() {
        return None;
    }

    // `git describe --dirty` semantics (builtin/describe.c describe_default,
    // --dirty runs `diff-index --quiet HEAD`): only tracked content that
    // differs from HEAD makes a tree dirty; untracked files never do.
    // `git status --porcelain` alone also counts `??` entries, so a tree
    // whose only changes are untracked scratch files used to bake a bogus
    // `-dirty` into the version banner.
    if let Some(status) = git(dir, &["status", "--porcelain", "--untracked-files=no"]) {
        if status.status.success() && !String::from_utf8_lossy(&status.stdout).trim().is_empty() {
            revision.push_str("-dirty");
            if let Some(digest) = worktree_digest(dir) {
                revision.push('-');
                revision.push_str(&digest);
            }
        }
    }
    Some(revision)
}

/// A short digest over the uncommitted tracked changes (`git diff HEAD`,
/// binary contents included), so a `-dirty` stamp names WHICH dirty state was
/// compiled. `git diff HEAD` covers staged and unstaged tracked edits in one
/// deterministic patch; untracked files are not part of it (matching the
/// dirty rule above). Git is allowed to be absent or to fail here: the stamp
/// then stays plain `-dirty`, which is still true, just less specific.
fn worktree_digest(dir: &Path) -> Option<String> {
    let diff = git(dir, &["diff", "HEAD", "--binary"])?;
    if !diff.status.success() {
        return None;
    }
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&diff.stdout);
    // 8 hex chars: collision-proof enough for a display marker, short enough
    // to stay readable in the banner.
    Some(
        digest
            .iter()
            .take(4)
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// `git` may be absent on a build host, and a source tarball has no `.git`
/// at all. Both are fine: the revision just stays "unknown".
fn git(dir: &Path, args: &[&str]) -> Option<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C");
    cmd.arg(dir);
    for arg in args {
        cmd.arg(arg);
    }
    cmd.output().ok()
}

/// A path dependency does not make Cargo re-run this script when only the
/// sibling checkout's state moves, so watch the git metadata files by hand.
///
/// The revision label has two halves and each needs its own cache key:
///
/// - The commit hash moves with `HEAD`. `HEAD` alone is not enough — on a
///   branch it stays `ref: refs/heads/<branch>` and only the pointed-at ref
///   file changes — so the symref target is watched too, on ANY branch (a
///   lane worktree moves `refs/heads/wt/...`, not master/main). Refs may
///   also live in `packed-refs` instead of a loose file, so that file is
///   watched as well. Per-worktree files (`HEAD`, `index`) live in the
///   worktree's own git dir, refs in the common dir; a linked worktree
///   splits the two.
/// - The `-dirty` half flips without any ref moving (edit, stage, restore,
///   stash, clean). Those operations all rewrite the index — and so does
///   every `git status` stat-cache refresh — so the index is the watch key
///   that keeps a dirty-at-build-time tree from serving a stale `-dirty`
///   after it was cleaned (or vice versa) while HEAD stood still.
fn watch_rubash_refs(dir: &Path) {
    let (git_dir, common_dir) = split_git_dirs(dir);
    for path in [
        git_dir.join("HEAD"),
        git_dir.join("index"),
        common_dir.join("FETCH_HEAD"),
        common_dir.join("packed-refs"),
        common_dir.join("refs/heads/master"),
        common_dir.join("refs/heads/main"),
    ] {
        if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    // Watch the branch HEAD actually points at, on any branch.
    if let Ok(head) = fs::read_to_string(git_dir.join("HEAD")) {
        if let Some(target) = head.trim().strip_prefix("ref:") {
            let target = target.trim();
            let path = common_dir.join(target);
            if path.is_file() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
}

/// Resolve (per-worktree git dir, common git dir) for a checkout. A plain
/// clone keeps everything in `<dir>/.git`; a linked worktree stores `.git`
/// as a `gitdir:` file pointing at `<main>/.git/worktrees/<name>`, whose
/// `commondir` file names the shared metadata directory.
fn split_git_dirs(dir: &Path) -> (PathBuf, PathBuf) {
    let marker = dir.join(".git");
    if !marker.is_file() {
        let plain = dir.join(".git");
        return (plain.clone(), plain);
    }
    let Some(target) = fs::read_to_string(&marker)
        .ok()
        .map(|text| text.trim().to_string())
        .and_then(|text| {
            text.strip_prefix("gitdir:")
                .map(str::trim)
                .filter(|rest| !rest.is_empty())
                .map(str::to_string)
        })
    else {
        let plain = dir.join(".git");
        return (plain.clone(), plain);
    };
    let git_dir = PathBuf::from(&target);
    let git_dir = if git_dir.is_absolute() {
        git_dir
    } else {
        dir.join(git_dir)
    };
    let common_dir = match fs::read_to_string(git_dir.join("commondir"))
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
    {
        Some(text) => {
            let path = PathBuf::from(text);
            if path.is_absolute() {
                path
            } else {
                git_dir.join(path)
            }
        }
        None => git_dir.clone(),
    };
    (git_dir, common_dir)
}

/// `git = "..."` dependencies record their revision in `Cargo.lock`; a path
/// dependency does not. This is the authoritative lookup while rubash is a git
/// dependency, because the lock names the commit Cargo actually compiles.
fn rubash_revision_from_lock() -> Option<String> {
    let lock = fs::read_to_string("Cargo.lock").ok()?;
    let mut in_rubash = false;

    for line in lock.lines() {
        let trimmed = line.trim();
        if trimmed == "[[package]]" {
            in_rubash = false;
            continue;
        }

        if trimmed == "name = \"rubash\"" {
            in_rubash = true;
            continue;
        }

        if in_rubash && trimmed.starts_with("source = ") {
            let source = trimmed.trim_start_matches("source = ").trim_matches('"');
            let rev = source.rsplit_once('#').map_or("unknown", |(_, rev)| rev);
            // Match the 12-character form the checkout path reports.
            return Some(rev.chars().take(12).collect());
        }
    }

    None
}
// Compiled on every host: the only call sites are runtime-gated on
// CARGO_CFG_TARGET_OS == "windows" (see main), and gating the definitions on
// the host triple instead would break non-Windows hosts that cross-check a
// Windows target (E0425: the call site compiles, the definition does not).
fn embed_windows_icon() {
    use std::env;
    use std::path::PathBuf;

    let manifest_dir =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let assets_dir = manifest_dir.join("assets");
    let rc_file = assets_dir.join("niubash.rc");
    let icon_file = assets_dir.join("niubash-icon.ico");

    println!("cargo:rerun-if-changed={}", rc_file.display());
    println!("cargo:rerun-if-changed={}", icon_file.display());
    println!("cargo:rerun-if-env-changed=NIU_NO_ICON");

    // niubash#1006: documented opt-out for hosts that cannot run any
    // resource compiler at all. The binary is fully functional without
    // the icon -- it only loses the .rsrc section.
    if env::var_os("NIU_NO_ICON").is_some() {
        println!("cargo:warning=NIU_NO_ICON is set; niu.exe is built without the embedded icon");
        return;
    }

    let compiled = compile_resource_script(&rc_file, "niubash");
    println!("cargo:rustc-link-arg-bin=niu={}", compiled.display());
}

/// Stamp the package version into a `VERSIONINFO` resource on both shipped
/// executables (niubash#1216). Explorer's properties dialog, `fastfetch` and
/// similar tools read a PE's version from this resource; `--version` output
/// is invisible to them, and the icon resource above carries no version at
/// all, so without this block the version field comes back empty.
///
/// The numbers and strings are generated from `CARGO_PKG_VERSION` at build
/// time, never hard-coded in a checked-in `.rc`: a version bump in
/// Cargo.toml flows into the resource on the next build. The resource
/// compiler the icon already requires does the work, so this adds no new
/// build prerequisite; the NIU_NO_ICON opt-out (hosts with no resource
/// compiler at all, niubash#1006) skips the version resource too.
fn embed_windows_version_info() {
    use std::env;
    use std::path::PathBuf;

    if env::var_os("NIU_NO_ICON").is_some() {
        println!(
            "cargo:warning=NIU_NO_ICON is set; shipped executables are built without the version resource"
        );
        return;
    }
    // The version lives in the manifest; watch it so a bump alone (with no
    // source edit) re-runs this script and re-stamps the resource.
    println!("cargo:rerun-if-changed=Cargo.toml");

    let version = env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));

    // (bin target, FileDescription, InternalName, OriginalFilename). The
    // `bash` face ships the same bytes as sh.exe / niu-shim.exe.
    let faces: [(&str, &str, &str, &str); 2] = [
        ("niu", "niu - niubash shell", "niu", "niu.exe"),
        (
            "bash",
            "niubash forwarding shim (bash face)",
            "bash",
            "bash.exe",
        ),
    ];
    for (bin, description, internal_name, original_filename) in faces {
        let script = version_info_script(&version, description, internal_name, original_filename);
        let rc_file = out_dir.join(format!("{bin}-version.rc"));
        fs::write(&rc_file, script).expect("write generated version resource script");
        let compiled = compile_resource_script(&rc_file, &format!("{bin}-version"));
        println!("cargo:rustc-link-arg-bin={bin}={}", compiled.display());
    }
}

/// One generated `VERSIONINFO` script for a shipped executable. Pure ASCII:
/// rc.exe reads the script in the host code page.
fn version_info_script(
    version: &str,
    description: &str,
    internal_name: &str,
    original_filename: &str,
) -> String {
    let [major, minor, patch, build] = version_numeric_parts(version);
    format!(
        r#"1 VERSIONINFO
FILEVERSION {major},{minor},{patch},{build}
PRODUCTVERSION {major},{minor},{patch},{build}
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "unixwin team"
            VALUE "FileDescription", "{description}"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "{internal_name}"
            VALUE "OriginalFilename", "{original_filename}"
            VALUE "ProductName", "niubash"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    )
}

/// The four numeric fields a `VERSIONINFO` carries, taken from the leading
/// digits of each `.`/`-`-separated component of the package version:
/// "1.5.5" -> [1, 5, 5, 0]. Splitting on `-` too keeps a pre-release
/// suffix from leaking into a field ("1.5.5-beta.1" -> [1, 5, 5, 0]).
fn version_numeric_parts(version: &str) -> [u32; 4] {
    let mut parts = [0u32; 4];
    let components = version.split(|c| c == '.' || c == '-');
    for (slot, component) in parts.iter_mut().zip(components) {
        let digits: String = component
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        *slot = digits.parse().unwrap_or(0);
    }
    parts
}

/// Compile one `.rc` script into the object form the TARGET's linker
/// accepts and return the output path (niubash#1006: the format is decided
/// by the target's linker, not the host). MSVC `link.exe` takes the `.res`
/// rc.exe writes; GNU ld/lld (`*-pc-windows-gnu` targets) reject that
/// format and need a COFF object from a windres-family tool instead. The
/// compiler runs with the script's own directory as its working directory
/// so relative references (the icon named by `assets/niubash.rc`) resolve.
fn compile_resource_script(rc_file: &Path, out_stem: &str) -> PathBuf {
    use std::env;
    use std::path::PathBuf;
    use std::process::Command;

    println!("cargo:rerun-if-env-changed=PATHEXT");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let out_file = out_dir.join(format!("{out_stem}-coff.o"));
        compile_resource_script_coff(rc_file, &out_file);
        return out_file;
    }

    let out_file = out_dir.join(format!("{out_stem}.res"));
    let rc_exe = find_resource_compiler().unwrap_or_else(|| {
        panic!(
            "could not find rc.exe or llvm-rc.exe; install the Windows SDK or LLVM resource compiler to embed niu.exe resources"
        )
    });

    let status = Command::new(&rc_exe)
        .current_dir(rc_file.parent().expect("resource script directory"))
        .arg("/nologo")
        .arg(format!("/fo{}", out_file.display()))
        .arg(rc_file.file_name().expect("resource file name"))
        .status()
        .unwrap_or_else(|err| panic!("failed to run {}: {err}", rc_exe.display()));

    if !status.success() {
        panic!("{} failed with status {status}", rc_exe.display());
    }

    out_file
}

/// Compile an `.rc` script into a COFF object for a `*-pc-windows-gnu`
/// target, for GNU ld to consume. Three spellings of the same tool family
/// are probed, each with its own way of naming the output machine:
///
/// - `<triplet>-w64-mingw32-windres` — the MinGW-w64 cross tool; its
///   configured default target already matches the Rust target, so no
///   `--target` is needed.
/// - `llvm-windres` (and the `llvm-windres-<ver>` names Linux distros
///   ship) — takes an LLVM architecture name (`--target=aarch64`).
/// - bare `windres` — e.g. an MSYS2 or distro binutils build, which
///   may default to a non-PE format; gets an explicit BFD target
///   (`--target=pe-x86-64`).
fn compile_resource_script_coff(rc_file: &Path, out_file: &Path) {
    use std::env;
    use std::process::Command;

    let target = env::var("TARGET").unwrap_or_default();
    let (mingw_prefix, bfd_target, llvm_arch) = if target.starts_with("aarch64") {
        ("aarch64-w64-mingw32-", "pe-aarch64-little", "aarch64")
    } else if target.starts_with("i686") || target.starts_with("i586") || target.starts_with("i386")
    {
        ("i686-w64-mingw32-", "pe-i386", "i386")
    } else {
        ("x86_64-w64-mingw32-", "pe-x86-64", "x86_64")
    };

    println!("cargo:rerun-if-env-changed=WINDRES");
    let explicit_windres = env::var("WINDRES")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    let (compiler, mut args) = if let Some(raw) = explicit_windres {
        let dirs: Vec<PathBuf> = env::var_os("PATH")
            .map(|p| env::split_paths(&p).collect())
            .unwrap_or_default();
        let pathext = env::var("PATHEXT").ok();
        resolve_windres_override(
            &raw,
            &dirs,
            cfg!(windows),
            pathext.as_deref(),
            bfd_target,
            llvm_arch,
        )
        .unwrap_or_else(|| {
            panic!(
                "WINDRES={raw:?} does not point to an existing file or executable on PATH; \
                 unset WINDRES or set NIU_NO_ICON=1 to build without niu.exe resources"
            )
        })
    } else {
        find_in_path(&format!("{mingw_prefix}windres"))
            .map(|path| (path, Vec::new()))
            .or_else(|| {
                find_llvm_windres().map(|path| (path, vec![format!("--target={llvm_arch}")]))
            })
            .or_else(|| {
                find_in_path("windres").map(|path| (path, vec![format!("--target={bfd_target}")]))
            })
            .unwrap_or_else(|| {
                panic!(
                    "could not find a windres-compatible resource compiler \
                     (tried {mingw_prefix}windres, llvm-windres*, windres); \
                     install binutils-mingw-w64 or LLVM, or set NIU_NO_ICON=1 \
                     to build without niu.exe resources"
                )
            })
    };

    args.extend([
        "-i".to_string(),
        rc_file
            .file_name()
            .expect("resource file name")
            .to_string_lossy()
            .into_owned(),
        "-O".to_string(),
        "coff".to_string(),
        "-o".to_string(),
        out_file.display().to_string(),
    ]);

    let status = Command::new(&compiler)
        .current_dir(rc_file.parent().expect("resource script directory"))
        .args(&args)
        .status()
        .unwrap_or_else(|err| panic!("failed to run {}: {err}", compiler.display()));
    if !status.success() {
        panic!("{} failed with status {status}", compiler.display());
    }
}

/// `llvm-windres` on Debian/Ubuntu is `llvm-windres-<ver>` on PATH, or
/// lives unversioned elsewhere. Accept the unversioned name first, then
/// the highest-suffixed one on PATH.
fn find_llvm_windres() -> Option<PathBuf> {
    if let Some(path) = find_in_path("llvm-windres") {
        return Some(path);
    }
    let path = std::env::var_os("PATH")?;
    let mut candidates: Vec<PathBuf> = Vec::new();
    for dir in std::env::split_paths(&path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            if file_name.to_string_lossy().starts_with("llvm-windres-") && entry.path().is_file() {
                candidates.push(entry.path());
            }
        }
    }
    candidates.sort();
    candidates.pop()
}

fn find_resource_compiler() -> Option<PathBuf> {
    find_in_path("rc.exe")
        .or_else(|| find_in_path("llvm-rc.exe"))
        .or_else(|| find_in_path("llvm-rc"))
        .or_else(find_windows_sdk_rc)
}

fn probe_executable_path(
    base: &Path,
    probe_windows_exts: bool,
    win_exts: &[String],
) -> Option<PathBuf> {
    if base.is_file() {
        return Some(base.to_path_buf());
    }
    if !probe_windows_exts {
        return None;
    }
    let name_lower = base
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if win_exts.iter().any(|ext| name_lower.ends_with(ext)) {
        return None;
    }
    for ext in win_exts {
        let mut os = base.as_os_str().to_os_string();
        os.push(ext);
        let candidate = PathBuf::from(os);
        if candidate.is_file() {
            return Some(candidate);
        }
        let upper_ext = ext.to_ascii_uppercase();
        if upper_ext != *ext {
            let mut os_upper = base.as_os_str().to_os_string();
            os_upper.push(&upper_ext);
            let upper_candidate = PathBuf::from(os_upper);
            if upper_candidate.is_file() {
                return Some(upper_candidate);
            }
        }
    }
    None
}

pub(crate) fn resolve_windres_override(
    raw: &str,
    dirs: &[PathBuf],
    probe_windows_exts: bool,
    pathext: Option<&str>,
    bfd_target: &str,
    llvm_arch: &str,
) -> Option<(PathBuf, Vec<String>)> {
    let win_exts = if probe_windows_exts {
        windows_pathext_candidates(pathext)
    } else {
        Vec::new()
    };
    let has_path_sep = raw.contains('/') || raw.contains('\\');
    let direct = PathBuf::from(raw);
    let resolved = if has_path_sep || direct.is_absolute() {
        probe_executable_path(&direct, probe_windows_exts, &win_exts)?
    } else if let Some(found) = probe_executable_path(&direct, probe_windows_exts, &win_exts) {
        found
    } else {
        find_in_path_in_dirs(raw, dirs, probe_windows_exts, pathext)?
    };
    let path = if resolved.is_absolute() {
        resolved
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(resolved)
    } else {
        resolved
    };
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let args = if stem.starts_with("llvm-windres") {
        vec![format!("--target={llvm_arch}")]
    } else if stem.ends_with("-mingw32-windres") {
        Vec::new()
    } else {
        vec![format!("--target={bfd_target}")]
    };
    Some((path, args))
}

fn windows_pathext_candidates(pathext: Option<&str>) -> Vec<String> {
    const SPAWNABLE_EXTS: &[&str] = &[".com", ".exe", ".bat", ".cmd"];
    let mut exts: Vec<String> = Vec::new();
    if let Some(raw) = pathext {
        for part in raw.split(';') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            let normalized = if lower.starts_with('.') {
                lower
            } else {
                format!(".{lower}")
            };
            if SPAWNABLE_EXTS.contains(&normalized.as_str())
                && !exts.iter().any(|e| e == &normalized)
            {
                exts.push(normalized);
            }
        }
    }
    if exts.is_empty() {
        for default_ext in SPAWNABLE_EXTS {
            exts.push((*default_ext).to_string());
        }
    } else if !exts.iter().any(|e| e == ".exe") {
        exts.push(".exe".to_string());
    }
    exts
}

pub(crate) fn find_in_path_in_dirs(
    exe: &str,
    dirs: &[PathBuf],
    probe_windows_exts: bool,
    pathext: Option<&str>,
) -> Option<PathBuf> {
    let win_exts = if probe_windows_exts {
        windows_pathext_candidates(pathext)
    } else {
        Vec::new()
    };

    for dir in dirs {
        if let Some(found) = probe_executable_path(&dir.join(exe), probe_windows_exts, &win_exts) {
            return Some(found);
        }
    }
    None
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let pathext = std::env::var("PATHEXT").ok();
    find_in_path_in_dirs(exe, &dirs, cfg!(windows), pathext.as_deref())
}

fn find_windows_sdk_rc() -> Option<PathBuf> {
    let arch_dir = match std::env::var("TARGET").ok()?.as_str() {
        target if target.contains("aarch64") => "arm64",
        target if target.contains("i686") => "x86",
        _ => "x64",
    };

    let mut candidates = Vec::new();
    for root_var in ["ProgramFiles(x86)", "ProgramFiles"] {
        let Some(root) = std::env::var_os(root_var) else {
            continue;
        };
        let bin_dir = Path::new(&root).join("Windows Kits").join("10").join("bin");
        let Ok(entries) = std::fs::read_dir(bin_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let candidate = entry.path().join(arch_dir).join("rc.exe");
            if candidate.is_file() {
                candidates.push(candidate);
            }
        }
    }

    candidates.sort();
    candidates.pop()
}
