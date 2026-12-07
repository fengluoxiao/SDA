# 原生反射处理顺序修复

本轮确认的是共享原生渲染器中可独立复现的处理顺序错误。没有把 JOC
稀疏预测开关或源文件标签当作所有歌曲听感问题的解释；iPhone 听感仍需
新包安装后确认。

后续用户安装 1025 后明确反馈“有改善”。这确认了该包在用户试听中的
改善，不等同于剩余空间表现问题已经全部解决或所有曲目通过验收。

## 反射激励没有经过相同处理

原链路每个采样先执行 presentation 的延时、瞬态保护和包围场，再执行
background 滤波；一个 1024 样本块混完以后，`FrontCommon::prepare`
才改写左右组和中心的 common 反射激励。后写入的替换绕过了前两级，
因此原始反射和应抵消它的信号没有经过相同的传递函数。

独立脉冲回归把反射 FIR 固定为第 96 样本处 0.2。先写入 +1 激励，
再模拟块末替换写入 −1，总激励应为零。旧实现却在第 96、144 样本
输出约 −0.2、+0.11；修复后输出抵消至测试的 1e−7 容差内。

现在先完成两个混音路径和 common 替换，再在同一既有块内按采样顺序
执行 presentation、background，最后卷积。记录每个采样的头姿、音箱
电平、background 和开关修订，避免把块末设置提前应用到整块。保留
solver，不在每个块重建。重置会丢弃尚未完成的控制快照和旧音频状态。
该修复没有增加一个音频块的延迟。

开关对照测试同时校正了参考条件：验证 common/direct 路径在 Off 状态
继续推进时，参考端必须使用同样刚开启的 presentation 状态，不能拿
已经积累 80 ms late history 的场与空场作逐样本等价比较。另在切换前
直接比较 common 中心的完整输出块，确认 Off 时路径确实保持推进；
完整合成输出则在已有反射 FIR（4608 点）、两个分块和保护延时之后
比较。原先只跳过一个块，没有覆盖不同反射激励留下的旧尾声。误差
门槛保持原值；没有用放宽门槛掩盖差异。

## 次要修正：参考频谱窗口

旧参考估计使用实际 1024 样本 Hann 窗，再补零至 4096 FFT。补零不
增加观察到的频率信息。现在累积完整 4096 样本窗口，每 1024 样本
更新，保留原 EMA、增益范围和 slew。首窗未满时继续已有几何参考值，
音频正常输出，不等待该窗口。

调查过程中曾误把 128 的控制间隔当成分析块长，已纠正；生产参数是
1024，不能用 128 样本合成例子的误差描述原生产问题。

独立 f64 Fourier sum 检查使用实际打包的 Apple 前左/右响应和现有
3 kHz/+3 dB presence 中心响应，在 14 个固定频率上，最大稳态估计
误差从约 0.436 dB 降到 0.029 dB。该检查没有覆盖所有频率和 HRTF。
合成 `1 + 0.7 z^-24` 在 1 kHz/48 kHz 应为 0.3，旧估计为
0.30832，新增回归要求误差小于 0.05 dB。

新增 history/window 约 32 KiB/前方组，是有界的实时 DSP 状态。没有
歌曲缓存、PCM 文件、响度结果持久化、打开文件后的新增扫描或等待，
也没有新增节目 master 动态音量算法。

## 真实片段对照

使用 1024 IPA 实际解出的 Apple HRTFHQ dense/fallback；不是旧 KU100
目录。Egaku、ado 各前 250 AU/384000 帧/8 秒，15 objects+LFE，固定
头姿、音量平衡和 Apple 对齐开启。复用现有首个有效 decoded speaker
reference 选择一次 programme gain，两段均为 0 dB。PCM 仅在本机内存
和子进程管道内传递，不写入文件、不上传歌曲。

2 段 × 10 模式共 20 次原生渲染完成；差异指标跳过首秒。

| 相对新默认的 PCM 相对 RMS 差异 | Egaku | ado |
| --- | ---: | ---: |
| 只恢复旧反射处理顺序 | 8.2309% | 5.3666% |
| 恢复旧顺序和旧频谱窗口 | 8.2733% | 5.3620% |
| 只恢复旧频谱窗口 | 0.1186% | 0.1134% |

这些是波形差异，不能说成听感改善的百分比。窗口修正贡献很小，不足以
解释主要问题。所有模式保护最小 gain 为 1、output ducking 为 0 dB。
新旧首个非零帧相同（15986、8265）；不把歌曲前导静音误称为播放延迟。
新默认快/慢混音路径最大逐样本差异分别约 2.235e−7、3.129e−7。
旧 pipeline 的逐 AU common gain 与此前旧实现记录最大差异为零。

记录：

- `D:/SDA/output/common-reflection-order-before.txt`：旧独立脉冲失败。
- `D:/SDA/output/joc-common-reflection-order-comparison-20261207.json`：最终歌曲指标。
- `D:/SDA/output/front-reference-meter-actual-before.json`、`front-reference-meter-actual-after.json`：14 频率检查。

上述均为 Windows 主机原生验证，不认证 Apple 平台 FFT、设备输出、
所有歌曲或主观定位效果。调查入口只在 test/`pcm-diagnostic` 编译，
不随正常移动端启用；打包使用独立的 package-only 流程。

本地回归覆盖 54 项：首轮 53 项通过，切换对照因上述不同状态和旧
尾声问题失败；修正对照并新增 Off 中心输出检查后，该项在 E-AC-3、
MPEG-H 和未知对象格式的快/慢两条路径均通过。生产 DSP 在这两次
检查之间没有再修改。日志分别为
`D:/SDA/output/ios1025-native-regressions.txt`（保留最初失败）、
`D:/SDA/output/ios1025-warm-field-regression.txt`（最终通过）。
不启用 `pcm-diagnostic` 的生产 library 检查通过，记录为
`D:/SDA/output/ios1025-production-check.txt`。没有把这些检查加入打包。

## 公开资料与使用边界

- [SciPy Welch 文档](https://docs.scipy.org/doc/scipy/reference/generated/scipy.signal.welch.html)
  和 [频谱分析指南](https://docs.scipy.org/doc/scipy/tutorial/signal.html#spectral-analysis)：
  已读相关原文，用于区分实际分段长度和 FFT 补零长度。
- [Welch 1967](https://doi.org/10.1109/TAU.1967.1161901)、
  [Harris 1978](https://doi.org/10.1109/PROC.1978.10837)：核对了题名和
  出版信息，没有声称阅读付费全文或复现整篇论文。
- [EBU BEAR direct/diffuse 源码](https://github.com/ebu/bear/blob/6127e897b941211051c2ad135ee09b00be2e6ae0/visr_bear/src/direct_diffuse_split.cpp)：
  阅读了固定提交的 README 和相关源文件，用于检查直达/扩散路径边界；
  该文件拆分增益矩阵，不提供 JOC 解码证明，也没有移植其代码。
- [Litovsky 等 1999](https://doi.org/10.1121/1.427914)、
  [Bischof 等 2023](https://acta-acustica.edpsciences.org/articles/aacus/full_html/2023/01/aacus210053/aacus210053.html)：
  既有先到声/反射研究背景。论文没有证明本项目 1 ms/0.55 等参数最优。

资料帮助确定检查方法；本次顺序错误的证据是本项目原生代码、失败的
独立反例和修复后的回归，不能把论文引用当成设备听感验收。
