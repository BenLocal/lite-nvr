# RKNN 与 RKLLM 插件接口

## 试用

使用安装包时，在「设置 → 插件管理 → 安装插件 → 插件来源」选择「随包 · RKNN 分类与 RKLLM 文本生成」。自行构建时，在仓库根目录执行 [示例构建步骤](README.md#快速试用) 后，将 `target/plugin-example/inference.wasm` 上传到「设置 → 插件管理」。每次安装只绑定一个设备和一种输入。两项权限默认关闭，已有 0.1 插件无需修改。

| 输入 | 勾选权限 | 示例行为 |
| --- | --- | --- |
| 图像 | RKNN 图像分类 | 每隔至少 2 秒请求一次当前帧分类。事件返回浮点分数 score 与类别索引 index。索引对应配置模型的标签顺序，分数不保证是概率。 |
| 音频 | RKLLM 文本生成 | 在收到音频块时按至少 60 秒间隔提交固定的中文提示词。事件返回 text。音频仅作触发条件，不进行语音识别。 |

保持配置为 `{}`，点击「试跑并安装」，然后「启用」。安装试跑使用合成样本，不访问真实模型。运行中可查看最近推理状态和事件，例如 `ai.ok.0`。默认拒绝未授权请求。授权只能由 admin 在安装时设置，变更时重新安装对应绑定。

## 主机配置

```sh
# Example paths inside a Rockchip container
export NVR_RKNN_MODEL=/opt/models/mobilenet_v1.rknn
export NVR_LLM_MODEL=/opt/models/chat.rkllm
export NVR_LLM_LIB=/opt/package/lib/librkllmrt.so
```

两种能力可以独立启用。请使用实际容器内路径。模型放在录像清理目录外，以只读方式挂载。RKNN 需要动态加载器能找到 `librknnrt.so`，例如放入安装包 lib 目录。Rockchip 离线打包可使用 `make package PACKAGE_ARCHS=rockchip PACKAGE_OFFLINE=1`，须另备模型。RKLLM 仅在 rockchip 构建中可用，复用现有聊天引擎和工作进程，详见[环境变量](../environment-variables.md)。

[RKNN 工作进程](../../crates/nvr-rknn/src/lib.rs) 支持单输入、单输出的固定尺寸 RGB 分类模型。输入为 NCHW 或 NHWC、批量 1、宽高各不超过 2048，输出为 2 至 65536 项的单个分数向量。运行库接收 NHWC uint8，按模型内置预处理执行。宿主从本次请求对应的原始帧直接缩放，不使用 320 × 180 预览图二次缩放。首个请求启动独立进程，多个绑定共享模型，同一时间仅接受一个分类请求。最后一个获授权的分类绑定停用或删除时释放模型。未实现 YOLO 后处理、视觉问答和多模型管理。

## 异步协议

[WIT](../../plugins/wit/plugin.wit) 保留原有 processor，plugin-ai world 额外导出 inference。没有新增 WASI 或文件系统权限。示例见 [ai.rs](../../plugins/media/src/ai.rs)。

1. 每次 process 结束，宿主调用 take-request，插件可以返回空或一条带 u64 ID 的请求。classify 只能引用本次设备帧。chat 只能提交 UTF-8 文本，最多 1024 字节，间隔至少 10 秒，每次最多请求生成 128 个 token。
2. 每个绑定只能有一个在途任务，使用 Tokio 异步执行。分类超时 10 秒，生成超时 60 秒。文本仅返回最终回复，不返回推理过程。RKLLM 与问答机器人共享队列，插件侧全局最多一个生成任务。
3. 原生推理完成后，宿主串行调用 complete(id, status, body)。body 为 JSON 字符串，成功时是分类或文本对象，其他情况为 null。complete 产生的事件遵循普通事件限制。原生推理不占用 WASM 单次执行的 500 毫秒预算。停用、断流或关停时取消在途任务，不向新实例投递过期结果。

| 状态 | 含义 |
| --- | --- |
| ok | 推理成功 |
| preview | 安装试跑，未调用模型 |
| denied | 对应模型权限未开启 |
| invalid | 输入类型或提示词不符合约束 |
| unavailable | 模型未配置或引擎未就绪 |
| busy | 存在在途任务、模型忙或命中频率限制 |
| timeout / failed | 执行超时或后端错误 |

## 实机结论

| 项目 | 验证结果 |
| --- | --- |
| RKNN | 在与线上相同镜像的临时容器里，使用 RKNN Runtime 2.5.0 和 RKNPU 驱动 0.9.8，完成模型初始化、输入、推理、取回结果和释放资源。官方 MobileNet V1 输入一张 224 × 224 RGB 黑帧，输出 1001 个有限浮点数。仅验证调用链，未测精度和持续吞吐。 |
| 容器设备 | 本机仅映射 /dev/dri/renderD129 时初始化失败。增加 /dev/dri/card1 后成功，无需额外映射 dma_heap 即可完成该样例。不同机器应通过 /sys/class/drm 下的 device/driver 确认 RKNPU 对应节点。 |
| 运行库 | 当前 NVR 容器内没有 librknnrt.so 和 .rknn 文件。旧部署库的 SHA-256 与仓库锁定值一致。宿主直接加载该库报 __strdup 符号缺失，实测 glibc 容器加载成功。使用 PACKAGE_OFFLINE=1 打包可带入运行库，需另配模型。 |
| RKLLM | 线上 DeepSeek-R1-Distill-Qwen-1.5B 的 RKLLM 工作进程已报告 ready。验证时模型保持加载，没有重新发送对话请求或测量两个模型并发生成时的性能。当前模型接受文本消息。 |

测试使用 [Rockchip 官方模型](https://github.com/airockchip/rknn-toolkit2/tree/2c723177a94fac65cbc036d722907ddbc91980cf/rknpu2/examples/rknn_api_demo/model/RK3588) 和 [同版本 C 接口](https://github.com/airockchip/rknn-toolkit2/blob/2c723177a94fac65cbc036d722907ddbc91980cf/rknpu2/runtime/Linux/librknn_api/include/rknn_api.h)。临时容器使用只读根文件系统、临时内存目录、关闭网络，未挂载线上数据。测试机 Docker 提示无法施加容器内存上限，生产限额需另行验证。

2026-12-15 在独立容器内用同一份 Rust 工作进程依次处理黑帧和白帧，返回类别索引 620 和 550。完整 NVR 测试通过临时 UDP 源驱动插件，真实 RKNN 分类回调返回 index 434 和 score 0.333251953125。RKLLM 测试使用延迟 800 毫秒的测试运行库验证文本回传，并覆盖未配置模型和未授权的分支。没有另起一份真实大模型；真实生成质量和双模型并发负载未测试。

UDP 测试源启动时，音频插件订阅仍可能落后并丢帧。一次复测中处理块数从 124 增至 755，期间 12 秒内丢帧计数保持在 20。此计数只针对插件订阅。音频插件应在收到 gap 标志时重置连续采样状态。
