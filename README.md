<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/woom-wordmark.svg">
    <img src="assets/woom-wordmark-light.svg" alt="Woom" width="264">
  </picture>
</h1>

**Woom 是一款为 Hyprland 设计的轻量级桌面演示、截图标注和即时录屏工具。** 冻结画面，放大一行代码，圈出重点，复制截图。需要展示操作过程时，可以[录制选区或单块显示器](#录屏)，保存后直接复制视频文件。

![在 Neovim 中放大 Rust 代码，用聚光灯和箭头标出数字 25，再框选并复制截图](docs/woom.gif)

左手按 `S`，右手用鼠标左键拖出选区。按 `Q` 复制并退出，或按 `E` 复制后继续标注。

*两段演示使用下方的 [Hyprland 快捷键](#hyprland-快捷键)，右下角的按键提示为后期添加。*

## 快速开始

在 Linux 的 Hyprland 会话中，确认能运行 `hyprctl`。使用支持 Rust 2024 的工具链，在项目目录执行以下命令。

```sh
cargo install --path . --locked
woom
```

| 想做什么 | 怎么开始 | 怎么结束 |
| --- | --- | --- |
| 演示代码 | 运行 `woom`，滚轮放大，右键画线 | `Esc` 返回桌面 |
| 截图标注 | 运行 `woom --region`，左键框选，松手后标注 | `Q` 或单击中键复制并退出 |
| 区域录屏 | 运行 `woom --record`，左键框选，松手后开始录制 | 任一录屏命令都能停止并保存 |
| 全屏录制 | 运行 `woom --record-full`，直接录制鼠标所在的显示器 | 任一录屏命令都能停止并保存 |
| 演示中途截图 | 按 `S` 框选，或直接复制当前整屏视图 | `E` 复制后继续，`Q` 复制后退出 |

按 `?` 查看当前快捷键。想改键时，先运行 `woom --init-config` 生成[带注释的配置文件](#自定义快捷键)。

复制 PNG 需要 `wl-clipboard` 提供的 `wl-copy`。只用放大镜和标注时可以跳过这个依赖。

<details>
<summary>试运行、预编译包和卸载</summary>

不安装也可以直接从源码运行。

```sh
cargo build --release --locked
./target/release/woom
```

可从 [GitHub Releases](https://github.com/Dewuner/woom/releases/latest) 下载文件名包含 `x86_64-unknown-linux-gnu` 的预编译包和 `SHA256SUMS`。在下载目录执行 `sha256sum --ignore-missing -c SHA256SUMS`，确认对应压缩包校验通过后解压，进入目录运行 `./woom` 或 `./woom --region`。

Cargo 默认安装到 `~/.cargo/bin/woom`。更新时在新版源码目录重新执行安装命令。卸载前移除对应的快捷键，再运行 `cargo uninstall woom`。

</details>

## 应用菜单和图标

通过 Cargo 安装后，可在项目目录运行以下命令，将 Woom 加入当前用户的应用菜单。支持桌面操作的启动器还会提供「区域截图」入口。

```sh
data="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$data/icons" "$data/applications"
cp -R assets/icons/hicolor "$data/icons/"
sed "s|^Exec=woom|Exec=$(command -v woom)|" assets/woom.desktop > "$data/applications/woom.desktop"
```

## Hyprland 快捷键

Woom 按需启动，不常驻。下面是可选的 Hyprland Lua 配置，使用前请确认按键空闲，安装路径正确。

```lua
local woom = os.getenv("HOME") .. "/.cargo/bin/woom"
hl.bind("SUPER + Z", hl.dsp.exec_cmd(woom))
hl.bind("SUPER + SHIFT + Z", hl.dsp.exec_cmd(woom .. " --region"))
hl.bind("SUPER + R", hl.dsp.exec_cmd(woom .. " --record"))
hl.bind("SUPER + SHIFT + R", hl.dsp.exec_cmd(woom .. " --record-full"))
```

把鼠标移到要演示的显示器，按 `Super+Z` 开始演示，或按 `Super+Shift+Z` 直接框选。

## 录屏

录屏需要 [wl-screenrec](https://github.com/rosalyntg/wl-screenrec)（已测试 0.3.3）和支持硬件编码的 GPU。采集后端由 wl-screenrec 自动选择。桌面通知使用 `notify-send`。

- **区域录屏** 按 `Super+R` 冻结鼠标所在的屏幕。左键框选，松手后开始录制实时画面。松手前按 `Esc` 可取消。
- **全屏录制** 按 `Super+Shift+R` 直接录制鼠标所在的单块显示器。鼠标移到其他屏幕时，录制目标保持不变。为避免遮挡视频，全屏时不显示角标和计时器。
- **停止并保存** 录制中按上面任一组快捷键即可停止。默认自动创建 `~/Videos/woom/`，以本地日期和时间命名 MP4，可在配置文件的 `[recording]` 中自定义。开始时不弹通知，保存完成或出错后才通知。

![按 Super+R 框选 Neovim 中的代码，录下编辑过程，再按 Super+R 停止并收到保存通知](docs/recording.gif)

开始写入 MP4 后，选区外默认会出现红色角标和计时器。它们和录制结束后的保存通知都不会出现在视频里。

保存后约 10 秒内可在通知中选择以下操作。需要 `timeout`、支持 `-A` 的 `notify-send` 和支持操作按钮的通知服务。

- **Copy** 用 `wl-copy` 复制这段视频的文件引用（`text/uri-list`），可粘贴到支持文件粘贴的应用。默认关闭或忽略通知会保留原剪贴板。粘贴前请保留原文件。
- **Reveal** 或点击通知正文，在文件管理器中定位视频。默认用 `gdbus` 请求桌面文件管理器选中文件，失败时尝试用 `xdg-open` 打开所在目录。使用 Elio 时，可在 `[recording]` 下添加 `reveal_command = ["kitty", "elio", "{file}"]`。

录制期间可以正常操作桌面，也可以用 `Super+Z` 演示。范围内的鼠标、标注和其他应用的弹窗都会被录入。当前只录画面，不录音。默认帧率上限为 60 fps，目标码率为 40 Mbps，可在[录制参数配置](#录制参数配置)中调整。

实际帧率随画面变化。在只交付变化帧的采集环境中，视频末尾的静止时间可能缩短。如果最后一页需要停留几秒，可以在停止前让录制区域内的内容变化一次。

可在 `[recording.hud]` 中分别关闭角标和计时器。鼠标可以穿透提示层。计时器优先放在上方，空间不足时依次尝试下方、右侧、左侧。贴边的角标会裁掉，选区外放不下计时器时会隐藏它。框选整屏或两个开关都关闭时不创建提示层。

在终端前台运行 `woom --record` 或 `woom --record-full` 时，按 `Ctrl+C` 即可停止并等待保存。另开终端运行 `woom --status` 可查询状态，例如 `{"state":"recording","elapsed":12}`，其中 `elapsed` 是已录秒数。查询不会启动或停止录制。

后台启动时，请保持启动录制的终端打开。停止命令只控制当前 Wayland 会话中由 Woom 启动的录制。

| Shell | 后台启动 | 停止并保存 |
| --- | --- | --- |
| Nushell | `job spawn { woom --record }` | `woom --record` |
| Bash / Zsh | `woom --record &` | `woom --record` |

## 操作速查

按 **`?`（`Shift+/`）** 打开右侧快捷键面板。左列显示按键和鼠标操作，右列说明功能。可以边看边画，再按 `?` 或 `Esc` 收起面板。面板关闭时，`Esc` 退出 Woom。

鼠标图标的亮色区域表示左键、右键或滚轮。复制行的滚轮图标表示按下中键，`/` 表示任选一种操作，`+` 表示同时按住，`→` 表示按顺序操作。绘图工具和聚光灯状态会在键帽上高亮，当前颜色在 **Color** 行以白圈标出。

| 按键 | 效果 |
| --- | --- |
| 主键区 `1` 到 `6` | 依次选择红、黄、绿、蓝、紫、白，默认红色 |
| `Tab` | 循环切换十字、圆点、圆环、十字圆环 |

换色后，底部色板显示约 1.2 秒。帮助打开时直接在面板中标出当前颜色。光标跟随选色，正在画的笔迹保持落笔时的颜色，下一笔才使用新颜色。撤销、重做和导出都保留每笔的颜色。颜色和光标样式只在本次运行中生效。

光标的中心就是落笔点。画形状时先按住对应的键，再用右键拖动。松开右键完成这一笔，松开工具键就能继续自由画线。

| 缩放与聚光灯 | 效果 |
| --- | --- |
| 滚轮 | 围绕鼠标缩放，范围为 1 至 16 倍 |
| 左键拖动 | 平移放大的画面，快速松手可滑行，再按左键停住 |
| 主键区 `0` | 复位视图，保留已完成的标注和聚光灯设置 |
| `F` | 开关聚光灯 |
| 空格 | 锁定光圈位置，再按恢复跟随鼠标 |
| `Ctrl` + 滚轮 | 调整光圈半径 |

| 绘制与修改 | 效果 |
| --- | --- |
| 按住 `W` + 滚轮 | 向上加粗，向下变细，每格 25 个百分点，范围 25% 到 300% |
| 按住 `W` + 单击中键 | 恢复配置的初始线宽，默认 100%，不会复制或退出 |
| 右键拖动 | 自由画线 |
| `A` + 右键拖动 | 画箭头 |
| `D` + 右键拖动 | 画直线 |
| 画直线或箭头时按住 `Shift` | 方向吸附到最接近的 45° 倍数，松开 `Shift` 恢复自由角度 |
| `R` + 右键拖动 | 画矩形 |
| `C` + 右键拖动 | 画椭圆 |
| `Shift+C` + 右键拖动 | 画正圆 |
| `u` 或 `Ctrl+Z` | 撤销上一笔，绘制中按下则取消当前笔迹 |
| `Ctrl+R` | 重做，画完新的一笔后清空重做记录 |

按住 `W` 时，屏幕中央显示当前百分比、所选颜色的实际线条和刻度条。松开后滚轮立即恢复缩放，提示约 800 毫秒后消失，开始画下一笔时会提前收起。已有笔迹和正在绘制的笔迹保持落笔时的宽度，提示不会出现在复制的图片里。

给代码画水平下划线时，按住 `D`，从起点按住右键向右拖动，再按住 `Shift`。先松开右键就能保留吸附结果。也可以一开始就按住 `Shift+D`。直线、角度吸附和键帽面板从 v0.4.0 起提供。

### 截图与保存

- **框选**　按 `S` 后左键拖出选区。松手后选框固定，可以缩放、平移框内的内容，或再按 `S` 重选。框选完成前复制键无效。
- **复制并继续**　按 `E` 或按住 `Shift` 单击鼠标中键。
- **复制并退出**　按 `Q` 或单击鼠标中键。复制成功后才退出，失败时可重试。画线或绘制形状时请先松开右键。按 `Esc` 退出会保留剪贴板已有的内容。
- **另存**　安装 `notify-send`（libnotify）、`timeout` 和 Swappy，使用支持操作按钮的通知服务。复制后约 10 秒内点击「打开 Swappy」即可继续编辑或保存。连续复制时，每条通知打开它对应的图片。

导出的 PNG 按屏幕物理像素生成，保留当前缩放、标注和聚光灯效果，去掉光标、选区边框、色板和帮助面板。Woom 不自动保存文件。剪贴板管理器可能保留图片历史。

<details>
<summary>演示和 OBS 录制提示</summary>

- Woom 只捕获启动时的一帧。底层应用和声音继续运行，按 `Esc` 即可回到实时画面。覆盖层失去键盘焦点或被合成器关闭时也会退出。第一次试用可以运行 `timeout 5s woom`。
- 要精确停在一行代码上，拖动后稍停再松手。缩小到画面边缘时，Woom 会调整视图以免露出空白。
- 标注跟随内容移动和缩放，线宽保持不变。聚光灯初始半径为 180 个逻辑像素，可在 40 个逻辑像素和屏幕短边的 80% 之间调整。
- 在 OBS 里使用 PipeWire 整屏采集，选中要演示的显示器并开启鼠标光标采集。先试录几秒，确认回放中能看见十字光标、聚光灯和标注。

</details>

## 自定义快捷键

从 v0.5.0 起，可在终端运行 `woom --init-config` 创建[带注释的默认配置](assets/config.example.toml)。命令会显示文件路径，已有文件不会被覆盖。直接启动 Woom 不会创建配置文件。

默认路径为 `~/.config/woom/config.toml`。设置了绝对路径的 `XDG_CONFIG_HOME` 时，使用 `$XDG_CONFIG_HOME/woom/config.toml`。

| 命令 | 用途 |
|---|---|
| `woom --help` 或 `woom -h` | 查看用法和配置文件路径 |
| `woom --version` 或 `woom -V` | 确认当前运行的版本 |
| `woom --print-config` | 在终端查看完整默认配置，不写文件 |
| `woom --check-config` | 校验整份配置文件，无需 Wayland 或录屏后端，出错时返回非零并指出行列与修复建议 |

`woom --help` 和 `woom --check-config` 在交互终端中高亮显示重点信息。设置 `NO_COLOR=1` 或把输出重定向到管道/文件时保持纯文本。`--print-config` 始终输出纯 TOML。

### 录制参数配置

从 v0.8.0 起可以自定义录制参数。升级后原有配置继续生效，缺省项沿用默认值。需要调整时，在 `~/.config/woom/config.toml` 中添加或修改 `[recording]` 和 `[recording.hud]`。运行 `woom --print-config` 可查看带注释的完整模板。

每次开始新录制时读取一次配置。录制过程中修改、删除或写坏配置文件，不影响当前正在进行的录制、状态查询、停止与保存；改动会在下一轮录制生效。如果 `[recording]` 字段有误但整份 TOML 语法有效且顶层无未知分区，冻结、截图和自定义快捷键仍照常工作；反之，快捷键或绘制字段有误时也不影响录屏启动。

| 配置项 | 默认值 | 合法取值与说明 |
| --- | --- | --- |
| `recording.directory` | `"~/Videos/woom"` | 支持绝对路径、`"~"` 或以 `"~/"` 开头的路径。`~//Videos` 和 `~/Videos` 指向同一目录。不展开 Shell 变量或 `~user`。确定录制目标后才创建目录 |
| `recording.filename` | `"{date}_{time}"` | 不含 `.mp4` 扩展名的单个文件名。支持 `{date}`（`2026-12-22`）、`{time}`（`15-30-00`）、`{mode}`（`region` 或 `full`），同一次本地时间生成，重名自动追加 `-1`、`-2` 不覆盖 |
| `recording.max_fps` | `60` | 整数 `1–240`。这是帧率上限；由于后端按需采集，静态画面实际帧率会低于上限 |
| `recording.codec` | `"auto"` | 严格小写：`"auto"`、`"h264"`、`"hevc"`、`"av1"`。`auto` 交由后端选择；`h264` 映射为后端的 `avc`，兼容性最广；`hevc`/`av1` 体积更小但依赖 GPU 和驱动支持（MP4 容器暂不提供 `vp8`/`vp9`） |
| `recording.bitrate_mbps` | `40` | 整数 `1–500`（单位 Mbps，换算为 `Mbps × 125_000 B/s` 传给后端）。平均码率为 20 Mbps 时，每分钟视频约 150 MB。实际大小随画面变化和编码器而异 |
| `recording.capture_cursor` | `true` | 布尔值。设为 `false` 时关闭桌面指针采集（应用在画面中自行绘制的十字光标仍会被录入） |
| `recording.notify_on_save` | `true` | 布尔值。设为 `false` 仅关闭保存成功的桌面通知，前台终端的 `Saved` 提示和所有错误通知仍保留 |
| `recording.copy_on_save` | `false` | 设为 `true` 后保存成功即覆盖剪贴板，关闭保存通知时也生效 |
| `recording.reveal_command` | 未设置 | 可选字符串数组，首项为程序名或路径，后续参数中必须恰好有一个独立的 `"{file}"`。点击定位时替换为视频绝对路径，不展开 Shell 变量。`--check-config` 只检查格式 |
| `recording.hud.timer` | `true` | 布尔值。控制选区外计时器；空间不足或全屏录制时自动隐藏 |
| `recording.hud.corners` | `true` | 布尔值。控制选区外红角标；贴边裁剪，全屏录制时自动隐藏 |

下面是三组常用场景的**建议配置示例**（均为经验建议值，实际画质、体积与可用编码器因 GPU、分辨率和画面动态程度而异；修改后建议运行 `woom --check-config` 校验）：

```toml
# 代码演示（帧率够用、体积克制、便于按模式归档）
[recording]
filename = "Woom-{mode}-{date}_{time}"
max_fps = 30
codec = "h264"
bitrate_mbps = 16
```

```toml
# 流畅桌面（高帧率与较高码率，隐藏选区计时器）
[recording]
max_fps = 60
codec = "auto"
bitrate_mbps = 40

[recording.hud]
timer = false
corners = true
```

```toml
# 节省空间（需 GPU 与驱动支持 HEVC 或 AV1 硬件编码）
[recording]
max_fps = 30
codec = "hevc"
bitrate_mbps = 10
```

#### 排查录制错误

配置有误时，桌面通知只显示第一条错误，并提示运行 `woom --check-config` 查看完整列表。后端启动失败时，通知优先显示编码器报出的错误。需要查看后端日志时，在终端中运行 `woom --record` 或 `woom --record-full`。

- `filename` 里手填了 `.mp4`、包含 `/` 或 `\`、使用未配对 `{}` 或未知占位符（例如 `{DATE}`）：按提示去掉扩展名或改用 `{date}`、`{time}`、`{mode}`。
- `codec` 填了 `"avc"` 或大写 `"H264"`：Woom 统一使用小写 `"h264"`（内部自动传 `--codec avc`）。
- 顶层拼错分区名（例如 `[recoding]`）或遗漏 `[recording]` 表头：会触发顶层未知设置错误，防止参数被悄悄忽略。
- 所选编码器在当前 GPU/驱动下不可用，或保存目录不可写：会在启动录制时由桌面通知和终端报告实际错误，不发送保存成功通知，并清理空文件。

### 复制快捷键（v0.6.0 起）

`copy` 和 `copy_exit` 接受一个字符串或一组可任选的快捷键。下面是新版默认值。升级前已经写入文件的 `copy = "Y"` 和 `copy_exit = "Enter"` 仍然只绑定这两个键。要启用所有新操作，在现有 `[keybindings]` 下替换这两行即可。

```toml
copy = ["E", "Shift+MouseMiddle"]
copy_exit = ["Q", "MouseMiddle"]
```

`MouseMiddle` 表示单击中键，`Shift+MouseMiddle` 表示按住 Shift 单击中键。也可以只绑定鼠标。帮助面板显示每个复制动作的第一个键盘键和已绑定的中键操作，其他键盘快捷键依然有效。

如果省略某项复制配置，Woom 会使用该项中未被其他操作占用的默认快捷键。例如，旧配置把 `E` 用于画线时，复制并继续仍可用 `Shift` 加中键。显式指定的键位不能重复。保存后重新启动 Woom，按 `?` 查看当前绑定。

### 线宽（v0.7.0 起）

初始线宽是 100%（3 个逻辑像素），所有绘图工具共用。修改键位和初始值时分别编辑以下两项，无需重复添加已有的表头。

```toml
[keybindings]
stroke_width = "W"

[drawing]
stroke_width = 100
```

初始值可以是 25 到 300 的整数。滚轮调整只在本次运行中生效。如果旧配置已将 W 分配给其他操作，原操作优先，请为 `stroke_width` 指定一个空闲键。

### 其他快捷键

每项只接受一个键名。例如，把直线改到 T、箭头改到 G 时，修改已生成文件中的对应行，或新建只含以下内容的文件。

```toml
[keybindings]
line = "T"
arrow = "G"
```

| 配置项及默认值 | 可用键名 |
|---|---|
| `arrow=A`、`line=D`、`rectangle=R`、`ellipse=C`、`stroke_width=W`、`region=S`、`undo=U` | A–Z、0、7、8、9 |
| `ctrl_undo=Z`、`ctrl_redo=R` | 同上，只填写 Ctrl 后的键 |
| `spotlight=F`、`lock=Space`、`cursor=Tab`、`reset=0` | 同上，另可用 Tab、Space、Enter |

键名要加引号，不区分大小写，按美式键盘物理位置识别。正圆跟随 `Shift` 加椭圆键。`Esc`、`?`、选色键 `1–6` 和鼠标左右键操作固定。启动 Woom 的桌面快捷键仍由 Hyprland 管理。普通键之间、两个 Ctrl 组合之间各自不能重复。可以同时交换两个绑定。

没有配置文件时使用默认键位。文件读取失败、TOML 语法错误、顶层分区拼写错误、快捷键或绘制配置有误时，Woom 会在终端提示原因，本次启动使用默认键位。单独的录制参数错误不会重置快捷键。

## 开发与测试

```sh
cargo fmt --check
cargo check --locked
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

双屏集成测试需要 Sway、swaymsg、swaybg、grim、wl-clipboard、wtype、jq、ImageMagick 7 和 dbus-run-session。

```sh
cargo build --release --locked
bash tests/freeze.sh
bash tests/record.sh
```

脚本在隔离的无头 Wayland 会话中运行虚拟鼠标测试，检查混合缩放、多色标注、光标切换、色板消失、帮助面板、聚光灯、截图像素、剪贴板、退出和屏幕重连。OBS 录制单独验证。

`tests/record.sh` 默认用模拟录制进程验证选区、全屏选屏、计时器、冻结截图、状态查询、两种命令交叉启停、异常退出和通知时机。有可用 GPU、wl-screenrec、FFmpeg 和 ffprobe 时，运行 `bash tests/record.sh --gpu` 可在隔离双屏中录制合成画面，检查视频尺寸、时长、首尾帧和提示层是否进入视频。自定义参数测试还会解码动态画面，检查帧时间戳和总帧数，并核对传给后端的帧率、码率和指针参数。

[架构与验证记录](docs/architecture.md) · [开发路线](ROADMAP.md) · [应用图标](assets/icons/hicolor/scalable/apps/woom.svg) · [单色图标](assets/icons/hicolor/symbolic/apps/woom-symbolic.svg) · [各尺寸 PNG](assets/icons/hicolor)
