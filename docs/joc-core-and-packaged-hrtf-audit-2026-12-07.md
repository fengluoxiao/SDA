# 1024 原生解码与实际 HRTF 资源核查

本轮没有确认“JOC 稀疏预测是普遍听感问题的根因”。1024 的对比开关只
影响少数稀疏帧，不能当作所有 E-AC-3/JOC 音乐的修复。本轮确认并修正
了另一个 OAMD 时间单位错误，但现有七个样本不触发它。当前听感问题
仍未解决，以下数值检查不代表手机听测或 Dolby 渲染认证。

## 纠正之前 HRTF 实验的范围

之前 `hrtf-pgc-verification-2026-12-07.md` 在另一研究工作树中选择了
`apps/mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json`，实际为 61 方向
KU100。它误把该源码目录当成了手机默认资源。原 PGC 计算仅对所选
KU100 实验有效，不能支持关于手机默认声场或其 PGC 候选的结论。

实际打包时，`prepare-ios-assets.mjs` 先复制该目录，然后调用
`stageSharedExperiment()`，根据 `ios-experiments/active.json` 替换为
Apple HRTFHQ 542 方向配方。本次直接检查了 1024 IPA：

- 应用源码：`4cf94c742e22eeac89e78c270fa80a0d348822ac`；
  原解码子模块：`ae688f391b46013192cd259b1f3d854ad95b6eff`。
- IPA SHA-256：
  `a823335304fed002116c92a9770b29667f44fe6721dfa7627a32d5785a191e43`。
- `SdaCoreAssets.bundle/hrtf-restored/hrtf-dense` 中，542 个响应文件、
  清单和三角支持文件共 544 个文件，与当前 Apple 源码资源逐字节一致。
- 同级 `hrtf` fallback 有 17 个响应文件和清单，共 18 个文件，同样一致。
- subject 为 `apple-public-hrtfhq`，measured response v3，shared clarity、
  depth、reference 均为 v1。原始每耳 512 taps；clarity 准备后为 640 taps。

只解出了清单引用的 HRTF 及三角文件，没有解出歌曲夹具。记录位于
`D:/SDA/output/ios1024-actual-hrtf-provenance.json`。

## 实际原生传递检查

使用从 IPA 解出的 dense/fallback 完整目录，不使用旧 KU100 默认路径。
新增显式忽略的调查测试
`shared_hrtfhq_tests::packaged_hrtf_impulses_match_measured_direct_plus_reflection_buses`：

- 四个实测方向：10°/0°、−90°/45°、−180°/−30°、0°/90°。
- 请求虚拟音箱和逐对象两种路径；保留 Dolby 高于布局的自动逐对象规则。
- 每种情况分别输入一个声源和 15 个同位置、合计同电平的声源，覆盖多对象
  原生批处理路径。使用 384 帧主机调用块，实际运行 `Engine::render_into`。
- 期望值从载入后的测量 dry 响应与独立音箱反射总线组合得到，不以逐对象
  插值 helper 的输出复制期望值。保留 fixed shared depth/reference residual；
  即使请求 wet=0，实际有效 wet 仍为 0.04。
- 为隔离滤波，关闭空间增强和节目平衡，固定诊断前级 −12 dB；不读取歌曲。
  另运行现有默认空间增强、头姿和 callback partition 测试，范围分别报告。

16 种脉冲检查全部通过：最大归一化滤波绝对误差 `2.981e-7`，最大相对
RMS 误差 `6.789e-7`。1 与 15 声源最大实际 PCM 差异 `1.165e-10`，保护
增益均为 1。统一内部传递延迟为 2288 样本，是现有图的时延，不是文件
打开等待时间。这些检查没有发现此范围内的重复卷积、丢失直达声、反射
重复叠加或多对象批处理抵消错误；不认证音乐的声学或主观效果。

指标：`D:/SDA/output/ios1024-packaged-hrtf-native-transfer.json`。只保存指标，
不保存 PCM。调查测试不加入 package-only 打包流程。

本次 `--lib shared_hrtfhq -- --include-ignored` 共 11 项通过，其中既有默认
空间增强、头姿/移动、回调分块不变性、重载幂等性及用户房间互斥检查也
通过。日志：`D:/SDA/output/ios1024-packaged-hrtf-native-tests.txt`。五项低层
测量检查读取源码 Apple 库，该库已与 IPA 内容逐字节核对一致；本模块的
六项引擎检查通过环境变量读取解包库。仍未验证 Apple 平台 FFT/设备输出。

## E-AC-3 核心 PCM 独立对照

`scripts/compare-eac3-core.py` 通过 `eac3-core-probe.rs` 将核心 PCM 发送到
stdout 管道，以独立 FFmpeg 4.3.1 原生 E-AC-3 解码为参照。禁用 FFmpeg
DRC，保留采样率和声道，无重采样或下混；显式核对 SDA 的 FL/C/FR/SL/SR/LFE
与 FFmpeg 的 FL/FR/C/LFE/SL/SR 顺序。七个既有文件各取前 250 AU（8 秒）。

所有文件共同声道时差为 0。参照 RMS 高于 −80 dBFS 的 32 个声道比较中，
最低相关性为 `0.9997075`，拟合固定增益范围为约 `−0.00508..+0.0000033 dB`。
有效音乐声道的拟合增益近于 0 dB，没有发现
可以解释普遍听感差异的声道排列、整体时差或缩放错误。低于 −95 dBFS
甚至约 −145 dBFS 的近静音声道，低相关性不能解释为可闻解码错误。
个别瞬时残差仍存在；噪声生成器和 FFmpeg 版本差异未被独立排除，因此
不宣称逐样本一致或规范认证。

结果：`D:/SDA/output/eac3-core-independent-20261207.json`。PCM 只在进程内存
和管道中存在；这是手动主机调查，不接入导入、打开文件或开播流程。

## 已确认的 OAMD 时间单位修复

[ETSI TS 103 420 V1.2.1](https://www.etsi.org/deliver/etsi_ts/103400_103499/103420/01.02.01_60/ts_103420v010201p.pdf)
§5.3.3、Figure 5/page 25 明确：

`start_sample_n = sample_offset + 32 * block_offset_factor_n`

旧解析把六位 factor 直接当作样本数相加。现改为乘 32；common sample
offset 和 ramp 已是 PCM 样本单位，不能再乘。修改仅在原生元数据解析，
不改变音量、PCM 重建、QMF、队列、JS 控制或开播方式。

两项编码位流测试覆盖 common offset 18、explicit offset 31、factor 0/1/47/63、
非零与最大偏移、indexed/explicit ramp 和位消费边界。下游测试另外覆盖
带 AU/EMDF/JOC 延迟的非零时间基准、2047 样本跨 AU 偏移、bed 跳过、
动态对象 ID 和 ramp 保留，防止重复换算或重复叠加 common offset。

七个现有样本累计 52,442 AU，所有 OAMD update 均为 common offset 0、
factor 0、ramp 1536。因此这是真实缺陷，但**没有证据把它当作当前七个
文件听感问题的修复**。普查仅对该语料有效，不外推到其他文件。

解码子模块修复提交：`63a0b4d`。原生解码库 70 项、下游 E-AC-3 pipeline
11 项测试通过。检查记录：`D:/SDA/output/oamd-timing-library-tests-20261207.txt`
及 `D:/SDA/output/oamd-timing-pipeline-tests-20261207.txt`。

## 重现与边界

```powershell
$env:SDA_SHARED_PROFILE_MANIFEST='D:/SDA/tmp/ios1024-packaged-hrtf/hrtf-dense/hrtf-set.json'
$env:SDA_PACKAGED_HRTF_REPORT='<fresh-report.json>'
cargo +1.98.0-x86_64-pc-windows-msvc test --manifest-path apps/native-renderer/Cargo.toml --no-default-features --offline --lib shared_hrtfhq -- --include-ignored --test-threads=1

$env:MACINDECODE_AC4_SPEC_DIR='D:/SDA/tmp/MacinDecode-AC4-Core/spec'
cargo +1.98.0-x86_64-pc-windows-msvc test --manifest-path packages/core/Cargo.toml --no-default-features --offline --lib eac3_pipeline::tests
```

一开始未加 `--lib` 的 renderer 测试命令被现有
`tests/mobile_front_back.rs` 缺失 `Direction.perceptual_width` 字段阻断。
随后限定为所需 library 检查；没有把它说成整个测试仓库全部通过，也未
为了此次调查修改无关测试。当前为 Windows 主机原生验证，没有新 IPA、
模拟器/真机运行或安装设备听感验收。
