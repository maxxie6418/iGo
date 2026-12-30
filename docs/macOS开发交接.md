# iGo · Mac 开发交接

**本轮接手 0.14.1-dev.13，包含 dev.10 至 dev.13 的全部改动。** 先在 Mac 上编译、运行和验收，按实际问题继续开发。本轮不制作应用包或 DMG。结果回填到[协作任务](协作任务.md#当前任务)。

| 核对项 | 本次交付 |
| --- | --- |
| 来源 | Windows 工作分支 `task/launcher-ui-file-search` 的本地快照，未提交、未推送 |
| Git 基线 | `11eea98d90e76b59940a61d54252285205158d13`，即 `task/windows-update-tab` 的 dev.9 |
| 源码标识 | `src/` 的 Git 树对象为 `1523205fed8503b382ee03d7825ebb414919fde6`，此值只标识文件内容，不是提交号 |
| 已完成 | Windows 构建、自动测试和隔离窗口检查。Apple Silicon 目标在 Windows 上通过全工作区 `cargo check` |
| 待完成 | Mac 本机编译、运行、系统拼音、Finder 拖放、Retina 绘制和 Dock 行为。按实际设备记录架构 |

## 1. 取得代码

解压交接包后，从包含 `source/`、`SHA256SUMS` 和补丁的目录开始。在终端执行以下命令确认交接包内容完整。

```bash
handoff="$PWD"
shasum -a 256 -c SHA256SUMS
```

**直接试跑**　进入 `source/` 即可按第 2 节操作。这个目录包含源码、锁文件、原型、文档和测试，不含 Git 历史、个人数据、构建目录及离线词包。

**在已有仓库继续开发**　推荐用下面的独立工作目录。补丁已经包含新文件、图标、文档和原型，无需再复制 `source/`。请将第一行改为本机 iGo 仓库路径，在同一终端运行。若已存在同名分支或目录，先检查其中的工作，避免重复套用补丁。

```bash
repo="$HOME/Git/iGo"
(
  set -e
  cd "$repo"
  git status -sb
  git fetch --prune origin
  base=11eea98d90e76b59940a61d54252285205158d13
  git cat-file -e "$base^{commit}"
  git worktree add -b task/mac-dev13 ../iGo-mac-dev13 "$base"
  cd ../iGo-mac-dev13
  git apply --check "$handoff/iGo-dev.9-to-dev.13.patch"
  git apply "$handoff/iGo-dev.9-to-dev.13.patch"
  git status -sb
)
```

成功后执行 `cd "$repo/../iGo-mac-dev13"`。此时 `HEAD` 仍为 dev.9，dev.13 的修改和新增文件保留在工作区。不要在原有修改上反复应用补丁。若取不到基线，可先用完整的 `source/` 验证。后续提交、推送及合并均按[仓库协作规则](../AGENTS.md)执行。

## 2. 在 Mac 上构建和验证

在选定的源码根目录执行。需要支持 Rust 2024 的稳定工具链、Xcode 命令行工具和图形登录会话。首次编译可能需要联网下载依赖。

```bash
sw_vers -productVersion
uname -m
rustc -V
grep -Fx 'version = "0.14.1-dev.13"' src/Cargo.toml
cargo build --manifest-path src/Cargo.toml --locked --release -p igo-desktop
cargo test --manifest-path src/Cargo.toml --locked --release --workspace
```

以下两种原生窗口测试按设备条件选择。测试使用临时资料和合成输入，真实输入法、失焦和全局快捷键仍需手动复核。

| 环境 | 命令和注意事项 |
| --- | --- |
| 可用前台窗口 | `cargo test --manifest-path src/Cargo.toml --locked --release -p igo-desktop --test desktop -- --mac-window`。先正常退出其他 iGo 实例，确保 Control + Shift + 空格和 Control + Option + K 可注册。测试期间保持窗口在前台。 |
| 接有副屏 | `bash src/scripts/Test-Mac-Secondary.sh`。依赖 `/usr/bin/python3`，不激活主应用或注册全局快捷键。没有副屏时记录该项待验，继续单屏验证。 |

手动验收使用 `cargo run --manifest-path src/Cargo.toml --locked --release -p igo-desktop`。普通运行沿用当前账户的 `~/Library/Application Support/iGo/rewrite` 和登录钥匙串。先确认已退出旧版，使用临时测试文件和可恢复的便签内容，不要清空已有资料。

Cargo 不会准备词包。副屏脚本仅在本地已有 `releases/iGo.app/Contents/Resources/dictionary/zh-en.isd` 时附带验证。输出 `dictionary=false` 时记录词包未测，无需为此打包。

## 3. 按用户操作验收

| 项目 | 操作和预期 | 主要代码 |
| --- | --- | --- |
| 桌面便签与 Dock | 分别开启和关闭「在 Dock 中显示」，记录原有菜单栏设置。分离、隐藏主窗、切换置顶、贴边预览、展开、重启和收回。Dock 不增加便签图标，原有两个开关保持不变。Mac 主窗在分离后显示预览，正文在独立窗编辑。 | [分离与恢复](../src/desktop/src/presentation/desk.rs) · [Dock 与菜单栏](../src/desktop/src/platform/macos/window/resident.rs) |
| 输入与段落置顶 | 用系统拼音连续选词、取消候选，按 Enter 追加普通文字。输入 `:明早开会` 或 `：明早开会` 后按 Enter 置顶。移开光标、折行、滚动、分离和收回后红线仍跟随置顶段落。首页能定位和取消，原有下划线、撤销和 RTF 格式保留。 | [段落标记](../src/desktop/src/presentation/pins.rs) · [TextKit 绘制](../src/desktop/src/platform/macos/note/view.rs) · [文字范围](../src/desktop/src/platform/macos/note/lines.rs) |
| 文件搜索 | 在已启用的目录准备同名的「季度报告.pdf」和「季度报告.docx」。空输入、纯空格、清空及刷新时不列文件或计数。「报告」和「bg」命中两项，「报告 .pdf」仅命中 PDF。筛选后清空保留类型和文件模式，关闭预览。关闭「搜索操作提示」后主区留空。 | [搜索状态](../src/desktop/src/presentation/file_search.rs) · [索引](../src/desktop/src/files.rs) · [主界面](../src/desktop/ui/window.slint) |
| 布局、鼠标与拖放 | 默认双排，切换单排后检查保存、取消、重开及预览位置。快速移过结果后按 Enter，执行当前高亮项。键盘选择时静止鼠标不抢选中。预览打开后用单击或上下键换文件。拖到 Finder 仅复制，按 Esc 取消后下一次单击正常。 | [结果行](../src/desktop/ui/entries.slint) · [交互偏好](../src/desktop/src/storage/panel.rs) · [AppKit 拖放](../src/desktop/src/platform/macos/drag.rs) |
| 模式与入口 | 从收起状态首次 Tab 展开应用，再按 Tab 进入文件搜索。启用临时固定后切换应用不收起，主动收起后解除。旧配置也不能通过模式栏、快捷键、前缀或设置打开 AI 对话。AI 详译和模型配置仍可用。 | [模式](../src/desktop/src/presentation/modes.rs) · [入口开关](../src/desktop/src/presentation/mod.rs) · [旧配置测试](../src/desktop/tests/cases/chat_gate.rs) |

## 4. 后续开发边界

- 遵守[搜索栏设计约束](../AGENTS.md#搜索栏设计约束)。未经用户明确允许，搜索栏内禁止新增按钮或其他元素。操作和提示优先放在模式主区、状态栏或工具栏。便签追加与置顶均用回车提交。
- 正式程序保持 `CHAT_AVAILABLE = false`，保留对话代码与历史配置。测试专用的 `fixture_enable_chat` 和[对照原型](../prototype/iGo-v3.html)中保留的对话演示不代表产品开放。
- 共用行为优先修改 [Slint](../src/desktop/ui) 和 [presentation](../src/desktop/src/presentation)。系统行为先查[平台差异](平台差异.md)及[模块入口](../src/desktop/src/platform/mod.rs)。修复后在[协作任务](协作任务.md#当前任务)逐项记录系统、架构、源码标识、自动测试、实机结果和未验证项。
