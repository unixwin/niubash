<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/readme/hero-c-dark.svg">
    <img src="assets/readme/hero-c-light.svg" alt="Niubash — native Bash for Windows, with Niuling the bell-wearing bull" width="100%">
  </picture>
</p>

<p align="center"><strong>Run Bash natively on <code>C:&#92;</code>.</strong> · <a href="README-zh.md">中文</a></p>

<p align="center">
  <a href="https://github.com/unixwin/niubash/blob/1927b63a9d77aa178cedeb86b24b2457c31ae70d/README.md?plain=1#L120"><img src="assets/readme/install-en.svg" alt="Windows install size, measured by the project on 2026-10-25. Niubash ≈16 MB vs. Git Bash ≈440 MB." width="144"></a>
  <a href="https://github.com/unixwin/rubash"><img src="assets/readme/bash-en.svg" alt="Rubash targets Bash 5.3.20 compatibility." width="144"></a>
  <a href="https://unixwin.github.io/niubash/index.html"><img src="assets/readme/gnu-en.svg" alt="Rubash passes 83/83 GNU Bash test suites." width="144"></a>
  <a href="https://github.com/unixwin/niubash/commit/a50638f21780a71ee39d3158bed9319e29d5d195"><img src="assets/readme/stars-en.svg" alt="Less than six months after the Rubash rewrite, Niubash had about 1/25 as many GitHub stars as Git for Windows on 2026-12-24." width="144"></a>
</p>

<p align="center">
  Searching for <code>/fn main</code>? Niubash passes it to <code>node.exe</code> unchanged.<br>
  <a href="assets/readme/argv.tape">Git Bash vs. niu · VHS source</a>
</p>

<p align="center"><strong>Install on Windows<br><code>winget install -e Unixwin.Niubash</code></strong></p>

<details>
<summary>Other install options and platforms</summary>

- **Windows** · Pick the x64 or arm64 [installer](https://github.com/unixwin/niubash/releases/latest) or use [Scoop](installer/scoop/niubash.json) with `scoop install https://raw.githubusercontent.com/unixwin/niubash/main/installer/scoop/niubash.json`.
- **Linux & macOS** · Extract the [archive](https://github.com/unixwin/niubash/releases/latest) for your CPU and run `./niu`.
- **Android** · Unzip the [Android build](https://github.com/unixwin/niubash/releases/latest) for your device in Termux.

**Debian & Ubuntu**

```sh
curl -fsSL https://unixwin.github.io/apt/KEY.gpg | sudo gpg --dearmor -o /usr/share/keyrings/niubash-archive-keyring.gpg
echo "deb [signed-by=/usr/share/keyrings/niubash-archive-keyring.gpg] https://unixwin.github.io/apt stable main" | sudo tee /etc/apt/sources.list.d/niubash.list
sudo apt update && sudo apt install niubash
```

[Installation guide](docs/src/installer.md) · [Platform guide](docs/src/platform-support.md)

</details>

<p align="center"><a href="https://github.com/Kuddev/pebrel/blob/54978c6a1dd8496321f8751b26c700e682cb96cc/pebrel_app/src/terminal_profiles.rs#L201-L204">Pebrel</a> recognizes <code>niu</code> as its own shell family. <a href="https://dshx.io/en/plugins/dsh-ops">dsh-ops</a> uses Niubash on Windows.</p>

## Niubash · native Bash for Windows

Open a new terminal and type `niu`. In a Git repository, try this pipeline to list files changed in today’s commits.

```bash
git log --since=midnight --name-only --format= | grep -v '^$' | sort -u
```

Niubash is a **Git Bash alternative** that runs Windows programs directly. [Rubash](https://github.com/unixwin/rubash) provides the Bash language. [WinuxCmd](https://github.com/unixwin/WinuxCmd) supplies tools like `grep` and `sort`. The bundled [niu-git](https://unixwin.github.io/niubash/using-git.html) is a native MSVC build of Git for Windows. Niubash runs Git’s shell scripts.

**Building C or C++ on Windows x64?** Run [`wpm install mingw`](https://github.com/unixwin/wpm-source/blob/5c1f26cb685af3429372e855cea651ede3b5048c/index.json#L13608-L13634) to install MinGW-w64. Use Niubash as the shell for `./configure`, then compile with `mingw32-make`.

**Moving scripts from Git Bash?** Switch `cmd //c` to `cmd /c "echo hi"` for one command. Quoted and unquoted arguments are translated [when they spell a path](docs/src/windows-path-contract.md#shell-namespace-ownership). For example, a native tool receives `/d/repo` as `D:\repo`, while the search pattern `/fn main` stays intact.

[★ Star Niubash](https://github.com/unixwin/niubash) · [Customize `~/.niubashrc`](docs/src/getting-started.md) · [Plugins](docs/src/plugins.md) · [Coding agents](docs/src/agents.md) · [Releases](https://github.com/unixwin/niubash/releases)

<details>
<summary>Where the numbers come from</summary>

- [Windows installation footprint](https://github.com/unixwin/niubash/blob/1927b63a9d77aa178cedeb86b24b2457c31ae70d/README.md?plain=1#L120) · The project measured about **16 MB** for Niubash and **440 MB** for Git Bash on 2026-10-25.
- [Rubash](https://github.com/unixwin/rubash) targets **Bash 5.3.20** compatibility and passes [**83/83** GNU Bash test suites](https://unixwin.github.io/niubash/index.html).
- On December 24, 2026, less than six months after the [July 13 Rubash rewrite](https://github.com/unixwin/niubash/commit/a50638f21780a71ee39d3158bed9319e29d5d195), [Niubash](https://github.com/unixwin/niubash/stargazers) had **391** stars. That’s about **1/25** of the **9,589** stars on [Git for Windows](https://github.com/git-for-windows/git/stargazers).

</details>

## Contributors

Maintained by [@caomengxuan666](https://github.com/caomengxuan666) and [@arookieofc](https://github.com/arookieofc). [Contribute](CONTRIBUTING.md) · [MIT license](LICENSE)

<!-- ALL-CONTRIBUTORS-BADGE:START - Do not remove or modify this section -->
[![All Contributors](https://img.shields.io/badge/all_contributors-70-orange.svg?style=flat-square)](#contributors)
<!-- ALL-CONTRIBUTORS-BADGE:END -->

<details>
<summary>Meet the contributors</summary>

<!-- ALL-CONTRIBUTORS-LIST:START - Do not remove or modify this section -->
<p align="center">
<a href="https://github.com/caomengxuan666"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F114896873&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="caomengxuan666" title="caomengxuan666" /></a>&#8201;<a href="https://github.com/arookieofc"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F186315048&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="arookieofc" title="arookieofc" /></a>&#8201;<a href="https://github.com/apps/devin-ai-integration"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F158243242&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="devin-ai-integration[bot]" title="devin-ai-integration[bot]" /></a>&#8201;<a href="https://github.com/daiaji"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F25875791&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="daiaji" title="daiaji" /></a>&#8201;<a href="https://github.com/cognition-team"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F167951170&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="cognition-team" title="cognition-team" /></a>&#8201;<a href="https://github.com/Uarz"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F149165079&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Uarz" title="Uarz" /></a>&#8201;<a href="https://github.com/Catapult291"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F200960228&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Catapult291" title="Catapult291" /></a>&#8201;<a href="https://github.com/Yuren0312"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F168316868&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Yuren0312" title="Yuren0312" /></a>&#8201;<a href="https://github.com/jhermelink"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F32125320&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="jhermelink" title="jhermelink" /></a>&#8201;<a href="https://github.com/x2410516039"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F234159335&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="x2410516039" title="x2410516039" /></a>&#8201;<a href="https://github.com/cmx"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F42783691&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="cmx" title="cmx" /></a>&#8201;<a href="https://github.com/apps/github-actions"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F41898282&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="github-actions[bot]" title="github-actions[bot]" /></a>&#8201;<a href="https://github.com/arookieofc-ai"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F282213208&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="arookieofc-ai" title="arookieofc-ai" /></a>&#8201;<a href="https://github.com/dingyi580"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F63770542&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="dingyi580" title="dingyi580" /></a>&#8201;<a href="https://github.com/ShiomiHC"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F136112345&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="ShiomiHC" title="ShiomiHC" /></a>&#8201;<a href="https://github.com/qwased"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F35343489&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="qwased" title="qwased" /></a>&#8201;<a href="https://github.com/kite12580"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F93443965&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="kite12580" title="kite12580" /></a>&#8201;<a href="https://github.com/xuangeyouneihan"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F50788434&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="xuangeyouneihan" title="xuangeyouneihan" /></a>&#8201;<a href="https://github.com/jay-waves"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F88886108&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="jay-waves" title="jay-waves" /></a>&#8201;<a href="https://github.com/whq12520"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F113580774&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="whq12520" title="whq12520" /></a>&#8201;<a href="https://github.com/YMRwithNoworry"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F168279861&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="YMRwithNoworry" title="YMRwithNoworry" /></a>&#8201;<a href="https://github.com/codex"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F267193182&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="codex" title="codex" /></a>&#8201;<a href="https://github.com/sonyxu"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F25625821&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="sonyxu" title="sonyxu" /></a>&#8201;<a href="https://github.com/chmzs"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F66004504&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="chmzs" title="chmzs" /></a>&#8201;<a href="https://github.com/willisdai"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F9738313&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="willisdai" title="willisdai" /></a>&#8201;<a href="https://github.com/yangxu52"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F64672399&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="yangxu52" title="yangxu52" /></a>&#8201;<a href="https://github.com/xiaoyun94"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F8382233&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="xiaoyun94" title="xiaoyun94" /></a>&#8201;<a href="https://github.com/CKlimeths"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F86591721&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="CKlimeths" title="CKlimeths" /></a>&#8201;<a href="https://github.com/yidasanqian"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F10655188&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="yidasanqian" title="yidasanqian" /></a>&#8201;<a href="https://github.com/CarterLi"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F6134068&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="CarterLi" title="CarterLi" /></a>&#8201;<a href="https://github.com/debugzxcv"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F5125392&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="debugzxcv" title="debugzxcv" /></a>&#8201;<a href="https://github.com/jacklove123"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F16149385&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="jacklove123" title="jacklove123" /></a>&#8201;<a href="https://github.com/I-Want-ToBelieve"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F24669431&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="I-Want-ToBelieve" title="I-Want-ToBelieve" /></a>&#8201;<a href="https://github.com/h897105167"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F55684602&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="h897105167" title="h897105167" /></a>&#8201;<a href="https://github.com/cristianadam"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F1257414&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="cristianadam" title="cristianadam" /></a>&#8201;<a href="https://github.com/yzc3582"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F122617095&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="yzc3582" title="yzc3582" /></a>&#8201;<a href="https://github.com/aiprogramming"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F37262905&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="aiprogramming" title="aiprogramming" /></a>&#8201;<a href="https://github.com/mm-zcx"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F23428120&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="mm-zcx" title="mm-zcx" /></a>&#8201;<a href="https://github.com/poorjackman"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F59805382&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="poorjackman" title="poorjackman" /></a>&#8201;<a href="https://github.com/linrongbin16"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F6496887&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="linrongbin16" title="linrongbin16" /></a>&#8201;<a href="https://github.com/aphrody-dev"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F324927936&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="aphrody-dev" title="aphrody-dev" /></a>&#8201;<a href="https://github.com/Aether-254"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F67494671&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Aether-254" title="Aether-254" /></a>&#8201;<a href="https://github.com/nicriverhoo"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F28250187&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="nicriverhoo" title="nicriverhoo" /></a>&#8201;<a href="https://github.com/magicprinc"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F362366&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="magicprinc" title="magicprinc" /></a>&#8201;<a href="https://github.com/Zniece"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F193718422&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Zniece" title="Zniece" /></a>&#8201;<a href="https://github.com/T-Auto"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F183904010&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="T-Auto" title="T-Auto" /></a>&#8201;<a href="https://github.com/SuperYogurt"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F43920641&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="SuperYogurt" title="SuperYogurt" /></a>&#8201;<a href="https://github.com/heptaspirit"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F36258795&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="heptaspirit" title="heptaspirit" /></a>&#8201;<a href="https://github.com/GavinMo1"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F147314959&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="GavinMo1" title="GavinMo1" /></a>&#8201;<a href="https://github.com/Yzyxmm"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F167607192&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Yzyxmm" title="Yzyxmm" /></a>&#8201;<a href="https://github.com/leeefun"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F66462907&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="leeefun" title="leeefun" /></a>&#8201;<a href="https://github.com/chengzhirenchaoshuai"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F39147322&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="chengzhirenchaoshuai" title="chengzhirenchaoshuai" /></a>&#8201;<a href="https://github.com/bbvdf"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F5507755&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="bbvdf" title="bbvdf" /></a>&#8201;<a href="https://github.com/ceeeeeeeeeeeeeeeeb"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F109498063&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="ceeeeeeeeeeeeeeeeb" title="ceeeeeeeeeeeeeeeeb" /></a>&#8201;<a href="https://github.com/delta-me13"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F122070254&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="delta-me13" title="delta-me13" /></a>&#8201;<a href="https://github.com/EidnG3lZ"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F117754938&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="EidnG3lZ" title="EidnG3lZ" /></a>&#8201;<a href="https://github.com/arookieofc-dev"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F186315048&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="arookieofc-dev" title="arookieofc-dev" /></a>&#8201;<a href="https://github.com/Pius-x"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F22451519&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Pius-x" title="Pius-x" /></a>&#8201;<a href="https://github.com/Vector2053"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F160245269&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Vector2053" title="Vector2053" /></a>&#8201;<a href="https://github.com/WXR-SEU"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F181736666&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="WXR-SEU" title="WXR-SEU" /></a>&#8201;<a href="https://github.com/Flybicy"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F88018322&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Flybicy" title="Flybicy" /></a>&#8201;<a href="https://github.com/StvEmn"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F57534923&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="StvEmn" title="StvEmn" /></a>&#8201;<a href="https://github.com/Ghost2391"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F30175260&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Ghost2391" title="Ghost2391" /></a>&#8201;<a href="https://github.com/huxint"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F58075853&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="huxint" title="huxint" /></a>&#8201;<a href="https://github.com/iamxiaojianzheng"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F29248764&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="iamxiaojianzheng" title="iamxiaojianzheng" /></a>&#8201;<a href="https://github.com/lanyu-211"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F221097972&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="lanyu-211" title="lanyu-211" /></a>&#8201;<a href="https://github.com/K-Jotaro"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F111753946&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="K-Jotaro" title="K-Jotaro" /></a>&#8201;<a href="https://github.com/vecStardo"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F76275318&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="vecStardo" title="vecStardo" /></a>&#8201;<a href="https://github.com/Zhanhuo0"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F88447325&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="Zhanhuo0" title="Zhanhuo0" /></a>&#8201;<a href="https://github.com/hollykbuck"><img src="https://wsrv.nl/?url=https%3A%2F%2Favatars.githubusercontent.com%2Fu%2F101749900&w=72&h=72&fit=cover&mask=circle" width="36" height="36" alt="hollykbuck" title="hollykbuck" /></a>
</p>
<!-- ALL-CONTRIBUTORS-LIST:END -->

<!-- AUTO:CONTRIBUTORS:START -->
| Contributor | Commits |
|---|---:|
| [@caomengxuan666](https://github.com/caomengxuan666) | 2,117 |
| [@arookieofc](https://github.com/arookieofc) | 35 |
| [@cognition-team](https://github.com/cognition-team) | 5 |
| [@jhermelink](https://github.com/jhermelink) | 5 |
| [@Catapult291](https://github.com/Catapult291) | 4 |
| [@Uarz](https://github.com/Uarz) | 4 |
| [@daiaji](https://github.com/daiaji) | 4 |
| [@arookieofc-ai](https://github.com/arookieofc-ai) | 2 |
| [@Yuren0312](https://github.com/Yuren0312) | 1 |
| [@codex](https://github.com/codex) | 1 |
| [@dingyi580](https://github.com/dingyi580) | 1 |
<!-- AUTO:CONTRIBUTORS:END -->

</details>

<details>
<summary>Code size by language</summary>

<!-- AUTO:CODE-SIZE:START -->
| Language | Files | Code lines |
|---|---:|---:|
| Rust | 366 | 134,816 |
| JSON | 24 | 65,400 |
| Python | 51 | 21,647 |
| TOML | 185 | 9,638 |
| Shell | 58 | 2,598 |
| PowerShell | 10 | 1,254 |
| C | 1 | 352 |
| SVG | 23 | 180 |
| BASH | 12 | 69 |
| JavaScript | 1 | 66 |
| Other | 3 | 105 |
| **Total** | **734** | **236,125** |
<!-- AUTO:CODE-SIZE:END -->

</details>
