# 单帧冻结、视图控制与录屏

## 参考实现

[Tsoding Boomer](https://github.com/tsoding/boomer/blob/master/src/screenshot.nim) 使用 X11 取得画面，[导航代码](https://github.com/tsoding/boomer/blob/master/src/navigation.nim) 在缩放前后校正鼠标指向的内容。[Woomer](https://github.com/coffeeispower/woomer/blob/main/src/main.rs) 在创建 Raylib 窗口前通过 libwayshot 截图，捕获输出与展示屏幕可以分别选择。Woom 复用同一个 Wayland 输出对象完成捕获和展示，避免多屏顺序不一致。

## 命令与会话

[cli.rs](../src/cli.rs) 解析命令，[main.rs](../src/main.rs) 分发命令。无参数启动和 `--region` 进入 [session.rs](../src/session.rs) 的 `run`，初始选区分别是整屏和等待框选。[recording.rs](../src/recording.rs) 统一管理 `--record` 和 `--record-full`，先检查当前会话的录制锁，已有录制时直接请求停止，无需重新选屏或重读配置。帮助、版本和配置命令（包括 `--check-config`）无需连接 Wayland。

[config.rs](../src/config.rs) 统一管理配置路径、模板初始化、离线校验和 `[recording]` 解析，基于 `toml::de::DeTable` 保留键值的源码位置。快捷键名称来自内置配置模板。[cli.rs](../src/cli.rs) 负责行列号、字段名和修复提示的显示，转义配置中的控制字符。录制出错时，桌面通知只显示第一条配置错误和 `--check-config` 提示。后端失败时优先选取日志中标明错误的一行，终端保留最多 4 KiB 的日志尾部。

顶层仅允许 `[keybindings]`、`[drawing]`、`[recording]`。当整体 TOML 语法有效且顶层无未知键时，冻结模式跳过 `[recording]` 的语义错误，录制模式跳过 `[keybindings]`/`[drawing]` 的语义错误，框选录屏阶段也直接使用默认绑定而不重复读取配置。`--check-config` 汇总报告全部分区错误，校验 `directory` 语法时不强依赖 `HOME` 展开，也不创建目录或视频。

`freeze` 持有本次冻结使用的 Wayland 连接、截图和图层。[input.rs](../src/input.rs) 处理座席、键盘和指针事件，`Scene::draw` 根据上次提交的状态更新画面。会话返回时释放这些资源。

## 录屏

`--record-full` 用鼠标逻辑坐标选定一个输出，将 xdg-output 的名称传给 `wl-screenrec --output`，避免从逻辑尺寸反推物理边界时发生舍入。输出名称缺失时直接报错。全屏路径跳过冻结、输入和提示层。隔离测试中，Hyprland 0.57.2 的 `no_screen_share` 将模拟顶栏替换成黑块，半透明图层也会遮住视频里的桌面。

### 区域选择

录屏框选复用 [selection.rs](../src/selection.rs)，只接受松开左键后形成的有效选区。按 Esc、失去焦点或图层关闭都会取消。用覆盖层逻辑尺寸计算屏内矩形，加上 xdg-output 的全局逻辑原点，保留负坐标。PNG 导出仍按物理像素裁剪。

启动后端前，先隐藏遮罩并提交透明缓冲区，避免合成器用冻结画面生成退出动画。等待一次 Wayland 往返后销毁图层和表面，再等待一次往返，随后释放冻结会话。录制进程独立采集实时桌面，演示模式仍可单独启动。

### 录制会话

同一 Wayland 显示连接的多个启动请求通过 `$XDG_RUNTIME_DIR` 下的文件锁互斥。[control.rs](../src/recording/control.rs) 在确定录制目标后绑定 Unix 流套接字，接收停止、状态查询和临时隐藏请求。所有者用 `poll` 等待请求、计时器、前台中断或子进程退出。SIGINT 处理函数只向非阻塞的 `eventfd` 写入计数。即使信号在进入 `poll` 前到达，或由读取日志的线程收到，没有开启计时器的录制也能及时停止。进入保存状态后停止监听这个事件，避免重复中断和空转。录制后端在独立进程组运行，前台 Ctrl+C 和任一录制命令发出的停止请求都由所有者通过 pidfd 向自己的 `wl-screenrec` 发送一次 SIGINT。父进程意外退出时 Linux 也会向子进程发送 SIGINT。正常停止后等待子进程退出，检查退出状态和非空文件，再发送保存通知。

取得录制锁后读取并校验一次配置。本次录制的输出路径、后端参数、HUD 和保存通知都使用这份快照。录制期间修改、删除或写坏配置文件不影响停止与保存。

保存成功并释放锁后，[actions.rs](../src/recording/actions.rs) 将本次文件路径和操作参数独立传给[通知脚本](../src/recording/actions.sh)。脚本请求显示 10 秒，最多等待 12 秒，期间可以继续录制。关闭通知和自动复制时跳过脚本。Copy 只把按路径字节编码的文件 URI 交给 `wl-copy`，无需读取视频。Reveal 与通知默认操作都优先使用配置的参数数组，否则调用 FileManager1.ShowItems，失败时尝试打开父目录。通知或操作失败不改变录制结果。

[recording/output.rs](../src/recording/output.rs) 在选定目标后按路径组件展开 `~`，避免重复斜杠让后续路径覆盖主目录。文件名中的日期和时间来自同一次 `libc::localtime_r` 调用。使用 `create_new` 以 `0600` 权限创建文件，重名时依次尝试 `-1`、`-2`。

让 wl-screenrec 自动选择采集后端，按配置传入 `--max-fps <1–240>`、显式单位换算的 `--bitrate <Mbps×125_000>B`（实测 `wl-screenrec 0.3.3` 的 `bytesize` 解析拒绝裸数字）、可选的 `--codec`（`auto` 省略，`h264` 映射为 `avc`，`hevc`/`av1` 同名）以及 `capture_cursor = false` 时的 `--no-cursor`。在 Hyprland 0.57.2 与 wl-screenrec 0.3.3 的实机测试中，强制 `wlr-screencopy` 时只提供 AR24，格式协商失败。自动选择 `ext-image-copy-capture` 后通过 XR24 和 VA-API 编码，空输出测试没有保存桌面画面。此后端不支持 `--no-damage`，实际帧率随画面变化。

隔离 Sway 的扩展采集协议只在画面变化时交付帧，末尾持续静止的时间可能被截短。`bash tests/record.sh --gpu` 在末尾加入一次背景变化作为时间标记，验证混合缩放下的 720 × 468 和 401 × 261 视频、录制中打开和关闭 Woom 的画面变化。自定义配置测试用虚拟鼠标移动 Woom 绘制的十字光标，核对后端参数、解码、帧时间戳和总帧数。测试不覆盖完全静止的末尾时长、实际码率或不同驱动对桌面指针的处理。

### 录制提示

`--status` 用共享锁探测录制进程持有的独占锁，避免把上次异常退出留下的文件当作活动录制。启动时若只有查询进程持有共享锁，Woom 会短暂重试。状态依次为 `idle`、`selecting`、`starting`、`recording`、`saving`，保存完成后回到 `idle`。以首次观察到输出文件非空作为开始计时的依据，按单调时钟计算经过的整秒。编码器日志仅保留最近 4 KiB 用于失败诊断。

[hud.rs](../src/hud.rs) 在选中的输出建立独立透明图层 `woom-recording-hud`，不申请键盘焦点，父表面和子表面的输入区域均为空。角标和计时器分别受 `[recording.hud]` 的 `corners` 和 `timer` 控制：角标与选区相距 4 个逻辑像素，横竖笔画分别裁剪；计时器只在启用且选区外有完整空间时显示，每秒更新一次；仅开启角标而不显示计时器时不再按秒唤醒重绘；没有任何可显示内容时跳过图层创建。

另一个 Woom 进程抓取冻结画面前先请求隐藏提示。录制进程提交隐藏操作并等到 Wayland 往返结束后才回复。抓取结束或进程退出后，连接关闭，录制进程恢复提示。这样放大和拖动冻结图片时也不会带入提示。

## 一次运行

1. [output.rs](../src/output.rs) 通过 [xdg-output v3](https://wayland.app/protocols/xdg-output-unstable-v1) 收集每个屏幕的逻辑位置和宽高。读取一次 `hyprctl cursorpos`，按左闭右开、上闭下开的矩形选屏。坐标已在同一空间，不再乘缩放系数。找不到输出时直接报错。
2. [capture.rs](../src/capture.rs) 用 [ext-image-capture-source](https://wayland.app/protocols/ext-image-capture-source-v1) 和 [ext-image-copy-capture](https://wayland.app/protocols/ext-image-copy-capture-v1) 创建不含鼠标的捕获会话。等候尺寸和格式协商结束后，按物理尺寸创建匿名 memfd 和 wl_shm 缓冲区。首帧声明整屏损伤，收到 ready 后销毁捕获帧和会话。
3. [session.rs](../src/session.rs) 在同一输出创建 [Layer Shell](https://wayland.app/protocols/wlr-layer-shell-unstable-v1) 的 overlay，四边锚定，独占区域为 -1，以覆盖面板。先空提交，确认 configure 后复用截图缓冲区，应用捕获变换，用 [viewporter](https://wayland.app/protocols/viewporter) 指定逻辑显示尺寸。仅在用户复制时编码 PNG。
4. 申请独占键盘焦点。按下物理 Esc 时先关闭帮助，帮助未打开时退出。合成器关闭图层时直接退出。副屏重连可能在同一批事件中触发键盘离开和重新进入，因此分发完这批事件后才判断是否失去焦点。重新进入时按键盘提供的按键列表恢复 A、D、R 和 C 的状态。无键盘时拒绝开始，运行中丢失键盘时报错退出。连接断开后，合成器回收图层。

## 缩放和平移

[view.rs](../src/view.rs) 把可见矩形表示为整张图的比例。左右和上下采用相同的可见比例 `span`，因此放大倍数为 `1 / span`。Wayland 给出的鼠标坐标相对覆盖层左上角，分别除以图层的逻辑宽高即可定位，无需再乘显示器缩放系数。

- 滚轮每向上滚动 10 个轴距离单位放大 1.25 倍，连续输入按距离换算。范围限制在 1 至 16 倍。
- 对单轴光标比例 `p`，缩放前后的图像坐标应保持一致。因此新起点等于 `旧起点 + p × (旧 span − 新 span)`。拖动画面时，起点减去鼠标移动比例乘以 `span`。
- 两轴起点限制在 `[0, 1 − span]`。缩小时若保持锚点会露出空白，优先保证整个视图位于截图内。
- 将归一化矩形乘以变换后的截图像素尺寸传给 `wp_viewport.set_source`，目标尺寸保持为图层逻辑尺寸。该路径复用同一缓冲区，未引入额外渲染框架。

## 动画与输入

[Crosshair](../src/overlay.rs) 在截图后创建独立的 28×28 逻辑像素光标。每次收到 `wl_pointer.enter`，用该事件的序列号调用 `set_cursor`，把热点固定在光标中心。合成器负责移动光标，鼠标停着时也能在进入画面后直接定位。冻结图像中不包含光标，移动时复用同一个缓冲区。切换颜色或按 Tab 循环切换十字、圆点、圆环、十字圆环时，向同一光标表面提交新缓冲区，指针静止时也能更新。

[Camera](../src/view.rs) 在空闲、拖动、缩放和惯性滑行之间切换。[事件循环](../src/session.rs) 通过 `wl_surface.frame` 请求下一帧，同时最多等待一个回调。用单调时钟计算三次缓出进度，帧间隔变化时沿用同一条时间曲线。画面和光圈都静止后停止请求帧。

- 缩放用时 170 毫秒。连续同向滚动累积目标倍率，反向时从当前比例重新计算。每一帧都以滚动时的鼠标位置校正视图。
- 左键按下时立即中断动画。拖动直接更新画面，只有松手速度经过平滑处理。用 Wayland 的毫秒时间戳估计速度，反向移动时丢弃该轴的旧速度。停留至少 80 毫秒再松手就不会滑行。
- 快速松手后最多滑行 300 毫秒。初速度有上限，避免单次急甩滑得过远。按主键区 0 会清空动画和拖动状态并立即复位。

## 聚光灯

[spotlight.rs](../src/spotlight.rs) 使用同步的 `wl_subsurface` 叠加黑色 ARGB 遮罩。子表面的输入区域为空，鼠标事件由截图所在的父表面处理。父子表面分别裁切，缩放截图不会改变光圈的屏幕半径。

- 遮罩覆盖两倍屏宽和两倍屏高，每轴按约四分之一的逻辑分辨率采样。利用径向对称性，只计算一个象限。光圈位于遮罩中心，Viewport 从中选取一屏内容，子表面不会伸到相邻显示器。
- 打开和关闭各用 150 毫秒。遮罩从透明过渡到 75% 不透明，光圈边缘在半径内外各 20 个逻辑像素之间平滑渐变。Ctrl 加滚轮调节目标半径并在 150 毫秒内过渡。
- 遮罩在尺寸、半径或透明度改变时重建。单纯移动鼠标只更新裁切位置。关闭动画结束后解绑并销毁遮罩缓冲区。F 沿用物理键码，Ctrl 使用标准 XKB Control 修饰位。按空格保存或释放光圈中心的屏幕坐标，重新开启聚光灯时恢复跟随鼠标。

## 标注

[annotations.rs](../src/annotations.rs) 保存当前笔迹预览和已完成的笔迹。按下右键时停止视图运动，按 A、D、R、C 或 Shift+C 选择箭头、直线、矩形、椭圆或正圆，默认使用画笔。绘制期间暂停平移和缩放。画笔记录沿途的点，其他形状只保留起点和最新终点。正圆的直径取逻辑宽高中的较大值。释放右键后将有效笔迹加入历史。u 和 Ctrl+Z 优先取消预览，否则撤销最后一笔。Ctrl+R 重做，完成新的有效笔迹才清空重做记录。复位和鼠标离开只取消预览。退出时释放全部标注。

- `View::image_point` 将光标比例换算为整张截图上的位置，每轴取 `起点 + 光标比例 × span`。`View::screen_point` 反向计算当前视图中的逻辑像素位置。每次从原始坐标绘制，避免反复缩放累积误差。
- [overlay.rs](../src/overlay.rs) 管理标注、聚光灯和选区各自的同步子表面与缓冲区。标注位于截图上方、聚光灯遮罩下方。子表面都不接收输入，随父表面一起提交。
- 直线和箭头保留原始终点，Shift 改变时只更新预览的吸附状态。绘制时用逻辑像素判断方向，把终点投影到最近的水平线、垂直线或 45° 对角线上，避免宽屏的归一化坐标扭曲角度。释放右键后，吸附状态随笔迹一起保存。
- 为了绘制抗锯齿曲线、圆形端点和接缝，使用 tiny-skia 的路径描边功能。每笔在按下右键时记录颜色和宽度，只合并相邻且同色同宽的路径，以便重叠笔迹和导出的 PNG 保持一致。100% 对应 3 个逻辑像素，外加深色轮廓。25% 到 300% 的线宽与视图缩放无关，箭头长度随线宽平方根变化。笔迹或视图变化时，按物理分辨率绘制笔迹外接矩形与屏幕相交的区域。没有可见笔迹时解绑缓冲区。

## 快捷键面板和色板

[panel.rs](../src/panel.rs) 复用一个无输入区域的同步子表面，叠在选区上方。Shift 加物理斜杠键切换右侧帮助。数字键选色时在当前面板标出颜色，没有打开帮助时在底部短暂显示色板。按住调宽键时改用居中的线宽提示，松开后 800 毫秒恢复原面板。色板和线宽提示共用一个截止时间，用 rustix 的 poll 等待 Wayland 事件，避免静止时持续请求动画帧。导出流程不读取这些子表面。

命令行一次接受一个选项。只有 `--init-config` 写入配置，通过 `File::create_new` 避免覆盖已有文件。内置默认值、`--print-config` 和初始化命令共用[同一份 TOML 模板](../assets/config.example.toml)。

[bindings.rs](../src/bindings.rs) 在启动时用 toml 读取可选的 `[keybindings]`，将键名转换为 Linux evdev 键码。按下、释放、焦点恢复和面板共享同一组绑定。Ctrl 组合先于普通键处理，释放工具键时不依赖当前修饰键。只接受图集支持且能放入对应行的按键。配置无效时在标准错误中报告原因，整组回退到内置绑定。

帮助面板在同一页左对齐快捷键和英文说明，两列分别从第 23 和第 227 个逻辑像素开始。help.svg 包含静态文字、固定鼠标图标和带数字的色标。单元测试校验色标与画笔颜色一致。keys.svg 每行 56 × 22 逻辑像素，前 58 行从 0 开始按 evdev 键码索引，之后三行是中键、加号和斜杠。帮助面板显示复制动作的首个键盘键和全部中键操作。绘制时借用启动时确定的绑定，避免每帧复制快捷键列表。两张图片以两倍尺寸嵌入，panel.rs 从左到右组合键帽，绘制选色白圈和按键高亮。添加功能行时仍需安排文字和键帽坐标。运行时不依赖系统字体。修改 SVG 后，在项目根目录使用 librsvg 和 Iosevka（Medium 和 Bold） 重新生成对应 PNG。

```sh
rsvg-convert -z 2 assets/keys.svg -o assets/keys.png
rsvg-convert -z 2 assets/help.svg -o assets/help.png
rsvg-convert -z 2 assets/palette.svg -o assets/palette.png
rsvg-convert -z 2 assets/width.svg -o assets/width.png
rsvg-convert -z 2 assets/record.svg -o assets/record.png
```

调宽键优先接管滚轮和中键。Wayland 座席 v5 的 `axis_discrete` 给出滚轮格数，在对应的 `axis` 事件中只消费一次。连续滚动按每 10 个轴单位累计一格。中键将宽度恢复到配置的初始值。width.svg 下方的数字图集用于组合百分比，预览线条复用标注和导出的描边函数。

## 区域和复制

- [selection.rs](../src/selection.rs) 区分整屏、等待框选、拖动和已选区域。`--region` 或 S 进入等待状态，左键松开后恢复平移。选区用屏幕比例保存，和视图变换独立。[overlay.rs](../src/overlay.rs) 用 `preview_rect` 按逻辑尺寸绘制选区遮罩，导出时用 `completed_rect` 按物理尺寸分别舍入四条边。空选区、等待或拖动期间禁止复制。
- [export.rs](../src/export.rs) 从启动时保留的 memfd 读取原图，统一 8 位和 10 位 RGB/BGR 格式，按缓冲区变换、视口和裁剪位置映射到输出图像。复用笔迹路径和聚光灯透明度函数，最后转换为 RGBA 并用 tiny-skia 编码 PNG。导出不重新截屏，十字光标、选区边框和通知都不会进入图片。合成器的缩放滤镜和遮罩采样可能使显示与导出在边缘略有差异。
- `copy` 和 `copy_exit` 分别保存一组键盘键或中键操作，单字符串按单项列表处理。显式配置优先，未配置的复制动作只采用未占用的默认键。空列表、重复或冲突的显式配置会触发整组回退。
- 键盘和中键按下时都通过 `request_copy` 请求复制。中键按下时检查 Shift 状态，释放不重复触发。正在选区、绘制或按住 Ctrl 时忽略复制。默认按 E 或 Shift 加中键保留会话，按 Q 或中键在复制成功后退出。
- 通过标准输入把 PNG 交给 `wl-copy --type image/png`。Esc 不写剪贴板。通知独立运行，等待操作期间用匿名 memfd 保留当次 PNG，点击后通过标准输入交给 Swappy。通知失效不影响复制。Woom 不把图片写入磁盘，剪贴板管理器和外部编辑器各自管理收到的内容。

## 范围与验证

- 当前要求 wl_subcompositor、可用的 32 位 RGB/BGR 共享内存格式、带键盘的 Wayland 座席（wl_seat v5 或更高）、互不重叠的输出布局。没有旧版 screencopy、DMA-BUF 或 Portal 回退。冻结期间不会重新捕获。
- 本机 Hyprland 0.57.2 限时验证中，真实鼠标选中 HDMI-A-1，缓冲区与覆盖层均为 1920×1080。模拟内屏坐标选中 eDP-1，2880×1800 缓冲区映射到 1600×1000 逻辑尺寸。两次退出后覆盖层均已消失。另用临时验证版本在 HDMI-A-1 自动开启聚光灯，确认子表面创建、动画帧提交、移动时复用缓冲区和退出清理。实际桌面没有注入按键。
- [隔离测试](../tests/freeze.sh) 使用无头 Sway 和模拟的 hyprctl。两次分别选择 1.8 倍和 1 倍输出，移除背景后比较像素。虚拟鼠标在非中心标记处放大并拖动，检查缩放中、缩放后、静止松手和快速甩动后的标记中心，允许 1 个物理像素的误差。动画结束后检查帧请求计数停止增长。滚轮缩回和按 0 复位都要求画面与原图逐像素相同，还会用 F 和 Ctrl 加滚轮测试亮区、羽化带、暗区和调整半径后的亮度，确认关闭遮罩后恢复原来的缩放画面。最后发送 Esc 验证退出。该测试只验证共享的 Wayland 协议路径。
- 标注测试在两个虚拟输出上分别画折线、箭头和反向拖出的矩形，采样笔迹位置，并检查放大和平移后的落点。按 0 后与缩放前的标注画面逐像素比较，再连续三次按 Ctrl+Z，每次都和上一笔完成时的画面比较，最后恢复冻结原图。
- 区域测试在两个缩放比例下检查椭圆和正圆、撤销重做、锁定光圈和裁剪像素。分别用 E/Q 和两种中键操作在隔离剪贴板连续复制，核对通知次数，模拟通知操作与 Swappy，检查第一条通知仍持有第一张图，并验证未选区或复制失败时能取消退出。另在临时会话下用模拟通知服务触发真实 notify-send 和 Swappy，核对无标注的整屏导出和合成测试图一致。
- 用户已在 Hyprland 上试用标注和十字光标。Hyprland 自身的图层动画可能影响进入和退出的观感。

## 演示验证

使用无头 Sway、Pixman 和模拟的 `hyprctl cursorpos`，在两个虚拟输出上各启动 Release 版本 15 次。计时从脚本启动进程到检测到 Wayland 日志中的首次 `wl_keyboard.enter`。结果包含日志和约 5 毫秒间隔的轮询开销，无法据此推算真实显示器的首帧延迟。

| 物理分辨率 | 输出缩放 | 中位数 | 范围 |
| --- | --- | --- | --- |
| 1440 × 900 | 1.8 | 17 ms | 16–19 ms |
| 640 × 480 | 1 | 10 ms | 8–18 ms |

- 强制结束冻结进程后，目标屏与底层桌面逐像素一致。禁用再启用副屏时进程继续运行。禁用目标屏时合成器关闭图层，Woom 正常退出。恢复目标屏后可以再次启动，断开唯一的虚拟键盘时 Woom 报错退出。
- 另用临时程序加载 libobs 33.0.3 的 `linux-pipewire` 插件，通过隔离的 PipeWire 和 xdg-desktop-portal-wlr 采集整个 640 × 480 输出，开启光标采集。FFmpeg 以 30 fps 无损编码为 FFV1，共 449 帧。解码为 RGB 后，十字光标、缩放、聚光灯、画笔、箭头、矩形、逐笔撤销及退出后的桌面都能匹配同次测试的截图。该录制检查独立于双屏脚本。
- 未实测物理显示器插拔、屏幕旋转和真实 Hyprland 会话下的 OBS 界面及编码设置。

## 自动发布

[GitHub Actions](../.github/workflows/release.yml) 在 main 和版本标签上使用 Ubuntu 24.04、Rust 1.97.1 和 Cargo.lock 检查、测试并打包。main 仅保留 7 天的构建产物。只有匹配 Cargo 版本的 `v主版本.次版本.修订号` 标签才会启动具有发布权限的任务，校验压缩包后创建 GitHub Release。

发布前同步修改 Cargo.toml 和 Cargo.lock，在本机运行 README 的隔离双屏测试。可把发布说明写入 `docs/releases/vX.Y.Z.md`，缺省时由 GitHub 生成。推送 main 并确认构建通过，再对同一提交执行以下命令。

```sh
version=$(cargo metadata --no-deps --locked --format-version 1 | jq -er '.packages[0].version')
git tag -a "v$version" -m "Woom v$version"
git push origin "refs/tags/v$version"
```
