/// Built-in Chinese (Simplified) translations for the setup wizard. Keys are
/// the exact English literals passed to `Lang::tr`; anything missing falls
/// back to English. Keep compound lines as one template with the same
/// placeholder order so `format!` args line up in both languages.
fn zh(en: &str) -> Option<&'static str> {
    Some(match en {
        // Welcome
        "Welcome to Niubash" => "欢迎来到 Niubash",
        "A native Rust implementation of bash for Windows \u{2014} no WSL, no MSYS2, no emulation layer." =>
            "Windows 原生 Rust 实现的 bash —— 无需 WSL、MSYS2，没有模拟层。",
        "Reconfigure your interactive prompt/plugins. Your existing rc stays untouched." =>
            "重新配置交互提示符/插件。现有 rc 文件保持原样，不会改动。",
        "Let\u{2019}s get you set up." => "我们开始配置吧。",

        // Environment summary
        "Environment" => "环境",
        "classic console" => "传统控制台",
        "none detected" => "未检测到",
        "terminal" => "终端",
        "nerd font" => "Nerd 字体",
        "command links" => "命令链接",
        "tools" => "工具",
        "detected" => "已安装",
        "not found" => "未检测到",
        "ready" => "就绪",
        "missing" => "缺失",

        // MinTTY note
        "This terminal can't host interactive menus (Git Bash/MinTTY)." =>
            "当前终端（Git Bash/MinTTY）不支持交互菜单。",
        "Applying the 'minimal' preset. Re-run `niu setup` inside" =>
            "已应用 'minimal' 预设。请在 Windows Terminal、cmd 或",
        "Windows Terminal, cmd, or PowerShell for the full wizard." =>
            "PowerShell 中重新运行 `niu setup` 进入完整向导。",

        // Command-link warning
        "WinuxCmd command links look missing (ls/cat/grep/ln)." =>
            "WinuxCmd 命令链接似乎缺失（ls/cat/grep/ln）。",
        "They are created automatically on startup; if Unix commands still" =>
            "它们会在启动时自动创建；若设置完成后 Unix 命令仍",
        #[cfg(windows)]
        "fail after setup, restart niu or run `wpm links rebuild`." =>
            "无法使用，请重启 niu 或运行 `wpm links rebuild`。",

        // Theme gallery step
        // niubash#179 L05-2: keys must match the runtime literals exactly
        // (the gallery Skip row uses a plain hyphen, and the empty-gallery
        // note names the external layer).
        "Skip - keep my current theme" => "跳过 —— 保留当前主题",
        "  · built-in fallback" => "  · 内置保底",
        "  \u{1f3a8}  Pick a theme" => "  \u{1f3a8}  选择主题",
        "  │  external themes come first; entries marked 'built-in fallback' are the safe built-ins\n  \u{2502}  Skip changes nothing" =>
            "  \u{2502}  外部主题排在前面；标注“内置保底”的是安全内置项\n  \u{2502}  跳过则不做任何改动",
        "  │  external themes from your installed plugin sources; Skip changes nothing" =>
            "  \u{2502}  来自你已安装插件源的外部主题；跳过则不做任何改动",
        "No external themes installed yet - keeping the default look." =>
            "尚未安装外部主题 —— 保持默认外观。",
        "Browse the ecosystem any time with `niu plugin discover` (read-only)." =>
            "随时用 `niu plugin discover` 浏览生态（只读，不安装）。",

        // Plugin collection question (Q2.5)
        "  \u{1f9f0}  Plugin collection?" => "  \u{1f9f0}  插件合集？",
        "default — browse later with `niu plugin recipe list`" =>
            "默认 —— 以后用 `niu plugin recipe list` 再浏览",
        "bash-completion only, no frameworks" => "仅 bash-completion，不含框架",
        "oh-my-bash + its default theme + completions" =>
            "oh-my-bash + 默认主题 + 补全",
        "both frameworks + hooks + curated bash plugins; fzf/starship \
                 are suggested installs (niu downloads nothing)" =>
            "双框架 + 钩子 + 精选 bash 插件；fzf/starship 仅为安装建议（niu 不下载任何东西）",
        "  |  installs only — activation stays an explicit verb; Skip changes nothing" =>
            "  |  只安装 —— 启用仍是显式动作；跳过则不做任何改动",

        // External completion providers question (Q4, opt-in)
        "  \u{1f50c}  External completion providers (carapace-bin)?" =>
            "  \u{1f50c}  外部补全 provider（carapace-bin）？",
        "default — add a provider later by editing the rc" =>
            "默认 —— 以后编辑 rc 自行添加 provider",
        "append the standard carapace-bin snippet (requires carapace-bin)" =>
            "追加标准 carapace-bin 接入片段（需自装 carapace-bin）",
        "  \u{2502}  writes an rc snippet only — any tool speaking the bash completion protocol integrates the same way" =>
            "  \u{2502}  只写入一段 rc 片段 —— 任何说 bash completion 协议的工具都能以同样方式接入",
        "carapace rc snippet" => "carapace rc 片段",

        // Post-install theme pick (owner ruling 2026-10-03; niubash#647
        // removed the trust question — installed sources list themes
        // directly)
        "Theme pick skipped — this run's summary follows" =>
            "已跳过主题选择 —— 接下来显示本次运行的摘要",
        "no themes appeared from {} — pick later with `niu plugin enable <theme>`" =>
            "{} 没有出现主题 —— 以后用 `niu plugin enable <主题>` 选择",
        "current look unchanged" => "当前外观保持不变",
        "keep" => "保留",
        "default" => "默认",
        "rendering preview …" => "预览渲染中 …",
        "(preview unavailable: " => "（预览不可用：",
        "your theme (~/.niubash/themes)" => "你的主题（~/.niubash/themes）",
        "theme (external source, primary)" => "主题（外部源，主选）",
        "renders via the bash-compatible PS1 channel; built-in themes stay as fallback" =>
            "经 bash 兼容 PS1 通道渲染；内置主题作为保底保留",
        "needs a Nerd Font — `niu font` shows install commands (optional)" =>
            "需要 Nerd Font —— `niu font` 给出安装命令（可选）",

        // Completion opt-in
        "Skip" => "跳过",
        "Enable" => "启用",
        "add" => "添加",
        "default — nothing changes" => "默认 —— 不做任何改动",
        "  \u{2328}\u{fe0f}  Extra tab completions for tools on PATH?" =>
            "  \u{2328}\u{fe0f}  为 PATH 上的工具启用更多 Tab 补全？",
        "  \u{2502}  adds the completion packs found on PATH; skip keeps the defaults" =>
            "  \u{2502}  添加在 PATH 上找到的工具的补全包；跳过则保持默认",

        // niu-git single-choice
        "Install" => "安装",
        "Don't ask again" => "不再询问",
        "remember this and stop offering" => "记住这个选择，之后不再提供",
        "default — nothing is installed" => "默认 —— 不安装任何东西",
        "  \u{1f9e9}  niu-git — Windows-native git experience?" =>
            "  \u{1f9e9}  niu-git —— Windows 原生 git 体验？",
        "  \u{2502}  a separate GPLv2 project; your current git keeps working either way" =>
            "  \u{2502}  独立的 GPLv2 项目；无论选不选，现有 git 照常工作",
        "  \u{2502}  a separate GPLv2 project — native Windows git without MSYS" =>
            "  \u{2502}  独立的 GPLv2 项目 —— 无 MSYS 的 Windows 原生 git",
        "niu-git installed" => "niu-git 已安装",
        "niu-git install failed — no other changes were made" =>
            "niu-git 安装失败 —— 其他内容未做任何改动",
        "niu installs nothing itself — run one of the commands above, then restart niu" =>
            "niu 本身不安装任何东西 —— 运行上面的命令之一，然后重启 niu",

        // niu-git global credential.helper (Scheme A)
        "  \u{1f510}  Configure global git credential.helper for standalone niu-git?" =>
            "  \u{1f510}  是否为独立调用的 niu-git 配置全局 git credential.helper？",
        "default — leave ~/.gitconfig untouched" => "默认 —— 保持 ~/.gitconfig 不变",
        "Configure" => "配置",
        "  \u{2502}  in-session niu auto-seeds credentials; standalone winuxcmd\\bin\\git.exe calls from PowerShell/cmd/IDE need a global helper" =>
            "  \u{2502}  niu 会话内会自动注入凭据；PowerShell/cmd/IDE 直接调用 winuxcmd\\bin\\git.exe 需要全局 helper",
        "git creds" => "git 凭据",
        "already configured (kept untouched)" => "已配置（保持原样）",
        "Configured global git credential.helper = {}" =>
            "已配置全局 git credential.helper = {}",
        "Skipped global git credential.helper — already configured (kept untouched)." =>
            "已跳过全局 git credential.helper —— 已有配置（保持原样）。",
        "Skipped global git credential.helper — GIT_CONFIG_GLOBAL disables global gitconfig." =>
            "已跳过全局 git credential.helper —— GIT_CONFIG_GLOBAL 已禁用全局 gitconfig。",
        "Skipped global git credential.helper — bundled niu-git was not found." =>
            "已跳过全局 git credential.helper —— 未检测到随附的 niu-git。",
        "Skipped global git credential.helper — neither host Git Credential Manager nor bundled wincred was found." =>
            "已跳过全局 git credential.helper —— 未找到宿主机 Git Credential Manager 或随附的 wincred。",
        "Skipped global git credential.helper — Windows-only niu-git setting." =>
            "已跳过全局 git credential.helper —— 仅 Windows 的 niu-git 设置。",
        "Could not configure global git credential.helper:" =>
            "无法配置全局 git credential.helper：",

        // Summary (labels shared with the environment summary above)
        "Summary" => "配置摘要",
        "theme" => "主题",
        "plugins" => "插件",
        "installed; activation stays an explicit verb" => "已安装；启用仍是显式动作",
        "plugin collection" => "插件合集",
        "installed — themes and assets are listed by `niu plugin list`" =>
            "已安装 —— 主题与资产见 `niu plugin list`",
        "plugin spec written — {} source(s) declared; `niu plugin sync` keeps them in sync" =>
            "插件规格已写入 —— 已声明 {} 个源；`niu plugin sync` 保持同步",
        "could not write the plugin spec" => "无法写入插件规格",
        "entries failed — retry with" => "个条目失败 —— 可重试：",
        "failed" => "失败",
        "completions" => "补全",
        "niu-git" => "niu-git",
        "oh-my-bash source" => "oh-my-bash 源",
        "unchanged" => "保持不变",
        "skipped" => "已跳过",
        "don't ask again" => "不再询问",
        "everything else stays untouched" => "其余一切保持原样",

        // Setup journal / undo
        "could not write the setup journal" => "无法写入设置日志",
        "Undo this run:" => "撤销本次设置：",
        "Collection entries failed — retry with:" => "合集条目安装失败 —— 重试：",

        // Confirm + final messages
        "  \u{2705}  Apply this configuration?" => "  \u{2705}  应用此配置？",
        "Apply" => "应用",
        "Cancel" => "取消",
        "Nothing was written." => "未写入任何内容。",
        "Setup cancelled \u{2014} nothing was written." =>
            "设置已取消 —— 未写入任何内容。",
        "Shell rc written to {}" => "Shell 配置已写入 {}",
        // niubash#359 create-only: an existing rc is never touched; the
        // proposal is parked as a sample for the user to diff and apply.
        "{} exists — it is yours, left untouched" =>
            "{} 已存在 —— 它属于你，未做任何改动",
        "the proposed configuration was written to {}" =>
            "建议的配置已写入 {}",
        "review and apply by hand, e.g. diff -u {} {}" =>
            "请自行审阅后手动应用，例如 diff -u {} {}",
        "could not write" => "无法写入",

        // Finish screen
        "New config takes effect in new terminals." =>
            "新配置将在新打开的终端生效。",
        "A running niu session applies it at the next prompt; other shells: `source ~/.niubashrc`" =>
            "正在运行的 niu 会话会在下一个提示符自动应用；其他终端请执行 `source ~/.niubashrc`",
        "Change things later:" => "之后想调整：",
        "theme      `niu plugin list`  →  `niu plugin enable <name>`" =>
            "主题       `niu plugin list`  →  `niu plugin enable <名称>`",
        "plugins    `niu plugin list`  ·  `niu plugin enable <name>`" =>
            "插件       `niu plugin list`  ·  `niu plugin enable <名称>`",
        "ecosystem  `niu plugin discover`  (sources & themes, read-only)" =>
            "生态       `niu plugin discover`（插件源与主题，只读）",
        "font / WT  `niu font`  ·  `niu --install-wt-profile`" =>
            "字体/终端  `niu font`  ·  `niu --install-wt-profile`",
        "this guide `niu setup`" => "本向导     `niu setup`",

        // apply_preset
        "unknown preset" => "未知预设",
        "available:" => "可用：",
        "Preset applied:" => "预设已应用：",

        // In-session apply of a finished setup run (niubash#180, shell.rs)
        "\u{21bb}  Applied the new configuration from ~/.niubashrc (`niu setup`)." =>
            "\u{21bb}  已应用新配置 —— ~/.niubashrc（来自 `niu setup`）。",
        "\u{26a0}\u{fe0f}  Could not apply the new configuration \u{2014} run \
         `source ~/.niubashrc` to see the error." =>
            "\u{26a0}\u{fe0f}  应用新配置失败 —— 请执行 `source ~/.niubashrc` 查看错误。",

        // Preset-expansion notes
        "pack '{}' skipped ('{}' not found on PATH)" =>
            "插件包 '{}' 已跳过（PATH 中未找到 '{}'）",
        "theme '{}' needs a Nerd Font \u{2014} using 'classic'" =>
            "主题 '{}' 需要 Nerd Font —— 改用 'classic'",
        "aliases for '{}' skipped (not found on PATH)" =>
            "'{}' 相关别名已跳过（PATH 中未找到）",
        "pack '{}' not in the bundle \u{2014} skipped" =>
            "插件包 '{}' 不在 bundle 中 —— 已跳过",

        _ => return None,
    })
}
