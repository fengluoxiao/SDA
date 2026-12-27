# 通用完全扩散场调音层

## 行为

设置中的“使用完全扩散场调音”是一个独立的原生双声道 DSP 开关：

- 对任意耳机或扬声器的 SDA 输出使用同一组固定频响参数，系数按当前原生输出采样率生成。
- 叠加在现有 `.sdaheadphone` 或其他输出设备补偿之后，不替换、不修改这些配置。
- 不读取耳机名称、设备 ID、蓝牙地址或 `.sdaheadphone` 内容。
- 不分析歌曲，不创建响度或音频缓存，不增加打开文件后的等待。
- 播放中开关使用 50 ms 原生淡变切换；会话重置、定位和下一首歌会保留当前选择。
- 使用文件混音参数（SDAR）或硬件监听旁路输出设备补偿时，同样旁路这一通用调音层。
- 被旁路时滤波器历史仍继续推进，退出文件混音或硬件监听旁路后不会恢复旧音频状态。

该层只在 SDA 双声道输出路径中生效。360RA／Audio Vivid 或立体声的 Apple 系统空间音频旁路 SDA 共享渲染时，不经过该层。

## 曲线定义

曲线不是 Sennheiser 官方公布的扩散场目标，也不是对未知耳机的自动校准。它是两条已发布数据的平滑差值：

1. oratory1990 测量的 Sennheiser HE 1 / Orpheus 2 原始响应；
2. AutoEq 的 GRAS KEMAR diffuse-field 目标响应。

数据固定在 AutoEq 提交 `7ae0f56d53074872b028649617a22bbb4232feb7`：

- [HE 1 原始测量](https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/measurements/oratory1990/data/over-ear/Sennheiser%20HE%201%20Orpheus%202.csv)
- [GRAS KEMAR diffuse-field 目标](https://raw.githubusercontent.com/jaakkopasanen/AutoEq/7ae0f56d53074872b028649617a22bbb4232feb7/targets/Diffuse%20field%20GRAS%20KEMAR.csv)

在 20 Hz–20 kHz 对数频率网格上计算 `HE 1 − GRAS KEMAR DF`，以约三分之一倍频程平滑后拟合为 5 段 RBJ biquad：

| 类型 | 频率 | Q | 增益 |
| --- | ---: | ---: | ---: |
| Low shelf | 100 Hz | 0.66 | +5.1 dB |
| Peaking | 215 Hz | 0.40 | +2.0 dB |
| Peaking | 2030 Hz | 0.89 | −4.3 dB |
| Peaking | 8980 Hz | 1.50 | −2.6 dB |
| High shelf | 10160 Hz | 1.15 | −2.3 dB |

固定前级为 −5.8 dB。滤波器峰值约 +5.24 dB，前级后保留约 0.56 dB 数值余量。拟合对平滑目标在 20 Hz–20 kHz 的误差为 0.090 dB RMS、0.234 dB 最大误差。滤波器按当前原生输出采样率实时生成系数，44.1、48 和 96 kHz 的 40 Hz 响应一致，8 kHz 响应差异小于 0.3 dB。

## 适用范围

这条曲线表达的是 HE 1 相对扩散场目标的固定音色偏差。把它应用到任意输出时，只会加入相同的幅度偏移；它不知道当前耳机距离扩散场目标原本有多远，因此不能把任意耳机变成实测扩散场耳机，也不能替代个体耳廓、佩戴和耳机单元测量。固定前级和系统峰值保护会共同防止数字削波，但不能恢复源文件已经丢失的带宽。

## 验证

- `output_device` 单元测试检查 44.1、48、96 kHz 下的 5 段系数、双耳一致性、固定余量、目标频响和无延迟变化的淡变。
- `listening_profile` 单元测试检查该层不替换现有输出 bank、对普通输出同样生效、会话重置后保留，以及实际最终混音在 40 Hz 和 8 kHz 达到固定传递值。
- 移动端与桌面偏好保留旧四字段 JSON 的兼容性，新字段为 `diffuseFieldTuning`，默认 `false`。
