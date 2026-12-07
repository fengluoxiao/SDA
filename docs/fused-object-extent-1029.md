# 1029 原生对象范围滤波

把上一轮未达到联合门限的双输入原型继续做成了可用于播放的单卷积滤波器。
实现位于 `apps/native-renderer/src/object_extent.rs`；调用位于共享原生 HRTF
准备路径。它处理已解码对象，独立于 E-AC-3、TrueHD、MPEG-H、Audio Vivid、
AC-4、IAMF、DTS、ADM/SDAR 的格式标识；没有增加这些格式的码流解码能力。

## 实际行为

- 现有空间增强开启、48 kHz 共享测量 HRTF、非零对象宽/高、无扩散、三维
  方向时，使用新的范围滤波。扩散、仅水平约束及其他 HRTF 保留既有处理。
- 点声源及关闭增强保留原响应，允许输出末尾补零；原有对象独立卷积历史、
  128 样本滤波器过渡、原生路由和头姿控制继续使用。
- 不改 JS、界面、解码队列、歌曲音量控制、打开文件流程；不分析节目电平，
  不保存歌曲、PCM 或歌曲响度数据。固定 FFT 计划与平滑权重仅取决于算法。
- 不使用实验额外的 128 样本共同延时；每对象仍只有一个原生双耳卷积器。
  1536 taps 加既有后级余量，在当前共享配置下仍是两个 1024 样本分区。
- 如果有限因果滤波器丢弃的系数能量超过 1%，沿用原范围滤波。这是系数
  有效性保护，不依据音乐大小声调整增益。

## 算法与研究边界

沿原范围几何取九个方向，累加各点双耳 HRTF 的功率/互谱目标 `S`，以保留
中心测量相位的酉基底求 `F = sqrt(S) U`。第二输入原型为同一单声道经过
23/71 样本、系数 0.5 的两级全通；其两路传递函数可在准备时直接相加：

```text
G_ear = (F0_ear + F1_ear * A23/71) * fixed_correction_ear
```

补偿依据目标功率和上述解析传递函数，在对数增益上按 0.25 ERB 平滑，
上限正负 9 dB，低于 80–150 Hz、高于 15–18 kHz 渐退。2048 点频率网格
准备后保留 1536 taps；不需要播放时的第二卷积器或全通状态。

正半定平方根不依赖特征向量排序；两列共同遵循中心 HRIR 相位。已有原型
与未补偿控制通过旧记录核对，未以新的生产路径重新定义旧基线。

[2023 扩展声源研究](https://cris.fau.de/publications/304158508/)和
[2024 非均匀扩展声源研究](https://cris.fau.de/publications/324246127/)
提供研究方向，尚未取得其完整算法，本文实现是独立设计。
九个互不相关子声源是显式参考模型，不是录音真值。单声道派生的线性响应
不能恢复不存在的独立对象；频带平均相干指标也不等于感知宽度或听感评分。

## 验证

静态调查仍以 4096 点分析网格、200 Hz–15 kHz 的 24 个 ERB 频带计算，
完整运行 16384 样本原生脉冲。62 个场景分为原选择集 18、已见上下方向 12、
已见新几何/头姿 16，以及第二批新几何/头姿 16。后续组不参与参数选择。
原八组候选、短/长全通控制仍保留，最终参数为 `erb025-cap9`。

最终融合实现全部通过先前七项门限：两种平均误差各降低至少 20%，逐场景
功率误差增加不超过 0.5 dB、相干误差增加不超过 0.05，能量质心增加不超过
3.5 ms，5%–95% 能量宽度增加不超过 5 ms，20 ms 后能量不超过 0.5%。
另外要求系数能量丢弃不超过 1%、低频耳间时差变化不超过 5 微秒。

全部 62 场景：频带功率误差 RMS 均值从 3.3915 降至 0.4115 dB，带平均
相干度绝对误差从 0.4845 降至 0.2159；最坏逐场景功率误差增加 0.1220 dB。
最大质心增加 0.809 ms、能量宽度增加 3.25 ms、20 ms 后能量 0.0229%，
最大系数丢弃 0.248%、低频耳间时差变化 1.057 微秒。
实际接入与独立调用准备器的最大相对差 `1.368e-6`。

新增移动过渡测试检查双源叠加、独立历史、静音和尾声清空。共享测量 HRTF
引擎对照覆盖两个布局、九种格式标识、普通/批量混音、不同调用块大小、
位置/范围/增益事件和静音；混合输出与逐对象独立引擎相加一致。

Windows x64 优化构建、关闭 LTO 的一次计时：单对象准备 P50 1.232 ms、
P95 2.762 ms；旧范围准备分别为 0.581/1.920 ms。两个执行通道、16 个
对象每块都移动时，准备、128 样本过渡及卷积合计 P50 9.525 ms、
P95 15.582 ms、最大 19.320 ms，块时长 21.333 ms。此计时没有包含引擎
全部处理，也不能替代 iPhone 回调耗时、能耗或试听验证。

完整原生回归为 643 通过、6 失败、59 忽略。六项失败均在改动前的
`b4ae8c6c`、相同优化构建配置下复现，涉及已有的 KU100 导出一致性、
头追返回、后方/下层保真、相关对象叠加及空间模式过渡；没有放宽断言。
失败原因和原始值见旁边的验证记录，不能将这次回归称为全部通过。
调查测试与打包分开；
GitHub Actions 使用 `master` 上的共享入口、不可变源码提交、`package-only`，
构建 1029。未创建 Release，也未做真机听感认证。

详细静态指标、候选选择和源文件身份见
[验证记录](fused-object-extent-receipt-1029.json)。原始频带数据与日志保存在
`D:/SDA/output/fused-extent-final-20261208/`，不含用户音乐。

## 复跑

```powershell
$env:SDA_SOURCE_COMMIT=(git rev-parse HEAD).Trim()
cargo test --manifest-path apps/native-renderer/Cargo.toml --locked --no-default-features --lib object_extent
cargo test --manifest-path apps/native-renderer/Cargo.toml --locked --no-default-features --lib object_independence_tests
$env:SDA_SHORT_EXTENT_DIR='<existing-output-directory>'
cargo test --manifest-path apps/native-renderer/Cargo.toml --locked --no-default-features --lib measured_short_decorrelation_compensation -- --ignored --nocapture --test-threads=1
python scripts/summarize-short-extent-compensation.py $env:SDA_SHORT_EXTENT_DIR
python scripts/summarize-fused-object-extent.py $env:SDA_SHORT_EXTENT_DIR
$env:SDA_EXTENT_PERF_FILE='<output-json>'
cargo test --release --manifest-path apps/native-renderer/Cargo.toml --locked --no-default-features --lib measured_extent_preparation_budget -- --ignored --nocapture --test-threads=1
```
