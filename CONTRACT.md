# Breeze 联调约定

Rust 2024，x86_64-pc-windows-msvc。共享类型见 [breeze-common](crates/breeze-common/src/lib.rs)。

## 进程与 IPC

- 主程序持有引擎和 UI 单例。设置进程调用 `breeze_ui::run() -> anyhow::Result<()>`，关闭窗口后返回，后台引擎继续运行。
- `breeze_common::request(Request) -> anyhow::Result<State>` 是同步调用，应由 UI 在后台执行。所有成功响应都包含最新配置和显示器列表。显示器 `Monitor { id, visible }` 的 visible 表示平台可见性，不包含手动暂停、电源策略或禁用状态。
- `Get` 查询，`Set(Config)` 更新配置，`Pause(bool)` 手动暂停或恢复，`Show` 唤醒 UI，`Exit` 结束引擎。旧 JSON 自动补齐新字段默认值。
- `Import(Vec<PathBuf>)` 登记本地绝对路径，支持 MP4、JPG、JPEG、PNG。目录展开由 UI 负责。UI 使用 `is_supported(&Path)` 和 `is_image(&Path)` 判断后缀。库由引擎维护，Set 不能变更库成员。
- `Remove(PathBuf)` 清理引用、收藏和别名，保留源文件。`Next` 按库顺序循环跳过缺失文件，独立模式下只推进已选择且未禁用的各屏配置。

## 配置

| 字段 | 约定 |
| --- | --- |
| `fps: u32` | 24、30、60，默认 30 |
| `fit: Fit` | Fill 填充（默认）、Fit 适应、Stretch 拉伸 |
| `mode: Mode` | Mirror 和 Span 使用 shared，Independent 使用 screens[id] |
| `disabled_screens: BTreeSet<String>` | 用户禁用的屏幕 ID，保留原选择，所有模式生效 |
| `pause: PausePolicy` | PerScreen 各屏独立，All 任一启用的有效输出不可见则全停，Never 忽略遮挡 |
| `paused`、`pause_on_battery`、`pause_on_saver` | 手动、电池供电、系统节能暂停，均为独立布尔值，默认 false |
| `favorites: BTreeSet<PathBuf>` | 库内已收藏路径 |
| `names: BTreeMap<PathBuf,String>` | 库内显示别名，空白名称恢复原名 |

## 窗口和媒体

`breeze_platform::Desktop::new()` 在引擎消息线程创建，`outputs(&mut self) -> Vec<(String,isize,bool)>` 返回稳定屏幕 ID、借用的 HWND 和可见性。零句柄不参与渲染。与 `screens()` 按相同顺序提供坐标和尺寸。

每个视频路径对应一个工作线程，调用 `breeze_media::run_configured(path, targets, fps, fit, span)`。targets 为 `Receiver<Vec<(isize,bool)>>`，每项对应窗口与播放标志，空列表或断开表示停止。fit 为 fill、fit 或 stretch。span 按实际窗口布局切分画面。静态图由主程序后台解码，缓存由窗口消息线程复用。

## 隔离验收与首帧确认

仅对子进程设置 BREEZE_TEST_ID（1–64 位 ASCII 字母、数字或短横线）和 BREEZE_TEST_DIR（全新绝对目录），以 dist\Breeze-fixed.exe --engine 启动。管道为 `\\.\pipe\Breeze.v1.<SID>.test.<ID>`，配置为 BREEZE_TEST_DIR\config.json。隔离模式跳过 Explorer、托盘图标与开机项写入，创建两个屏外 STATIC 顶层窗口 Breeze.TEST-1 和 Breeze.TEST-2（640×360），显示器 ID 为 TEST-1 和 TEST-2，第二屏模拟遮挡。每个宿主当前可见的直接子窗口为呈现目标，跨进程取样先核对 PID，再用 PrintWindow(child, memory_dc, 3) 绘制到私有内存 DC。WM_PRINTCLIENT 仅用于进程内测试。仅在测试管道发送 Exit。

Set/Import/Next 返回的是请求状态。轮询 Get，等待 pending=false，检查 error 为 null 且 applied（屏幕 ID → 已确认的原文件绝对路径）匹配预期。失败时 error 返回原因，保留旧画面。
