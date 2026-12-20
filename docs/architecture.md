# 单帧冻结和视图控制

## 参考实现

[Tsoding Boomer](https://github.com/tsoding/boomer/blob/master/src/screenshot.nim) 使用 X11 取得画面，[导航代码](https://github.com/tsoding/boomer/blob/master/src/navigation.nim) 在缩放前后校正鼠标指向的内容。[Woomer](https://github.com/coffeeispower/woomer/blob/main/src/main.rs) 在创建 Raylib 窗口前通过 libwayshot 截图，捕获输出与展示屏幕可以分别选择。Woom 复用同一个 Wayland 输出对象完成捕获和展示，避免多屏顺序不一致。

## 一次运行

1. [output.rs](../src/output.rs) 通过 [xdg-output v3](https://wayland.app/protocols/xdg-output-unstable-v1) 收集每个屏幕的逻辑位置和宽高。读取一次 `hyprctl cursorpos`，按左闭右开、上闭下开的矩形选屏。坐标已在同一空间，不再乘缩放系数。找不到输出时直接报错。
2. [capture.rs](../src/capture.rs) 用 [ext-image-capture-source](https://wayland.app/protocols/ext-image-capture-source-v1) 和 [ext-image-copy-capture](https://wayland.app/protocols/ext-image-copy-capture-v1) 创建不含鼠标的捕获会话。等候尺寸和格式协商结束后，按物理尺寸创建匿名 memfd 和 wl_shm 缓冲区。首帧声明整屏损伤，收到 ready 后销毁捕获帧和会话。
3. [main.rs](../src/main.rs) 在同一输出创建 [Layer Shell](https://wayland.app/protocols/wlr-layer-shell-unstable-v1) 的 overlay，四边锚定，独占区域为 -1，以覆盖面板。先空提交，确认 configure 后复用截图缓冲区，应用捕获变换，用 [viewporter](https://wayland.app/protocols/viewporter) 指定逻辑显示尺寸。仅在用户复制时编码 PNG。
4. 申请独占键盘焦点。按下物理 Esc 时先关闭帮助，帮助未打开时退出。合成器关闭图层时直接退出。副屏重连可能在同一批事件中触发键盘离开和重新进入，因此分发完这批事件后才判断是否失去焦点。重新进入时按键盘提供的按键列表恢复 A、D、R 和 C 的状态。无键盘时拒绝开始，运行中丢失键盘时报错退出。连接断开后，合成器回收图层。

## 缩放和平移

[view.rs](../src/view.rs) 把可见矩形表示为整张图的比例。左右和上下采用相同的可见比例 `span`，因此放大倍数为 `1 / span`。Wayland 给出的鼠标坐标相对覆盖层左上角，分别除以图层的逻辑宽高即可定位，无需再乘显示器缩放系数。

- 滚轮每向上滚动 10 个轴距离单位放大 1.25 倍，连续输入按距离换算。范围限制在 1 至 16 倍。
- 对单轴光标比例 `p`，缩放前后的图像坐标应保持一致。因此新起点等于 `旧起点 + p × (旧 span − 新 span)`。拖动画面时，起点减去鼠标移动比例乘以 `span`。
- 两轴起点限制在 `[0, 1 − span]`。缩小时若保持锚点会露出空白，优先保证整个视图位于截图内。
- 将归一化矩形乘以变换后的截图像素尺寸传给 `wp_viewport.set_source`，目标尺寸保持为图层逻辑尺寸。该路径复用同一缓冲区，未引入额外渲染框架。

## 动画与输入

[Crosshair](../src/overlay.rs) 在截图后创建独立的 28×28 逻辑像素光标。每次收到 `wl_pointer.enter`，用该事件的序列号调用 `set_cursor`，把热点固定在光标中心。合成器负责移动光标，鼠标停着时也能在进入画面后直接定位。冻结图像中不包含光标，移动时复用同一个缓冲区。切换颜色或按 Tab 循环切换十字、圆点、圆环、十字圆环时，向同一光标表面提交新缓冲区，指针静止时也能更新。

[Camera](../src/view.rs) 在空闲、拖动、缩放和惯性滑行之间切换。[事件循环](../src/main.rs) 通过 `wl_surface.frame` 请求下一帧，同时最多等待一个回调。用单调时钟计算三次缓出进度，帧间隔变化时沿用同一条时间曲线。画面和光圈都静止后停止请求帧。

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
- 为了绘制抗锯齿曲线、圆形端点和接缝，使用 tiny-skia 的路径描边功能。每笔在按下右键时记录颜色，按绘制顺序只合并相邻的同色路径，以便重叠笔迹和导出的 PNG 保持一致。线条保持 3 个逻辑像素宽，外加深色轮廓。笔迹或视图变化时，按物理分辨率绘制笔迹外接矩形与屏幕相交的区域。没有可见笔迹时解绑缓冲区。

## 快捷键面板和色板

[panel.rs](../src/panel.rs) 复用一个无输入区域的同步子表面，叠在选区上方。Shift 加物理斜杠键切换右侧帮助。数字键选色时在当前面板标出颜色，没有打开帮助时在底部短暂显示色板。等待 1.2 秒超时期间用 rustix 的 poll 等待 Wayland 事件，避免静止时持续请求动画帧。导出流程不读取这些子表面。

命令行一次接受一个选项。帮助、版本和配置命令在连接 Wayland 之前返回，只有 `--init-config` 写入配置，通过 `File::create_new` 避免覆盖已有文件。内置默认值、`--print-config` 和初始化命令共用[同一份 TOML 模板](../assets/config.example.toml)。

[bindings.rs](../src/bindings.rs) 在启动时用 toml 读取可选的 `[keybindings]`，将键名转换为 Linux evdev 键码。按下、释放、焦点恢复和面板共享同一组绑定。Ctrl 组合先于普通键处理，释放工具键时不依赖当前修饰键。只接受图集支持且能放入对应行的按键。配置无效时在标准错误中报告原因，整组回退到内置绑定。

帮助面板的静态文字和鼠标图标保留在 help.svg。keys.svg 每行一个 56 × 22 逻辑像素的键帽，行号从 0 开始，对应 evdev 键码。两张图片以两倍尺寸嵌入，panel.rs 按绑定组合键帽、绘制色标和高亮。添加功能行时仍需安排文字和键帽坐标。运行时不依赖系统字体。修改 SVG 后，在项目根目录使用 librsvg 和 Iosevka（Medium 和 Bold） 重新生成对应 PNG。

```sh
rsvg-convert -z 2 assets/keys.svg -o assets/keys.png
rsvg-convert -z 2 assets/help.svg -o assets/help.png
rsvg-convert -z 2 assets/palette.svg -o assets/palette.png
```

## 区域和复制

- [selection.rs](../src/selection.rs) 区分整屏、等待框选、拖动和已选区域。`--region` 或 S 进入等待状态，左键松开后恢复平移。选区用屏幕比例保存，和视图变换独立。显示时按逻辑尺寸绘制最上层遮罩，导出时按物理尺寸分别舍入四条边。空选区、等待或拖动期间禁止复制。
- [export.rs](../src/export.rs) 从启动时保留的 memfd 读取原图，统一 8 位和 10 位 RGB/BGR 格式，按缓冲区变换、视口和裁剪位置映射到输出图像。复用笔迹路径和聚光灯透明度函数，最后转换为 RGBA 并用 tiny-skia 编码 PNG。导出不重新截屏，十字光标、选区边框和通知都不会进入图片。合成器的缩放滤镜和遮罩采样可能使显示与导出在边缘略有差异。
- 通过标准输入把 PNG 交给 `wl-copy --type image/png`。y 保留会话，Enter 只在成功后退出，Esc 不写剪贴板。通知独立运行，等待操作期间用匿名 memfd 保留当次 PNG，点击后通过标准输入交给 Swappy。通知失效不影响复制。Woom 不把图片写入磁盘，剪贴板管理器和外部编辑器各自管理收到的内容。

## 范围与验证

- 当前要求 wl_subcompositor、可用的 32 位 RGB/BGR 共享内存格式、带键盘的 Wayland 座席（wl_seat v5 或更高）、互不重叠的输出布局。没有旧版 screencopy、DMA-BUF 或 Portal 回退。冻结期间不会重新捕获。
- 本机 Hyprland 0.57.2 限时验证中，真实鼠标选中 HDMI-A-1，缓冲区与覆盖层均为 1920×1080。模拟内屏坐标选中 eDP-1，2880×1800 缓冲区映射到 1600×1000 逻辑尺寸。两次退出后覆盖层均已消失。另用临时验证版本在 HDMI-A-1 自动开启聚光灯，确认子表面创建、动画帧提交、移动时复用缓冲区和退出清理。实际桌面没有注入按键。
- [隔离测试](../tests/freeze.sh) 使用无头 Sway 和模拟的 hyprctl。两次分别选择 1.8 倍和 1 倍输出，移除背景后比较像素。虚拟鼠标在非中心标记处放大并拖动，检查缩放中、缩放后、静止松手和快速甩动后的标记中心，允许 1 个物理像素的误差。动画结束后检查帧请求计数停止增长。滚轮缩回和按 0 复位都要求画面与原图逐像素相同，还会用 F 和 Ctrl 加滚轮测试亮区、羽化带、暗区和调整半径后的亮度，确认关闭遮罩后恢复原来的缩放画面。最后发送 Esc 验证退出。该测试只验证共享的 Wayland 协议路径。
- 标注测试在两个虚拟输出上分别画折线、箭头和反向拖出的矩形，采样笔迹位置，并检查放大和平移后的落点。按 0 后与缩放前的标注画面逐像素比较，再连续三次按 Ctrl+Z，每次都和上一笔完成时的画面比较，最后恢复冻结原图。
- 区域测试在两个缩放比例下检查椭圆和正圆、撤销重做、锁定光圈和裁剪像素。用真实的隔离剪贴板连续复制，模拟通知操作与 Swappy，检查第一条通知仍持有第一张图，并验证未选区或复制失败时能取消退出。另在临时会话下用模拟通知服务触发真实 notify-send 和 Swappy，核对无标注的整屏导出和合成测试图一致。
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
