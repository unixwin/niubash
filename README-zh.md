<p align="center">
  <img src="assets/niubash-banner.svg" alt="niubash — real Bash, native on Windows, Linux, and macOS." />
</p>

# Niubash — 原生 Windows Bash（Git Bash alternative）

> **真·Bash，Windows、Linux、macOS 原生构建。** 不用 WSL，不开虚拟机，没有 `/mnt/c`，没有 cmdlet 方言——一个 `niu` 二进制，既是你手指肌肉记得的那个 shell，也是你 AI agent 天生会说的那个 shell。

<div align="center">

[English](README.md) · [中文](README-zh.md) · [文档与下载](https://unixwin.dev)

[![niubash CI](https://github.com/unixwin/niubash/actions/workflows/ci.yml/badge.svg)](https://github.com/unixwin/niubash/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/unixwin/niubash)](https://github.com/unixwin/niubash/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS%20%7C%20Android-blue)](https://github.com/unixwin/niubash)
[![Rust](https://img.shields.io/badge/rust-1.95%2B-orange)](https://github.com/unixwin/niubash)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Stars](https://img.shields.io/github/stars/unixwin/niubash)](https://github.com/unixwin/niubash/stargazers)

<a href="#快速开始"><img src="https://img.shields.io/winget/v/Unixwin.Niubash?style=for-the-badge&logo=windows&label=winget" height="36" alt="winget"></a>&nbsp;&nbsp;<a href="https://apps.microsoft.com/detail/xpddrqg5vcvn51"><picture><source media="(prefers-color-scheme: dark)" srcset="https://get.microsoft.com/images/zh-cn%20dark.svg"><img src="https://get.microsoft.com/images/zh-cn%20light.svg" height="36" alt="Microsoft Store"></picture></a>

</div>

**[快速开始](#快速开始) · [随包内容](#随包内容) · [Git 与凭据](#git-与凭据) · [为什么选 niu](#为什么选-niu) · [AI agent](#为-ai-agent-而建) · [平台支持](#平台支持) · [已知限制](#已知限制明说)**

<p align="center">
  <a href="assets/demo-gitbash.gif"><img src="assets/demo-gitbash-poster.png" alt="同一组命令，在 Git Bash 与 niubash 下的并排实录" width="880" /></a>
</p>

*同一组命令，并排实录——Git Bash 的 MSYS 层对比 niu。点击图片查看动图版。*

## 快速开始

下载统一从 [unixwin.dev](https://unixwin.dev) 进入；最新构建始终在 [Releases](https://github.com/unixwin/niubash/releases) 页。

**Windows — winget：**

```powershell
winget install --id Unixwin.Niubash
```

**Windows — 安装器：** 从 [Releases](https://github.com/unixwin/niubash/releases) 下载 `niubash-v*-win-*-setup.exe` 并运行。每用户安装器无需管理员权限，会自动创建 Windows Terminal 配置，并自 [#1141](https://github.com/unixwin/niubash/pull/1141) 起同时将 `{app}`（使 `niu` 可解析）和 `{app}\winuxcmd\bin`（声明的 `git` / `wpm` 命令入口目录）加入用户 `PATH`；`winuxcmd\usr\bin` 故意不加入 `PATH`。

**Linux — apt**（x86_64、aarch64；Ubuntu 22.04+、Debian 12+）：

```sh
curl -fsSL https://unixwin.github.io/apt/KEY.gpg | sudo gpg --dearmor -o /usr/share/keyrings/niubash-archive-keyring.gpg
echo "deb [signed-by=/usr/share/keyrings/niubash-archive-keyring.gpg] https://unixwin.github.io/apt stable main" | sudo tee /etc/apt/sources.list.d/niubash.list
sudo apt update && sudo apt install niubash
```

**Linux / macOS 便携版：** 从 [Releases](https://github.com/unixwin/niubash/releases) 获取对应平台的 `.tar.gz`，解包后运行 `niu`。Linux 要求 glibc 2.35+；macOS 构建覆盖 aarch64 与 x86_64。Android（aarch64、armv7）随发布提供用于 Termux 的 `.zip` 资产——详见[平台支持](#平台支持)。

<details>
<summary><strong>Scoop、归档格式与源码构建</strong></summary>

**Scoop** 安装便携 zip 并将 `niu` shim 挂上 `PATH`。Extras 仓库的提交（[ScoopInstaller/Extras#19334](https://github.com/ScoopInstaller/Extras/pull/19334)）仍在审核中；合并后即可 `scoop bucket add extras` 再 `scoop install niubash`。在此之前可直接通过仓内参考 manifest 安装：

```powershell
scoop install https://raw.githubusercontent.com/unixwin/niubash/master/installer/scoop/niubash.json
```

**选哪个 Windows 归档？** 优先选择 `.tar.gz`（`tar -xf niubash-v*-win-x64.tar.gz`，Windows 10+ 自带）：解包时会还原随包 git/awk 载荷的硬链接，解压目录体积更小。`.7z` 下载体积最小，但会展开重复载荷内容。`.zip` 仅用于只认 zip 的工具链；它无法表示硬链接，体积要大得多。完整打包契约见 [installer.md](docs/src/installer.md)。

**源码构建**（Rust 1.95+）：

```sh
git clone https://github.com/unixwin/niubash.git
cd niubash
cargo build --release
```

</details>

在 Windows 上，配置只有一个纯 Bash 语法的文件 `~/.niubashrc`。Linux/macOS 登录 shell 还会按 GNU profile 链加载；`~/.bashrc` 永不被直接 source。从[快速上手](docs/src/getting-started.md)开始。

### 首跑实测

```console
$ niu --version
Niubash <version> — bash-compatible shell for Windows, Linux, macOS, and Android
  rubash   git <rubash-revision>
  winuxcmd WinuxCmd <winuxcmd-version>

$ niu -c 'echo $BASH_VERSION'
5.3.20(1)-release
```

`--version` 直接报出这个二进制携带的引擎与命令层的确切构建——“我在跟哪个构建说话”永远有案可查，这正是 agent 日志依赖的性质（[rubash#488](https://github.com/unixwin/rubash/issues/488)）。每个版本锁定的引擎修订记录在 `scripts/release/rubash-pin.json`，该文件是这一取值的唯一来源；`niu --version` 报出实际运行的构建，WinuxCmd 1.2.4 随同一版本发布。顶部的 release 徽章自动追踪当前最新版本。

## 随包内容

在 Windows 上，一个 `niu.exe` 装下整个栈：

- [rubash](https://github.com/unixwin/rubash) 语言引擎——用 Rust 原生实现的 GNU Bash 5.3 语义，无模拟层；
- [WinuxCmd](https://github.com/unixwin/winuxcmd)——176 个 Unix 命令外加内部辅助 `wpm` 与 `[`（共 178 个 applet），专为 shell 使用而构建的原生程序；
- [niu-git](https://github.com/unixwin/niu-git)——用 MSVC 构建的 git-for-windows 真 C 源码，因此 `git` 二进制就是 git 本身：没有 MSYS 运行时，没有启动器跳板，不捆绑 perl；git 的 shell 脚本部分跑在 niubash 自己的 `sh` 上；
- 带 git 状态的提示符、补全系统，以及由 `~/.niubashrc` 驱动的权限模型插件系统。

Linux 与 macOS 构建是便携 `niu` 二进制，直接使用系统自带工具。各平台的完整契约（包括每个目标的诚实状态）见 [platform-support.md](docs/src/platform-support.md)。

**诚实说明 MSYS 边界（[#1126](https://github.com/unixwin/niubash/issues/1126)）：** shell 引擎、WinuxCmd coreutils 与 niu-git 本身都不包含任何 MSYS 运行时，也不加载 `msys-2.0.dll`。WinuxCmd 当前未提供的工具——`gzip`、`perl`、`mount`、`tar`、`ssh` 与 `xz`——不在随包范围内，会通过正常的系统 `PATH` 解析；在安装了 Git for Windows 的机器上，这可能落入 Git 的 MSYS 或 mingw64 目录树。这种 PATH 穿透是当前行为，并在此作为产品覆盖边界明确记录，而不是被“无 MSYS 运行时”的说法掩盖；后续是否以及如何调整见 [#1126](https://github.com/unixwin/niubash/issues/1126)。

## Git 与凭据

在 niu 内部，随包的 niu-git 默认胜出，因为随包命令目录在启动时会被注入到继承 `PATH` 的最前面。若想改由你自己的 `PATH` 顺序整体胜出——包括你自己的 git、bash、grep 等，而仅将随包命令追加在后作为兜底——请在启动 niu 前设置 `NIU_USER_PATH_FIRST=1`。niu 之外的程序可通过唯一的入口目录 `<root>\winuxcmd\bin` 调用随包 git；切勿把 `winuxcmd\usr\bin` 放上 `PATH`。详见[使用 Git](docs/src/using-git.md)。

在安全前提下，凭据配置是自动的。当某个 niu 会话实际会执行随包的 niu-git、且用户尚未配置凭据助手时，niu 会通过 git 的环境变量配置注入会话级 `credential.helper`：优先采用宿主机的 Git Credential Manager（包含 `ucrt64` 目录布局），找不到时回退到随包的 `wincred` 助手（[#1069](https://github.com/unixwin/niubash/pull/1069)、[#1112](https://github.com/unixwin/niubash/pull/1112)）。当有效 `PATH` 由外部 git 领跑或用户已配置凭据时，该注入会跳过。在 niu 之外直接启动的独立 `niu-git` 不会获得此 niu 会话注入；它会按该进程可见的 git 配置运行，因此请像配置其他 git 一样为其配置 `credential.helper`。

## 为什么选 niu

| | **Niubash** | **Git Bash** |
| --- | --- | --- |
| 引擎 | Rust 原生重实现的 Bash 语义；无模拟层 | GNU Bash 移植到 MSYS2 POSIX 模拟运行时之上 |
| Bash 语言层级 | GNU Bash 5.3 语义，含 `${ cmd; }` 无 fork 命令替换 | 当前 Git for Windows 捆绑的 GNU Bash 5.2 |
| 路径处理 | Windows 路径即原生表示；一份成文的翻译契约 | 启发式参数改写，以 `MSYS_NO_PATHCONV` 作为逃生舱 |
| `git` | 用 MSVC 构建的 git-for-windows 真 C 源码 | 经 MSYS 运行时启动的 git |
| 子壳 | `( )` 与 `$( )` 在进程内执行 | `fork()` 模拟 |
| 控制台设备 | `/dev/tty` 重定向行为与 GNU 一致 | 控制台设备重定向在 MSYS 层失败 |
| 安装体积 | ≈16 MB，零 DLL | ≈440 MB + 20 MB `msys-2.0.dll`（项目自测，2026-10-25） |

长版论据——包括同一命令行下「到底有什么抵达了原生进程」的并排对照——见 [Why niubash](docs/src/why-niubash.md)。

<details>
<summary><strong>为什么不用 Git Bash / MSYS2 / Cygwin — 更多凭据</strong></summary>

**Git Bash** 官网自称是「a BASH emulation used to run Git from the command line」——为跑 Git 而设的模拟。`echo >/dev/tty` 等控制台设备重定向在它的 MSYS 层直接以 `Invalid argument` 失败，而 niubash 与 GNU 一致；它捆绑的 bash 停在 5.2 系，5.3 的 `${ cmd; }` 无 fork 命令替换不存在；它的提示符每一帧都跑 `__git_ps1`——一个 git 进程，而 niu 的 git 段每遍至多询问一次你自己的 git（一条有界的 `status --porcelain=v2 --branch` 查询，2 秒超时），同遍重绘复用结果、不再重复 spawn。

**MSYS2** 的官方文档自承：参数只要像 Unix 路径，传给原生程序前就会被自动改写，而且「并不完美」——会命中根本不是路径的参数、或不是路径列表的参数。niubash 把翻译面刻意收窄：引号参数与不带引号的参数一样，只要拼出路径就会被翻译，`name=value` 形式原样保留，唯一设备翻译是精确 token `/dev/null` → `nul`；每次发现的过度翻译都立公开 issue 并固化为回归测试。

**Cygwin** 官网自承其核心是一个提供 POSIX API 功能的 DLL，并明说应用必须从源码重编才能在它的世界里运行。模拟层是它的官方定义。niubash 是原生构建，没有模拟 DLL。

</details>

<details>
<summary><strong>命令层与「轻量替代」shell 实测</strong></summary>

随包命令层是 **WinuxCmd**：原生 Windows 构建，与这个 shell 同节奏演进；路径形态、参数传递与 shell 配合面都按 shell 语义设计。显而易见的替代品——微软自家的 coreutils 包——是把上游 uutils *打包* 给 PowerShell/CMD 用的。它自己的 README 写明了边界：没有 `/dev/null`、没有 POSIX 信号、`kill` 与 `timeout` 不发货，`chmod`、`chown`、`id`、`tty`、`mkfifo`、`nohup`、`stty` 等二十多个命令以「POSIX-only concepts」为由整批丢弃。给 shell 用的命令层，不能从丢掉 shell 赖以生存的概念开始。

轻量 Rust shell 同行里，hush 是基于 Lua 的语言，从未自称要替代 bash；Oils/OSH 自称「从 bash 升级出去的路径」，而不是 drop-in 替代。**brush** 宣称自己是 drop-in。用 306 例差分语料对 GNU Bash 5.3.20 逐字节比对实测：其发行版 v0.4.0 得分为 181/306，当时 master 源码构建复测为 183/306——同一把尺子上 rubash 为 304/306。它缺失的是基础机制：alias 时机模型、`wait $!`、递归 globstar 与 nameref `unset`。其 Windows 支持自述为「Preview」，v0.4.0 没有发布任何 Windows 二进制。

完整 bash 语义不用 fork 逐路径复刻、加上跨平台本身，按当前公开的同口径台账共计 **456,762 净行**：rubash 391,758 + niubash 65,004（不含测试）。rubash 台账见 [rubash docs/code-size.md](https://github.com/unixwin/rubash/blob/master/docs/code-size.md)；其中 niubash 侧测量日期为 2026-11-20，本仓库每周自动更新的毛行数表见下方[代码规模](#代码规模)。

</details>

## 为 AI agent 而建

模型是按 Bash 训练的；在 Windows 上，它们的命令理应由一个照原文执行的 shell 来跑。

- **从 niu 启动的 agent 通常开箱即用。** niu 会导出 `SHELL=<niu.exe 路径>`，遵循 POSIX shell 约定的 agent 会自动继承 niu。而在 niu 之外启动的 agent 不会继承该变量，需要按 [Coding agents on Windows](docs/src/agents.md) 中的说明逐个配置。
- **安装 agent 技能：** `niu skill install` 将内置的 niubash skill 安装供 agent 使用（`--target all` 可覆盖所有受支持的 agent 目录）；`niu skill status` 可查看各副本是否为最新。
- **`--ec`：别再折腾引号了，直接传 base64。** agent 的命令在到达 shell 前要经过好几层宿主——每一层都可能弄坏嵌套引号、展开 `$` 或吃掉反斜杠。niu 接受把整条命令作为一个 base64 字符串传入，从而没有任何可被转义破坏的东西：

  ```console
  # printf '%s\n' "hello from niu"
  $ niu --ec cHJpbnRmICclc1xuJyAiaGVsbG8gZnJvbSBuaXUi
  hello from niu
  ```

  PowerShell 的 `-EncodedCommand` 拼写同样可用；解码器支持换行折行、省略填充符以及可选的 `v1:` 前缀。Python / Node / Rust / PowerShell 完整对照手册见 [agents.md](docs/src/agents.md#--ec--the-verbatim-handoff-cookbook)。

- **把 niu 接进你的工具？** 凡是宿主组装 `["-c", cmd]` 的地方，改组装 `["--ec", b64]` 即可。载荷前面的 shell 标志照常生效：`niu -eu -o pipefail --ec <b64>`。
- **确定性的非交互行为。** `niu -c` 与脚本运行安静而稳定：无横幅，stdout/stderr 稳定，退出码精确传播。
- **没有路径轮盘赌。** 没有需要记住的 `MSYS_NO_PATHCONV`，也没有在子进程背后启发式改写参数——路径形操作数遵循一份成文契约（[windows-path-contract.md](docs/src/windows-path-contract.md)）。

催生这一节的事故清单——agent 在 PowerShell 与模拟层 shell 上的真实翻车，带凭据——见 [Why niubash](docs/src/why-niubash.md#agent-casualties-with-receipts)。

## 兼容性与测试

niu 的语言语义就是 rubash 引擎的语义，门禁靠机械手段、不靠轶事：

- GNU 官方的 83 套上游语料是标尺；完整台账在 [rubash README](https://github.com/unixwin/rubash#compatibility-at-a-glance)，rubash CI 每次推送都在 Linux 上回放该语料。
- 独立的 246 例差分套件对 GNU Bash 5.3.20 在最近一次公开审计中为 244/246 逐字节一致；用于同行对比测量的 306 例语料中 rubash 得分为 304/306。
- 每个已修 issue 都带一条以它命名的回归测试，断言 GNU 行为（`tests/compat.rs`、`tests/host_contract.rs`，及[兼容性矩阵](docs/src/rubash-bash-compat-matrix.md)中的逐能力夹具）。
- 发布经过烟测门与预算门：产物在自己的 OS 上跑不通、或超出逐资产计时预算，就发不出去。
- 仓库实时计数器由机器生成于 [docs/repo-stats.md](docs/repo-stats.md)，不再硬编码在此。

## 实证

下面每条结论都链到产出它的工件：入仓日志、基线文件或 CI 门禁。

<details>
<summary><strong>真实生态收割与框架计时实证</strong></summary>

**6,336 个真实生态资产，逐个收割、逐个回放。** 管线从 GitHub 抓取 shell 脚本、框架、主题和 dotfiles，逐个在 niu 下 source 并记录裁决：4,891 个 OK，350 个慢，224 个 GNU Bash 也过不了，101 个挂起，698 个拉取失败——另有 72 个落在小类桶中：54 个 rubash 仍拒绝而 GNU 接受的语法形式、17 个提前退出、1 个错误风暴。完整日志已入仓（[eco-harvest.py](scripts/harvest/eco-harvest.py)、[eco-test.py](scripts/harvest/eco-test.py)、快照 [wt92-local-20261005](scripts/harvest/snapshots/wt92-local-20261005/)）。

**生态框架是被 source、被计时的。** 计时基线加载 437 个真实 oh-my-bash 与 bash-it 资产（166 款主题加上 plugins、completions、aliases），每资产测三个阶段（source、首帧 prompt、重渲染），取三次运行的中位数。两个框架的 nvm 资产都包含在内，真实用户 dotfiles 里加载 nvm.sh 的链路也走同一套 harness 并留有分相计时记录（[基线](scripts/perf/baselines/asset-timing-baseline.json)、[快照](scripts/harvest/snapshots/wt92-local-20261005/)）。

**慢的发布发不出去。** [budgets.json](scripts/perf/budgets.json) 里每个资产都带有实测预算（Windows 参考基线下，健康主题重渲染 11–35 ms，预算线为 120 ms；超预算 5 倍硬失败）。发布流水线运行 `perfbudget` 门禁，超限即终止发布；另有每夜运行持续跟踪趋势。

</details>

## 性能

下面每个数字都来自同一份已发布规程——2026-10-25 基线（PERF-BASELINE-2026-10-25，存于公开的 [shellbench](https://github.com/unixwin/shellbench) 仓）：release 构建、Linux、对自编译 GNU Bash 5.3.20。

**先说诚实结论。** 内嵌的 rubash 引擎在解释器受限的微观负载上付一层近似均匀的 **~3× 地板税**（算术、函数调用、赋值、read 循环的单操作成本为 2.8–3.2×）。全表超越 GNU 是公开目标，现状如实发布、不藏。在成本主要是进程创建的负载上则反过来：管道段与命令替换在进程内执行，耗时是 GNU 的 **0.05×**（管道）与 **0.11×**（命令替换循环）。

**启动——唯一可引用的口径。** `-c 'true'`，50 样本交错采样取 p50，release 构建，Linux：**niu 3.96 ms，rubash 3.43 ms，GNU Bash 5.3.20 2.59 ms**。Windows 面的启动数字在真机按同一规程复测之前，一律不引用。

**循环脚本——Windows 同机实测。** Windows 同机实测（niubash 1.4.4）：50 次循环 × `sed|grep|awk` 管道、共 150 次外部命令启动，niubash 耗时 1.502s，Git Bash 为 27.256s——约 18 倍。差距来自 Windows 的进程启动成本：无 fork、无 POSIX 模拟层，启动面小一个数量级以上。原始记录：[niubash #567](https://github.com/unixwin/niubash/issues/567)。

**Android，明说。** 机上实测基线存在（[#352](https://github.com/unixwin/niubash/issues/352)）；其引擎侧根因已被定位并关闭，fork 受限负载在那份基线里本就更快；修后真机复测尚欠——我们如实说，而不是引用修前的旧数字。

## 平台支持

| 平台 | 状态 | 发布形态 |
|---|---|---|
| Windows x64 / ARM64 | 已发布；每次发布过烟测门禁 | 安装器 `.exe` + 便携 `.tar.gz`/`.7z`/`.zip`，Unix 命令随包 |
| Linux x86_64 / aarch64（glibc 2.35+） | 已发布；每次发布过烟测门禁 | apt 仓（`stable`）、便携 `.tar.gz`，使用系统工具 |
| macOS aarch64 / x86_64 | 已发布；每次发布过烟测门禁 | 便携 `.tar.gz`，使用系统工具 |
| Android aarch64 / armv7 | v1.4.3 起随 release 发货；在真机上运行（Termux），CI 自动烟测腿尚未接入 | NDK 链接 `.zip` release 资产 |
| OpenHarmony（`aarch64-unknown-linux-ohos`） | 仅 CI check，未发布 | CI 保持可编译，未在真机运行 |

「烟测门禁」指产物构建完成后、上传之前，在其对应 OS 上跑四项检查（`--version`、`-c` 执行、一条穿过原生 coreutils 的管道、离线插件栈）。OpenHarmony 尚未通过该门禁；Android 仍缺 CI 中的自动化逐 release 烟测腿。各平台完整契约与全量状态矩阵见 [platform-support.md](docs/src/platform-support.md)。

## 快答

- **niu 需要 WSL 吗？** 不需要。niu 在所有发布平台上都是原生构建：Windows 上没有 Linux 虚拟机、没有模拟层、没有 `/mnt/c`。
- **niu 跑得了真 Bash 脚本吗？** 跑得了。rubash 引擎以 GNU Bash 官方上游测试套件作门禁，记录在[兼容性矩阵](docs/src/rubash-bash-compat-matrix.md)。
- **不止于 Git Bash 兼容。** 控制台设备重定向在连 Git Bash 都失败的地方照常工作：`echo >/dev/tty`、`exec 3<>/dev/tty`、`test -e /dev/tty` 全部与 GNU 一致——引擎把 `/dev/tty` 映射到控制台，并把 `CON` 拆成 `CONIN$`/`CONOUT$` 两半。`git`/`ssh` 的 askpass 提示靠的正是这个。
- **现在能在 Android 或鸿蒙上装 niu 吗？** Android 能：v1.4.3 起 release 自带 `.zip`，真机（Termux aarch64/armv7）可运行。鸿蒙还不能：CI 能编译，但没有可安装产物。
- **niu 用的是哪个 git？niu 的 git 怎么给 pwsh / IDE 用？** 随包 niu-git 在 niu 内默认胜出；设 `NIU_USER_PATH_FIRST=1` 可改由你自己的 `PATH` 顺序胜出。niu 之外请使用 `<root>\winuxcmd\bin`——切勿使用 `usr\bin`。详见[使用 Git](docs/src/using-git.md)。
- **从 Git Bash 迁来的脚本里 `cmd //c` 为什么停在提示符？** `//` 是 MSYS 自家参数改写的转义拼写，niu 没有这层改写：cmd.exe 会原样收到 `//c` 并打开一个交互会话。写 `cmd /c` 即可；在 niu 下原样可用（[路径契约](docs/src/windows-path-contract.md#shell-namespace-ownership)）。

## 已知限制，明说

- **安装器尚未代码签名。** 首次运行时 Windows SmartScreen 会警告（[#511](https://github.com/unixwin/niubash/issues/511)——SignPath 签名通道已就绪，正式发布签名批准仍在等待中）。在此之前，请对照发布的 SHA-256 校验和验证下载。
- **解释器速度是一份实测在案、公开发布的差距**（见[性能](#性能)）——不是藏着的。进程受限负载已经领先；解释器受限的微观负载是性能专项攻关的硬目标。
- **WinuxCmd 覆盖边界是明确的。** 随包命令集之外的工具通过系统 `PATH` 解析，其中可能包含 Git for Windows 的 MSYS 目录树工具（[#1126](https://github.com/unixwin/niubash/issues/1126)；见[随包内容](#随包内容)）。

## 文档

[文档站](https://unixwin.github.io/niubash/) · [快速上手](docs/src/getting-started.md) · [安装器](docs/src/installer.md) · [使用 Git](docs/src/using-git.md) · [Coding agents](docs/src/agents.md) · [Why niubash](docs/src/why-niubash.md) · [平台支持](docs/src/platform-support.md) · [Bash 兼容性矩阵](docs/src/rubash-bash-compat-matrix.md) · [Roadmap](docs/src/niubash-roadmap.md)

引擎侧，1.5 系列包含**可嵌入引擎 API**（[rubash#595](https://github.com/unixwin/rubash/issues/595)）与**原生脚本调试器**——`rubash --debug` 给人用、`--dap` 给编辑器，同一调试会话的两个前端（[rubash#497](https://github.com/unixwin/rubash/issues/497)）。

---

如果 niu 帮你省掉了一台虚拟机、一段被改坏的引号、一个被 PowerShell 吃掉的参数，[给仓库点个 Star](https://github.com/unixwin/niubash)，转告下一位开发者。★

## 代码规模

净行数口径（非空行、不含测试）与 rubash 共用，维护于 [rubash 的 docs/code-size.md](https://github.com/unixwin/rubash/blob/master/docs/code-size.md)。下表为毛行数口径——由 [tokei](https://github.com/XAMPPRocky/tokei) 统计全树（含测试），由 readme-stats 工作流每周刷新。

<!-- AUTO:CODE-SIZE:START -->
| Language | Files | Code lines |
|---|---:|---:|
| Rust | 344 | 133,773 |
| JSON | 24 | 65,396 |
| Python | 47 | 21,017 |
| TOML | 185 | 9,638 |
| Shell | 58 | 2,576 |
| PowerShell | 10 | 1,254 |
| C | 1 | 352 |
| SVG | 23 | 180 |
| BASH | 12 | 69 |
| JavaScript | 1 | 66 |
| Other | 3 | 105 |
| **Total** | **708** | **234,426** |
<!-- AUTO:CODE-SIZE:END -->

## 维护者

| 维护者 | 角色 |
|---|---|
| [@caomengxuan666](https://github.com/caomengxuan666) | 创建者与核心维护者 |
| [@arookieofc](https://github.com/arookieofc) | 核心维护者 |

所有提交过代码的成员均列于下方[贡献者](#贡献者)。

## 贡献者

<!-- ALL-CONTRIBUTORS-BADGE:START - Do not remove or modify this section -->
[![All Contributors](https://img.shields.io/badge/all_contributors-70-orange.svg?style=flat-square)](#contributors)
<!-- ALL-CONTRIBUTORS-BADGE:END -->

感谢每一位共建 niubash 的贡献者——issue、修复、插件、移植贡献，以及上游引擎的工作 ([emoji key](https://allcontributors.org/docs/en/emoji-key))：

<p align="center">
  <a href="https://github.com/unixwin/niubash/graphs/contributors"><img src="https://contrib.rocks/image?repo=unixwin/niubash&max=100&columns=16" alt="Contributors" /></a>
</p>

<details>
<summary>全部贡献者（含 issue 提报者，按贡献类型）</summary>

<!-- ALL-CONTRIBUTORS-LIST:START - Do not remove or modify this section -->
<!-- prettier-ignore-start -->
<!-- markdownlint-disable -->
<table>
  <tbody>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/caomengxuan666"><img src="https://avatars.githubusercontent.com/u/114896873?v=4&size=100" width="100px" height="100px" alt="caomengxuan666"/><br /><sub><b>caomengxuan666</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=caomengxuan666" title="Code">💻</a> <a href="#maintenance-caomengxuan666" title="Maintenance">🚧</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/arookieofc"><img src="https://avatars.githubusercontent.com/u/186315048?v=4&size=100" width="100px" height="100px" alt="arookieofc"/><br /><sub><b>arookieofc</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=arookieofc" title="Code">💻</a> <a href="#maintenance-arookieofc" title="Maintenance">🚧</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/apps/devin-ai-integration"><img src="https://avatars.githubusercontent.com/u/158243242?v=4&size=100" width="100px" height="100px" alt="devin-ai-integration[bot]"/><br /><sub><b>devin-ai-integration[bot]</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=devin-ai-integration[bot]" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/daiaji"><img src="https://avatars.githubusercontent.com/u/25875791?v=4&size=100" width="100px" height="100px" alt="daiaji"/><br /><sub><b>daiaji</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=daiaji" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/cognition-team"><img src="https://avatars.githubusercontent.com/u/167951170?v=4&size=100" width="100px" height="100px" alt="cognition-team"/><br /><sub><b>cognition-team</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=cognition-team" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Uarz"><img src="https://avatars.githubusercontent.com/u/149165079?v=4&size=100" width="100px" height="100px" alt="Uarz"/><br /><sub><b>Uarz</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=Uarz" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Catapult291"><img src="https://avatars.githubusercontent.com/u/200960228?v=4&size=100" width="100px" height="100px" alt="Catapult291"/><br /><sub><b>Catapult291</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=Catapult291" title="Code">💻</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Yuren0312"><img src="https://avatars.githubusercontent.com/u/168316868?v=4&size=100" width="100px" height="100px" alt="Yuren0312"/><br /><sub><b>Yuren0312</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=Yuren0312" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/jhermelink"><img src="https://avatars.githubusercontent.com/u/32125320?v=4&size=100" width="100px" height="100px" alt="jhermelink"/><br /><sub><b>jhermelink</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=jhermelink" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/x2410516039"><img src="https://avatars.githubusercontent.com/u/234159335?v=4&size=100" width="100px" height="100px" alt="x2410516039"/><br /><sub><b>x2410516039</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=x2410516039" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/cmx"><img src="https://avatars.githubusercontent.com/u/42783691?v=4&size=100" width="100px" height="100px" alt="cmx"/><br /><sub><b>cmx</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=cmx" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/apps/github-actions"><img src="https://avatars.githubusercontent.com/u/41898282?v=4&size=100" width="100px" height="100px" alt="github-actions[bot]"/><br /><sub><b>github-actions[bot]</b></sub></a><br /><a href="#tool-github-actions[bot]" title="Tools">🔧</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/arookieofc-ai"><img src="https://avatars.githubusercontent.com/u/282213208?v=4&size=100" width="100px" height="100px" alt="arookieofc-ai"/><br /><sub><b>arookieofc-ai</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=arookieofc-ai" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/dingyi580"><img src="https://avatars.githubusercontent.com/u/63770542?v=4&size=100" width="100px" height="100px" alt="dingyi580"/><br /><sub><b>dingyi580</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=dingyi580" title="Code">💻</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/ShiomiHC"><img src="https://avatars.githubusercontent.com/u/136112345?v=4&size=100" width="100px" height="100px" alt="shiomi"/><br /><sub><b>shiomi</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AShiomiHC" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/qwased"><img src="https://avatars.githubusercontent.com/u/35343489?v=4&size=100" width="100px" height="100px" alt="qwased"/><br /><sub><b>qwased</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Aqwased" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/kite12580"><img src="https://avatars.githubusercontent.com/u/93443965?v=4&size=100" width="100px" height="100px" alt="kite12580"/><br /><sub><b>kite12580</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Akite12580" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/xuangeyouneihan"><img src="https://avatars.githubusercontent.com/u/50788434?v=4&size=100" width="100px" height="100px" alt="轩哥有内涵"/><br /><sub><b>轩哥有内涵</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Axuangeyouneihan" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/jay-waves"><img src="https://avatars.githubusercontent.com/u/88886108?v=4&size=100" width="100px" height="100px" alt="jay-waves"/><br /><sub><b>jay-waves</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Ajay-waves" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/whq12520"><img src="https://avatars.githubusercontent.com/u/113580774?v=4&size=100" width="100px" height="100px" alt="whq12520"/><br /><sub><b>whq12520</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Awhq12520" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/YMRwithNoworry"><img src="https://avatars.githubusercontent.com/u/168279861?v=4&size=100" width="100px" height="100px" alt="Paojiao134"/><br /><sub><b>Paojiao134</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AYMRwithNoworry" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/codex"><img src="https://avatars.githubusercontent.com/u/267193182?v=4&size=100" width="100px" height="100px" alt="Codex"/><br /><sub><b>Codex</b></sub></a><br /><a href="https://github.com/unixwin/niubash/commits?author=codex" title="Code">💻</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/sonyxu"><img src="https://avatars.githubusercontent.com/u/25625821?v=4&size=100" width="100px" height="100px" alt="sonyxu"/><br /><sub><b>sonyxu</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Asonyxu" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/chmzs"><img src="https://avatars.githubusercontent.com/u/66004504?v=4&size=100" width="100px" height="100px" alt="陈明"/><br /><sub><b>陈明</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Achmzs" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/willisdai"><img src="https://avatars.githubusercontent.com/u/9738313?v=4&size=100" width="100px" height="100px" alt="willisdai"/><br /><sub><b>willisdai</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Awillisdai" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/yangxu52"><img src="https://avatars.githubusercontent.com/u/64672399?v=4&size=100" width="100px" height="100px" alt="yangxu52"/><br /><sub><b>yangxu52</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Ayangxu52" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/xiaoyun94"><img src="https://avatars.githubusercontent.com/u/8382233?v=4&size=100" width="100px" height="100px" alt="0x46414E47"/><br /><sub><b>0x46414E47</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Axiaoyun94" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/CKlimeths"><img src="https://avatars.githubusercontent.com/u/86591721?v=4&size=100" width="100px" height="100px" alt="CKlimeths"/><br /><sub><b>CKlimeths</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3ACKlimeths" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/yidasanqian"><img src="https://avatars.githubusercontent.com/u/10655188?v=4&size=100" width="100px" height="100px" alt="yidasanqian"/><br /><sub><b>yidasanqian</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Ayidasanqian" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/CarterLi"><img src="https://avatars.githubusercontent.com/u/6134068?v=4&size=100" width="100px" height="100px" alt="Carter Li"/><br /><sub><b>Carter Li</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3ACarterLi" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/debugzxcv"><img src="https://avatars.githubusercontent.com/u/5125392?v=4&size=100" width="100px" height="100px" alt="debugzxcv"/><br /><sub><b>debugzxcv</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Adebugzxcv" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/jacklove123"><img src="https://avatars.githubusercontent.com/u/16149385?v=4&size=100" width="100px" height="100px" alt="Zhang shitian"/><br /><sub><b>Zhang shitian</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Ajacklove123" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/I-Want-ToBelieve"><img src="https://avatars.githubusercontent.com/u/24669431?v=4&size=100" width="100px" height="100px" alt="I-Want-ToBelieve"/><br /><sub><b>I-Want-ToBelieve</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AI-Want-ToBelieve" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/h897105167"><img src="https://avatars.githubusercontent.com/u/55684602?v=4&size=100" width="100px" height="100px" alt="h897105167"/><br /><sub><b>h897105167</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Ah897105167" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/cristianadam"><img src="https://avatars.githubusercontent.com/u/1257414?v=4&size=100" width="100px" height="100px" alt="Cristian Adam"/><br /><sub><b>Cristian Adam</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Acristianadam" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/yzc3582"><img src="https://avatars.githubusercontent.com/u/122617095?v=4&size=100" width="100px" height="100px" alt="YZC M."/><br /><sub><b>YZC M.</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Ayzc3582" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/aiprogramming"><img src="https://avatars.githubusercontent.com/u/37262905?v=4&size=100" width="100px" height="100px" alt="aiprogramming"/><br /><sub><b>aiprogramming</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Aaiprogramming" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/mm-zcx"><img src="https://avatars.githubusercontent.com/u/23428120?v=4&size=100" width="100px" height="100px" alt="赵晨贤"/><br /><sub><b>赵晨贤</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Amm-zcx" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/poorjackman"><img src="https://avatars.githubusercontent.com/u/59805382?v=4&size=100" width="100px" height="100px" alt="carnian"/><br /><sub><b>carnian</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Apoorjackman" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/linrongbin16"><img src="https://avatars.githubusercontent.com/u/6496887?v=4&size=100" width="100px" height="100px" alt="linrongbin16"/><br /><sub><b>linrongbin16</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Alinrongbin16" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/aphrody-dev"><img src="https://avatars.githubusercontent.com/u/324927936?v=4&size=100" width="100px" height="100px" alt="Aphrody"/><br /><sub><b>Aphrody</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Aaphrody-dev" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Aether-254"><img src="https://avatars.githubusercontent.com/u/67494671?v=4&size=100" width="100px" height="100px" alt="Aether_254"/><br /><sub><b>Aether_254</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AAether-254" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/nicriverhoo"><img src="https://avatars.githubusercontent.com/u/28250187?v=4&size=100" width="100px" height="100px" alt="Nic"/><br /><sub><b>Nic</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Anicriverhoo" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/magicprinc"><img src="https://avatars.githubusercontent.com/u/362366?v=4&size=100" width="100px" height="100px" alt="Andrej Fink"/><br /><sub><b>Andrej Fink</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Amagicprinc" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Zniece"><img src="https://avatars.githubusercontent.com/u/193718422?v=4&size=100" width="100px" height="100px" alt="Znie"/><br /><sub><b>Znie</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AZniece" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/T-Auto"><img src="https://avatars.githubusercontent.com/u/183904010?v=4&size=100" width="100px" height="100px" alt="风雪"/><br /><sub><b>风雪</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AT-Auto" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/SuperYogurt"><img src="https://avatars.githubusercontent.com/u/43920641?v=4&size=100" width="100px" height="100px" alt="ddfh"/><br /><sub><b>ddfh</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3ASuperYogurt" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/heptaspirit"><img src="https://avatars.githubusercontent.com/u/36258795?v=4&size=100" width="100px" height="100px" alt="David Wong"/><br /><sub><b>David Wong</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Aheptaspirit" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/GavinMo1"><img src="https://avatars.githubusercontent.com/u/147314959?v=4&size=100" width="100px" height="100px" alt="Gavin Mo"/><br /><sub><b>Gavin Mo</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AGavinMo1" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Yzyxmm"><img src="https://avatars.githubusercontent.com/u/167607192?v=4&size=100" width="100px" height="100px" alt="Yzyxmm"/><br /><sub><b>Yzyxmm</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AYzyxmm" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/leeefun"><img src="https://avatars.githubusercontent.com/u/66462907?v=4&size=100" width="100px" height="100px" alt="leeefun"/><br /><sub><b>leeefun</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Aleeefun" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/chengzhirenchaoshuai"><img src="https://avatars.githubusercontent.com/u/39147322?v=4&size=100" width="100px" height="100px" alt="chengzhirenchaoshuai"/><br /><sub><b>chengzhirenchaoshuai</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Achengzhirenchaoshuai" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/bbvdf"><img src="https://avatars.githubusercontent.com/u/5507755?v=4&size=100" width="100px" height="100px" alt="bbvdf"/><br /><sub><b>bbvdf</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Abbvdf" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/ceeeeeeeeeeeeeeeeb"><img src="https://avatars.githubusercontent.com/u/109498063?v=4&size=100" width="100px" height="100px" alt="ceeeeeeeeeeeeeeeeb"/><br /><sub><b>ceeeeeeeeeeeeeeeeb</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Aceeeeeeeeeeeeeeeeb" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/delta-me13"><img src="https://avatars.githubusercontent.com/u/122070254?v=4&size=100" width="100px" height="100px" alt="Cyrene"/><br /><sub><b>Cyrene</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Adelta-me13" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/EidnG3lZ"><img src="https://avatars.githubusercontent.com/u/117754938?v=4&size=100" width="100px" height="100px" alt="EidnG3lZ"/><br /><sub><b>EidnG3lZ</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AEidnG3lZ" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/arookieofc-dev"><img src="https://avatars.githubusercontent.com/u/186315048?v=4&size=100" width="100px" height="100px" alt="elyxilian"/><br /><sub><b>elyxilian</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Aarookieofc-dev" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Pius-x"><img src="https://avatars.githubusercontent.com/u/22451519?v=4&size=100" width="100px" height="100px" alt="Pius-x"/><br /><sub><b>Pius-x</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3APius-x" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Vector2053"><img src="https://avatars.githubusercontent.com/u/160245269?v=4&size=100" width="100px" height="100px" alt="XIE Shihua"/><br /><sub><b>XIE Shihua</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AVector2053" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/WXR-SEU"><img src="https://avatars.githubusercontent.com/u/181736666?v=4&size=100" width="100px" height="100px" alt="WANG"/><br /><sub><b>WANG</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AWXR-SEU" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Flybicy"><img src="https://avatars.githubusercontent.com/u/88018322?v=4&size=100" width="100px" height="100px" alt="Flybicy"/><br /><sub><b>Flybicy</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AFlybicy" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/StvEmn"><img src="https://avatars.githubusercontent.com/u/57534923?v=4&size=100" width="100px" height="100px" alt="Serin"/><br /><sub><b>Serin</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AStvEmn" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Ghost2391"><img src="https://avatars.githubusercontent.com/u/30175260?v=4&size=100" width="100px" height="100px" alt="Ghost2391"/><br /><sub><b>Ghost2391</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AGhost2391" title="Bug reports">🐛</a></td>
    </tr>
    <tr>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/huxint"><img src="https://avatars.githubusercontent.com/u/58075853?v=4&size=100" width="100px" height="100px" alt="huxint"/><br /><sub><b>huxint</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Ahuxint" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/iamxiaojianzheng"><img src="https://avatars.githubusercontent.com/u/29248764?v=4&size=100" width="100px" height="100px" alt="xiaojianzheng"/><br /><sub><b>xiaojianzheng</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Aiamxiaojianzheng" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/lanyu-211"><img src="https://avatars.githubusercontent.com/u/221097972?v=4&size=100" width="100px" height="100px" alt="lanyu-211"/><br /><sub><b>lanyu-211</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Alanyu-211" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/K-Jotaro"><img src="https://avatars.githubusercontent.com/u/111753946?v=4&size=100" width="100px" height="100px" alt="K-Jotaro"/><br /><sub><b>K-Jotaro</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AK-Jotaro" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/vecStardo"><img src="https://avatars.githubusercontent.com/u/76275318?v=4&size=100" width="100px" height="100px" alt="vecStardo"/><br /><sub><b>vecStardo</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AvecStardo" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/Zhanhuo0"><img src="https://avatars.githubusercontent.com/u/88447325?v=4&size=100" width="100px" height="100px" alt="Zhanhuo0"/><br /><sub><b>Zhanhuo0</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3AZhanhuo0" title="Bug reports">🐛</a></td>
      <td align="center" valign="top" width="14.28%"><a href="https://github.com/hollykbuck"><img src="https://avatars.githubusercontent.com/u/101749900?v=4&size=100" width="100px" height="100px" alt="Salvador Hintz"/><br /><sub><b>Salvador Hintz</b></sub></a><br /><a href="https://github.com/unixwin/niubash/issues?q=author%3Ahollykbuck" title="Bug reports">🐛</a></td>
    </tr>
  </tbody>
</table>

<!-- markdownlint-restore -->
<!-- prettier-ignore-end -->

<!-- ALL-CONTRIBUTORS-LIST:END -->

</details>
提交过代码的每位成员（不含机器人）的提交数，由 readme-stats 工作流每周刷新：

<!-- AUTO:CONTRIBUTORS:START -->
| Contributor | Commits |
|---|---:|
| [@caomengxuan666](https://github.com/caomengxuan666) | 2,028 |
| [@arookieofc](https://github.com/arookieofc) | 35 |
| [@cognition-team](https://github.com/cognition-team) | 5 |
| [@Catapult291](https://github.com/Catapult291) | 4 |
| [@Uarz](https://github.com/Uarz) | 4 |
| [@daiaji](https://github.com/daiaji) | 4 |
| [@arookieofc-ai](https://github.com/arookieofc-ai) | 2 |
| [@jhermelink](https://github.com/jhermelink) | 2 |
| [@Yuren0312](https://github.com/Yuren0312) | 1 |
| [@codex](https://github.com/codex) | 1 |
| [@dingyi580](https://github.com/dingyi580) | 1 |
<!-- AUTO:CONTRIBUTORS:END -->

## 许可证

MIT，详见 [LICENSE](LICENSE)。
