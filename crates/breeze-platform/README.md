# breeze-platform

在有消息泵的主线程创建并持有一个 Desktop，建议每 500–1000 ms 调用一次 outputs()，显示配置变化后也可立即刷新。请在应用清单中声明 Windows 10/11 兼容性（新版层级使用 WS_EX_LAYERED 子窗口）及 PerMonitorV2。模块只临时切换当前线程 DPI 上下文。

```rust,ignore
desktop.set_paused(config.paused);
desktop.set_pause_on_occlusion(config.pause != PausePolicy::Never);
let mut outputs = desktop.outputs();
if config.pause == PausePolicy::All && outputs.iter().any(|o| !o.2) {
    for o in &mut outputs { o.2 = false; }
}
let layout = desktop.screens();
```

- 每项依次为屏幕 ID、借用的 HWND 和可播放标志。锁屏、进入安全桌面或未挂载时返回 0 和 false，禁止将 0 交给渲染器。每次刷新后按 ID 更新渲染目标，丢弃已消失或变更的旧句柄。Explorer 可异步销毁 HWND，渲染器须处理失效。退出时先停止渲染，再在原线程释放 Desktop。
- screens() 对应最近一次刷新，含 name（驱动提供的名称）、device、primary 和物理像素 x/y/width/height，原点可为负。ID 优先使用监视器设备接口路径，驱动未提供时回退到 GDI 设备名。换接口、重装驱动或回退时 ID 可能变化。系统克隆显示按一个逻辑屏处理。
- 默认按屏幕工作区扣除可见、不透明窗口的区域，全部遮住才暂停。逐像素透明层保守忽略。普通窗口的 DWM 特效透明度无法从窗口矩形精确推断。虚拟桌面 COM 不可用时依赖 DWM cloaking。关闭遮挡暂停仍保留手动暂停、锁屏和挂载检查。
- 仅使用 Explorer 子窗口。必要时向 Progman 发送 0x052C 请求，最多每五秒一次。该协议未公开，层级不匹配时不创建顶层替代窗口。不会更改系统壁纸设置或管理其他壁纸程序。

测试用 cargo test -p breeze-platform。已有桌面宿主的交互会话中可另运行 cargo test -p breeze-platform inspect_desktop_read_only -- --ignored --nocapture，只读枚举，不调用 outputs()。