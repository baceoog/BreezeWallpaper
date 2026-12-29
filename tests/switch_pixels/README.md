# 复制模式切换回归

适用于 Windows x64、可用的 Windows Graphics Capture 和 D3D11 硬件设备。使用项目 Rust/MSVC 环境、Windows SDK 的 mt.exe 和 Python 3，无需额外 Python 包。先在项目根目录执行

```powershell
cargo fetch --locked
python -B tests/switch_pixels/prepare.py
```

取最后一行 Ready 后的临时目录，运行

```powershell
python -B tests/switch_pixels/run.py '<临时目录>' 'C:/samples/video.mp4' 'C:/samples/photo.jpg'
```

prepare.py 可接受额外的源码根目录参数用于旧快照。它只在新临时目录使用源码副本，替换桌面发现、显示器枚举、管道命名、托盘与自启动入口，保留原来的壁纸子窗口、引擎调度、视频及图片绘制。测试不启动原 dist，不使用用户配置。若源文件结构不匹配，准备阶段会报错。

测试宿主为 640×180 的独立窗口，内含两个 320×180 逻辑屏。探针只对匹配 PID 和随机标题的测试宿主调用 CreateForWindow，读取 WGC 合成帧并将 RGB 采样点经管道传回，不读取桌面或保存截图。测试过程中可能显示系统捕获边框。

每屏取 3354 点，分别与同一素材独立冷启动得到的参考帧比较，RGB 平均绝对误差须低于 12/255。两份基准之间须相差 40 以上。请选用画面差异明显、视频主体稳定的两份素材。测试同步检查 Get 返回、独立配置文件、可用时的 applied/pending/error 字段。失败退出码非零。

覆盖两轮双向切换、快速连续请求、单屏遮挡及恢复、损坏 MP4/JPG 的状态和画面回退、失败后视频是否继续运动。此测试不覆盖真实 Explorer、多显示器物理拓扑或 UI 点击。