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
