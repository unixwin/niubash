# Windows WinuxCmd activation on PR #1405

Refs #1394 · UNVERIFIED-BY-CAPTAIN

[Windows build-and-test](https://github.com/unixwin/niubash/actions/runs/51914400012/job/160506811909) passed on the CI merge commit `f377d97f60121ef112c8fd7187e8ef39cbc948e9` (head `a2ea4b50e2ae18cecfcab85a6e72c22d167e7241`, base `9a39a4ee65a5df1e98ee8cba358c724a7609426e`). This records existing hosted CI results. The job did not test a rebase onto `736512a697543044c84e24c4f939811889262e94`.

## Normal installed path

With the CI-staged Windows x64 WinuxCmd 1.2.2 distribution and its command links, the job ran

```text
cargo test --locked --test host_contract -- --nocapture --exact winuxcmd_ls_preserves_unicode_filenames installed_layout_publishes_the_derived_shell_root_to_children installed_winuxcmd_links_back_logical_bin_namespaces_without_root_copies
```

All three tests passed, with 49 filtered out. The [installed layout test](https://github.com/unixwin/niubash/blob/a2ea4b50e2ae18cecfcab85a6e72c22d167e7241/tests/host_contract.rs) launches niu with a staged WinuxCmd, resolves /usr/bin/ls and runs /bin/ls without copying ls.exe into the temporary root. Check the staging output before accepting a future run because this test can return early without a provider.

The same job also passed [reconcile_materializes_missing_bundled_shims](https://github.com/unixwin/niubash/blob/a2ea4b50e2ae18cecfcab85a6e72c22d167e7241/crates/niubash-runtime/src/winuxcmd_tests.rs) in the workspace nextest step. It checks that both awk.exe and gawk.exe refer to the engine image. These ordinary-path checks establish compatibility only. They do not establish backup collision behavior.

## Outstanding CI failure

[Ubuntu cross-check](https://github.com/unixwin/niubash/actions/runs/51914400012/job/160506812369) failed on the same CI merge. `cargo test --test issue827_pty_gate --locked` exited 101 with 7 passed and 1 failed. S6 timed out waiting for COL827=80 after a resize. The cause remains unconfirmed. Keep this failure visible when reviewing the PR.

### S6 comparison for the PR reviewer

The Ubuntu jobs below all invoked `cargo test --test issue827_pty_gate --locked` against the real interactive niu binary.

| Revision | S6 |
| --- | --- |
| [PR base 9a39a4ee](https://github.com/unixwin/niubash/actions/runs/51907025184/job/160483359209) | Passed |
| [PR head a2ea4b50 tested as f377d97f](https://github.com/unixwin/niubash/actions/runs/51914400012/job/160506812369) | Timed out |
| [main 736512a6](https://github.com/unixwin/niubash/actions/runs/51918646868/job/160520421532) | Passed, all 8 scenarios green |
| [Earlier PR head ef246bae tested as 08269e3](https://github.com/unixwin/niubash/actions/runs/51636279392/job/160259650867) | Passed on a different base |

The earlier and current PR heads share the exact winuxcmd_shims.rs blob `2a285d732266a922dc2ca09f3540772d19a879aa`. The first three jobs used rustc 1.101.0. In the failed transcript, COL827=100 belongs to the initial query. The transcript has no second query result. It cannot establish that the shell reported a stale width after resizing.

[Scenario S6](https://github.com/unixwin/niubash/blob/a2ea4b50e2ae18cecfcab85a6e72c22d167e7241/tests/issue827_pty_gate.rs) sends a line immediately after the PTY resize. The driver returns when the resize call succeeds, without waiting for the shell to process the resize. Timing is a hypothesis. No PR-specific cause has been isolated.

For a focused check on an already provisioned Ubuntu runner, use the following in separate checkouts of the PR base and tested merge with the same toolchain. Record whether the second command was echoed and whether it produced a width. Preserve the original timeout and assertion.

```sh
cargo test --test issue827_pty_gate --locked -- pty_gate_s6_resize_prompt_survives_and_columns_follows --exact --nocapture
```

This focused command is pending. The results above come from the existing eight-scenario jobs.
