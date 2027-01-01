# 逐耳 HRTF 扩散场均衡与逐方向局部扩散场（`sda-hdf-dtf-v2`）

设置中的“使用完全扩散场调音”处理的是当前 HRTF/BRIR 系数库，而不是节目音频。它为左右耳分别估计扩散场传递幅度，设计线性相位 FIR，并用它均衡 HRTF 的直达响应；可选子项“逐声道／对象扩散场”进一步为每个实测方向准备局部扩散场 FIR。两条路径都不分析歌曲，不读取歌曲开头，不生成响度或节目 PCM 缓存。

当前默认准备版本为 `sda-hdf-dtf-v2`：全局单耳校正限制为 ±3 dB，逐方向局部修正和耳间残差限制为 ±1.5 dB。HRTFHQ 的旧系数在 8–12 kHz 有约 3–5 dB 的衰减；新界限保留部分高频 HDF 上扬。这个限幅是 SDA 的保守音色策略，不是 Apple 提供的 HRTFHQ 目标，也不构成主观听感已验收。运行时仍支持读取已保存的 v1 个人 HRTF 系数；新准备操作写出 v2。

当前实现入口是 `apps/native-renderer/src/diffuse_field.rs`，由 `apps/native-renderer/src/hrtf.rs` 接入 HRTF bank，再由 `apps/native-renderer/src/lib.rs` 中的设置和渲染路径使用。历史上的固定输出曲线和四段频带逐声源近似已经退出这条路径；现在的 `perSourceDiffuseField` 是绑定到原始 HRTF 测量网格的逐方向局部扩散场选择，而不是旧的节目内容近似。

## 它解决什么问题

对一个测得的双耳传递函数，可以把每只耳的响应写成扩散场分量和方向谱形之比：

\[
\left|H_e(f,\Omega)\right|
=
\operatorname{HDF}_e(f)\,
\left|\operatorname{DTF}_e(f,\Omega)\right|,
\qquad e\in\{L,R\}.
\]

这里 `Ω` 是声源方向，`HDF` 是扩散场传递幅度，`DTF` 可理解为去除扩散场平均传递后剩下的方向谱形。默认模式只估计并反向均衡逐耳全局 `HDF`，不重建复数 `DTF`；同一只耳的所有方向乘同一个 FIR，方向之间的相对谱形和相位关系仍来自原始测量。可选的逐声道／对象模式则在每个实测方向附近重新估计局部扩散场功率，并为该方向设计 FIR，因此会有界地改变方向之间的谱形与左右耳校正差。两种模式都不把歌曲内容当作扩散场测量。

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
10^{-3/20},
10^{+3/20}\right),
\]

即每只耳相对本库自身扩散场响应的谱形修正最多 `-3 dB` 到 `+3 dB`。密集／辅助库之间用于对齐绝对 1 kHz 参考的独立标量不包含在这个界限内，见下节。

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

### 密集主库与辅助库共享 1 kHz 参考

带 companion／fallback bank 的密集库（例如 `hrtf-dense` 与 `hrtf`）必须先由主库产生扩散场参考，再载入辅助库，不能各自按自己的 HDF 独立设计：

1. 主库仍按自身的球面加权 HDF 计算共同标量参考 `R`，均衡后左右耳在 1 kHz 的目标都是 `R`；
2. `filter_reference_1khz` 根据主库原始 bank 和实际 FIR 在 1 kHz 的幅度，记录每耳目标 `[T_L, T_R]`；对正常主库，两者都等于 `R`；
3. 辅助库若需要现场设计，把 `[T_L, T_R]` 作为外部参考传入 `equalize_bank_to_reference`。先按本库自身 HDF 完成有界 `±3 dB` 谱形校正，再乘每耳一个与频率无关的参考标量；该标量单独记入 `Report.shared_reference_gain_db`，可以为超过 `±3 dB`，因为两个库的绝对测量电平本来就可能不同；
4. 辅助库若使用 schema-v1 预计算 FIR，则先根据“原始 bank + FIR”计算当前 1 kHz 每耳输出，再用每耳一个与频率无关的正标量重新缩放全部 257 个系数，使 1 kHz 达到 `[T_L, T_R]`。标量只改变电平，不改变滤波器形状、线性相位、ITD 或共同 128 采样延迟。

这样，密集网格缺少某些物理音箱锚点而切换到标准辅助库时，两条库的 1 kHz HDF 与耳间平衡保持在同一参考上，不会因切换产生整体电平或 ILD 台阶。该参考对齐只约束 1 kHz 标尺；其它频率仍由各库的扩散场形状与测量网格决定。现场设计路径的 `Report.max_correction_db` 只记录前述有界谱形校正，跨库参考增益由 `Report.shared_reference_gain_db` 单独审计，不能把后者误报成超过 ±3 dB 的扩散场谱形修正；预计算路径在载入时直接执行同一标量缩放，不生成这份设计报告。

清单和 `processing.diffuseFieldFilter` 仍保持 schema v1，旧系数继续兼容。旧格式没有独立保存参考场，因此预计算路径的当前参考按“原始 bank 的扩散场 HDF × FIR 在 1 kHz 的幅度”推断，再与主库目标比较和缩放。主库与辅助库的共享清晰度策略、扩散场来源状态仍必须一致；任一边缺少可用 bank 时，开启操作在改变主库前失败。

## 257-tap FIR、相位与 ITD

频率响应用以下参数离散化并设计 FIR：

| 参数 | 当前值 |
| --- | ---: |
| 算法标识 | `sda-hdf-dtf-v2` |
| FIR 长度 | 257 taps |
| 中心/共同群延迟 | 128 samples |
| 正则化 | `1e-3` |
| 单耳谱形修正 | ±3 dB（不含独立共享参考增益） |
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

左右耳 FIR 可以不同，而且各自都以共同 1 kHz 参考设计，所以共同耳间频响平衡、ILD 和总电平可以发生变化。`Report` 中的 `before_hdf_db` / `after_hdf_db` 记录 250 Hz、1 kHz、8 kHz 的逐耳 HDF，`max_correction_db` 记录截断前有界谱形目标增益的峰值修正，`shared_reference_gain_db` 记录跨库共享参考的独立标量增益，`max_ild_change_db` 记录上述三个检查点的 ILD 变化；不能把“保留 ITD”表述成“保留全部双耳线索”。

## 逐方向双耳指标与汇总

`measure_direction_metrics` 对 bank 中每个方向同时计算均衡前后的以下指标，并保存在 `Report.direction_metrics_before` 与 `Report.direction_metrics_after`：

| 指标 | 定义 |
| --- | --- |
| `broadband_ild_db` | 完整直达 HRIR 的左右耳样本能量比，`10 log10(E_L / E_R)` |
| `interaural_phase_rad[3]` | 三个频段内左右耳复数互谱相位的等权平均，包含原始耳间到达差 |
| `broadband_coherence` | 左右耳归一化互相关的峰值绝对值，搜索范围为 `±1 ms` |
| `broadband_drr_db` | 左右耳合计直达能量与左右耳合计房间残差能量之比 |
| `band_drr_db[3]` | 同一能量比在三个频段内按 FFT 频点功率分别求和 |

频段边界固定为：

- 低频：`[125, 500) Hz`；
- 中频：`[500, 4 kHz)`；
- 高频：`[4 kHz, 16 kHz)`。

每个频段从 `ceil(low * N / sample_rate)` 到 `ceil(high * N / sample_rate)`（不含上界）累计 FFT 频点，并限制在正频率范围内。相位平均不使用普通复互谱 `L R*`：它在每个有效频点先归一化为单位相量

\[
\frac{L_k R_k^*}{|L_k|\,|R_k|},
\]

再取频段内平均值的主值角。这样逐耳扩散场 FIR 的正幅度变化不会因改变各频点权重而制造虚假的相位偏移。没有有效频点，或单位相量平均恰好抵消时，相位字段记为 `0`，因此它只是该退化条件下的数值占位，不应解释为“耳间相位为零”。

相干性字段是 `±1 ms` 延迟范围内的归一化互相关峰值绝对值，限制在 `[0, 1]`，不是 Welch 互谱相干函数，也不排除原始 ITD 造成的时移。DRR 把 `wet - dry` 当作房间残差，见下一节；没有 wet 或某只耳 wet 全零时，该耳残差为空，不产生虚假的 `-dry` 能量。

DRR 的无穷值采用确定规则：

| 直达能量 | 残差能量 | DRR |
| --- | --- | --- |
| `<= 0` | `<= 0` | `0 dB`（数值占位） |
| `<= 0` | `> 0` | `-∞ dB` |
| `> 0` | `<= 0` | `+∞ dB` |

比较前后 DRR 时，相同数值（包括同为 `+∞` 或同为 `-∞`）的变化为 `0`；有限值与无穷值互换，或任一值非数时为 `+∞`。相位变化按圆周差 `[-π, π]` 计算。`Report` 另外记录每个频段的最大相位变化 `max_phase_change_rad`、最大相干性变化 `max_coherence_change`、最大宽带 DRR 变化 `max_drr_change_db`，以及三个频段各自的最大 DRR 变化 `max_band_drr_change_db`。

## 房间残差公式

对某个方向的左、右耳分别记直达响应为 `D_e`，完整房间响应为 `W_e`，旧房间残差为：

\[
R_e=W_e-D_e.
\]

设逐耳均衡 FIR 为 `h_e`，应用后的直达响应为：

\[
D'_e=h_e * D_e.
\]

为了让扩散场校正既不把房间变干、也不把房间变湿，代码用左右耳共享的一个标量

\[
g=
\begin{cases}
\sqrt{\dfrac{\sum_e\lVert D'_e\rVert^2}
                   {\sum_e\lVert D_e\rVert^2}},
  & \sum_e\lVert D_e\rVert^2>10^{-20}
    \ \text{且}\
    \sum_e\lVert D'_e\rVert^2>10^{-20},\\
1, & \text{其它情况},
\end{cases}
\]

缩放旧残差，再整体延迟 128 个采样以对齐新 FIR 的共同群延迟：

\[
W'_e=D'_e+z^{-128}gR_e.
\]

等价地：

\[
R'_e=W'_e-D'_e=z^{-128}g(W_e-D_e).
\]

标量 `g` 在理想对齐下保持宽带直达／残差能量比，也就是保持宽带 DRR；因为两耳使用同一个 `g`，旧残差的左右耳能量比、到达时序和波形形状也保持不变。分频段 DRR 仍可能小幅变化：新直达响应经过频率相关 FIR，而残差只得到标量补偿。这个差别由 `max_band_drr_change_db` 如实报告，不能被“保持 DRR”掩盖。

这条规则同时用于：

- `equalize_bank` / `apply_filter_to_bank` 对 HRTF/BRIR 系数库的预处理；
- `Filter::apply_with_residual` 对独立房间档案中直达响应和完整 wet 响应的运行时处理。

在 `mixed_speaker` 调用 `apply_with_residual` 时，参数名虽然叫 `room_left` / `room_right`，传入的是完整 wet BRIR `W_e`，代码内部用 `W_e - D_e` 得到残差。若某只耳没有 wet 数据或 wet 全零，该耳按直达响应处理，不生成 `-dry` 伪残差；若 HRTF 只有直达响应，则新 wet 直接复制新 dry。

这意味着扩散场均衡只改变直达 HRIR，不把房间反射重新染成扩散场均衡后的方向谱形。对于强反射或混响节目，直达声和残差之间的音色关系仍可能与直接均衡整个 BRIR 不同；这是当前算法有意的边界。

## 全局模式：原始网格先插值，再施加扩散场 FIR

`Grid` 的波形插值包含方向相关的能量归一化、相干混合和 KU100 凹口保护，这些步骤与逐耳扩散场 FIR 不交换。因此开启扩散场调音时，运行路径使用以下顺序：

1. 在未均衡的原始测量 HRIR 上计算方向权重、对齐、能量归一化与凹口保护；
2. 得到当前方向的原始插值 HRIR；
3. 对插值结果施加与实测锚点相同的逐耳 257-tap FIR；
4. 进入既有直达声、房间残差、扩散与对象卷积路径。

启用后的 `Grid` 保存原始 HRIR bank 的共享引用，并校验其方向与网格一致；即使调用方误传入均衡后的 bank，也明确使用绑定的原始源，避免把已经均衡的系数再插值一次。两耳滤波器的 FFT 计划与滤波器频谱在 `Grid` 构建时准备，运动路径只执行有界的缓存 FFT 卷积，不重新规划 FFT，也不接触节目音频。房间残差仍按上一节的共享标量公式保持宽带 DRR，与这条“先原始插值、后直达均衡”的直达路径分离。

输出长度保持为“最大原始 dry 长度 + 96 采样插值尾部 + 256 采样 FIR 尾部”，其中 257-tap FIR 的共同中心延迟为 128 采样，因此不会改变下游卷积分区与缓冲区长度契约。当前仍有每次方向插值增加一次 257-tap FIR 卷积的计算成本；本地数值测试验证顺序、锚点、ITD、共同延迟与 ±180° 接缝，尚未替代真机实时预算和听感验证。

## 逐声道／对象局部扩散场

“逐声道／对象扩散场”默认关闭，并且只能在“使用完全扩散场调音”开启时开启；关闭总开关会原子地清除子开关。把同一个全局扩散场 FIR 简单复制给每个声道在数学上不会产生新结果，所以当前实现改为：只在 HRTF 测量网格上，为每个测量方向估计局部扩散场功率并预计算一组局部 FIR，再由声源方向选择或插值。

### 声床与对象的方向语义

- **声床声道使用固定扬声器布局。** 声道身份与方位／仰角来自当前选定的格式布局，不随歌曲内容、声像或头部姿态改配到另一个扬声器。Dolby 格式默认沿用 7.1.4 等文档布局；MPEG-H／360RA 默认沿用 `360RA-13` 布局。其方位／仰角表在 `apps/native-renderer/src/vbap.rs`，其中 `360RA-13` 来源于已记录的 Sony 演示图（五个中层、五个上层、三个下层扬声器），是当前预设，不是所有 360RA 节目强制使用的唯一布局；角度与边界见 `docs/360ra-layout.md`。头部转动改变的是双耳 HRIR 相对头部的观察方向，不会把固定声床声道重排成另一套布局。LFE 继续走独立低频路径，不套用方向局部 FIR。
- **对象使用实时相对方向。** 独立音频对象按 ADM／解码器给出的实时位置投影到听者头部坐标，包含头追姿态。移动对象沿用 1024 采样分块的中点投影；局部 FIR 的抽头使用与当前 HRIR 相同的空间插值权重，所以固定声床、静态对象与移动对象共享同一套方向连续语义。
- **各向同性扩散场仍使用全局 HDF。** 对象的 `direction.diffuse` 扩展成分和各向同性扩散场不按某个声源方向挑选局部 FIR，而继续使用全局扩散场滤波器；局部 FIR 只负责每个有方向的直达声源。

### 局部功率、邻域与频带

对测量网格中的每个方向 `i`，代码先复用全局扩散场的 Fibonacci 球面面积权重 `w_j`，再按最近邻角度的中位数 `δ` 设置高斯邻域宽度：

\[
\sigma=\operatorname{clamp}(3\delta,\ 30^\circ,\ 45^\circ),
\qquad
K_{ij}=
\frac{w_j\exp\!\left[-\tfrac12(\theta_{ij}/\sigma)^2\right]}
{\sum_{k:\,\theta_{ik}\le2.5\sigma}w_k\exp\!\left[-\tfrac12(\theta_{ik}/\sigma)^2\right]}.
\]

邻域截断为 `2.5σ`。模型至少需要 8 个测量方向，并要求每个方向的有效邻域数
\[
N_{\mathrm{eff}}=1/\sum_j K_{ij}^2\ge3.
\]
少于 8 个方向时，整个资产安全回退到全局 HDF bank。方向数量足够但球面覆盖不足时
也整体回退：用 Fibonacci 球面探针计算 45° 内覆盖率、最大 Voronoi 单元半径、最大
面积比和空单元比例；当前要求 45° 覆盖率至少 97%、最大单元半径不超过 60°、最大
面积比不超过 4、空单元比例不超过 5%。这些检查拒绝只有半个球面、局部堆叠或大面积
空洞的网格，避免把“方向数量多”误判成“球面覆盖完整”。

### 覆盖、邻域和频带置信度

通过全局覆盖门槛后，每个方向、每个频点仍会计算置信度，并把局部修正乘上该值：

- 几何置信度由该方向 Voronoi 单元最大半径（45–60° 平滑降为零）、最近邻距离
  （60–90° 降为零）和面积比（4–8 降为零）相乘；
- 核置信度按有效邻域数从 3 到 6 平滑升为一；
- 频带置信度比较邻域内左右耳功率的标准差，从 12 dB 开始衰减，到 30 dB 降为零。

置信度为零时该方向、该频带严格使用全局扩散场响应；介于零和一之间时按对数幅度
混合局部与全局结果。这样稀疏个人 HRTF 或局部测量噪声不会被当作可靠的全向扩散场。

局部频带使用标准三分之一倍频程中心
\[
f_k=1000\cdot2^{k/3},\qquad k=-21,\ldots,12,
\]
即约 80 Hz 到精确的 16 kHz，并包含精确的 1 kHz 中心。每个中心带仍用 15 个对数等距采样对功率做平均，频率之间按对数频率插值。对每个方向、每只耳，用该方向的 1 kHz 局部功率作归一化，计算有界逆增益；单耳局部修正限制为 **±1.5 dB**，左右耳修正比再限制为 **±1.5 dB**，超过时围绕两耳几何平均重新配平。

局部曲线不从绝对零电平开始，而是锚定到已经通过验证的全局滤波器在 1 kHz 的左右耳幅度，避免把资产重复均衡两次，也避免辅助库的公共电平标量把局部形状压平。每个方向随后设计一对对称的 257-tap 线性相位 FIR，共同中心延迟为 128 采样，沿用 80–125 Hz 与 14–16 kHz 的余弦淡出以及 16 kHz 上限。

历史 61 方向 KU100 的 `-30°` 以下 support 使用另一套权重域。该路径不强行混用主网格的局部邻域，仍安全使用全局 HDF；正常 7.1.4／360RA 方向不经过这个回退。

### 前后与高度线索保护

局部扩散场仍可能削弱方向之间原有的耳廓谱峰／凹口。左右镜像配对，以及方位差
不超过 2°、仰角差 30–60° 的前后／高度配对，组成约束对；算法先把有相同约束的
方向归入连通分量，再为每个
分量、每个频点求一个共享的局部／全局混合系数。这样两端使用同一系数，允许损失的
界可以直接算出，不需要迭代猜测。

默认约束是最多削弱原方向对比度的 25%，且最多 1.5 dB，并预留 0.4 的数值余量。
保护权重在 6–12 kHz 保持 1.5 倍，在 3–6 kHz 和 12–15 kHz 余弦淡出；每个方向左右耳
还会检测 2–14 kHz 内最显著的凹口和谱峰，对显著性至少 3 dB 的特征增加最多 1.5 倍
保护。混合系数先做 1/6 倍频程腐蚀再平滑，使有限的 257-tap FIR 不容易在受保护频带
外产生旁瓣超调。核宽仍限制在 30–45°，没有通过收窄局部扩散场邻域来换取前后线索。

### 准备、插值与边界

- 局部模型只从已载入的原始 HRTF/BRIR 系数准备；第一次开启该模式时才设计并缓存到原生内存中的 bank／grid，不会在打开歌曲时运行，也不读取节目 PCM 或创建歌曲缓存。
- 固定声床通过固定布局方向选择或插值局部 FIR；移动对象在每个分块的中点取方向，并与原始 HRIR 使用同一组空间权重插值 257 个 FIR 抽头。插值后仍由每个声源已有的原生卷积分区维护历史状态。
- 有实测房间 BRIR 的扬声器档案通过相同的局部 FIR 和原有 `apply_with_residual` 公式处理直达响应与延迟房间残差；伴随 bank 与主 bank 都完成准备后才原子切换。
- 标记为 `publisher-equalized` 的 SADIE II 等资产已经包含发布方扩散场均衡，局部模式同样跳过处理并保持逐样本 bit-exact。测量方向不足或有效邻域不足时也跳过局部处理并回退全局 bank。

## 扩散场的头坐标语义与静态缓存

双耳渲染中的去相关扩散场在监听者本地坐标中合成。每个 `Grid` 实例为球面模式和水平模式各保留一个无锁 `OnceLock<Arc<DiffuseField>>`：

- 球面模式使用 12 个等面积分布的仰角／方位采样；
- 水平模式固定在同一水平面上的 12 个方位；
- 每个采样先经当前 bank 的方向插值取得直达 HRIR，再以固定延迟和权重叠加；
- 最终能量按 12 个直达响应的平均能量归一化。

这些方向不随头部姿态旋转。扩散场本身被定义为各向同性；若把固定世界方向重新投影到转动后的头坐标，同一个静态场会在头部经过不同姿态时得到不同的离散实现，产生可闻抖动，并迫使热路径重复构造场。当前实现让直达 HRIR 的正常头部旋转保持有效，而扩散场在头坐标中保持同一实现。

缓存按 bank／`Grid` 实例及其球面或水平模式隔离，不保存歌曲、PCM、前次头姿或查询结果。旧实现按姿态键缓存、达到 8 项后整体清空并在热路径重建的路径已移除；静止姿态和连续转头现在都读取同一静态场。该选择保证旋转不变性和时序稳定，不宣称在世界坐标中固定某个反射体位置。

## 运动对象与 1024 采样分块

原生卷积器每个分块处理 1024 个采样，但分块开始时已知的对象运动状态只代表该块的起点。当前两条原生混音路径都会把对象几何与运动投影到分块时间中点：

1. 从分块起点 `at` 开始，沿已排队的 `spatial_events` 前进到中点 `at + 512`；
2. 对线性 ramp 按经过时间插值 `position`、`extent`、`spread` 与 `diffuse`；`horizontal_only` 与 `zone_exclusion` 在各自事件时刻切换；
3. 使用中点投影方向选择整个分块使用的连续 HRTF；
4. 扩散扬声器路由也使用同一中点位置与投影后的排除区，避免对象 HRTF 与扩散路由落在不同时间点。

这样消除了“整块都使用块首方向”所引入的系统性半块滞后。距离字段继续由既有逐采样事件路径和近场模型处理，不参与方向 HRTF 的中点投影。

限制是每个 1024 采样分块仍然只有一个连续 HRTF，不能表示块内突然反向或多次转向。中点投影降低线性运动的平均误差；若需要表示块内急转，必须在更短的分区更新卷积状态并同步更新加速器布局，这是独立于本次改动的架构工作。

## 个人 HRTF 三角支持与离线匹配

### 三角支持

个人 HRTF 的移动端生成器和桌面 SOFA 导入器会识别规则经纬网格：南极点、若干等仰角环、北极点，每一环具有相同方位采样数、均匀方位步进和共同方位偏移，并且整个方位集合必须包含每个方向的左右镜像；配对直接检查全部实际方向，并按原生加载器相同的单位方向分量 `1e-9` 容差判定。例如 16 方位环的 `0°` 与 `11.25°` 偏移可镜像闭合，`17.5°` 偏移则不能。满足全部条件时生成 `triangle-grid.json`，其中包含：

- 与 manifest 完全同序的方向位置；
- 闭合球面三角面的顶点索引；
- 每个三角面的精确逆基矩阵；
- 拓扑尺寸和文件的 SHA-256。

生成后要求所有面非退化、逆基与三个单位方向满足 `M V = I`（容差 `1e-7`，中间与最终数值必须有限）、每个面位于其余顶点的凸包支撑平面内侧、所有顶点均被使用、每条边恰属于两个面，且总面数不超过 8192。文件限制为 4 MiB。manifest 的 `triangleSupportFile`、`triangleSupportSha256` 与 `processing.triangleSupport` 必须一致；`.phrtf` 归档会携带并再次校验支持文件，缺失、未声明、摘要错误、方向顺序错误、非有限矩阵、退化面、非凸或非闭合网格都会被拒绝。旧归档若原本没有三角支持字段仍可读取，并在缺少显式字段时沿用旧插值。

原生 `TriangleSupport` 在载入时再次核对方向顺序、逆基、左右镜像方向和全方向覆盖；缺少镜像或覆盖检查失败的资产会被拒绝。有效闭合凸网格可用邻接面查找并计算重心权重；方向覆盖通过但网格未闭合或矩阵精度不足、无法安全建立邻接索引的旧资产保留原线性搜索。三角支持只定义“应取哪些测量方向及权重”，不生成新的耳廓测量，也不保证任意非规则个人网格都能获得该支持。

### 离线匹配建议

桌面端离线匹配器只在随包内置的 `ku100` 与 `h3`–`h20` 完整受试者库中选择，不联网，也不读取歌曲或节目音频。它支持 `headWidthMm`、`headLengthMm`、`headHeightMm`、`interauralDistanceMm`、`earLengthMm`、`earWidthMm`、`earProtrusionMm` 及对应短别名。

非数值或超出定义范围的特征会被忽略并写入限制记录。有可用的人体测量特征时，候选按归一化特征距离计算，覆盖率和准确度共同形成分数，并由主观历史证据打破同分；结果写入推荐方法、置信度、候选列表、缺失特征与限制。没有特征时不会伪造测量匹配，而是依次回退到：

1. 调用方明确指定的受试者；
2. 既有主观选择历史；
3. 中性默认 `ku100`。

回退置信度分别为 `0.5`、`0.35`、`0.1`，并明确记录原因。当前随包 SADIE II manifest 尚不包含人体测量特征，所以真实内置资产通常只能走回退路径；合成目录上的特征匹配测试验证的是算法路径，不能当作现有受试者库已经具备人体测量匹配能力。即使将来补齐特征，匹配结果也只是受试者代理选择，不是对当前听者耳朵的测量，不能据此保证定位准确度或主观改善。

## 近场距离模型的单调范围

独立近场校正与扩散场 bank 是两条不同处理。近场层接收显式物理距离；没有物理距离时，只有用户开启映射才把 ADM 坐标半径乘 `metres_per_unit`。无限距离、零向量或无效输入保持透明。

当前模型在 `0.2–1.0 m` 之间使用连续衰减系数

\[
\text{fade}=\operatorname{clamp}\left(\frac{1-r}{0.8},0,1\right),
\]

并始终先把距离限制到 `0.2 m`。因此：

- `r >= 1.0 m` 时逐耳增益严格为 `[1, 1]`；
- 从 `1.0 m` 接近到 `0.2 m` 时，正前／正后方向感增益、横向 ILD 和低频贴近感单调增加；
- `0.2 m` 以下的直达增益和房间发送均保持在同一地板，不再出现直达已经饱和而残差继续变化的不一致；
- 房间发送系数为 `0.25 + 0.75 * clamp(r, 0.2, 1.0)`，在 `0.2 m` 为 `0.4`、在 `1.0 m` 及以上为 `1.0`。

上述几何增益仍是球形扩散近似、约 700 Hz 低频棚形和 20 ms 平滑，负责近场距离趋势。
它现在与一个紧凑的实测 KU100 近场残差库组合，覆盖全频带而不是只做低频棚形。

实测残差来自 Arend 的 2702 方向 KU100 近场 HRIR（Zenodo
`10.5281/zenodo.4297951`）。生成器从 0.50 m、0.75 m 和 1.00 m 三层选择
642 个最远点方向；对每个方向、每只耳计算相对 1.00 m 的 1/6 倍频程平滑对数幅度
残差，在 100–300 Hz 和 20–23 kHz 余弦淡出，限制到 ±12 dB，再转为 32-tap
最小相位 FIR。库内数据是压缩后的残差系数，不包含原始 SOFA 脉冲响应。

运行时：

- 0.50 m 以下饱和使用 0.50 m 层；0.50–0.75 m 在两实测层之间插值；
  0.75–1.00 m 从 0.75 m 残差淡到严格单位响应；
- 方向使用最近三个实测方向的逆距离平方加权，而不是把任意位置当作实测方向；
- 系数更新分 60 步、每 17 个采样推进一步，约 21 ms 平滑；每只耳 32-tap 残差
  与输入相加，不引入额外群延迟；
- 1.00 m 及以上严格旁路，输入为零且尾部清空后跳过卷积。

库的 200 Hz–20 kHz 重建频谱均方根误差平均为 0.098 dB、最大为 0.752 dB。它仍是
通用 KU100 模型，不是当前听者、耳机或歌曲的个体测量；0.50 m 以下也没有声称
存在实测外推，不能替代前后方向 HRTF。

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
| `unverified` | `sda-hdf-dtf-v2` | `sda-hdf-dtf-v2` | 读取并校验 `diffuseFieldFilter`，不再现场设计 |
| `not-equalized` | `sda-hdf-dtf-v2` | `sda-hdf-dtf-v2` | 读取并校验 `diffuseFieldFilter`，不再现场设计 |
| `publisher-equalized` | `none` | 其它/缺省 | 未知组合会被拒绝，不能静默猜测 |

另外还有三条约束：

- `perEar` 必须为 `true`，否则清单被拒绝。
- 若 `state` 为 `publisher-equalized` 且同时要求任一 `sda-hdf-dtf` 版本，加载会报错，避免重复均衡。
- v2 `preparation` 必须同时声明匹配的 v2 `method` 和有效的 `processing.diffuseFieldFilter`；v1 仅为读取旧个人 HRTF 保留。`preparation: "none"` 的未处理状态不得残留任何 `method`。缺失或损坏的预计算系数会在加载时被拒绝，不会被静默当作未处理资产。

缺少 `processing.diffuseField` 的旧清单按来源名称回退：`source.name` 中包含区分大小写的 `SADIE II` 时视为 `publisher-equalized`，其它资产一律视为 `unverified`。没有预计算系数的旧个人或第三方资产仍能播放原始 HRTF，但开启扩散场调音前需要重新导入或重新生成资产。已知已经按其它方法做过扩散场均衡的资产，应提供明确元数据，而不是仅依赖名称。

预计算系数保存在 `processing.diffuseFieldFilter`，记录 `schemaVersion`、算法标识、采样率、tap 数、源 HRTF 摘要、系数摘要以及左右耳各 257 个 `f32` 系数。载入时会同时核对 `sourceSha256` 和 `filterSha256`，防止系数与当前 HRTF 样本不匹配或清单被截断。该对象只包含静态 HRTF 系数，不包含歌曲或节目 PCM。

### Apple `HRTFHQ` 资产

仓库中的 Apple 资产由 `scripts/apple-spatial-reference.swift` 用 macOS 公开的 `AVAudioEnvironmentNode` 与 `.HRTFHQ` 离线合成脉冲响应捕获，采样率 48 kHz，保存为左右耳交织的 `f32le` 核。它记录的是公开 API 的合成测量：

- 不是 Apple Music、个性化空间音频、AirPods DSP 或 Atmos 解码器的参考测量；
- Apple 官方文档只说明 `HRTFHQ` 是频率响应和三维定位有所改进的高质量 HRTF 算法，没有声明它已经完成扩散场均衡；
- 因此当前清单保留 `unverified` 来源状态，并同时保存已由 `scripts/prepare-diffuse-field-filters.mjs` 在资产构建阶段生成的 `sda-hdf-dtf-v2` FIR；播放时直接读取系数，不现场设计。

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

因此，SDA 遇到 `publisher-equalized` 的 SADIE II 资产时返回单位滤波器，不修改任何 dry/wet 样本；开关只记录当前选择，结果逐样本 bit-exact。SDA 自己的 v2 单阶段 1/3 倍频程实现不应叠加到 SADIE II 已发布的两阶段结果上。

当前 KU100 清单记录来源为 SADIE II Database V2.2、Zenodo DOI `10.5281/zenodo.12092466`、Apache-2.0；HRIR 为 Genelec 8010、半径 1.2 m，BRIR 为 Genelec 8030/40、半径 1.5 m。个人 HRTF 的 SOFA 与参数化生成器也显式写入 `unverified`，因为导入文件没有足够证据表明发布方做过扩散场均衡。

## 运行路径、切换与旁路

“使用完全扩散场调音”默认关闭，“逐声道／对象扩散场”也默认关闭且受主开关约束。主开关有两处生效点：资产加载时准备原始网格与 post-interpolation diffuse-field 网格，开关在两者间选择；独立房间档案在 `mixed_speaker` 中通过保留的 `Filter` 均衡直达 BRIR 并保留房间残差。全局模式使用一组逐耳 FIR；子开关开启时则选择每个测量方向的局部 FIR，对象按同一空间权重插值 FIR 抽头，而各向同性扩散成分继续使用全局 FIR。

- 内置 Apple 系数在资产构建时预计算；桌面端和 iOS 的个人 HRTF 在导入或旧档案迁移时调用原生准备工具。播放器打开歌曲时只读取清单中的 257-tap 系数，校验源样本与系数摘要；精确锚点读取已均衡 cache，连续方向则在原始 HRIR 插值后应用同一静态 FIR。逐声道／对象模式在第一次开启时从原始测量方向准备局部 FIR 模型；打开文件时既不读取节目音频，也不现场设计滤波器。
- 没有预计算系数的旧资产以 raw bank 正常载入；关闭开关可用。尝试开启时，原生层在修改任何状态前拒绝，并提示重新导入或重新生成。
- 切换开关时，`set_diffuse_field_mode` 预检主 HRTF 和 companion bank，选择 raw bank／grid、全局 diffuse-field cache／raw-bound post-filter grid 或逐方向局部 cache／local-weight post-filter grid，并使原生卷积 bank 失效后重建。任何一边缺少 bank 时不会发生半切换。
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

1. **只处理 HRTF/BRIR 系数中的全局或局部扩散场模型**。它不是通用耳机频响修正；对任意耳机，它不会测量或消除耳机本身的 HpTF、漏音、佩戴差异或耳罩共振。
2. **全局模式保留原始方向间谱形，局部模式有界修正方向间谱形**。逐声道／对象模式只根据当前 HRTF 网格的局部扩散场功率修正，不合成新的个体 HRTF；覆盖、邻域和频带置信度不足时会退回全局模式。即使有前后／高度对比度保护，非个体 HRTF 原有的前后混淆和个体耳廓不匹配仍不会被彻底消除。
3. **只均衡直达 HRIR**。房间残差按两耳共享标量保持宽带 DRR，再延迟 128 采样；它不会被逐耳扩散场 FIR 染色，所以有混响的 BRIR 仍不会得到完整扩散场均衡，分频段 DRR 也不保证完全不变。
4. **有明确的频带与幅度边界**。80 Hz 以下和 16 kHz 以上不处理，14–16 kHz 和 80–125 Hz 平滑淡出；v2 全局模式单耳谱形修正限制为 ±3 dB；逐方向模式单耳局部修正和耳间修正比限制为 ±1.5 dB。两者都使用 1/3 倍频程功率平滑。局部模式另受 97% 球面覆盖门槛、方向／频带置信度和前后高度线索预算约束。密集／辅助库共享 1 kHz 参考的独立电平标量单独报告，可能超过全局 ±3 dB。
5. **FIR 长度有限**。257 taps 会截断目标响应，并带来 128 采样共同群延迟。它保留原始 ITD，但左右耳的不同修正会改变 ILD 和耳间频谱差。
6. **1 kHz 是共同标尺，不是绝对目标**。全局模式让左右耳对齐到共同 1 kHz HDF 参考；局部模式把每个方向的 1 kHz 锚定到全局滤波器在该频率的幅度。两者都可能改变整体输出电平；它们与响度平衡、Apple 响度对齐和峰值保护是不同机制。
7. **依赖来源元数据**。若资产被错误标成 `publisher-equalized`，SDA 不会再次校正；若已完成其它扩散场均衡却缺少标记，SDA 会再处理一次。
8. **Apple 资产的范围有限**。`AVAudioEnvironmentNode` 的 `HRTFHQ` 离线合成响应不等同于 AirPods、Apple Music 或消费者系统空间音频的真实处理链。
9. **没有主观听感保证**。频响、ITD、残差和位精确性可以测试；是否在某个耳机或某首歌上“更好听”仍需独立听音验证，不能由单元测试推断。
10. **插值后滤波增加实时计算量**。当前实现先在原始 HRIR 上完成对齐、能量归一化、相干混合和凹口保护，再施加全局 FIR；局部模式则用同一空间权重插值局部 FIR 抽头后再卷积。两者在每次方向更新时都增加 257-tap FIR 运算。局部置信度、覆盖和线索保护只在准备 HRTF 时计算，不在歌曲打开或逐采样热路径运行。
11. **运动对象仍按 1024 采样分区更新**。中点投影减少块首滞后，但单个分区只有一个 HRTF，不能准确表示块内急转；距离事件也不在这组方向中点投影内。
12. **三角支持只覆盖可验证且左右镜像闭合的规则网格**。任意散点、缺少镜像配对的规则网格、非凸或不完整个人 HRTF 不会被猜成闭合球面，而是回退到原有方向插值；通过几何验证也不等于测量声学精度更高。
13. **离线匹配目前缺少真实人体测量目录**。随包受试者清单没有人体测量特征，实际结果通常只能是指定受试者、主观历史或中性默认回退；指定受试者或历史选择不在兼容候选集时也会回退。置信度同时受特征覆盖率与归一化距离约束，但合成测试不能证明真实听者匹配收益。
14. **近场模型是通用 KU100 实测残差与几何增益的组合**。0.50 m 和 0.75 m 的全频残差来自公开测量，0.50 m 以下饱和、0.75–1.00 m 淡出，低距离趋势仍由几何模型决定；它不是当前听者、耳机或任意录音距离的测量，也不能替代前后方向 HRTF。

## 验证方法

当前原生测试覆盖以下不变量：

- `diffuse_field::tests::per_ear_hdf_is_corrected_toward_a_common_target_with_a_three_db_limit`：在左右耳 HDF 明显不同的合成 bank 上，检查两耳 HDF 向共同目标改善、1 kHz 左右耳差收敛，且谱形修正不超过 ±3 dB；该合成夹具还要求 ILD 变化不超过 3 dB。
- `diffuse_field::tests::common_linear_phase_filter_preserves_itd_and_directional_spectra`：检查多个方向的左右耳互相关到达差和主峰 ITD 最多变化 1 个采样，并检查 500 Hz、1 kHz、3 kHz、6 kHz、10 kHz 的前后方向谱形比误差小于 0.1 dB。
- `diffuse_field::tests::direction_metrics_cover_ild_phase_coherence_and_drr`：检查每个方向的 ILD、三段相位、`±1 ms` 相干性、宽带 DRR 与分段 DRR 的取值，并用独立能量计算核对 ILD。
- `diffuse_field::tests::linear_phase_dfe_preserves_band_phase_and_coherence`：在含独立噪声残差的合成 bank 上检查线性相位 DFE 后分段相位变化小于 `1e-3 rad`、相干性与 DRR 汇总为有限值。
- `diffuse_field::tests::local_diffuse_field_cue_guard_preserves_direction_contrast` 与
  `local_diffuse_field_cue_guard_weights_6_to_12_khz_and_pinna_features`：检查前后／高度
  对比度预算、6–12 kHz 加权和显著耳廓峰谷保护。
- `diffuse_field::tests::local_diffuse_field_coverage_gate_uses_spherical_area_and_neighbours`、
  `local_diffuse_field_confidence_falls_back_per_direction_and_band` 与
  `local_diffuse_field_falls_back_when_grid_has_too_few_directions`：检查半球／聚簇／
  重复方向覆盖拒绝、方向和频带置信度回退及过小网格整体回退。
- `near_field::tests::measured_full_band_bank_is_valid_directional_and_distance_sensitive`
  与 `spatial_targets_reach_the_full_band_filter_and_bypass_again`：检查 642 方向库的
  方向／距离差异、0.50 m 饱和、1.00 m 精确旁路和运行时残差接入。
- `object_independence_tests::diffuse_field_and_source_diffusion_cover_360ra_ac4_joc_and_audio_vivid`：
  检查 360RA、AC-4、Audio Vivid 和 E-AC-3 JOC 在全局、逐声源、方向扩散及
  velvet-noise 分支中的格式覆盖；细节见 `spatial-format-diffuse-coverage-2026-12-16.md`。
- `diffuse_field::tests::room_residual_is_time_aligned_and_exact`：同时比较系数库预处理与 `Filter::apply_with_residual` 的结果，检查残差按共享标量缩放并延迟 128 采样、宽带 DRR 变化小于 `1e-5 dB`，以及独立计算的宽带／分段 DRR 与报告一致。
- `diffuse_field::tests::direct_only_wet_ears_create_no_residual_and_match_filter_composition`：覆盖空 wet、全零 wet 与单耳零 wet，检查不会从直达响应减去自身产生伪残差，且逐耳组合与 bank 预处理一致。
- `diffuse_field::tests::companion_bank_shares_the_primary_diffuse_field_reference`：用 `0.4×` 辅助库刻意制造超过 `6 dB` 的跨库电平差，检查独立 `shared_reference_gain_db` 正确记录、有界谱形修正仍不超过 `±3 dB`，且共享参考后的 1 kHz HDF、ILD 与边界响应一致；`precomputed_companion_filter_is_rescaled_without_changing_its_shape` 另检查预计算 FIR 只按每耳正标量缩放，系数比例和波形不变。
- `directional::tests::post_interpolation_diffuse_field_is_raw_first_in_both_interpolators`：在波形插值与历史频谱插值两条路径中，分别比较显式“原始插值→滤波”和开启 post-filter 的结果，并确认旧“先滤波→插值”顺序确有差异、传入均衡 bank 时仍使用绑定的原始 HRIR。
- `directional::tests::post_interpolation_diffuse_field_preserves_anchors_itd_and_seam_continuity`：检查测量锚点保持、共同群延迟／ITD 与方位 ±180° 接缝连续性。
- `directional::tests::post_interpolation_local_diffuse_field_preserves_anchors_and_seam`：检查局部 FIR 抽头按 HRIR 空间权重插值后，实测锚点、共同延迟和方位接缝保持连续。
- `diffuse_field::tests::local_diffuse_field_design_is_direction_specific_bounded_and_anchored`：检查不同方向得到不同局部 FIR、1 kHz 锚定到全局滤波器，并满足单耳 ±1.5 dB 与耳间 ±1.5 dB 边界。
- `diffuse_field::tests::local_diffuse_field_power_correction_has_the_right_direction_and_bounds`：检查局部功率逆修正的增减方向和 ±1.5 dB 上下界。
- `diffuse_field::tests::local_diffuse_field_matches_global_for_an_isotropic_bank_and_scales_as_one_reference`：检查各向同性网格的局部结果接近全局 HDF，并验证辅助库公共电平缩放只缩放整体而不抹平局部形状。
- `diffuse_field::tests::local_diffuse_field_centres_cover_exact_one_and_sixteen_khz`：检查三分之一倍频程中心单调覆盖并精确包含 1 kHz 与 16 kHz。
- `diffuse_field::tests::local_diffuse_field_falls_back_when_grid_has_too_few_directions`：检查少于 8 个方向时安全回退全局路径。
- `diffuse_field::tests::precomputed_filter_matches_designed_bank_without_runtime_design`：检查预先计算的系数与资产准备阶段设计的 bank 一致，而运行时应用路径不重新设计滤波器。
- `diffuse_field::tests::publisher_equalized_bank_is_bit_exact`：检查发布方已均衡资产使用单位滤波器、HDF 摘要不变、全部 dry/wet 样本不被修改。
- `hrtf::raw_tests::diffuse_field_provenance_rejects_contradictory_preparation_records`：检查发布方已均衡、未处理、SDA 已准备三类合法记录，并拒绝 `publisher-equalized` 叠加 SDA、缺失或错误的 `method`、以及未处理状态残留 `method` 等矛盾组合。
- `hrtf::raw_tests::precomputed_diffuse_field_filter_validates_source_and_coefficient_digests`：检查预计算系数会拒绝错误源摘要、错误系数摘要、缺少准备声明等损坏组合，并兼容 v1 与 v2 方法版本。
- `hrtf::raw_tests::apple_hrtfhq_global_and_local_diffuse_field_corrections_stay_bounded`：检查 542 点主 bank 的局部目标和耳间目标均不超过 ±1.5 dB；全局和混合后逐方向 FIR 的频响采样均不超过 ±3.35 dB（包含截断容差）。
- `hrtf::raw_tests::prepared_diffuse_field_bank_switches_atomically_and_reverts_bit_exact`：检查开启后切换到均衡 bank，关闭后恢复原始系数且逐样本一致。
- `hrtf::raw_tests::legacy_manifest_loads_raw_and_rejects_enable`：检查旧资产在 release 语义下可载入 raw bank，但缺少预计算系数时开启会失败；声明准备却缺系数或摘要损坏的资产会直接加载失败。
- `hrtf::raw_tests::missing_companion_bank_rejects_enable_before_primary_changes`：检查 dense 主 bank 与 companion 任一边缺少系数时，开启不会造成半切换。
- `hrtf::raw_tests::dense_and_companion_share_reference_across_boundary_switching`：构造密集主库与缩放不同的标准辅助库，检查共享 1 kHz 参考、HDF／ILD、精确边界回退以及切换后的响应一致性。
- `hrtf::raw_tests::per_source_diffuse_field_switches_three_ways_and_gives_bed_directions_distinct_filters`：检查 raw／全局／逐声道三种状态可原子切换，不同固定声床方向使用不同 FIR，关闭后回到原始系数。
- `listening_profile::renderer_tests::diffuse_field_switch_does_not_introduce_a_sample_discontinuity`：检查开关切换前后输出接缝无样本不连续。
- `listening_profile::renderer_tests::diffuse_field_switch_selects_prepared_hrtf_bank_atomically`：检查 PCM 队列保留、准备结果原子发布以及重复设置不重建。
- `listening_profile::renderer_tests::unavailable_diffuse_field_bank_rejects_switch_without_changing_preferences_or_graph`：检查缺 bank 时偏好、渲染图和准备编号均不被污染。
- `listening_profile::renderer_tests::publisher_equalized_sadie_bank_is_not_processed_a_second_time`：检查 SADIE II 开关不创建第二只均衡滤波器、不改变准备编号。
- `listening_profile::renderer_tests::engine_render_uses_direction_local_diffuse_field_for_objects_and_beds`：检查对象与声床在逐声道／对象开关下都产生不同于全局扩散场的有限渲染结果。
- `spatial_contract_tests::continuous_hrtf_projects_linear_motion_to_the_partition_midpoint`、`continuous_hrtf_projection_honors_queued_events_before_the_midpoint` 与 `moving_object_applies_midpoint_hrtf_in_both_native_mixers`：检查线性运动按分块中点求方向、中点前已排队事件参与投影，并在普通与快速两条原生混音路径产生一致结果。
- `directional::tests::diffuse_field_is_rotation_invariant_and_reused_across_poses`：检查球面与水平扩散场在不同头姿下逐样本保持同一实现，并且每个模式只构造一次。
- `near_field::tests::static_distance_and_dry_wet_cues_remain_monotonic_to_the_floor`：检查 `1.0→0.2 m` 的正面存在感、横向 ILD 与房间发送单调变化，且 `0.2 m` 地板在直达与残差路径一致。
- `scripts/test/personal-hrtf-grid.test.cjs` 与 `scripts/test/personal-hrtf-library.test.cjs`：覆盖规则网格检测、三角面／逆基生成、损坏与非闭合网格拒绝、归档支持文件往返，以及无支持旧档案兼容。
- `scripts/test/personal-hrtf-recommend.test.cjs`：覆盖合成人体测量目录的确定性排序、特征缺失回退、主观历史、显式受试者、持久化与桌面 IPC/preload 可达性；真实随包目录没有人体测量特征这一限制应单独记录。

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
2. 比较均衡前后 `HDF_L`、`HDF_R` 在 250 Hz、1 kHz、8 kHz 的值；检查共同 1 kHz 目标，并确认 v2 报告的最大修正不超过 ±3 dB。
3. 检查左右耳 FIR 的中心对称性和 128 采样群延迟。
4. 对任意方向按 `W'_e - D'_e = z^-128 g (W_e - D_e)` 独立计算共享标量 `g`，检查残差形状、时序与宽带 DRR 保持，同时检查分段 DRR 报告。
5. 对 `publisher-equalized` 资产做逐字节或逐样本比较，确认开关前后 bit-exact。
6. 将客观频响、ITD、残差结果与实际听音分开记录；苹果捕获脚本的 LTI 检查只属于测量有效性验证。

## 来源与代码位置

- 核心算法：`apps/native-renderer/src/diffuse_field.rs`
- HRTF bank 与元数据解析：`apps/native-renderer/src/hrtf.rs`
- 连续方向、扩散场静态缓存与三角支持：`apps/native-renderer/src/directional.rs`、`apps/native-renderer/src/triangle_support.rs`
- 固定声床扬声器布局：`apps/native-renderer/src/vbap.rs`、`docs/360ra-layout.md`
- 设置校验、运动中点投影与渲染接入：`apps/native-renderer/src/listening_profile.rs`、`apps/native-renderer/src/lib.rs`、`apps/native-renderer/src/object_mixer.rs`
- 近场距离模型：`apps/native-renderer/src/near_field.rs`
- 预计算工具：`apps/native-renderer/examples/prepare_diffuse_field_filter.rs`、`scripts/prepare-diffuse-field-filters.mjs`
- Apple 合成响应捕获：`scripts/apple-spatial-reference.swift`
- Apple 清单：`assets/hrtf/apple-hrtfhq-v1/`
- 个人档案准备与迁移：`apps/desktop/personal-hrtf-diffuse-field.cjs`、`apps/mobile/modules/sda-core/ios/PersonalHrtfStore.swift`
- SADIE II/KU100 生成与清单：`scripts/build-hrtf.mjs`、`scripts/build-calibrated-hrtf.mjs`、`scripts/build-raw-ku100.mjs`、`scripts/build-mobile-ku100.mjs`
- 个人 HRTF 清单、三角支持与离线匹配：`apps/desktop/personal-hrtf.cjs`、`apps/desktop/personal-hrtf-grid.cjs`、`apps/desktop/personal-hrtf-recommend.cjs`、`apps/mobile/modules/sda-core/ios/PersonalHrtfResponseBuilder.swift`、`apps/mobile/modules/sda-core/ios/PersonalHrtfTriangleSupport.swift`

发布方资料：

- C. Armstrong, L. Thresh, D. Murphy, G. Kearney, “A Perceptual Evaluation of Individual and Non-Individual HRTFs: A Case Study of the SADIE II Database,” *Applied Sciences* 8(11), 2029, 2018. DOI: <https://doi.org/10.3390/app8112029>. 核查用 PDF SHA-256：`9ccb40b35696f035be0fb28b3002d92c6f134502bd4ef3614c5bb0f17f7b9909`。
- University of York, SADIE II Database: <https://www.york.ac.uk/sadie-project/database.html>。
- SADIE II Database V2.2: <https://doi.org/10.5281/zenodo.12092466>。
- Apple `AVAudioEnvironmentNode`: <https://developer.apple.com/documentation/avfaudio/avaudioenvironmentnode>。
- Apple `AVAudio3DMixingRenderingAlgorithm.hrtfHQ`: <https://developer.apple.com/documentation/avfaudio/avaudio3dmixingrenderingalgorithm/hrtfhq>。
