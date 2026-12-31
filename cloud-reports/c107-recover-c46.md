# C107 · Recovery of C46 · Niubash startup

**Successor branch** `codex/c107-recover-c46`. Neither Git nor the GitHub branch and commit lookups resolved `unixwin/niubash:codex/c46-niu-clusters-fg`. With no parent commit to continue, I used `9432a81c366baecc0e9d732aca37cac77cfb7b69`, the common Niubash baseline of C44, C45, C47, C48 and C86. All prototypes require captain review.

**Reconstructed scope** — C46 was to isolate two startup divergences, explain the cause of each, design and prototype fixes and check them against GNU Bash. The assignment of symptoms to letters is still missing.

| Requested cluster | Recoverable definition |
| --- | --- |
| F | A Niubash startup divergence. No surviving input found that identifies its trigger, route or expected behavior. |
| G | A second Niubash startup divergence. No surviving input found that identifies its trigger, route or expected behavior. |

## Recovery evidence

The checkout started clean at the baseline. Before publishing this successor I ran the following from the Niubash root.

```sh
git ls-remote --exit-code origin refs/heads/codex/c46-niu-clusters-fg
git fetch origin refs/heads/codex/c46-niu-clusters-fg
git fetch --no-tags origin 'refs/heads/*:refs/remotes/origin/*'
git log --all -i --oneline --grep='\bc46\b\|clusters\? [FG]\b\|startup cluster\|clusters-fg'
git log --all --format= --name-only -- cloud-reports/ | sort -u
git fsck --no-reflogs --unreachable
```

The first lookup returned no rows and status 2. The exact fetch reported `fatal: couldn't find remote ref refs/heads/codex/c46-niu-clusters-fg`. I checked all 313 advertised heads, the history of report paths, local reflogs and unreachable objects. No C46 commit, design, script, transcript or partial prototype surfaced. GitHub's commit lookup returned 422 for the branch name. The GitHub Actions branch query returned zero runs.

The [repository activity](https://github.com/unixwin/niubash/activity) pages I read spanned 2026-12-31 05:59:52–15:07:06 UTC. They cover the reported 21:33 launch if CST means UTC+8. They show creation of C44 at 13:44:58, C45 at 13:47:31, C47 at 13:49:30 and C48 at 13:55:25 UTC. The [C46 filter](https://github.com/unixwin/niubash/activity?ref=codex%2Fc46-niu-clusters-fg) returned an empty list and a null current object ID. This establishes what was visible during recovery. It cannot establish the fate of a previous push.

These adjacent reports share the same merge base, verified with `git merge-base`. The descriptions below are from those reports.

| Source | Assigned symptoms |
| --- | --- |
| [C44](https://github.com/unixwin/niubash/blob/de7d606098380e3f23bff0b35b720cb833e06cf5/cloud-reports/c44-niu-clusters-bc.md) | B and C cover bare and option-led script operands and arguments during startup. |
| [C45](https://github.com/unixwin/niubash/blob/11f60514ddb55f78498c277673b91470d91b2873/cloud-reports/c45-niu-clusters-de.md) | D concerns stdin and source-frame names. E concerns command mode and edits to `BASH_EXECUTION_STRING`. |
| [C47](https://github.com/unixwin/niubash/blob/7b593243d7dcaaab82a6b355f418d60d685cdb1b/cloud-reports/c47-niu-clusters-ij.md) | I covers profile unsets and startup path selection. J covers prompt import and reassignment. |
| [C48](https://github.com/unixwin/niubash/blob/6b72164fbb03a339c6169767e825e57ece4a78f0/cloud-reports/c48-niu-clusters-klmn.md) | K–N cover aliases, startup directories, `-c` operands and option diagnostics. |

None defines F or G. The gap also includes H. A C46 SHA, the original two symptom descriptions or the captain's lettered probe list would resolve the mapping.
