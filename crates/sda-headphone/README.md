# sdaheadphone 制作器

原生 `.sdaheadphone` 二进制制作、导入与校验库。制作时无需耳机、设备 ID 或 MAC。
同一文件可导入多台手机，再分别绑定各手机当前输出的本地 UID。手机参数只读，
电脑端可编辑并通过手机 IP 配对调试。

```powershell
cargo build --release --locked --manifest-path crates/sda-headphone/Cargo.toml
crates/sda-headphone/target/release/sdaheadphone new --output headphone.json
# 编辑 headphone.json 中的名称、作者、条件、频段及来源/许可，然后：
crates/sda-headphone/target/release/sdaheadphone build headphone.json --output MyHeadphone.sdaheadphone
crates/sda-headphone/target/release/sdaheadphone verify MyHeadphone.sdaheadphone
```

也可用 `import-eq ParametricEQ.txt --output MyHeadphone.sdaheadphone` 导入明确参数的
AutoEq / EqualizerAPO 文本，支持 PK、LS/LSC、HS/HSC 及 Q，不支持左右耳单独路由。
原始测量曲线须先用外部工具拟合成参数 EQ。导入不会推断测量身份或再分发许可。

`inspect` 返回参数、来源和固定频响；`new-id` 创建新系列 UUID。保留 UUID 以制作同一
系列的新版本，内容摘要区分不同版本。固定前级由滤波器自身响应计算，不读取或分析歌曲。

完整格式和 IP 调试协议见 [规范](../../docs/sdaheadphone-format.md)。可编辑 XM5 示例与
已制作文件位于 [资源目录](../../apps/native-renderer/assets/sony-wh1000xm5/)。示例只适用于
来源注明的耳机及工作条件，不要简单改名当作其他型号的补偿。


v1.1 可在制作 JSON 顶层加入 `monitor`，携带电脑“监听”菜单的电平、输出通道、
低频管理和硬件链路。电脑菜单内的“制作耳机 / 监听配置”可直接带入当前参数；
手机只读导入，由同一原生监听处理器执行，支持电脑 IP 调试。仅 EQ 的 v1.0 文件保持兼容。

v1.2 可在顶层加入 `hptf`，分别给出左右耳的参数频段、附加增益、极性和 0–480 个
48 kHz 样本的整数延迟。v1.3 在该层上为每耳增加可选的 0–1024 抽头因果 FIR
系数（每项绝对值不超过 64），可直接表达任意相位、分数样本延迟和较长脉冲：

```json
{
  "hptf": {
    "left": {
      "bands": [
        { "kind": "peaking", "frequencyHz": 1000, "q": 1.0, "gainDb": 6.0 }
      ],
      "gainDb": -3.0,
      "delaySamples": 5,
      "inverted": false,
      "firCoefficients": [0.0, 0.25, 0.75, 0.0]
    },
    "right": {
      "bands": [],
      "gainDb": 2.0,
      "delaySamples": 11,
      "inverted": true
    }
  }
}
```

共享 `bands` 继续作为偏好参数均衡，`hptf` 作为独立逐耳硬件补偿；前级和余量扫描
同时覆盖两耳及 FIR 的全部扫描频点。省略或清空 `firCoefficients` 时仍写出与旧版
字节一致的 v1.2/算法 1；任一耳含 FIR 时写出 v1.3/算法 2，旧读取器会明确拒绝。
该层支持幅频、最小相位、任意因果 FIR 相位、整数或分数样本延迟、极性和增益，
但不保存原始测量曲线或承担自动拟合。手机端只读，电脑编辑器、JSON/CLI 可制作。
