<p align="center"><img src="crates/breeze-ui/src/breeze.png" width="88" alt="Breeze"></p>

# Breeze 动态壁纸

Breeze 是一款 Windows x64 动态壁纸应用。可以让多块显示器共用一段视频、将画面跨屏铺开，或为每块屏幕单独选择壁纸。

## 快速开始

1. 按下方步骤构建，双击 `dist\Breeze.exe`。
2. 把视频或图片拖到设置窗口，选择显示模式。所有目标屏幕首帧就绪后才会显示“已应用”。切换失败时保留原画面并显示错误。
3. 关闭窗口后后台引擎继续播放。右击系统托盘中的 Breeze 图标可以暂停、切换或退出。

## 导入与管理

- 支持本地 MP4、JPG、JPEG、PNG。可拖入文件或目录，或按 Ctrl+O 选择文件、Ctrl+Shift+O 选择目录。目录导入只读取当前层，按路径排序。批量导入后应用首项。
- 壁纸库记录绝对路径。移除条目会清理选择、收藏和别名，保留原文件。移动源文件后需要重新导入。
- Ctrl+F 搜索原文件名或显示名称，可筛选收藏。重命名只改显示名称，清空别名可恢复文件名。悬停视频卡片约半秒开始预览，移开后停止。
- 空格切换暂停，Ctrl+N 或托盘菜单切换下一张。按库顺序循环，跳过不存在的文件。独立模式下，已配置且启用的屏幕分别前进一项。
- 左击托盘图标打开设置，右击可暂停、继续、切换下一张或退出。退出会同时请求关闭设置窗口。命令行 `--engine` 仅启动后台引擎，`--ui` 打开或唤醒设置。

## 显示与播放

| 选项 | 行为 |
| --- | --- |
| 复制 | 每屏显示相同内容。同一路径的视频共用一个播放线程。 |
| 独立 | 按屏幕 ID 保存选择，未分配的屏幕留空。 |
| 跨屏 | 按启用屏幕的实际位置合成大画布，各屏显示对应部分。屏幕间隙和错位会影响可见范围。 |
| 屏幕开关 | 可以单独禁用任意屏幕，包括虚拟屏，重新启用后保留原选择。 |
| 填充、适应、拉伸 | 默认居中裁剪填满；适应保留完整比例，空白处填黑；拉伸直接铺满。 |
| 视频帧率 | 24、30、60 fps，默认 30。限制呈现帧率，低帧率源不补帧。仅播放视频流，无音频输出。 |
| 静态图片 | 在后台解码并缓存，窗口重绘和缩放复用像素。透明像素合成到黑底。 |

引擎约每 500 ms 刷新屏幕位置和遮挡状态。自动暂停可选逐屏、任一启用屏被遮挡时全部暂停、忽略遮挡。电池供电暂停和系统节能模式暂停是两个独立开关，默认关闭。手动暂停优先。视频所有目标暂停约 5 秒后释放解码和渲染资源，恢复时重新建立并定位到之前的进度。

配置保存在 `%LOCALAPPDATA%\Breeze\config.json`，旧配置缺少的新字段按默认值补齐。开机启动默认关闭。开启后向当前用户 Run 项写入 `BreezeWallpaper`，命令为带引号的程序路径加 `--engine`。移动程序前请先关闭开机启动，在新位置重新开启。命名管道按用户 SID 区分，拒绝远程连接并校验服务端所有者。接口见 [CONTRACT.md](CONTRACT.md)。

## 从源码构建

需要 Rust stable（`x86_64-pc-windows-msvc`）、Visual Studio 2022 的 C++ 桌面开发工具和 Windows SDK。使用 x64 Developer PowerShell，确保 `cargo`、`link.exe`、`rc.exe` 和 `mt.exe` 在 PATH 中。

```powershell
git clone https://github.com/baceoog/BreezeWallpaper.git
cd BreezeWallpaper
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File .\package.ps1
```

打包脚本构建 Release 并合并 GPUI 与 Windows 兼容性清单，生成单文件 `dist\Breeze.exe`。直接使用 Cargo 中间产物可能导致 Explorer 分层窗口创建失败。运行需要 VC++ x64 运行库、Media Foundation 解码器和 D3D11 驱动。

## 项目结构

| 模块 | 职责 |
| --- | --- |
| [breeze](crates/breeze) | 主程序、托盘、配置、渲染窗口和静态图片 |
| [breeze-common](crates/breeze-common) | 配置类型与当前用户命名管道 |
| [breeze-platform](crates/breeze-platform) | Explorer 挂载、屏幕枚举与遮挡检测 |
| [breeze-media](crates/breeze-media) | Media Foundation 视频解码与 D3D11 呈现 |
| [breeze-ui](crates/breeze-ui) | GPUI 设置窗口、壁纸库与悬停预览 |

## 测试

```powershell
cargo fmt --all --check
cargo test --workspace --locked
```

完整测试需要 Windows 图形会话和自备的短 MP4。请将示例路径替换为本地素材路径。

```powershell
$env:BREEZE_VIDEO = (Resolve-Path .\sample.mp4).Path
$env:BREEZE_UI_TEST_MP4 = $env:BREEZE_VIDEO
$env:BREEZE_FPS = '30'
cargo test --workspace --locked -- --include-ignored --test-threads=1
```

更多信息见[隔离测试及 IPC 约定](CONTRACT.md)与[视频和图片切换回归](tests/switch_pixels/README.md)。仓库不包含媒体素材。

## 许可证

Breeze 源码采用 [MIT 许可证](LICENSE)。第三方依赖遵循各自的许可证。
