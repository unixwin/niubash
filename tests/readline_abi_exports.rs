//! Regression gate for the in-process readline ABI export (niubash#775,
//! ruline#8).
//!
//! `build.rs` publishes the whole ruline `readline-abi` C surface from the
//! `niu` executable (`-rdynamic` on ELF, `-export_dynamic` on Mach-O, a
//! generated `.def` on MSVC and on MinGW) so `dlopen`ed
//! bash loadable builtins (`enable -f`) resolve `rl_*` / `history_*` against
//! the live editor. This test inspects the *dynamic* symbol table of the
//! binary Cargo just built for this integration test and fails if any entry
//! in `scripts/readline-abi-exports.txt` disappears.
//!
//! On Windows the check needs `dumpbin` (Visual Studio's C++ toolchain). It
//! is not on `PATH` in a plain shell, so a missing `dumpbin` skips with a
//! clear message instead of failing: `cargo test` must stay runnable on a
//! machine without the MSVC developer environment.
//!
//! The same file gates the other half of the executable's link surface that
//! `build.rs` owns: on MSVC, the feature-only system DLLs it delay-loads
//! (niubash#352) must stay out of the static import table, or every `niu`
//! start pays to load them again. That check reads the PE import tables
//! directly, so it needs no `dumpbin` and always runs on MSVC hosts.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

// build.rs is included for its `DELAY_LOADED_DLLS` list, so the audit below
// and the linker switches can never drift apart; everything else in it is
// legitimately unused here (same edge allowance as tests/build_rs_dirty.rs).
#[allow(dead_code)]
#[path = "../build.rs"]
mod build_rs;

/// The checked-in inventory `build.rs` reads. One `F <name>` / `D <name>`
/// entry per line; comments and blank lines ignored.
const EXPORTS_FILE: &str = "scripts/readline-abi-exports.txt";

/// The symbols `scripts/readline-plugin-probes/loadable_builtin.c` resolves
/// through `dlsym(RTLD_DEFAULT)`, plus a representative slice of the history
/// API. Kept as a focused test so a failure names the plugin-facing set
/// without printing all ~274 missing symbols.
const PLUGIN_PROBE_SYMBOLS: [&str; 10] = [
    "rl_readline_version",
    "rl_library_version",
    "rl_add_defun",
    "rl_bind_key",
    "rl_line_buffer",
    "rl_point",
    "rl_end",
    "add_history",
    "history_length",
    "history_list",
];

/// Parse the checked-in inventory. Mirrors `build.rs`'s parser: a malformed
/// line fails here too, rather than silently auditing a shorter list.
fn read_exports() -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(EXPORTS_FILE);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));

    let mut exports = Vec::new();
    let mut seen = HashSet::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let kind = fields.next();
        assert!(
            matches!(kind, Some("F") | Some("D")),
            "{}:{}: expected `F` or `D`, found {kind:?}",
            path.display(),
            index + 1
        );
        let name = fields.next().unwrap_or_else(|| {
            panic!(
                "{}:{}: missing symbol name after the kind",
                path.display(),
                index + 1
            )
        });
        assert!(
            fields.next().is_none(),
            "{}:{}: expected two fields (`kind name`)",
            path.display(),
            index + 1
        );
        assert!(
            seen.insert(name.to_string()),
            "{}:{}: duplicate entry for {name}",
            path.display(),
            index + 1
        );
        exports.push(name.to_string());
    }

    // The ruline surface is ~274 symbols today. A much shorter file means
    // it was truncated or an nm parse went wrong; that must not pass as
    // "everything exported".
    assert!(
        exports.len() >= 250,
        "{}: only {} entries; expected the full ruline ABI (~274)",
        path.display(),
        exports.len()
    );
    exports
}

/// Names found in a symbol listing, one per whitespace-separated token.
/// `nm`, `readelf` and `dumpbin` all put the (possibly decorated) symbol
/// name somewhere in the line, so token membership is enough — and avoids
/// matching `rl_library_version` as a substring of another symbol. Strip the
/// Mach-O leading underscore and any ELF `@VERSION` suffix.
fn listed_symbols(listing: &str) -> HashSet<String> {
    listing
        .split_whitespace()
        .map(|token| {
            let token = token.trim_start_matches('_');
            token.split_once('@').map_or(token, |(name, _)| name)
        })
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        eprintln!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Dynamic-table listing on Unix. ELF: `nm -D` (dynamic symbols only) with a
/// `readelf --dyn-syms` fallback for hosts whose nm predates `-D`. Mach-O:
/// `nm -gU` (global, defined — the executable's exported set).
fn unix_listing(binary: &str) -> Result<String, String> {
    if cfg!(target_os = "macos") {
        return run("nm", &["-gU", binary]).ok_or_else(|| {
            "nm -gU failed (is the Xcode command-line toolchain installed?)".into()
        });
    }

    if let Some(listing) = run("nm", &["-D", "--defined-only", binary]) {
        return Ok(listing);
    }
    run("readelf", &["--dyn-syms", "--wide", binary])
        .ok_or_else(|| "neither `nm -D` nor `readelf --dyn-syms` could read the binary".to_string())
}

fn windows_listing(binary: &str) -> Result<Option<String>, String> {
    match run("dumpbin", &["/nologo", "/exports", binary]) {
        Some(listing) => Ok(Some(listing)),
        None => {
            // Distinguish "dumpbin not installed" (skip) from "dumpbin ran
            // and found nothing" (fail). `run` already printed stderr for
            // the latter; probe availability once more to classify.
            if Command::new("dumpbin").arg("/?").output().is_err() {
                eprintln!(
                    "skipping readline ABI export check: `dumpbin` not found on PATH; \
                     run this test from a Visual Studio developer prompt to enforce it"
                );
                Ok(None)
            } else {
                Err("dumpbin /exports did not produce a listing".to_string())
            }
        }
    }
}

/// The built binary and its exported names. `Ok(None)` means the platform
/// tool needed for the inspection is absent (Windows without dumpbin).
fn exported_symbols() -> Result<Option<(String, HashSet<String>)>, String> {
    let binary = env!("CARGO_BIN_EXE_niu");

    let listing = if cfg!(windows) {
        match windows_listing(binary)? {
            Some(listing) => listing,
            None => return Ok(None),
        }
    } else {
        unix_listing(binary)?
    };

    Ok(Some((binary.to_string(), listed_symbols(&listing))))
}

fn missing_from(exported: &HashSet<String>, wanted: &[String]) -> Vec<String> {
    wanted
        .iter()
        .filter(|symbol| !exported.contains(*symbol))
        .cloned()
        .collect()
}

#[test]
fn readline_abi_full_surface_is_dynamically_exported() {
    let Some((binary, exported)) = exported_symbols().unwrap_or_else(|error| panic!("{error}"))
    else {
        return;
    };

    let wanted = read_exports();
    let missing = missing_from(&exported, &wanted);

    assert!(
        missing.is_empty(),
        "{} of {} readline ABI symbols missing from the dynamic symbol table of {binary}:\n{}\n\
         build.rs must anchor every entry in {EXPORTS_FILE} (-rdynamic/-export_dynamic/.def), \
         and the ruline `readline-abi` crate must stay linked (main.rs calls rl_initialize).\n\
         Regenerate the list with scripts/gen-readline-abi-exports.sh if the ruline ABI moved.",
        missing.len(),
        wanted.len(),
        missing.join("\n")
    );
}

#[test]
fn readline_abi_plugin_probe_symbols_are_dynamically_exported() {
    let Some((binary, exported)) = exported_symbols().unwrap_or_else(|error| panic!("{error}"))
    else {
        return;
    };

    let wanted: Vec<String> = PLUGIN_PROBE_SYMBOLS
        .iter()
        .map(|symbol| symbol.to_string())
        .collect();
    let missing = missing_from(&exported, &wanted);

    assert!(
        missing.is_empty(),
        "loadable-builtin probe symbols missing from the dynamic symbol table of {binary}: \
        {missing:?}\n\
         scripts/readline-plugin-probes/loadable_builtin.c resolves these with \
         dlsym(RTLD_DEFAULT); without them the `loadable-builtin-niu` probe reports \
         add_defun=missing bind_key=missing line_buffer=absent."
    );
}

/// The DLL names in a PE image's static import table and in its delay-load
/// import table, lowercased. A minimal reader of the two data directories —
/// enough for the audit below, and free of any toolchain dependency.
#[cfg(all(windows, target_env = "msvc"))]
fn pe_import_dlls(image: &[u8]) -> (Vec<String>, Vec<String>) {
    let u16_at = |offset: usize| u16::from_le_bytes([image[offset], image[offset + 1]]);
    let u32_at = |offset: usize| u32::from_le_bytes(image[offset..offset + 4].try_into().unwrap());
    let u64_at = |offset: usize| u64::from_le_bytes(image[offset..offset + 8].try_into().unwrap());

    let pe = u32_at(0x3c) as usize;
    assert_eq!(&image[pe..pe + 4], b"PE\0\0", "not a PE image");
    let section_count = u16_at(pe + 6) as usize;
    let optional = pe + 24;
    let optional_size = u16_at(pe + 20) as usize;
    let pe32_plus = u16_at(optional) == 0x20b;
    let image_base = if pe32_plus {
        u64_at(optional + 24)
    } else {
        u64::from(u32_at(optional + 28))
    };
    let directories = optional + if pe32_plus { 112 } else { 96 };
    let sections: Vec<(u32, u32, u32)> = (0..section_count)
        .map(|index| {
            let header = optional + optional_size + 40 * index;
            let virtual_size = u32_at(header + 8).max(u32_at(header + 16));
            (u32_at(header + 12), virtual_size, u32_at(header + 20))
        })
        .collect();
    let file_offset = |rva: u32| -> usize {
        let (base, _, raw) = sections
            .iter()
            .copied()
            .find(|(base, size, _)| rva >= *base && rva < base + size)
            .unwrap_or_else(|| panic!("RVA {rva:#x} is outside every section"));
        (rva - base + raw) as usize
    };
    let c_string = |offset: usize| {
        let end = offset + image[offset..].iter().position(|byte| *byte == 0).unwrap();
        String::from_utf8_lossy(&image[offset..end]).to_ascii_lowercase()
    };

    // IMAGE_IMPORT_DESCRIPTOR: 20 bytes, the DLL name RVA at +12; an
    // all-zero entry ends the table.
    let mut static_dlls = Vec::new();
    let import_rva = u32_at(directories + 8);
    if import_rva != 0 {
        let mut entry = file_offset(import_rva);
        while u32_at(entry + 12) != 0 {
            static_dlls.push(c_string(file_offset(u32_at(entry + 12))));
            entry += 20;
        }
    }
    // ImgDelayDescr: 32 bytes, the DLL name at +4 — an RVA when bit 0 of
    // the attributes word is set (every current linker), a VA before that.
    let mut delay_dlls = Vec::new();
    let delay_rva = u32_at(directories + 13 * 8);
    if delay_rva != 0 {
        let mut entry = file_offset(delay_rva);
        while u32_at(entry + 4) != 0 {
            let name = u32_at(entry + 4);
            let name_rva = if u32_at(entry) & 1 == 1 {
                name
            } else {
                (u64::from(name) - image_base) as u32
            };
            delay_dlls.push(c_string(file_offset(name_rva)));
            entry += 32;
        }
    }
    (static_dlls, delay_dlls)
}

/// niubash#352: the loader maps and initializes every static import before
/// `main` runs, so the feature-only system DLLs build.rs delay-loads must
/// never reappear in the static import table — a dependency bump or a new
/// `windows-sys` call cannot silently put the ~8 ms back on every `niu -c`.
/// Every entry must also show up in the delay-load table, proving the
/// switches reached the linker rather than the imports merely vanishing.
///
/// niubash#1199: `user32.dll`, `shell32.dll` and `ws2_32.dll` are the
/// deliberate exception — they must stay OUT of the delay-load table and
/// IN the static one. Their delay-load thunk groups split in the MSVC
/// link (see build.rs), and a first call through a stub outside the
/// registered descriptor IAT crashed the process.
#[cfg(all(windows, target_env = "msvc"))]
#[test]
fn feature_only_system_dlls_stay_delay_loaded() {
    let binary = env!("CARGO_BIN_EXE_niu");
    let image = fs::read(binary).unwrap_or_else(|error| panic!("read {binary}: {error}"));
    let (static_dlls, delay_dlls) = pe_import_dlls(&image);
    assert!(
        static_dlls.iter().any(|dll| dll == "kernel32.dll"),
        "import table of {binary} did not parse: {static_dlls:?}"
    );
    let statically_imported: Vec<&str> = build_rs::DELAY_LOADED_DLLS
        .iter()
        .copied()
        .filter(|dll| static_dlls.iter().any(|name| name == dll))
        .collect();
    assert!(
        statically_imported.is_empty(),
        "{binary} statically imports {statically_imported:?}; build.rs must keep every \
         DELAY_LOADED_DLLS entry delay-loaded (static imports: {static_dlls:?})"
    );
    for dll in build_rs::DELAY_LOADED_DLLS {
        assert!(
            delay_dlls.iter().any(|name| name == dll),
            "{dll} is missing from the delay-load table of {binary}: {delay_dlls:?}"
        );
    }
    for dll in ["user32.dll", "shell32.dll", "ws2_32.dll"] {
        assert!(
            !delay_dlls.iter().any(|name| name == dll),
            "{dll} is delay-loaded in {binary}; niubash#1199: its delay-load thunk \
             groups split in the MSVC link and the first call through an out-of-range \
             stub crashes in __delayLoadHelper2 — keep it statically imported"
        );
        assert!(
            static_dlls.iter().any(|name| name == dll),
            "{dll} is missing from the static import table of {binary}: {static_dlls:?}"
        );
    }
}

/// The delay-load descriptors of a PE image (name, IAT slot RVAs) and every
/// delay-load thunk the linker emitted, as `(descriptor_slots, stub_slots)`
/// in RVA space.
///
/// A delay-load thunk is the 12-byte sequence
/// `lea rax, [rip + slot]` / `jmp __tailMerge<dll>`; before resolution the
/// IAT slot it names holds the thunk's own address, which is how genuine
/// thunks are told apart from identical byte patterns inside real code.
#[cfg(all(windows, target_env = "msvc", target_arch = "x86_64"))]
fn pe_delay_load_layout(image: &[u8]) -> (Vec<u32>, Vec<u32>) {
    let u16_at = |offset: usize| u16::from_le_bytes([image[offset], image[offset + 1]]);
    let u32_at = |offset: usize| u32::from_le_bytes(image[offset..offset + 4].try_into().unwrap());
    let u64_at = |offset: usize| u64::from_le_bytes(image[offset..offset + 8].try_into().unwrap());

    let pe = u32_at(0x3c) as usize;
    assert_eq!(&image[pe..pe + 4], b"PE\0\0", "not a PE image");
    let section_count = u16_at(pe + 6) as usize;
    let optional = pe + 24;
    let optional_size = u16_at(pe + 20) as usize;
    let pe32_plus = u16_at(optional) == 0x20b;
    let image_base = if pe32_plus {
        u64_at(optional + 24)
    } else {
        u64::from(u32_at(optional + 28))
    };
    let directories = optional + if pe32_plus { 112 } else { 96 };
    // (virtual address, virtual size, raw pointer, characteristics)
    let sections: Vec<(u32, u32, u32, u32)> = (0..section_count)
        .map(|index| {
            let header = optional + optional_size + 40 * index;
            let virtual_size = u32_at(header + 8).max(u32_at(header + 16));
            (
                u32_at(header + 12),
                virtual_size,
                u32_at(header + 20),
                u32_at(header + 36),
            )
        })
        .collect();
    let file_offset = |rva: u32| -> usize {
        let (base, _, raw, _) = sections
            .iter()
            .copied()
            .find(|(base, size, _, _)| rva >= *base && rva < base + size)
            .unwrap_or_else(|| panic!("RVA {rva:#x} is outside every section"));
        (rva - base + raw) as usize
    };
    let field_rva = |entry: usize, field: usize| -> u32 {
        let value = u32_at(entry + field);
        if u32_at(entry) & 1 == 1 {
            value
        } else {
            (u64::from(value) - image_base) as u32
        }
    };

    // ImgDelayDescr: 32 bytes — attributes +0, name +4, module handle
    // +8, IAT +12, import name table +16. The name-table entry count is
    // the IAT slot count.
    let mut descriptor_slots = Vec::new();
    let delay_rva = u32_at(directories + 13 * 8);
    if delay_rva != 0 {
        let mut entry = file_offset(delay_rva);
        while u32_at(entry + 4) != 0 {
            let iat = field_rva(entry, 12);
            let int = field_rva(entry, 16);
            let mut index = 0;
            while u64_at(file_offset(int + 8 * index)) != 0 {
                descriptor_slots.push(iat + 8 * index);
                index += 1;
            }
            entry += 32;
        }
    }

    // Scan executable sections for thunks. A candidate counts only when
    // the slot it names still holds the candidate's own address, exactly
    // as the linker leaves an unresolved delay IAT.
    let mut stub_slots = Vec::new();
    for (base, size, raw, characteristics) in &sections {
        if characteristics & 0x2000_0000 == 0 {
            continue; // not IMAGE_SCN_MEM_EXECUTE
        }
        let start = *raw as usize;
        let bytes = &image[start..start + *size as usize];
        for index in 0..bytes.len().saturating_sub(12) {
            let window = &bytes[index..index + 12];
            if window[0] != 0x48 || window[1] != 0x8d || window[2] != 0x05 || window[7] != 0xe9 {
                continue;
            }
            let stub_rva = base + index as u32;
            let slot_rva = (i64::from(stub_rva)
                + 7
                + i64::from(i32::from_le_bytes(window[3..7].try_into().unwrap())))
                as u32;
            if u64_at(file_offset(slot_rva)) == image_base + u64::from(stub_rva) {
                stub_slots.push(slot_rva);
            }
        }
    }
    (descriptor_slots, stub_slots)
}

/// niubash#1199: `__delayLoadHelper2` converts the called thunk's IAT
/// address into an index into the registered descriptor's IAT. The shipped
/// 1.5.4 link emitted extra `user32.dll`/`shell32.dll` thunks whose slots
/// sit outside every descriptor range, so the first call through one read
/// outside the import name table and killed the process with an access
/// violation (Caps Lock at the prompt was the shortest path to it). Every
/// delay-load thunk in the image must name a slot inside some registered
/// descriptor's IAT — no exceptions, for every delay-loaded DLL.
#[cfg(all(windows, target_env = "msvc", target_arch = "x86_64"))]
#[test]
fn delay_load_stubs_stay_inside_descriptor_iat() {
    let binary = env!("CARGO_BIN_EXE_niu");
    let image = fs::read(binary).unwrap_or_else(|error| panic!("read {binary}: {error}"));
    let (descriptor_slots, stub_slots) = pe_delay_load_layout(&image);
    assert!(
        !descriptor_slots.is_empty() && !stub_slots.is_empty(),
        "delay-load layout of {binary} did not parse: {} descriptor slots, {} stubs",
        descriptor_slots.len(),
        stub_slots.len()
    );
    let known: HashSet<u32> = descriptor_slots.iter().copied().collect();
    let stray: Vec<u32> = stub_slots
        .iter()
        .copied()
        .filter(|slot| !known.contains(slot))
        .collect();
    assert!(
        stray.is_empty(),
        "{binary} has delay-load thunks pointing at IAT slots outside every registered \
         ImgDelayDescr range: {stray:#x?}; __delayLoadHelper2 would compute an \
         out-of-range index for them and crash on first call (niubash#1199)"
    );
}
