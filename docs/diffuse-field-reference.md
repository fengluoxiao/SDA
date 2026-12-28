# 逐耳 HRTF 扩散场均衡（`sda-hdf-dtf-v1`）

设置中的“使用完全扩散场调音”处理的是当前 HRTF/BRIR 系数库，而不是节目音频。它为左右耳分别估计扩散场传递幅度，设计一对共同的线性相位 FIR，并用它均衡 HRTF 的直达响应。它不分析歌曲，不读取歌曲开头，不生成响度或节目 PCM 缓存。

当前实现入口是 `apps/native-renderer/src/diffuse_field.rs`，由 `apps/native-renderer/src/hrtf.rs` 接入 HRTF bank，再由 `apps/native-renderer/src/lib.rs` 中的设置和渲染路径使用。历史上的固定输出曲线和逐声源近似已经退出这条路径；旧配置中的 `perSourceDiffuseField` 字段只用于反序列化兼容，读取和写入时都会归零。

## 它解决什么问题

对一个测得的双耳传递函数，可以把每只耳的响应写成扩散场分量和方向谱形之比：

\[
\left|H_e(f,\Omega)\right|
=
\operatorname{HDF}_e(f)\,
\left|\operatorname{DTF}_e(f,\Omega)\right|,
\qquad e\in\{L,R\}.
\]

这里 `Ω` 是声源方向，`HDF` 是扩散场传递幅度，`DTF` 可理解为去除扩散场平均传递后剩下的方向谱形。当前实现只估计并反向均衡逐耳 `HDF`，不重建复数 `DTF`。因此同一只耳的所有方向都乘同一个 FIR，方向之间的相对谱形和相位关系仍来自原始测量；左右耳使用各自估计的 `HDF`，所以左右耳之间的频响平衡会改变，原始 ILD 不能宣称完全不变。

这项功能只校准 HRTF/BRIR 资产自身的扩散场平均。它不知道耳机单元、耳罩耦合、漏音、佩戴状态或耳道入口处的实际响应，因而不能替代 HpTF 测量、`.sdaheadphone` 或其它输出设备补偿，也不是歌曲响度归一化。

## 扩散场平均与球面权重

代码对每个方向 `m` 的直达 HRIR 左、右耳分别做 FFT，并在正频率上计算功率：

\[
P_e(f)
=
\sum_{m=1}^{M} w_m
\left|H_e(f,\Omega_m)\right|^2.
\]

`H_e` 只取 `StereoIr.dry`，房间尾音 `wet` 不参与扩散场估计。左右耳完全分开计算。

球面面积权重 `w_m` 用 Fibonacci 球面近似 Voronoi 立体角：

1. 将每个测量的方位角、仰角转换为单位方向向量。
2. 在单位球面上均匀生成
   \[
   S=\operatorname{clamp}(32M,\ 16384,\ 65536)
   \]
   个 Fibonacci 采样点。
3. 每个采样点按最大点积归入最近的一个测量方向，得到计数 `c_m`。
4. 没有采样落入的方向给 `c_m = 0.5`，随后把所有计数归一化，使 `Σ w_m = 1`。

这一步避免密集测量区域在平均中占据过大的面积。它是对连续球面立体角的数值近似；测量网格本身的覆盖范围仍决定结果是否完整。

### 三分之一倍频程功率平滑

对每个 FFT 频点 `f`，代码在

\[
\left[f/2^{1/6},\ f\cdot2^{1/6}\right]
\]

之间取 15 个对数等距点，对 `P_e` 做线性插值并算术平均，得到平滑功率 `\bar P_e(f)`。随后取平方根：

\[
\operatorname{HDF}_e(f)=\sqrt{\bar P_e(f)}.
\]

平滑作用于功率，不是 dB 值；因此它对应真正的三分之一倍频程平均能量。频带端点被限制在当前 FFT 的 Nyquist 以内。

## 共同 1 kHz 参考、正则化与频带限制

左右耳在 1 kHz 处的 HDF 先线性插值，再取算术平均作为共同参考：

\[
R=\frac{1}{2}
\left(\operatorname{HDF}_L(1000)+\operatorname{HDF}_R(1000)\right).
\]

每只耳的目标比值为：

\[
r_e(f)=\frac{\operatorname{HDF}_e(f)}{R}.
\]

逆滤波不是直接取 `1/r`，而是使用正则化形式：

\[
g_{\mathrm{reg},e}(f)
=
\frac{r_e(f)}{r_e(f)^2+\varepsilon}(1+\varepsilon),
\qquad \varepsilon=10^{-3}.
\]

当 `r_e = 1` 时，上式严格等于 1。正则化抑制窄谷附近过大的提升，并把结果限制在：

\[
g_{\mathrm{bounded},e}(f)
=
\operatorname{clamp}
\left(g_{\mathrm{reg},e}(f),
10^{-6/20},
10^{+6/20}\right),
\]

即每只耳最多 `-6 dB` 到 `+6 dB`。

频带权重 `b(f)` 为：

\[
b(f)=
\begin{cases}
0, & f<80\ \text{Hz}\ \text{或}\ f>16\ \text{kHz},\\
\frac{1}{2}\left[1-\cos\left(\pi\frac{f-80}{125-80}\right)\right],
   & 80\le f<125\ \text{Hz},\\
1, & 125\le f\le 14\ \text{kHz},\\
\frac{1}{2}\left[1+\cos\left(\pi\frac{f-14000}{16000-14000}\right)\right],
   & 14\ \text{kHz}<f\le 16\ \text{kHz}.
\end{cases}
\]

最终幅度响应为：

\[
g_e(f)=1+b(f)\left(g_{\mathrm{bounded},e}(f)-1\right).
\]

因此，标称工作带是 `100 Hz–14 kHz`；完全平坦的权重从 `125 Hz` 开始，`100 Hz` 位于低频余弦过渡带内，权重约为 `0.413`。`80 Hz` 以下和 `16 kHz` 以上保持单位增益。文档和界面不应把 `100 Hz–14 kHz` 误写成平坦通带。

## 257-tap FIR、相位与 ITD

频率响应用以下参数离散化并设计 FIR：

| 参数 | 当前值 |
| --- | ---: |
| 算法标识 | `sda-hdf-dtf-v1` |
| FIR 长度 | 257 taps |
| 中心/共同群延迟 | 128 samples |
| 正则化 | `1e-3` |
| 单耳最大修正 | ±6 dB |
| 面积采样 | 每个方向 32 点，限制在 16,384–65,536 点 |
| 1/3 倍频程采样 | 15 点 |
| 设计 FFT 最小长度 | 4096 |
| 采样率限制 | 低于 32 kHz 时拒绝 |

设设计 FFT 长度为

\[
N=\max\left(\operatorname{nextPow2}(\text{maxDryTaps}+256),4096\right).
\]

设计过程如下：

1. 在 `0..N/2` 上填入 `g_e(f)`，并对负频率做实偶对称镜像，得到零相位实频响。
2. 做 IFFT，提取以中心偏移 `-128..+128` 为范围的 257 个系数，循环索引回到 `0..N`。
3. 对系数做中心对称化，得到精确线性相位的对称 FIR。
4. 截断会轻微改变 1 kHz 响应，因此按每只耳的正则化目标值重新缩放 257 个系数，使最终 FIR 达到各自在 1 kHz 的目标增益；当两耳在 1 kHz 的比值接近 1 时，两耳都收敛到共同参考。
5. 系数以 `f32` 保存。当前实现没有在截断后额外乘 Hann 窗。

对称 FIR 的中心位于第 128 个 tap。作为因果滤波器，它的相对群延迟是 128 个采样；两只耳使用同一个线性相位延迟，所以原始左右耳到达时间差不会被滤波器重新排列。保留的是：

- 原始 HRIR 的 ITD；
- 每只耳内不同方向之间的相位差；
- 每只耳内不同方向之间的相对谱形。

左右耳 FIR 可以不同，而且各自都以共同 1 kHz 参考设计，所以共同耳间频响平衡、ILD 和总电平可以发生变化。`Report` 中的 `before_hdf_db` / `after_hdf_db` 记录 250 Hz、1 kHz、8 kHz 的逐耳 HDF，`max_correction_db` 记录截断前目标增益的峰值修正，`max_ild_change_db` 记录上述三个检查点的 ILD 变化；不能把“保留 ITD”表述成“保留全部双耳线索”。

## 房间残差公式

对某个方向的左、右耳分别记直达响应为 `D_e`，完整房间响应为 `W_e`，旧房间残差为：

\[
R_e=W_e-D_e.
\]

设逐耳均衡 FIR 为 `h_e`，应用后的直达响应为：

\[
D'_e=h_e * D_e.
\]

代码保留旧房间残差样本，只把它整体延迟 128 个采样，以对齐新 FIR 的共同群延迟：

\[
W'_e=D'_e+z^{-128}R_e.
\]

等价地：

\[
R'_e=W'_e-D'_e=z^{-128}(W_e-D_e).
\]

这条规则同时用于：

- `equalize_bank` / `apply_filter_to_bank` 对 HRTF/BRIR 系数库的预处理；
- `Filter::apply_with_residual` 对独立房间档案中直达响应和完整 wet 响应的运行时处理。

在 `mixed_speaker` 调用 `apply_with_residual` 时，参数名虽然叫 `room_left` / `room_right`，传入的是完整 wet BRIR `W_e`，代码内部用 `W_e - D_e` 得到残差。若 HRTF 只有直达响应而没有 wet 数据，则新 wet 直接复制新 dry。

这意味着扩散场均衡只改变直达 HRIR，不把房间反射重新染成扩散场均衡后的方向谱形。对于强反射或混响节目，直达声和残差之间的音色关系仍可能与直接均衡整个 BRIR 不同；这是当前算法有意的边界。

## 资产来源与防重复处理

算法不能仅凭音频或文件名判断一个 HRTF 是否已经由发布方做过扩散场均衡。当前通过清单中的 `processing.diffuseField` 元数据决定是否处理：

```json
{
  "state": "unverified",
  "preparation": "none",
  "method": null,
  "perEar": true
}
```

当前解析规则如下：

| `state` | `preparation` | `method` | 结果 |
| --- | --- | --- | --- |
| `publisher-equalized` | `none` | `sadie-ii-two-stage-dfe` | 视为发布方已完成，不再处理 |
| `unverified` | `none` | `null` | 可播放原始 bank；没有预计算系数时拒绝开启扩散场调音 |
| `not-equalized` | `none` | `null` | 可播放原始 bank；没有预计算系数时拒绝开启扩散场调音 |
| `unverified` | `sda-hdf-dtf-v1` | `sda-hdf-dtf-v1` | 读取并校验 `diffuseFieldFilter`，不再现场设计 |
| `not-equalized` | `sda-hdf-dtf-v1` | `sda-hdf-dtf-v1` | 读取并校验 `diffuseFieldFilter`，不再现场设计 |
| `publisher-equalized` | `none` | 其它/缺省 | 未知组合会被拒绝，不能静默猜测 |

另外还有三条约束：

- `perEar` 必须为 `true`，否则清单被拒绝。
- 若 `state` 为 `publisher-equalized` 且同时要求 `preparation: "sda-hdf-dtf-v1"`，加载会报错，避免重复均衡。
- `preparation: "sda-hdf-dtf-v1"` 必须同时声明 `method: "sda-hdf-dtf-v1"` 和有效的 `processing.diffuseFieldFilter`；`preparation: "none"` 的未处理状态不得残留任何 `method`。缺失或损坏的预计算系数会在加载时被拒绝，不会被静默当作未处理资产。

缺少 `processing.diffuseField` 的旧清单按来源名称回退：`source.name` 中包含区分大小写的 `SADIE II` 时视为 `publisher-equalized`，其它资产一律视为 `unverified`。没有预计算系数的旧个人或第三方资产仍能播放原始 HRTF，但开启扩散场调音前需要重新导入或重新生成资产。已知已经按其它方法做过扩散场均衡的资产，应提供明确元数据，而不是仅依赖名称。

预计算系数保存在 `processing.diffuseFieldFilter`，记录 `schemaVersion`、算法标识、采样率、tap 数、源 HRTF 摘要、系数摘要以及左右耳各 257 个 `f32` 系数。载入时会同时核对 `sourceSha256` 和 `filterSha256`，防止系数与当前 HRTF 样本不匹配或清单被截断。该对象只包含静态 HRTF 系数，不包含歌曲或节目 PCM。

### Apple `HRTFHQ` 资产

仓库中的 Apple 资产由 `scripts/apple-spatial-reference.swift` 用 macOS 公开的 `AVAudioEnvironmentNode` 与 `.HRTFHQ` 离线合成脉冲响应捕获，采样率 48 kHz，保存为左右耳交织的 `f32le` 核。它记录的是公开 API 的合成测量：

- 不是 Apple Music、个性化空间音频、AirPods DSP 或 Atmos 解码器的参考测量；
- Apple 官方文档只说明 `HRTFHQ` 是频率响应和三维定位有所改进的高质量 HRTF 算法，没有声明它已经完成扩散场均衡；
- 因此当前清单保留 `unverified` 来源状态，并同时保存已由 `scripts/prepare-diffuse-field-filters.mjs` 在资产构建阶段生成的 `sda-hdf-dtf-v1` FIR；播放时直接读取系数，不现场设计。

捕获脚本会检查重复脉冲一致性、输入幅度线性关系和 2/15 个同向声源叠加，阈值均为 `-60 dB`。这些检查只证明捕获核在所测条件下是线性时不变的，不能证明它已经扩散场均衡，也不能证明其主观音质。

### SADIE II 资产

当前仓库使用的 SADIE II/KU100 HRTF 与 BRIR 清单标记为：

```json
{
  "state": "publisher-equalized",
  "preparation": "none",
  "method": "sadie-ii-two-stage-dfe",
  "perEar": true
}
```

依据是 Armstrong 等人的 SADIE II 论文，Applied Sciences 2018, 8(11), 2029，第 9–10 页明确写明：

- 数据库中所有测量都做扩散场均衡；
- 每只耳分别计算功率平均，并按相邻测量的立体角加权；
- 均衡分窗前后两个阶段执行；
- 第一阶段使用三分之一倍频程平滑，第二阶段在加窗后使用五分之一倍频程平滑；
- 逆滤波使用 Kirkeby–Nelson 正则化和线性相位 FIR。

因此，SDA 遇到 `publisher-equalized` 的 SADIE II 资产时返回单位滤波器，不修改任何 dry/wet 样本；开关只记录当前选择，结果逐样本 bit-exact。SDA 自己的 `sda-hdf-dtf-v1` 是单阶段 1/3 倍频程实现，不应叠加到 SADIE II 已发布的两阶段结果上。

当前 KU100 清单记录来源为 SADIE II Database V2.2、Zenodo DOI `10.5281/zenodo.12092466`、Apache-2.0；HRIR 为 Genelec 8010、半径 1.2 m，BRIR 为 Genelec 8030/40、半径 1.5 m。个人 HRTF 的 SOFA 与参数化生成器也显式写入 `unverified`，因为导入文件没有足够证据表明发布方做过扩散场均衡。

## 运行路径、切换与旁路

“使用完全扩散场调音”默认关闭。它有两处生效点：资产加载时选择预先均衡的 HRTF/BRIR 系数库；独立房间档案在 `mixed_speaker` 中通过保留的 `Filter` 均衡直达 BRIR 并保留房间残差。两条路径使用同一组逐耳 FIR。

- 内置 Apple 系数在资产构建时预计算；桌面端和 iOS 的个人 HRTF 在导入或旧档案迁移时调用原生准备工具。播放器打开歌曲时只读取清单中的 257-tap 系数，校验源样本与系数摘要，再应用静态 FIR；不会读取节目音频，也不会在打开文件时设计滤波器。
- 没有预计算系数的旧资产以 raw bank 正常载入；关闭开关可用。尝试开启时，原生层在修改任何状态前拒绝，并提示重新导入或重新生成。
- 切换开关时，`set_diffuse_field_enabled` 预检主 HRTF 和 companion bank，选择 raw bank 或 diffuse-field bank，并使原生卷积 bank 失效后重建。任何一边缺少 bank 时不会发生半切换。
- 关闭开关会回到原始 HRTF 系数；该回退在测试中要求逐样本 bit-exact。
- 再次发送相同设置不会重新启动 HRTF 准备。
- `replace_hrtf` 会按当前设置选择新资产的 bank，因此切换预设后偏好仍然保留。

这里没有歌曲响度分析、开头音频采样、节目动态估计或 PCM 持久化。处理对象只有 HRTF/BRIR 的静态冲激响应；播放过程中的卷积历史仍由原生播放器正常维护。预计算发生在构建、导入或档案迁移阶段，不属于打开歌曲后的内容分析。在当前开发机的 release 探针中，载入 542 方向的 Apple dense 资产共约 299 ms，其中源摘要约 32 ms、应用预计算 FIR 约 4 ms、构建 DFE grid 约 0.04 ms；主要成本是读取静态 HRIR 与既有共享清晰度处理，不是现场设计扩散场 FIR。

不同播放路径的语义如下：

- **SDA Spatial 双耳路径**：使用当前 HRTF/BRIR bank；当资产需要校正且开关开启时生效。
- **360RA / Audio Vivid 的 Apple 系统空间音频**：12 声道交给系统空间化，旁路 SDA 共享渲染；设置界面在该路径活动时禁用此开关。
- **SDAR authored playback**：文件自带混音与调优参数优先。界面禁用试听参数编辑，原生 `set_listening_profile` 也会拒绝在 authored 模式下覆盖设置，因此不能假设该开关可叠加到 authored chain。
- **硬件监听**：扩散场校正位于 HRTF/BRIR 系数层，不是旧的最终混音输出 EQ。`set_diffuse_field_enabled` 没有因 `hardware.enabled` 自动切回 raw bank；若硬件监听路径调用带 HRTF 的扬声器 bank，该 bank 会包含已选中的扩散场均衡。硬件链路补偿本身仍由监听配置单独控制，不能把“硬件监听”概括为自动旁路此层。
- **`.sdaheadphone` / 输出设备补偿**：在 HRTF/BRIR 卷积和立体声合并之后独立运行。扩散场开关不修改 `.sdaheadphone`、设备绑定或耳机补偿链，也不替代它们。

## 适用范围与局限

1. **只处理 HRTF/BRIR 的平均扩散场响应**。它不是通用耳机频响修正；对任意耳机，它不会测量或消除耳机本身的 HpTF、漏音、佩戴差异或耳罩共振。
2. **只保留原始方向谱形，不合成新的个体 HRTF**。非个体 HRTF 原有的前后混淆、个体耳廓不匹配和测量网格缺口不会被消除。
3. **只均衡直达 HRIR**。房间残差保持原样本并延迟 128 采样，所以有混响的 BRIR 不会得到完整扩散场均衡。
4. **有明确的频带与幅度边界**。80 Hz 以下和 16 kHz 以上不处理，14–16 kHz 和 80–125 Hz 平滑淡出；单耳修正限制为 ±6 dB，且使用 1/3 倍频程功率平滑。
5. **FIR 长度有限**。257 taps 会截断目标响应，并带来 128 采样共同群延迟。它保留原始 ITD，但左右耳的不同修正会改变 ILD 和耳间频谱差。
6. **1 kHz 是共同标尺，不是绝对目标**。代码让左右耳都对齐到共同 1 kHz HDF 参考，因此可能改变整体输出电平；它与响度平衡、Apple 响度对齐和峰值保护是不同机制。
7. **依赖来源元数据**。若资产被错误标成 `publisher-equalized`，SDA 不会再次校正；若已完成其它扩散场均衡却缺少标记，SDA 会再处理一次。
8. **Apple 资产的范围有限**。`AVAudioEnvironmentNode` 的 `HRTFHQ` 离线合成响应不等同于 AirPods、Apple Music 或消费者系统空间音频的真实处理链。
9. **没有主观听感保证**。频响、ITD、残差和位精确性可以测试；是否在某个耳机或某首歌上“更好听”仍需独立听音验证，不能由单元测试推断。
10. **插值顺序仍是一个保守限制**。当前实现先对测量 HRIR 逐耳施加共同 FIR，再用现有 `Grid` 对均衡后的 HRIR 做对齐、相干混合与插值。由于 `Grid` 包含幅度/相关性相关的非线性步骤，结果不等同于“先在原始 HRIR 网格上插值，再对插值结果施加同一 FIR”；后者更接近线性滤波与插值的交换顺序，但会牵动直达声、移动对象、房间残差、扬声器 bank 和共同延迟的全部路径，尚未在本版本中切换。

## 验证方法

当前原生测试覆盖以下不变量：

- `diffuse_field::tests::per_ear_hdf_is_equalized_independently_to_a_flat_common_target`：在左右耳 HDF 明显不同的合成 bank 上，检查均衡后两只耳的 HDF 在 250 Hz–12 kHz 检查点趋于共同平坦目标、1 kHz 左右耳差收敛，且峰值修正不超过 ±6 dB；该合成夹具还要求 ILD 变化不超过 3 dB。
- `diffuse_field::tests::common_linear_phase_filter_preserves_itd_and_directional_spectra`：检查多个方向的左右耳互相关到达差和主峰 ITD 最多变化 1 个采样，并检查 500 Hz、1 kHz、3 kHz、6 kHz、10 kHz 的前后方向谱形比误差小于 0.1 dB。
- `diffuse_field::tests::room_residual_is_time_aligned_and_exact`：同时比较系数库预处理与 `Filter::apply_with_residual` 的结果，检查残差按 128 采样延迟后保持原值，且新 wet 与新 dry 的组合一致。
- `diffuse_field::tests::precomputed_filter_matches_designed_bank_without_runtime_design`：检查预先计算的系数与资产准备阶段设计的 bank 一致，而运行时应用路径不重新设计滤波器。
- `diffuse_field::tests::publisher_equalized_bank_is_bit_exact`：检查发布方已均衡资产使用单位滤波器、HDF 摘要不变、全部 dry/wet 样本不被修改。
- `hrtf::raw_tests::diffuse_field_provenance_rejects_contradictory_preparation_records`：检查发布方已均衡、未处理、SDA 已准备三类合法记录，并拒绝 `publisher-equalized` 叠加 SDA、缺失或错误的 `method`、以及未处理状态残留 `method` 等矛盾组合。
- `hrtf::raw_tests::precomputed_diffuse_field_filter_validates_source_and_coefficient_digests`：检查预计算系数会拒绝错误源摘要、错误系数摘要、缺少准备声明等损坏组合。
- `hrtf::raw_tests::prepared_diffuse_field_bank_switches_atomically_and_reverts_bit_exact`：检查开启后切换到均衡 bank，关闭后恢复原始系数且逐样本一致。
- `hrtf::raw_tests::legacy_manifest_loads_raw_and_rejects_enable`：检查旧资产在 release 语义下可载入 raw bank，但缺少预计算系数时开启会失败；声明准备却缺系数或摘要损坏的资产会直接加载失败。
- `hrtf::raw_tests::missing_companion_bank_rejects_enable_before_primary_changes`：检查 dense 主 bank 与 companion 任一边缺少系数时，开启不会造成半切换。
- `listening_profile::renderer_tests::diffuse_field_switch_does_not_introduce_a_sample_discontinuity`：检查开关切换前后输出接缝无样本不连续。
- `listening_profile::renderer_tests::diffuse_field_switch_selects_prepared_hrtf_bank_atomically`：检查 PCM 队列保留、准备结果原子发布以及重复设置不重建。
- `listening_profile::renderer_tests::unavailable_diffuse_field_bank_rejects_switch_without_changing_preferences_or_graph`：检查缺 bank 时偏好、渲染图和准备编号均不被污染。
- `listening_profile::renderer_tests::publisher_equalized_sadie_bank_is_not_processed_a_second_time`：检查 SADIE II 开关不创建第二只均衡滤波器、不改变准备编号。
- `listening_profile::renderer_tests::engine_render_uses_hrtf_diffuse_field_for_objects_and_beds_and_ignores_legacy_field`：检查对象与声床都走 HRTF bank 扩散场路径，旧的 `perSourceDiffuseField` 不再改变渲染结果。

另有默认忽略的实资产探针 `diffuse_field::tests::real_hrtf_assets_preparation_probe`。它加载 Apple HRTFHQ 与 SADIE II 资产，输出准备耗时、前后 HDF、修正范围、ILD 变化与残差误差，便于检查真实网格上的数值行为；它不作为普通打包测试运行。

可在具备完整 Rust 构建工具链的环境中运行：

```powershell
cargo test --manifest-path apps/native-renderer/Cargo.toml --lib diffuse_field -- --nocapture
cargo test --manifest-path apps/native-renderer/Cargo.toml --lib hrtf::raw_tests -- --nocapture
cargo test --manifest-path apps/native-renderer/Cargo.toml --lib listening_profile::renderer_tests -- --nocapture
cargo test --manifest-path apps/native-renderer/Cargo.toml --lib real_hrtf_assets_preparation_probe -- --ignored --nocapture
```

对具体 HRTF 资产做数值审计时，应按本文公式独立计算：

1. 用同一套 Fibonacci 球面采样复算 `w_m`，确认权重总和为 1。
2. 比较均衡前后 `HDF_L`、`HDF_R` 在 250 Hz、1 kHz、8 kHz 的值；检查带内共同 1 kHz 目标，并确认报告的最大修正不超过 ±6 dB。
3. 检查左右耳 FIR 的中心对称性和 128 采样群延迟。
4. 对任意方向比较 `W'_e - D'_e` 与延迟 128 采样后的 `W_e - D_e`，确认房间残差不被二次染色。
5. 对 `publisher-equalized` 资产做逐字节或逐样本比较，确认开关前后 bit-exact。
6. 将客观频响、ITD、残差结果与实际听音分开记录；苹果捕获脚本的 LTI 检查只属于测量有效性验证。

## 来源与代码位置

- 核心算法：`apps/native-renderer/src/diffuse_field.rs`
- HRTF bank 与元数据解析：`apps/native-renderer/src/hrtf.rs`
- 设置校验与渲染接入：`apps/native-renderer/src/listening_profile.rs`、`apps/native-renderer/src/lib.rs`
- 预计算工具：`apps/native-renderer/examples/prepare_diffuse_field_filter.rs`、`scripts/prepare-diffuse-field-filters.mjs`
- Apple 合成响应捕获：`scripts/apple-spatial-reference.swift`
- Apple 清单：`assets/hrtf/apple-hrtfhq-v1/`
- 个人档案准备与迁移：`apps/desktop/personal-hrtf-diffuse-field.cjs`、`apps/mobile/modules/sda-core/ios/PersonalHrtfStore.swift`
- SADIE II/KU100 生成与清单：`scripts/build-hrtf.mjs`、`scripts/build-calibrated-hrtf.mjs`、`scripts/build-raw-ku100.mjs`、`scripts/build-mobile-ku100.mjs`
- 个人 HRTF 清单生成：`apps/desktop/personal-hrtf.cjs`、`apps/mobile/modules/sda-core/ios/PersonalHrtfResponseBuilder.swift`

发布方资料：

- C. Armstrong, L. Thresh, D. Murphy, G. Kearney, “A Perceptual Evaluation of Individual and Non-Individual HRTFs: A Case Study of the SADIE II Database,” *Applied Sciences* 8(11), 2029, 2018. DOI: <https://doi.org/10.3390/app8112029>. 核查用 PDF SHA-256：`9ccb40b35696f035be0fb28b3002d92c6f134502bd4ef3614c5bb0f17f7b9909`。
- University of York, SADIE II Database: <https://www.york.ac.uk/sadie-project/database.html>。
- SADIE II Database V2.2: <https://doi.org/10.5281/zenodo.12092466>。
- Apple `AVAudioEnvironmentNode`: <https://developer.apple.com/documentation/avfaudio/avaudioenvironmentnode>。
- Apple `AVAudio3DMixingRenderingAlgorithm.hrtfHQ`: <https://developer.apple.com/documentation/avfaudio/avaudio3dmixingrenderingalgorithm/hrtfhq>。
