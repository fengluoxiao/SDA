# HarmonyOS NEXT 移植与无真机验证计划

日期：2026-11-29。源码基线：`master`，`d7637bd685b9d168d9c102dbba765e183f32d05a`。

状态：可行性分析与后续实施计划。本次仅编写文档，未进行鸿蒙开发环境安装、鸿蒙产物编译或模拟器／真机测试。下文的任务、命令和验收标准均不代表已经完成的验证。

## 1. 目标与结论

目标平台为纯血鸿蒙 HarmonyOS NEXT。开发者目前没有鸿蒙真机，因此第一阶段以 **可在鸿蒙模拟器运行的原型，以及与现有 SDA 一致的核心音频输出** 为目标，不要求先购买设备。

工程上存在明确的移植路径：复用 Rust 解码与空间渲染核心，增加鸿蒙原生桥接、OHAudio 输出和应用生命周期适配。Rust 的 OpenHarmony 目标、RNOH 和 OHAudio 提供了技术基础，但这些能力不等于当前 SDA 已支持鸿蒙，也不证明现有 Expo 应用可以直接重新打包。

第一阶段先完成原生库加载、PCM 输出、共享 HRTF 渲染和一条代表性的对象解码链路。完整界面、全部格式、头部追踪和设备性能逐步纳入，不把它们作为最小原型的前置条件。

## 2. 当前仓库事实与兼容性缺口

以下结论以本页记录的源码基线为准，早期 Android 移植文档只作为历史背景。

| 部分 | 当前代码事实 | 对鸿蒙移植的影响 |
| --- | --- | --- |
| 移动界面 | [apps/mobile/package.json](../apps/mobile/package.json) 使用 Expo `~58.0.23`、React Native `0.88.1`、React `19.3.0`，包含 Expo UI、文件、GL、传感器等模块 | 需要独立核对 RNOH 版本和每个原生模块，不能预设界面直接兼容 |
| 解码核心 | [packages/core/Cargo.toml](../packages/core/Cargo.toml) 已用 `wasm` feature 隔离 JS 绑定，原生依赖使用 `default-features = false` | 可评估原生交叉编译；子模块、路径依赖、锁文件和构建生成资料仍要齐全 |
| 共享引擎 | [crates/sda-native/src/lib.rs](../crates/sda-native/src/lib.rs) 的 `MobileEngine` 连接解码和渲染，PCM 保留在原生层 | 复用现有引擎和事件契约，增加宿主适配，无须重新实现 HRTF 算法 |
| 输出边界 | [apps/native-renderer/src/lib.rs](../apps/native-renderer/src/lib.rs) 已有 `AudioOutput`、`StereoFifo` 和 `RuntimeTelemetry` | 可以新增 OHAudio 输出实现，保留渲染与设备输出的边界 |
| 默认 feature | [渲染器](../apps/native-renderer/Cargo.toml) 默认开启 `cpal-output`；[sda-native](../crates/sda-native/Cargo.toml) 默认开启 `desktop-output` | 鸿蒙宿主应从禁用默认桌面输出的构建开始，另接 OHAudio |
| 平台桥接 | Android 使用 JNI；现有 iOS C 接口位于 [SdaNative.h](../apps/mobile/modules/sda-core/ios/Headers/SdaNative.h)，Rust 模块受 `ios-host` 控制 | 接口设计可以参考，但不能直接以 iOS feature 代替鸿蒙宿主；需要平台中立的薄 C ABI |
| MPEG-H 构建 | [crates/sda-native/build.rs](../crates/sda-native/build.rs) 当前无条件运行 Node 准备步骤并编译 MPEG-H C 源码 | 即使第一批不验收 MPEG-H 播放，接入整个 crate 时仍须处理这条构建依赖；`--no-default-features` 不会自动移除它 |

Core ML、Metal、Android 专用加速和设备策略需要按目标平台隔离。首版以共享 CPU 路径建立正确性基线，再根据设备证据评估加速方案。

## 3. 在线文档依据

查阅日期：2026-11-29。OpenHarmony 文档用于确认底层接口与编译路线，最终 API、签名和模拟器能力以选定的 HarmonyOS SDK／系统镜像为准。

| 来源 | 已确认的能力 | 尚不能据此确认的事情 |
| --- | --- | --- |
| [Rust OpenHarmony 平台支持](https://doc.rust-lang.org/rustc/platform-support/openharmony.html) | 包含 `aarch64-unknown-linux-ohos`、`x86_64-unknown-linux-ohos` 等目标，并说明 SDK Clang、sysroot 和链接器配置 | 当前 SDA 的全部依赖、商业 HarmonyOS SDK 组合和实时性能已经通过验证 |
| [OHAudio 播放指南](https://github.com/openharmony/docs/blob/master/zh-cn/application-dev/media/audio/using-ohaudio-for-playback.md) | 原生 C/C++ PCM 输出、数据回调和流状态管理 | 所有模拟器镜像均能完整模拟实际设备的音频路由与硬件行为 |
| [Node-API 简介](https://github.com/openharmony/docs/blob/master/zh-cn/application-dev/napi/napi-introduction.md) | ArkTS／JS 与 C/C++ 原生模块交互 | 提供完整 Node.js 或 Electron 运行环境 |
| [RNOH 项目说明](https://gitee.com/openharmony-sig/ohos_react_native/blob/master/README.md)与[环境搭建](https://gitee.com/openharmony-sig/ohos_react_native/blob/master/docs/zh-cn/环境搭建.md) | 存在 HarmonyOS NEXT 和模拟器开发路线 | 当前 Expo 58／RN 0.88.1 已兼容；所读取的环境搭建页仍使用 RN 0.72.5 示例，不能把它当成最新支持矩阵 |
| [长时任务指南](https://github.com/openharmony/docs/blob/master/zh-cn/application-dev/task-management/continuous-task.md) | 后台音乐播放需要结合 AVSession 和音频播放类型长时任务 | 仅在前台成功出声即可保证锁屏和长时间后台播放 |

RNOH 能否承载正式界面必须单独验证。先选择最小 ArkTS／ArkUI 诊断页面连接原生引擎，可以在这一问题解决前推进音频原型；该页面仅用于开发验证，不作为正式 UI 的验收结果。

## 4. 拟采用的原生链路

```text
ArkTS 诊断页面；正式界面路线待 RNOH 兼容性验证
  │ 播放命令、设置、状态和节流后的空间元数据
  ▼
Node-API C/C++ 模块 → 平台中立的 Rust C ABI
  │
  ├─ 文件描述符／应用沙盒读取 → 解封装与解码工作线程
  │                               │
  │                               ▼
  │                  sda-core / MobileEngine
  │                               │ PCM 与带时间戳的对象事件
  │                               ▼
  │                  sda-native-renderer：HRTF／房间／混音
  │                               │ 48 kHz 双声道 PCM
  │                               ▼
  └────────────────────────── StereoFifo
                                  │
                       OHAudio 输出或独立离线导出
```

- PCM 保留在原生层；UI 接收状态和元数据，避免每个音频块往返 ArkTS／JS。
- C ABI 明确引擎句柄、字符串、缓冲区的所有权和释放方法；线程间传递错误，避免 panic 穿过 FFI 边界。
- 音频回调消费已经渲染的 FIFO，不执行文件读取、解码、HRTF 加载或同步 UI 调用。控制操作在适当工作线程执行。
- 内部渲染时钟保持 48 kHz，读取实际输出格式并处理交错布局、格式转换和必要的重采样。播放位置按真实消费的节目采样推进，不能把欠载补零计入节目进度。
- 普通音乐播放先验证普通输出通路和缓冲稳定性，再评估低时延模式。暂停、恢复、seek、清空 FIFO、流重建与资源释放需要明确顺序。
- 离线比对优先在系统输出之前导出 float32 PCM。现有 `WavDumpOutput` 写出 16-bit WAV，不能把其量化误差混入 float32 算法一致性的结论。验证导出不能增加第二个竞争消费同一 FIFO 的读者。
- 文件选择返回的 URI 需通过鸿蒙文件接口取得可读资源，再按需传递描述符或复制到沙盒；不能把它直接当作普通文件路径。

## 5. 没有真机时的里程碑

以下任务均为待实施。每阶段保存源码提交、命令、环境版本、配置和原始日志；失败或尚未覆盖的项目单独列明。

| 阶段 | 产出 | 验收标准 |
| --- | --- | --- |
| M0：工具链与界面路线摸底 | DevEco Studio、SDK/API、镜像、模拟器 ABI、Rust、Clang/sysroot 和依赖版本清单；RNOH／Expo 兼容性表 | 最小应用能在所选模拟器安装启动；确认实际 ABI；逐项记录 Expo 文件、UI、GL、传感器等模块的兼容状态和替代接口 |
| M1：原生库与 PCM 输出 | 对应模拟器 ABI 的鸿蒙原生库、Node-API 桥、OHAudio 正弦／静音诊断 | HAP 能加载原生库；能记录真实音频回调、消费帧数、错误及起停行为；记录是否实际出声。镜像缺少所需能力时保留离线验证，不把它记作播放通过 |
| M2：共享渲染与离线一致性 | 使用固定 HRTF、配置和激励的双声道 PCM；差异报告 | 相同输入的帧数、声道顺序、事件时序正确；无 NaN／Inf；比较最大绝对误差、RMS 误差、峰值和尾部，说明目标架构与浮点容差 |
| M3：一条本地对象解码链路 | 优先选择一条基线已支持的 E-AC-3 JOC 语料；解封装、解码、对象事件和 HRTF 全链路 | 完整播放所选语料；对象 ID、时间戳、增益和坐标与基线核对；暂停／恢复、seek、结束和重复打开无陈旧事件或资源泄漏迹象 |
| M4：生命周期与可复现交付 | 文件导入、AVSession、后台任务、音频中断处理；模拟器构建与运行说明 | 在镜像支持范围内检查退后台、恢复、锁屏控制与中断；保存实测时长和日志；给出可复现的构建步骤及测试 HAP |

M1 可先只依赖共享渲染器验证输出，M3 再接入完整 `sda-native`。这只能分阶段暴露风险，不能消除其 MPEG-H 和其他本地依赖的交叉编译工作。

### 5.1 工具链验证顺序

1. 安装并记录选定版本的 DevEco Studio、SDK 和模拟器镜像；先运行最小 ArkTS 应用。
2. 查询镜像实际 ABI，再选择对应 Rust 目标；Windows 宿主不代表模拟器必然采用某个架构。
3. 使用目标 SDK 的 Clang、归档工具、sysroot 和 C/C++ 运行库配置交叉编译，不能复用 Android NDK 的链接设置。
4. 按 crate 检查条件编译、原生依赖和 feature。先编译最小库并完成 HAP 加载，再扩大到共享渲染和完整解码。
5. 对未来 ARM64 真机另产出对应 ABI 的库。模拟器原生库不能作为另一 ABI 的设备产物分发。

下面仅为后续检查命令示例，**本次未执行**。它们需要完整源码、子模块、依赖和对应目标工具链，且 `cargo check` 通过不等于最终链接或应用加载通过。

```sh
# 按实际镜像选择目标；这里仅以 x86_64 为例。
rustup target add x86_64-unknown-linux-ohos
rustc --print cfg --target x86_64-unknown-linux-ohos

# 为该目标配置好 SDK 链接器和原生 C/C++ 编译环境后检查。
cargo check --manifest-path apps/native-renderer/Cargo.toml --locked --no-default-features --target x86_64-unknown-linux-ohos
cargo check --manifest-path crates/sda-native/Cargo.toml --locked --no-default-features --target x86_64-unknown-linux-ohos
```

不得仅根据目标名称推断 `target_os`／`target_env`，应读取 `rustc --print cfg` 的实际输出后编写平台条件。后续还需执行目标 `cargo build`、HAP 打包与加载验证。

### 5.2 音频一致性报告

每份报告至少记录：

- 输入文件或合成激励的哈希、长度、采样率和声道／对象信息。
- 源码提交、ABI、编译器、feature、解码器和渲染器版本。
- HRTF／房间资源的哈希，以及实际生效的对象、近场、房间、监听和电平配置。
- 比较位置、有效帧数、任何对齐偏移、误差指标与运行前确定的容差。
- 正弦、左右声道独立激励、脉冲、移动对象、暂停恢复和 seek 后的结果。

先比较系统输出之前的 PCM。区分跨架构浮点误差、输出量化和设备重采样，不默认要求所有架构逐位相同，也不通过增益拟合、EQ 或随意放宽容差来掩盖差异。保留原始结果和失败项。

## 6. 格式与正式界面的推进顺序

1. 合成信号和 PCM 验证输出、声道顺序与 HRTF，不依赖全部容器和解码器先完成。
2. 接入一条 E-AC-3 JOC 对象语料，建立解码 PCM、对象事件和最终双耳输出的共同基线。
3. 按现有支持边界逐项验证 TrueHD／Atmos、DTS、ALAC、ADM、AC-4、MPEG-H／360RA 等内容；每项分别记录编译、解码、元数据、渲染和播放状态。不能把格式识别或双声道出声当作独立对象完整保留。
4. 界面在确认 RNOH 支持版本和所需模块后决定迁移方式。不要为套用旧示例而整体降级现有 Expo／React Native 工作区。兼容性不足时，评估独立鸿蒙宿主及可复用业务逻辑。
5. 正式界面的外观与交互另行验收；最小诊断页面、模拟器截图和代码检查不构成现有移动端视觉一致性证明。

头部追踪、平台加速、完整三维视图和全部高负载设置在基础播放与一致性通过后再评估。

## 7. 需要后续真机完成的验收

没有真机不阻止 M0–M4，但以下结论需通过借机或测试用户反馈补齐：

| 项目 | 真机需要补充的证据 |
| --- | --- |
| 实际耳机输出 | 系统音效、音量、重采样、耳机链路及实际听感；原生 PCM 一致不等于最终 DAC 输出一致 |
| 输出路由与中断 | 蓝牙／USB 等实际设备的接入、拔出、切换、音量同步，以及来电／其他音频应用引起的中断 |
| 长时间后台播放 | 锁屏、应用切换和不同系统策略下的连续播放日志与恢复行为 |
| 持续性能 | 代表性对象数量、房间设置下的欠载、内存、发热、降频、耗电和稳定性 |
| 传感器与外设 | 姿态坐标、时间戳、延迟及实际耳机／设备传感器是否可访问 |

模拟器上的运行速度不能外推手机功耗或最坏实时负载。后续设备验证保持相同源码、资源和生效配置，并单独标注设备型号与系统版本。

## 8. 实施起点与交付边界

下一步从 M0 开始，随后优先推进 M1、M2；不以购买真机为前提。首次原型交付应包含：

- 固定源码提交和可复现的工具链／构建说明。
- 对应模拟器 ABI 的测试 HAP、加载和音频回调日志。
- 共享渲染的原始 PCM、元数据和一致性报告。
- 各项“通过／失败／未测试”的清单，以及需要真机补齐的项目。

在上述工作完成前，项目状态应描述为“鸿蒙移植计划”或“模拟器原型验证中”。模拟器原型通过后可以推进功能移植；正式设备兼容性与发布验收仍需后续证据。
