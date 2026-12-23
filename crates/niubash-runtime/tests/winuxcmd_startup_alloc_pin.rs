//! Fail-first pin for the embedded WinuxCmd completion tables at startup.
//!
//! Every interactive start builds the 180 embedded applet definitions
//! (`winuxcmd_assets::definitions()`, behind `ExternalCompletionPlugin::new`).
//! Before build.rs pre-parsed them, that meant running serde/toml over about
//! 760 KB of TOML on every start: 51.6M of an interactive start's 91.8M
//! instructions (callgrind). The parse allocates its document tree, keys and
//! spans on the way, so its allocation count is many times the number of
//! strings and vectors the finished `CommandDef`s own.
//!
//! The pin is deterministic (allocation counts, not wall time): building the
//! definitions may allocate no more than the owned strings and vectors of the
//! result plus a small allowance for growing the collecting `Vec`. A copy out
//! of static data meets it; a TOML parse misses it by a wide margin, and so
//! would a table silently falling back to the runtime parse.
//!
//! This file holds exactly one test on purpose: the counting allocator is
//! process-wide, so a second test running in parallel would pollute the count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use niubash_runtime::completion::external::{CommandDef, ValuesSource};

struct CountingAlloc;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards every call to the system allocator unchanged; the only
// addition is a relaxed counter bump.
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

/// Heap blocks the finished definitions own: one per non-empty `String`
/// and one per non-empty `Vec`.
fn owned_blocks(defs: &[CommandDef]) -> usize {
    fn text(value: &str) -> usize {
        usize::from(!value.is_empty())
    }
    fn opt(value: &Option<String>) -> usize {
        value.as_deref().map_or(0, text)
    }
    let mut blocks = 0;
    for def in defs {
        blocks += text(&def.command) + opt(&def.description);
        blocks += usize::from(!def.flags.is_empty());
        for flag in &def.flags {
            blocks += opt(&flag.short) + opt(&flag.long) + opt(&flag.description);
            if let Some(ValuesSource::Static { values }) = &flag.values_source {
                blocks += usize::from(!values.is_empty());
                blocks += values.iter().map(|value| text(value)).sum::<usize>();
            }
        }
        blocks += usize::from(!def.subcommands.is_empty());
        for subcommand in &def.subcommands {
            blocks += text(&subcommand.name) + opt(&subcommand.description);
            blocks += usize::from(!subcommand.flags.is_empty());
        }
    }
    blocks
}

#[test]
fn building_the_embedded_definitions_allocates_only_what_they_own() {
    // Warm anything lazily initialized on first use (logger, thread
    // machinery) outside the counted window.
    let warm: Vec<CommandDef> =
        niubash_runtime::completion::winuxcmd_assets::definitions().collect();
    drop(warm);

    ALLOCATIONS.store(0, Ordering::Relaxed);
    COUNTING.store(true, Ordering::Relaxed);
    let defs: Vec<CommandDef> =
        niubash_runtime::completion::winuxcmd_assets::definitions().collect();
    COUNTING.store(false, Ordering::Relaxed);
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);

    assert!(
        defs.len() >= 170,
        "expected the embedded applet set, got {}",
        defs.len()
    );
    let owned = owned_blocks(&defs);
    // Growing the collecting Vec by doubling to ~180 entries is 8-9
    // reallocations; 32 leaves room for that and nothing else.
    let budget = owned + 32;
    eprintln!(
        "definitions: {} tables, {owned} owned blocks, {allocations} allocations (budget {budget})",
        defs.len()
    );
    assert!(
        allocations <= budget,
        "building {} embedded definitions made {allocations} allocations for {owned} owned \
         blocks (budget {budget}): startup is parsing TOML instead of copying build-time data",
        defs.len()
    );
}
