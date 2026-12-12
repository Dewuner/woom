# Woom

Woom 是为 Hyprland 做的 Rust 桌面演示工具。启动后会定格鼠标所在显示器的画面，你可以放大代码、拖动查看细节，或用聚光灯指出正在讲解的位置。另一块屏幕仍会刷新。

## 运行

在 Hyprland 会话中打开终端。需要支持 Rust 2024 的工具链，且 `hyprctl` 在 PATH 中。

```sh
cargo build --release --locked
./target/release/woom
```

| 操作 | 效果 |
| --- | --- |
| 滚轮向上 / 向下 | 围绕鼠标平滑缩放，范围为 1 至 16 倍 |
| 按住左键拖动 | 放大后画面跟随鼠标移动，快速松手可让画面滑行 |
| `F` | 开关跟随鼠标的聚光灯 |
| `Ctrl` + 滚轮 | 聚光灯开启时，上滚扩大光圈，下滚缩小光圈 |
| 主键区 `0` | 复位缩放和平移，保留聚光灯设置 |
| `Esc` | 退出并返回实时桌面 |

聚光灯初始半径为 180 个逻辑像素，最小为 40，最大为屏幕短边的 80%。直接滚动仍会缩放画面，光圈大小保持不变。

想精确停在某行代码上，可以先停一下再松开左键。滑行途中再按左键可立即停住，反向滚动也会打断之前的缩放。

缩小时如果视图会越过截图边界，Woom 会把视图移回边界内，鼠标指向的内容可能随之移动。

可以先在浏览器播放一段视频，然后把鼠标放在视频所在屏幕上再启动 Woom。画面会停在启动那一刻，声音和底层应用继续运行。按 Esc 后能看到视频已经向前播放。

覆盖层获得键盘焦点，失去焦点时也会退出。Woom 只在内存中保留这一帧，不生成截图文件，不常驻。若需限制第一次试运行的时长，可用 `timeout 5s ./target/release/woom`。

## 可选快捷键

如果使用 Hyprland Lua 配置，可以将下面的路径换成编译后的绝对路径。项目不会自行写入配置。

```lua
hl.bind("SUPER + Z", hl.dsp.exec_cmd("/absolute/path/to/woom/target/release/woom"))
```

## 测试

```sh
cargo fmt --check
cargo check --locked
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

构建 Release 后，运行 `bash tests/freeze.sh` 可做双屏集成测试。该测试需要 Sway、swaybg、grim、wtype、jq、ImageMagick 7 和 dbus-run-session，日常运行 Woom 无需这些软件。脚本启动隔离的无头 Wayland 会话，模拟两组 Hyprland 鼠标坐标，用虚拟鼠标滚动和拖动，检查缩放过程中的锚点、拖动和滑行距离、聚光灯亮度及半径、静止时的帧请求、复位后的像素及 Esc 退出。`cargo test` 默认跳过的虚拟鼠标测试由该脚本启动。

支持范围、协议要求和验证记录见[架构说明](docs/architecture.md)。
