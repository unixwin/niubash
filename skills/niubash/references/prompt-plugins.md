# Prompt ownership and the external plugin ecosystem

[RC](#rc) · [Plugin files](#plugin-files) · [Sources](#sources) · [Validation](#validation)

Use `niu setup` for guided configuration and `niu plugin --help` for
plugin management. Inspect `niu doctor` before repairing activation or
font issues. Review the source and requested changes before enabling code.

## RC

Use ordinary Bash syntax in `~/.niubashrc`. The old `NIU_THEME` and
`NIU_PLUGINS` settings no longer activate themes or plugins.

```bash
# Example user settings in ~/.niubashrc
export NIU_PROMPT_CWD_STYLE='home'
export NIU_COMPLETION_STYLE='column'
alias ll='ls -la'
export EDITOR='vim'
```

A hand-set `PS1`, Starship or an enabled framework can own the prompt.
The built-in prompt appears when nothing else claims it. Keep personal
aliases, functions, exports, bindings and prompt overrides in the rc.

## Plugin files

| File | Role | Written by |
|---|---|---|
| `~/.niubash/plugins.json` | declarative spec — what should be installed and enabled | `niu plugin` verbs, or hand-edit + `niu plugin sync` |
| `~/.niubash/sources/registry.json` | lockfile — what is installed (commit pins) | `niu plugin` verbs |
| `~/.niubash/generated/plugins.niu` | generated activation code | `niu plugin` writes after validation |

The generated loader is host-owned. Never edit it. During normal
interactive startup the host loads it before `~/.niubashrc` so user
overrides win. Use `niu doctor` to check missing or invalid loader files.

- Executable content under old managed markers can suppress loading to
  prevent duplicate execution. Comment-only blocks are inert. Review
  `niu plugin migrate-rc`. Its `--diff` option can write a candidate under
  `~/.niubash/candidates/`. Leave removal of old rc content to the user.
- `NIU_PLUGIN_LOADER=off` (also `false`/`0`/`no`) — the rollback switch.
  Unset the variable to allow loading again.

Example `~/.niubash/plugins.json`

```json
{
  "schema": "niubash:plugin-spec@0.1.0",
  "sources": [
    {
      "target": "oh-my-bash",
      "enable": ["git", "npm"],
      "theme": "agnoster"
    }
  ]
}
```

Use a catalog ID, `owner/repo`, URL or path for `target`. Check the
framework's actual asset names before filling in `enable` and `theme`.
For a pre-1.5.0 TOML spec, `niu plugin migrate` performs a one-time conversion.

## Sources

These commands illustrate separate actions. Select only those needed.

```bash
niu plugin discover            # read-only overview of the ecosystem
niu plugin add oh-my-bash      # declare in the spec + git clone
niu plugin enable agnoster     # theme pick → OSH_THEME in the loader
niu plugin enable git          # enable one asset (plugin/alias/completion)
niu plugin disable oh-my-bash  # deactivate this source
niu plugin sync                # reconcile spec ↔ lockfile ↔ loader
niu plugin list                # sources, assets, activation state
niu plugin ui                  # menu over the same verbs
```

- Sources are git clones under `~/.niubash/sources/` (`NIU_PLUGIN_SOURCES_ROOT`
  relocates them). Enabling a source can execute its code at startup.
- Theme names are the framework's own (`OSH_THEME` for oh-my-bash,
  `BASH_IT_THEME` for bash-it). Use `niu plugin list` or `niu plugin discover`
  to check the theme names.
- For missing icons, check the terminal font and `niu font`.
- For an installed Starship, use `eval "$(starship init bash)"` in the rc.
- For a requested Git mirror, see `niu plugin mirror --help`.

## Validation

```bash
niu plugin list                # is the source declared + installed + enabled?
cat ~/.niubash/generated/plugins.niu   # did the loader pick it up?
niu doctor                     # full install health (links, rc, loader, font)
printf '%s\n' "$PS1"           # who owns the prompt right now
```

- If a plugin stays silent, check whether a manual spec edit needs
  `niu plugin sync` and whether `NIU_PLUGIN_LOADER=off` is set.
  Check for active legacy blocks and validation warnings. Start a new
  interactive session to rerun the loader. Sourcing the rc alone normally
  skips that step.
- For garbled icons check both the installed fonts and the active
  terminal profile. Check `PS1` to locate a competing prompt definition.
