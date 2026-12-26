# `completion/` 16 文件归属判定台账（`niubash#894` 行动项 3）

基线提交：`c94bba2`（唯一计数器口径：`python3 scripts/count_code_size.py`，仅统计主桶 `crates/niubash-runtime/src/completion/*.rs`，不含 `*_tests.rs` 与内嵌 `#[cfg(test)]`）。

下表记录 `c94bba2` 时的 16 个非测试源文件及行数，后续拆分新增的文件归属见[实时归属表](completion-ownership.md)，由 [`completion_ownership_ratchet.rs`](../../crates/niubash-runtime/tests/completion_ownership_ratchet.rs) 核对文件清单。

## 汇总统计

| 归属类别 | 文件数 | 主桶物理行 | 主桶净行 | 治理判定 |
| --- | ---: | ---: | ---: | --- |
| 宿主正当所有 — 呈现层（非生产） | 6 | 3,198 | 2,119 | 宿主永久保留，显式登记为「呈现，非生产」，不进入引擎收回队列 |
| 宿主正当所有 — 桥接 / 资产 / 后处理层 | 4 | 1,748 | 1,382 | 宿主保留（reedline / WinuxCmd / bash-completion 导入适配及非候选生产后处理），遵循 `#863` 单一走法 |
| 候选生产面（与 `#863` GAP 互锁） | 6 | 4,980 | 3,529 | 逐项随 `#863` GAP 队列核验：引擎已有公开面的能力收回引擎并同 PR 删除宿主旧接线，宿主专有 UX 叠加项（如 CWD 优先、动态工具缓存、WinuxCmd 虚拟命名空间）显式登记为宿主正当所有 |
| **合计** | **16** | **9,926** | **7,030** | 全项有主，无归属含糊文件 |

## 16 文件逐项归属判定表

| 文件 | 主桶物理行 | 主桶净行 | 归属角色 | 判定与边界说明 |
| --- | ---: | ---: | --- | --- |
| `gnu_menu.rs` | 885 | 540 | 宿主正当所有（呈现，非生产） | GNU readline 风格 TAB 列表/菜单呈现状态机（reedline 交互层） |
| `column_menu.rs` | 184 | 115 | 宿主正当所有（呈现，非生产） | 列式补全菜单呈现层（封装 reedline `ColumnarMenu`） |
| `cycle_menu.rs` | 1,449 | 973 | 宿主正当所有（呈现，非生产） | zsh/menuselect 风格循环菜单交互呈现层（`niubash#631`） |
| `insert_menu.rs` | 256 | 182 | 宿主正当所有（呈现，非生产） | 首次 TAB 公共前缀插入交互呈现层 |
| `menu_open.rs` | 169 | 114 | 宿主正当所有（呈现，非生产） | 菜单展开态共享标志（服务呈现层与 hinter 协调） |
| `file_colors.rs` | 255 | 195 | 宿主正当所有（呈现，非生产） | `LS_COLORS` 候选着色呈现层（`niubash#743`） |
| `mod.rs` | 512 | 313 | 宿主正当所有（桥接层） | 模块入口、补全配置类型与 reedline/engine 粘合辅助 |
| `bash_import.rs` | 295 | 194 | 宿主正当所有（资产层） | 外部 `bash-completion` 静态定义导入器 |
| `winuxcmd_assets.rs` | 782 | 762 | 宿主正当所有（资产层） | 内置 WinuxCmd applet 补全定义回退资产表 |
| `completer.rs` | 1,433 | 942 | 候选生产面（双边界） | reedline `Completer` 顶层编排器；compspec 钩子、词跨度与 quoting 语义以 `rubash` 公开 API 为单一真理源，宿主仅保留菜单触发、多来源编排与 `compdef` 候选合并（`compdef_suggestions`） |
| `command.rs` | 464 | 355 | 候选生产面（待 `#863` 收口） | 命令位候选枚举与 `PATH` 缓存；内建/函数/别名集合须直接消费 `rubash` 公开视图，禁止宿主侧重复维护第二份命令语义 |
| `external.rs` | 1,374 | 958 | 候选生产面（宿主 UX 扩展） | 外部工具动态补全（磁盘缓存 / TTL / `PATHEXT`）；属宿主级增强，仅当 `rubash` compspec 未接管该命令时生效 |
| `path.rs` | 1,335 | 1,006 | 候选生产面（双边界） | 路径/glob 补全；glob 匹配规则须对齐 `rubash` 引擎，宿主保留 CWD 优先、元数据精炼预算（`#747`）与虚拟 `/proc` / `/dev` 呈现适配（`#627`） |
| `brace.rs` | 159 | 113 | 宿主正当所有（非候选生产后处理器） | GNU readline `bracecomp.c` 花括号压缩移植（与 `completion-ownership.md` 口径一致：仅压缩已有候选切片，不枚举候选）；若未来上移至 `ruline`/`rubash` 公开面则同 PR 删除宿主副本 |
| `sources.rs` | 232 | 172 | 候选生产面（宿主源适配） | 主机名（`/etc/hosts`）与用户名（`passwd`）补全数据源；服务于引擎未直接暴露的宿主环境信息 |
| `variables.rs` | 142 | 96 | 候选生产面（待 `#863` 收口） | 变量名补全候选；须直接读取 `rubash` 会话变量公开面，不另建阴影表 |

## 复核约束（规则一 / 规则二）

1. 本台账与 `niubash#863` 互锁：每当一个 GAP 能力在 `rubash` 公开面落地并完成迁移，须在**同一 PR** 内删除本仓对应旧接线并更新本台账。
2. 三套核心菜单（`gnu_menu.rs`、`column_menu.rs`、`cycle_menu.rs`）及辅助呈现文件（`insert_menu.rs`、`menu_open.rs`、`file_colors.rs`）已显式登记为「呈现，非生产」，不再计入待收回生产面。
