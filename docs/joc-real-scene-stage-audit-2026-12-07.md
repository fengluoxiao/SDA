# 实际 Apple 配方与 JOC 歌曲分级核查

本轮继续隔离原生多对象混音和增强处理，没有把稀疏预测开关当作普遍
听感问题的修复。以下为 Windows 主机调查；不等同于 iOS 安装设备听测。

## 已确认：插值下方音箱误扣直达声

当前 Apple HRTFHQ 的部分 360RA 下方音箱没有精确测量锚点，需要使用
所选下半球测量插值。`NativeHrtfSet::speaker_ir` 原先返回插值 dry 和
全零 wet；但这里 wet 表示完整 room 响应，而非单独的 residual。

`cinema::mix` 按 `D + w * (R - D)` 合成。因此 R=0、w=0.04 会得到
0.96D，再叠加固定 shared bank，意外扣去 4% 的直达声。先去掉固定
bank 后的独立对照实测拟合增益 `0.9599999984`，即 `−0.354575 dB`，
拟合后最大残差约 `1.34e-8`，与该错误相符。

修正为 measured-lower 插值返回 `wet == dry`，表示零反射残差。固定
shared bank 仍通过原来的路径叠加；没有更改测量、位置、历史 KU100
配方、默认反射强度或全局音量。这项修复的作用范围是对应的插值下方
音箱，不能解释所有 E-AC-3/JOC 歌曲的普遍听感问题。

## 修正调查对照入口

旧 `diagnostic_without_spatial_residual()` 只把旧空间线索增益设为零，
当前 integrated shared bank 不使用该增益，因此对 Apple 配方并未真正
移除反射。现在 test / 显式 `pcm-diagnostic` 下的零增益诊断标记也会跳过该 bank 的叠加；
保留原有准备长度、活动路由和重新配置行为。正常公开 setter 不接受零，
该改动不改变生产增益控制的语义。

新增检查分别验证完整 bank 的直接合成公式，以及 Atmos/360RA 两种
布局下去反射对照的长度、路由、重配和各音箱 dry 响应。旧实现先失败；
修正诊断后还复现了上述 0.96D，随后修正 measured-lower 数据语义。

## 真实歌曲对照的范围

`packages/core/examples/joc_scene_pipe.rs` 是显式运行的有界主机工具，
最多读取 250 个原生 JOC 输出帧，通过 stdout 二进制管道传递 PCM、
元数据和已解码的参考测量。不向文件写入 PCM，不进入导入/打开/播放
流程。Windows 调查线程使用显式栈大小，避免调试构建解码器在默认主
线程栈上溢出；这不是手机播放修复。

`mix_parity_probe::real_joc_scene_stage_ablation` 使用从 1024 IPA 解出的
542 方向 Apple dense 与匹配 fallback，分别检查 Egaku、ado 两个已有
本地片段，各前 250 AU / 8 秒。每种对照重用同一份已解码 PCM 和原始
事件，不调整对象电平、相位或位置来制造差别。

固定头姿，音量平衡和 Apple 对齐开启。对照使用播放器当前首个满足
57 blocks 条件的 decoded speaker reference，按现有 `master_gain` 公式
选一次 programme gain；不误用 dialnorm 代替当前音量平衡。所有模式
使用同一固定 gain。此处是手动离线调查对原生已有逻辑的复现，不是新
增开播分析。帧路由复现本语料的稳定对象声明和同目标去重，不认证完整
移动端调度、输出队列或设备响度。

模式包括增强关闭基线、当前默认、默认强制慢路径，以及每次只停用
前方公共声、细节增强、反射/包围场、固定反射的四种对照。只保存差异
指标、每 AU 的标量状态和测试日志；不导出试听音乐或歌曲 PCM。

对应工具与结果均为调查用途，不自动成为产品开关或新的混音配方。

主机工具可使用已有 `pcm-diagnostic` feature 单独构建
`apps/native-renderer/examples/joc_scene_stages.rs`，避免优化编译整套测试。
诊断计数、慢路径选择和只读状态访问仅在 test / 此 feature 下编入，
正常移动端不启用。没有修改打包 workflow 或添加打包测试。

## 最终结果与无效对照的更正

第一轮直接调用 `set_presentation(false)`，但 `Engine::render_into` 在每次
回调开始会按当前原生设置恢复 presentation，因而该项旁路没有保持。
这不能证明产品增强没生效。最终 v2 使用仅供调查的持续旁路，并在每
个 AU 的回调后断言实际活动状态。增强关闭基线与 field 旁路的状态均
为 false，其余模式均为 true，覆盖全部 3500 次回调。

最终记录：`D:/SDA/output/joc-actual-profile-stage-ablation-v2-20261207.json`。
旧无 v2 文件中的 field 旁路项无效，不用于结论。每段各 7 模式，共
14 次实际原生渲染，按原样保留音频和事件；差异统计统一跳过首秒。

| 每次停用一项，相对于默认的 PCM 相对 RMS 差异 | Egaku | ado |
| --- | ---: | ---: |
| 前方公共声重混 | 14.36% | 19.14% |
| 细节增强 | 4.70% | 2.43% |
| 反射/包围增强 | 15.98% | 11.56% |
| 固定反射 bank | 12.23% | 12.94% |

这些是波形差异，不是听感改善或劣化的百分比；各项有信号依赖关系，
不能相加。前方公共声层会把左右物理组的共同分量送到居中的响应并
施加已接受的 presence。反射/包围层也明显改变波形；它在实际图中
确实生效。没有根据这些数值移除既有用户接受的处理。

真实歌曲快/慢路径的最大逐样本差异分别约 `2.273e-7`、`2.534e-7`，
相对 RMS 误差约 `1.296e-6`、`5.520e-7`，符合浮点计算差异。两种
执行路径均正确推进 384000 帧；强制慢路径计数为 0，默认路径计数
非零。所有模式的保护最小增益为 1，整体 output ducking 为 0 dB。
这两个片段中的差异不能归因于整体限幅、整体响度压低或批处理丢音。

两段采用的既有首个可用参考 programme gain 都为 0 dB，后续不重新
选增益。前方公共声自身的标量增益在 Egaku 为约 `0.881..1.122`，ado
为约 `1..1.285`，这是该增强层现有的内容相关归一化，并非节目总音量
推子；本轮只记录，没有把它误标成解码失败或未经听测更换配方。

13 项相关 HRTF 原生检查通过，包括 16 个实际渲染脉冲场景、测量锚点、
头姿/移动、callback partition、重载及新增的下方直达声/诊断语义检查。
日志：`D:/SDA/output/hrtf-lower-fix-native-tests.txt`。实际设备听感和
普遍 JOC 音乐问题仍未确认解决；本轮没有新 IPA。

最终源码另复核两项定向回归（2/2，通过），并检查不启用调查 feature
的生产 library。结果分别在
`D:/SDA/output/hrtf-lower-fix-final-targeted-tests.txt`、
`D:/SDA/output/hrtf-lower-fix-production-check.txt`；两项是前述 13 项的
子集，不重复计数。调查程序单独构建/执行，不加入移动端流水线。

复现入口（路径和输出文件需自行指定，输出拒绝覆盖既有记录）：

```powershell
cargo +1.98.0-x86_64-pc-windows-msvc build --config 'profile.dev.package.eac3.opt-level=2' --manifest-path packages/core/Cargo.toml --no-default-features --example joc_scene_pipe
cargo +1.98.0-x86_64-pc-windows-msvc build --config 'profile.dev.package.sda-native-renderer.opt-level=2' --config 'profile.dev.package.rustfft.opt-level=2' --manifest-path apps/native-renderer/Cargo.toml --no-default-features --features pcm-diagnostic --example joc_scene_stages
# SDA_SCENE_PIPE: joc_scene_pipe.exe 的绝对路径
# SDA_SCENE_INPUTS: 本地输入路径的 JSON 数组，最多 7 个
# SDA_SHARED_PROFILE_MANIFEST: 已解包的 dense 清单（保留匹配 fallback）
# SDA_SCENE_STAGE_REPORT: 新 JSON 输出路径
# 然后运行 joc_scene_stages.exe；不使用音频设备，也不生成 PCM 文件。
```
