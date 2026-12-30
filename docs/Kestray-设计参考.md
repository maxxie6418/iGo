# Kestray 功能与交互设计参考

> 本文保留 dev.9 时的研究记录。开发时以[当前验收要求](协作任务.md#当前任务)和[搜索栏约束](../AGENTS.md#搜索栏设计约束)为准。dev.13 空搜索不展示最近文件，AI 对话入口关闭，悬停选中优先即时响应。

[打开交互对照页](Kestray-交互对照.html) · [Kestray 项目](https://github.com/Ciao1019/kestray) · [搜索原图](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/docs/images/readme/preview-instant.png) · [预览原图](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/docs/images/readme/preview-video.png) · [设置原图](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/docs/images/readme/preview-indexing.jpg)

研究基线为 Kestray 0.0.4（`8f0821e`）与 iGo 0.14.1-dev.9（`d0f43f2`）。以公开截图、源码、测试用例和 iGo 的桌面实现为依据。iGo README 配图来自网页原型。动效数字是代码参数，未进行两款应用的双端实机对测。以下为设计备选及初步成本判断，尚未排期。

## 先看同一次操作

用户在 Windows 或 macOS 呼出 iGo，输入 `/cght`，从多份采购合同中选出需要的版本，预览后返回，再把它拖入邮件。两端都应能看清为何命中、当前选中哪一份、下一步会发生什么。返回时保留搜索词、目标与阅读位置。候选词未确认时，方向键留给输入法。

两款工具都有快捷呼出、失焦隐藏、拼音启动、文件与目录检索、预览、复制路径、定位和最近使用。iGo 已支持按路径与扩展名检索、文件夹收藏、跨模式保留输入、双栏预览和可选快速恢复。翻译、AI 对话、媒体、便签和提醒也共用主窗。保留这些操作和既有的模式前缀、Tab 顺序、预览开关及自定义快捷键。

## 功能备忘

优先级沿用初次讨论，表示建议研究顺序。界面小改与原生能力的成本差异较大。

| 顺序 | 候选项 | 操作与边界 | 估计成本 |
| --- | --- | --- | --- |
| P0 | [结果向外拖放](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/results.go#L309-L325) | 从结果拖 PDF 到邮件、图片到设计工具或 FBX 到编辑器。提供文件复制语义，拖动中保持浮窗，取消不打开文件。保留现有拖入目录收藏。 | 中高，分别适配系统拖放 |
| P0 | [键盘进预览](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup.go#L376-L531) | 仅文件模式且预览已启用，光标在末尾，无选区、无组字时，→ 展开。保留上下切文件、现有预览键、Esc 返回，按目标类型提供打开、定位、复制、收藏目录。 | 低至中 |
| P0 | [拼音高亮](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/internal/search/launcher_test.go#L10-L56)与[长名称](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/results.go#L348-L362) | `wx` 标出「微信」，`cght` 标出「年度采购合同」中的「采购合同」。保留命中段和扩展名，先省略冗长前缀。英文多段首字母高亮可另行补充。 | 中 |
| P0 | [临时固定主窗](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup_composer.go#L72-L79) | 查词、参考回答、连续拖文件时暂时关闭失焦隐藏。取消固定或主动关闭后沿用原偏好，与独立便签置顶分开。 | 低，需核对焦点 |
| P1 | [内联计算器](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/internal/search/calc.go#L13-L57) | 首页输入 `1920*1080` 显示结果，回车复制原始数字。纯日期和编号不抢占搜索，`=` 可明确计算。单位换算可后续评估。 | 低 |
| P1 | [命令与别名](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/launcher.go#L62-L106) | 首页搜索「设置」「刷新索引」「检查更新」「分离便签」「深色模式」和已收藏目录的显示名。可选复制本机局域网 IP。优先复用现有动作，收藏目录不自动加入索引。 | 中 |
| P1 | [组合筛选](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/internal/search/filter.go#L117-L187) | 例如 `/合同 .pdf 7d`、`/图片:参考`、`/模型 >100mb`、`/in:ArtPass 配置`。提供等价菜单，显示可单独清除的条件。时间、体积条件应覆盖完整候选集，不能只过滤屏幕上前 60 项。 | 中高，补足元数据与刷新 |
| P1 | [连续输入](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup_test.go#L277-L345) | 从「项目」输入到「项目会」时保留仍匹配的可见项。后台返回后按身份核对再操作，已失效的选择不自动替换。后到的扩展结果避免挤走当前目标。 | 中 |
| P2 | [最近修改](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup_composer.go#L63-L71) | 文件页空白时提供主动进入的最近修改视图，便于寻找刚下载或导出的文件。保持原空态可用，不扩大索引范围。 | 中 |
| P2 | [频率与时间加权](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/internal/search/usage.go#L45-L64) | 同一匹配级别内参考使用次数和时间，尊重收藏及历史开关。按具体关键词记住选择是 iGo 的延伸设想，需可关闭和清除。 | 中 |

**保留观察**　可按目录选择性评估文档正文和系统 OCR，保留默认索引只记名称与路径的边界。以图搜图与素材管理软件有重合。语义模型、音视频转写涉及下载、存储与后台成本，暂缓。索引进度可借鉴「已可搜索、仍在处理、哪些跳过、如何重试」的反馈。macOS 顶部入口可参考拖入显态、悬停反馈和固定宽度展开，双端优先用现有浮窗。[功能说明](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/README.md) · [索引反馈](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/settings_overview.go#L557-L604)

## 为什么会显得细腻

### 1. 两边都是 42px，一行承担的任务不同

Kestray 的结果主体为 42px，另有上下各 1px 外边距。首组标题 24px、后续组标题 30px，组内统一 30px 色块、16px 线性图标、14.5px 半粗文件名和 12.5px 摘要。摘要上限为行内可用宽度的 45%，优先收缩。用户纵向扫文件名，只有需要判断命中原因时才向右读。代价是分组和摘要挤占了结果数量及长路径空间。[分组尺寸](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/results.go#L118-L125) · [标题与摘要](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/results.go#L552-L570)

iGo 默认上下分栏时，文件行同样为 42px。显示路径时，标题行框 21px、间隔 1px、路径行框 18px，共 40px。剩余 2px 指行框之外的空间，字形自身还有留白。路径和日期均为 12px、同一颜色。七行里有七个标题、七条路径和一列日期，需要同时判断三组信息。单栏文件行是 46px，首页直输应用结果另有尺寸。[几何](../src/desktop/ui/window.slint#L222-L228) · [排版](../src/desktop/ui/entries.slint#L183-L212)

**适合 iGo**　保留七行、日期列和[同名路径消歧](../src/desktop/src/presentation/file_search/hints.rs)。先在原高度内把两行文字收成一组，降低日期的视觉权重，保留能够区分版本的目录段。路径对同名文件比摘要更有价值。固定图标槽后，应用和文件模式的标题起点也可以一致。

### 2. 颜色告诉用户每处变化意味着什么

Kestray 的选中行使用中性半透明底色和细描边，蓝色标出文字命中，类型色集中在图标。浮窗维持暗色，Windows 和 macOS 分别使用不同深度的底色，边缘通过一圈亮度不均的细线交代轮廓。高对比或减少透明度时改用实色。设置窗口可以独立跟随系统主题。[颜色](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup.go#L22-L44) · [材质](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup_panel.go#L107-L138)

iGo 已有[明暗主题](../src/desktop/ui/shared.slint)、[Windows 合成层](../src/desktop/src/platform/window/glass.rs)与 [macOS 毛玻璃](../src/desktop/src/platform/macos/window/shadow.rs)。默认文件类型、展开的预览按钮、当前选中行会用到相同浅蓝底，命中词又用蓝色。若媒体会话可用，收起的实心播放键在浅色下仍很突出。媒体在 Windows 默认开启，在 Mac 默认关闭。

**适合 iGo**　普通筛选保持中性，仅在范围被缩小时强调。选中行靠底色和边线，命中靠文字。文件类型图标统一视觉尺寸，保留真实应用图标。只在搜索态弱化播放键，保持位置、热区和悬停反馈。先用明暗两种主题比较，再决定是否需要调材质。

### 3. 一次选择有起点、落点和后续动作

Kestray 把选中底色独立于结果行绘制。连续经过多行时，底色从当前位置转向新目标，文字本身不跟着滑。首次出现或系统减少动态效果时直接落位。只在当前行出现回车提示，底部随选择显示启动、复制、执行或打开。还有结果可滚动时下缘轻微淡出，到底后撤掉。[选中与滚动](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/results.go#L146-L224) · [按键提示](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup.go#L938-L974)

iGo 的[选中与悬停](../src/desktop/ui/entries.slint#L145-L150)分别成立，可以同时露出两处操作入口。它也有明确优势，鼠标停着不会覆盖键盘选择，按下与松开还会核对文件身份。

**适合 iGo**　键盘选择立即生效，底色可以短距离跟随。静止鼠标不夺取焦点，悬停只露出更多操作，开关「搜索操作提示」仍然有效。文件无法直接打开时不显示「回车打开」。拖动中取消按压与误点。

### 4. 微小位置变化比整窗动画更容易被反复察觉

iGo 新查询会先[清空列表和选择](../src/desktop/src/presentation/file_search.rs#L182-L232)。启用预览功能时，[预览入口](../src/desktop/ui/window.slint#L166-L167)可能随结果消失再出现，「更多」与「返回」的横坐标随之相差 71px。切换「文件与文件夹」和「仅文件夹」还会改变 22px。是否肉眼可见取决于结果返回与实际绘制时机。[位置计算](../src/desktop/ui/window.slint#L502-L529)

Kestray 的标题工具、输入框与结果区职责分开。搜索区顶部固定，内容展开主要向下生长。进入预览时文件图标在原行和预览之间有对应关系，输入区显示当前文件并可查找当前内容，退出后回到列表。[窗口测量](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup_panel.go#L252-L310) · [预览过渡](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/results.go#L661-L728) · [预览内查找](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup_composer.go#L308-L322)

**适合 iGo**　预览功能已开但暂无目标时保留入口位置并禁用，关闭该功能时不占位。固定常用按钮热区。保留 [240px 侧边预览](../src/desktop/ui/window.slint#L636-L646)和上下连续切换，列表中的图标、标题左缘、选中行纵坐标尽量不动。先按最终宽度排版，再揭开预览，避免每帧重新断行。

### 5. 按下、确认、取消和反向操作分别处理

Kestray 的[基础时长](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/motion.go#L9-L65)区分指针反馈 140ms、尺寸变化 170ms、内容进入 240ms、退出 120ms 和浮窗进入 290ms。列表共用展开时钟，每行错开 24ms，最多累积四次，位移只有 3px。后续滚动或新结果到达不重播整套动作。[行时序](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/results.go#L462-L499) · [展开曲线](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup_panel.go#L79-L88)

[设置开关](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/settings_switch.go#L15-L89)按下时滑块先原地伸展，状态确认后才移动，拖出取消时复原，快速反向点击从当前进度折返。相比之下，iGo 的[开关](../src/desktop/ui/v2.slint#L32-L37)在两个端点切换。iGo 已有 235ms 展开、205ms 收起以及[媒体控件](../src/desktop/ui/media.slint#L101-L114)的 85ms 按压和 150ms 展开反馈，适合优先复用。

**取舍**　借鉴各状态之间的衔接。Kestray 的[正常列表执行路径](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/view.go#L214-L232)有 [380ms 等待](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup.go#L17-L20)，减少动态效果等路径例外。iGo 应立即提交有效操作，慢任务再原位提示，不为播放反馈延迟启动。

### 6. 空白、取消、收窄也有各自的设计

- **取消只撤掉用户想撤的部分。** Kestray 将文件类型、参考图和输入文字分别处理。类型标签有独立关闭键，移除后把焦点还给输入框，不要求重新输入。预览内的局部查找也有自己的草稿。[筛选与焦点](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup_composer.go#L133-L215) · [局部查找](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/results.go#L710-L724)
- **空态解释下一步。** Kestray 区分查找中、范围未设置、索引尚在提取、图片检索能力未开启等情况。只有需要配置时才显示设置入口。iGo 已有很好的例子，「仅文件夹」无结果但有文件时给出「查看匹配文件」。继续把这种可直接解除限制的做法用于其他筛选即可。[Kestray 空态](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/popup.go#L813-L885) · [iGo 搜索提示](../src/desktop/ui/window.slint#L17-L68)
- **收窄时保住内容的参照点。** 设置侧栏先淡出文字，图标横坐标保持不变。macOS 顶部入口展开时，内部按最终宽度排版，外轮廓负责裁切。触控板手势还会忽略惯性滚动，反向时清空累计值，收起比展开需要更大幅度。iGo 的侧预览、贴边便签可以借鉴这种处理，避免用户刚移入或刚滚完就意外切换。[设置侧栏](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/settings_sidebar.go#L120-L132) · [展开与裁切](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/island.go#L854-L872) · [手势](https://github.com/Ciao1019/kestray/blob/8f0821eb24260b796faff39b9f96f416391fd35e/cmd/kestray/island.go#L245-L284)

## 后续若做桌面原型，优先验证什么

1. 同样的七个文件、两组重名、一个超长路径，在相同尺寸和配色下比较选对文件的速度和误选次数。
2. 反复在空结果与有结果间切换，检查「更多」和「返回」的点击位置。快速按 ↓ ↓ ↑ 后立即按 Enter，确认操作目标始终是最后一次选择。
3. 从结果进入预览再退出，关注选中行、阅读位置和输入选区。按住开关后移出取消，快速开关两次，核对最终状态与保存结果。
4. Windows 与 macOS 分别检查中文组字、键鼠交替、缩放、明暗背景、减少动态效果及系统关闭透明效果。本轮未改变任何默认值、用户配置或应用行为。
