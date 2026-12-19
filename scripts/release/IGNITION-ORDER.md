# Ignition order — cross-repo version displacement

One page, fixed order. Version numbers move through three repos, and
the order is load-bearing (each constraint below was paid for by a
red CI leg on the 1.5.8 train). Every repo's own surfaces are moved
by its bump script; this page owns only the cross-repo sequence.

## The order

### 1. WinuxCmd — bump, merge, tag, publish

```
pwsh scripts/release/bump-version.ps1 -Version X.Y.Z   # PROJECT_VERSION + wpm date stamps + self-check
# (scripts/release.ps1 drives the same script inside its PR flow)
```

- Merge the bump PR, tag `vX.Y.Z` on the merge commit.
- **Verify:** the GitHub release exists and carries BOTH
  `WinuxCmd-X.Y.Z-win-x64.zip` and `...-win-arm64.zip`, with the
  digests shown on the release page. niubash's pin (step 3) may only
  be filled from these published digests.

### 2. rubash — bump (five-piece set), merge, tag, publish

```
python3 scripts/release/bump-version.py A.B.C
```

- The five faces (root version, build-info dependency requirement,
  build-info's own version, both Cargo.lock entries) move atomically;
  the script asserts each edit and greps for the old version.
- Merge the bump PR, tag `vA.B.C` on the merge commit (the pin in
  step 3 must name the tag's commit SHA), publish the release + crates.

### 3. niubash — pin/floor follow-up + own bump, one PR

By hand (deliberate release decisions, recorded in the pin files'
notes as on previous trains):

- `Cargo.toml` + `crates/niubash-runtime/Cargo.toml`: rubash floors
  rise to A.B.C.
- `scripts/release/rubash-pin.json`: `rubash_rev` → the rubash
  `vA.B.C` tag commit SHA from step 2, `rubash_version` → A.B.C; append the
  bump note.
- `Cargo.lock`: refresh the rubash entry to A.B.C against the new
  pin (the pin-bump practice: `cargo update -p rubash` with the
  `[patch]` checkout in place, or the equivalent lock edit).
- `scripts/release/winuxcmd-pin.json`: `winuxcmd_tag` → `vX.Y.Z`,
  both sha256 values → the step-1 published asset digests. Both
  arches, always together; a digest measured on a gate candidate is
  provisional until the published asset confirms it.

Then niubash's own version:

```
python3 scripts/release/bump-version.py N.N.N
```

(root + runtime versions, own Cargo.lock entries, SKILL.md stamp via
the generator.)

- **Verify before merge:** CI green — the rename gate
  (`scripts/check-rename-clean.sh`) now checks the whole surface:
  root == runtime == own lock entries == SKILL.md stamp, and
  pin `rubash_version` == floors == locked rubash version. Run
  `python3 scripts/release/verify-rubash-pin.py --fetch` against the
  new pin as the independent audit.
- Merge, tag `vN.N.N`, release. Dual gates (performance +
  functional) run on the shipped-layout candidate, as always.

## Why this order

- **rubash before niubash's pin:** the niubash canary builds with
  `--locked`; a lock that disagrees with the bumped rubash version
  fails closed (rubash #4738's canary leg, 1.5.8 train).
- **Pin names the tag commit:** a pin and its tag must name one commit
  (standing formation since 1.5.1); a pin taken before the tag
  exists points at a commit the release never shipped.
- **WinuxCmd digests last:** a sha256 pin can only be final once
  the asset it names is published; filling it earlier pins a
  candidate, not the release (1.5.8 train: x64 filled from the gate
  build, arm64 waited for the official assets).
- WinuxCmd and rubash bumps are independent of each other; both
  must land before step 3.
