# 单帧冻结和视图控制

## 参考实现

[Tsoding Boomer](https://github.com/tsoding/boomer/blob/master/src/screenshot.nim) 使用 X11 取得画面，[导航代码](https://github.com/tsoding/boomer/blob/master/src/navigation.nim) 在缩放前后校正鼠标指向的内容。[Woomer](https://github.com/coffeeispower/woomer/blob/main/src/main.rs) 在创建 Raylib 窗口前通过 libwayshot 截图，捕获输出与展示屏幕可以分别选择。Woom 复用同一个 Wayland 输出对象完成捕获和展示，避免多屏顺序不一致。

## 一次运行

1. [output.rs](../src/output.rs) 通过 [xdg-output v3](https://wayland.app/protocols/xdg-output-unstable-v1) 收集每个屏幕的逻辑位置和宽高。读取一次 `hyprctl cursorpos`，按左闭右开、上闭下开的矩形选屏。坐标已在同一空间，不再乘缩放系数。找不到输出时直接报错。
2. [capture.rs](../src/capture.rs) 用 [ext-image-capture-source](https://wayland.app/protocols/ext-image-capture-source-v1) 和 [ext-image-copy-capture](https://wayland.app/protocols/ext-image-copy-capture-v1) 创建不含鼠标的捕获会话。等候尺寸和格式协商结束后，按物理尺寸创建匿名 memfd 和 wl_shm 缓冲区。首帧声明整屏损伤，收到 ready 后销毁捕获帧和会话。
3. [main.rs](../src/main.rs) 在同一输出创建 [Layer Shell](https://wayland.app/protocols/wlr-layer-shell-unstable-v1) 的 overlay，四边锚定，独占区域为 -1，以覆盖面板。先空提交，确认 configure 后复用截图缓冲区，应用捕获变换，用 [viewporter](https://wayland.app/protocols/viewporter) 指定逻辑显示尺寸。没有逐帧轮询或图片编解码。
4. 申请独占键盘焦点。收到物理 Esc 按下、焦点离开或合成器关闭图层时退出。无键盘时拒绝开始，运行中丢失键盘时报错退出。连接断开后，合成器回收图层。

## 缩放和平移

[view.rs](../src/view.rs) 把可见矩形表示为整张图的比例。左右和上下采用相同的可见比例 `span`，因此放大倍数为 `1 / span`。Wayland 给出的鼠标坐标相对覆盖层左上角，分别除以图层的逻辑宽高即可定位，无需再乘显示器缩放系数。

- 滚轮每向上滚动 10 个轴距离单位放大 1.25 倍，连续输入按距离换算。范围限制在 1 至 16 倍。
- 对单轴光标比例 `p`，缩放前后的图像坐标应保持一致。因此新起点等于 `旧起点 + p × (旧 span − 新 span)`。拖动画面时，起点减去鼠标移动比例乘以 `span`。
- 两轴起点限制在 `[0, 1 − span]`。缩小时若保持锚点会露出空白，优先保证整个视图位于截图内。
- 将归一化矩形乘以变换后的截图像素尺寸传给 `wp_viewport.set_source`，目标尺寸保持为图层逻辑尺寸。该路径复用同一缓冲区，未引入额外渲染框架。

## 动画与输入

[Camera](../src/view.rs) 在空闲、拖动、缩放和惯性滑行之间切换。[事件循环](../src/main.rs) 通过 `wl_surface.frame` 请求下一帧，同时最多等待一个回调。用单调时钟计算三次缓出进度，帧间隔变化时沿用同一条时间曲线。画面和光圈都静止后停止请求帧。

- 缩放用时 170 毫秒。连续同向滚动累积目标倍率，反向时从当前比例重新计算。每一帧都以滚动时的鼠标位置校正视图。
- 左键按下时立即中断动画。拖动直接更新画面，只有松手速度经过平滑处理。用 Wayland 的毫秒时间戳估计速度，反向移动时丢弃该轴的旧速度。停留至少 80 毫秒再松手就不会滑行。
- 快速松手后最多滑行 300 毫秒。初速度有上限，避免单次急甩滑得过远。按主键区 0 会清空动画和拖动状态并立即复位。

## 聚光灯

[spotlight.rs](../src/spotlight.rs) 使用同步的 `wl_subsurface` 叠加黑色 ARGB 遮罩。子表面的输入区域为空，鼠标事件由截图所在的父表面处理。父子表面分别裁切，缩放截图不会改变光圈的屏幕半径。

- 遮罩覆盖两倍屏宽和两倍屏高，每轴按约四分之一的逻辑分辨率采样。利用径向对称性，只计算一个象限。光圈位于遮罩中心，Viewport 从中选取一屏内容，子表面不会伸到相邻显示器。
- 打开和关闭各用 150 毫秒。遮罩从透明过渡到 75% 不透明，光圈边缘在半径内外各 20 个逻辑像素之间平滑渐变。Ctrl 加滚轮调节目标半径并在 150 毫秒内过渡。
- 遮罩在尺寸、半径或透明度改变时重建。单纯移动鼠标只更新裁切位置。关闭动画结束后解绑并销毁遮罩缓冲区。F 沿用物理键码，Ctrl 使用标准 XKB Control 修饰位。

## 范围与验证

- 当前要求 wl_subcompositor、可用的 32 位 RGB/BGR 共享内存格式、带键盘的 Wayland 座席（wl_seat v5 或更高）、互不重叠的输出布局。没有旧版 screencopy、DMA-BUF 或 Portal 回退。冻结期间不会重新捕获。
- 本机 Hyprland 0.57.2 限时验证中，真实鼠标选中 HDMI-A-1，缓冲区与覆盖层均为 1920×1080。模拟内屏坐标选中 eDP-1，2880×1800 缓冲区映射到 1600×1000 逻辑尺寸。两次退出后覆盖层均已消失。另用临时验证版本在 HDMI-A-1 自动开启聚光灯，确认子表面创建、动画帧提交、移动时复用缓冲区和退出清理。实际桌面没有注入按键。
- [隔离测试](../tests/freeze.sh) 使用无头 Sway 和模拟的 hyprctl。两次分别选择 1.8 倍和 1 倍输出，移除背景后比较像素。虚拟鼠标在非中心标记处放大并拖动，检查缩放中、缩放后、静止松手和快速甩动后的标记中心，允许 1 个物理像素的误差。动画结束后检查帧请求计数停止增长。滚轮缩回和按 0 复位都要求画面与原图逐像素相同，还会用 F 和 Ctrl 加滚轮测试亮区、羽化带、暗区和调整半径后的亮度，确认关闭遮罩后恢复原来的缩放画面。最后发送 Esc 验证退出。该测试只验证共享的 Wayland 协议路径。
- 尚未验证 OBS 录制、热插拔和屏幕旋转。Hyprland 自身的图层动画可能影响进入和退出的观感。
