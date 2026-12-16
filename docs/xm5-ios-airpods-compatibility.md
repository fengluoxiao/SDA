# WH-1000XM5 与 iOS 系统空间音频

检索日期：2026-12-16。用户反馈：WH-1000XM5 的空间听感不明显，AirPods Pro
2/3 正常。没有获得用户设备上的音频路由或耳机测量，不把频响或头追直接认定
为这次主观差异的唯一根因。

## 查到的开源项目

| 项目 | 阅读到的实际范围 | 与本需求的关系 |
|---|---|---|
| [LibrePods](https://github.com/kavishdevar/librepods) | 在 Android/Linux 上与真 AirPods 交换私有协议数据；README 的 VendorID spoofing 是让主机表现为 Apple 设备；头追空间音频仍有未完成说明 | 没有把索尼耳机仿真成 iOS 空间音频耳机的实现 |
| [OpenPods](https://github.com/adolfintel/OpenPods) | Android 上显示真 AirPods 的状态与电量 | 不提供 iOS 音频端或空间音频仿真 |
| [AppleJuice](https://github.com/ECTO-1A/AppleJuice) | 实验性的 BLE 接近配对广播模拟 | 弹窗出现不能证明音频链路、空间能力协商或头姿传输已经实现 |
| [PodsGrant Enhanced](https://github.com/LamKwong-99/PodsGrant-Enhanced) | Theos 越狱注入，处理新 AirPods/Beats 与旧 iOS 的 PID/配对兼容问题 | 不能据此推断 WH-1000XM5 在未越狱 iOS 上获得系统空间音频 |

目前没有找到经过验证、可以直接用于 WH-1000XM5 的现成开源方案。
这不等于证明所有硬件仿真或越狱路线都不可能；完整耳机端仿真需要独立验证
身份、能力协商、音频连接以及头姿通道，修改设备名或 BLE 广播不足以证明完成。
没有执行广播模拟、修改耳机固件或安装越狱组件。

Apple 的 [isSpatialAudioEnabled 文档](https://developer.apple.com/documentation/avfaudio/avaudiosessionportdescription/isspatialaudioenabled)
明确将该属性用于判断输出端口是否支持空间音频。允许音频进行空间化，和
实际输出设备具有该能力，是两个需要分别检查的条件。
[AVAudioEnvironmentNode](https://developer.apple.com/documentation/avfaudio/avaudioenvironmentnode)
也提供应用内三维渲染，但不等同于 AirPods 的系统空间音频或头追。

## 未越狱途径的进一步核对

Apple 官方的 [Apple Music 杜比全景声说明](https://support.apple.com/en-us/109354)
提供 Automatic / Always On / Off 选择。非自动识别耳机可在 Apple Music 中
选择“始终开启”；这是该应用对相应音乐内容的播放选项，不是将 XM5 变成
AirPods，也不会给 SDA 或其他应用解锁控制中心的头追/空间立体声权限。
[AirPods 控制指南](https://support.apple.com/guide/airpods/control-spatial-audio-and-head-tracking-dev00eb7e0a3/web)
另行说明了支持型号及 Fixed / Head Tracked 控制。

进一步按未越狱、TrollStore、耳机端仿真方向检索后，仍未找到可用于 XM5 的
已验证开源实现。TrollStore 本身是安装/签名工具，不能凭其存在推断已有耳机
端仿真或音频能力实现。检索到的广播演示、旧系统兼容补丁和音乐应用内部
渲染不能作为“XM5 已在未越狱 iOS 获得 AirPods 系统空间音频”的验收证据。
没有把搜索引擎的 AI 概览当作实现或兼容性依据。

## 本次实现

1. 设置显示当前音频输出的名称、输出端口 UID 和声音配置。名称只供显示，
   不用于判断型号。首次选择的 XM5 配置绑定到精确 UID；之后连接、切换耳机
   由原生通知自动选择。未知 UID、无绑定、有线插口和多个输出保持 reference。
   iOS 不公开通用蓝牙耳机的 MAC 或实际佩戴状态，UID 本身也不包含可用的型号
   证明；重新配对或系统变更可能需要重新确认绑定。
   Apple 的 [输出端口 UID 文档](https://developer.apple.com/documentation/avfaudio/avaudiosessionportdescription/uid)
   将其定义为端口的唯一标识；此处只做精确绑定，不解析 UID 来猜测厂商或型号。
2. 原生模块创建、音频路由/能力通知、回到前台和明确的设置操作负责更新设备
   选择；打开文件不读设备身份、不比较名称、不扫描蓝牙，只使用已选配置。
   已绑定 XM5 时，即使系统空间输出偏好开启，也使用 SDA 原生
   双耳渲染，避免将允许空间化误当作耳机一定支持系统空间输出。其他耳机的
   系统路线不改动。系统路线运行中更换耳机沿用既有后端生命周期；重新打开
   文件或进入下一首时才重新选择系统/原生后端。
3. 原生输出增加固定、温和的 XM5 宽带补偿：取 AutoEq/oratory1990 的 105 Hz
   低架、173 Hz 与 1327 Hz 宽带参数，使用原增益的 60%。不使用高 Q 窄带与
   10 kHz 高架。两耳使用相同系数，不交叉混音，不改变 HRTF 方向或伪造头姿。
4. 补偿在最终双耳混合后、输出保护前处理；有文件自带调优或硬件模拟时旁路。
   固定 -2 dB 余量在第一份 PCM 之前装入；没有歌曲分析、PCM 持久化或附加
   延迟缓冲。播放中更换输出时由原生层做 50 ms 过渡，重复状态不重新开始。
5. 诊断快照分别记录当前/目标补偿和系统空间音频支持状态。设置里只有展示与
   一次绑定操作，JS 延迟不阻塞原生选择。绑定时核对当前 UID，拒绝设备切换后
   的过期 UI 操作。UI 新增一组系统样式设置行，原有声音开关不迁移。

这是针对公开测量的候选补偿，不是个体耳机、佩戴或耳道校准。Sony App EQ、
自适应降噪、固件和密封状态会影响结果，iOS 路由信息不能读取这些设置。
正式试听应保持 Sony EQ 关闭及一致的降噪状态；仍需要用户在 XM5 上确认效果。
没有新增 Sony 在 iOS 上的头部姿态能力，也没有宣称已启用 AirPods 系统功能。

测量来源、固定版本、推导和许可在
`apps/native-renderer/assets/sony-wh1000xm5/profile.json`。原生脉冲与两个公开
测量曲线的独立对照由 `scripts/verify-xm5-output-response.py` 执行；指标只描述
频响误差、双耳传递与时序，不是空间感的听感评分。

## 本地验证结果

- 5 项原生补偿/完整引擎检查通过：UID 绑定与传输匹配、reference 精确旁路、两耳
  独立状态、重复选择/快速切换、完整输出链的时序与固定响应。
- 8 项既有耳机 FIR/切换/旁路检查通过；iOS C 边界的无引擎路由分类检查通过。
- 显式原生脉冲检查及独立 Python 校核通过：native/解析传递函数最大相对差
  `2.36e-8`，含 17 样本双耳时差和 0.7 幅比的最大传递误差 `3.70e-8`。
- 80–5000 Hz、415 个对数频点，剔除总体音量偏置后的曲线形状误差 RMS：
  oratory1990 `3.478 → 1.839 dB`，Rtings `2.790 → 1.335 dB`。这些是两个
  测量样本上的频响结果，不能等同于空间感改善或用户耳机实测。
- 含固定 -2 dB 余量后，完整频率扫描最大增益 `-0.083 dB`；没有附加延迟帧。

调查测试在本地单独执行；iOS 1030 打包继续使用 master 的共享入口及
`package-only`。尚未做 XM5、AirPods Pro 2/3 的安装后试听。

后续通用化设计见 [sdaheadphone 格式与跨设备调试规范](sdaheadphone-format.md)：
支持导入自定义二进制适配文件，手机参数只读，电脑编辑并按 IP 连接手机调试。
这些属于待实现能力，不代表 iOS 1030 已经支持。
