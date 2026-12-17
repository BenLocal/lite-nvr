# 环境变量配置

本文整理 LiteNVR 直接读取的环境变量、启动脚本配置和常用 Makefile 参数。表中默认值指未设置变量时的行为。安装包和容器可能另外提供配置。

- [启动方式](#如何配置) · [RK3588 部署示例](#rk3588-部署示例) · [存储目录与清理](#存储目录与清理)
- [端口与媒体](#录像端口与媒体) · [语音与检测](#asr检测与语音合成) · [板端 LLM](#rockchip-板端-llm) · [GB28181](#gb28181-上级平台)
- [运行库](#原生运行库与构建依赖) · [构建与打包](#编译与交叉打包参数) · [集成测试](#集成测试与模拟设备)

## 如何配置

### 源码运行

仓库根目录的 `.env` 由 Makefile 和 `scripts/build.sh` 加载。可在本机 `.env` 中配置：

```dotenv
NVR_DB_DIR=/mnt/data/nvr
NVR_LOG_DIR=/mnt/data/nvr/logs
NVR_DATA_DIR=/mnt/data/nvr/records
NVR_ZLM_RTSP_PORT=8556
NVR_ZLM_RTMP_PORT=8557
RUST_LOG=info
```

然后运行 `make run`。Makefile 命令行参数可以覆盖文件中的同名 Make 变量，例如 `make run NVR_DATA_DIR=/mnt/archive`。不要假定 shell 中的值一定覆盖 `.env`；Makefile 的文件赋值及构建脚本的 `source` 都可能覆盖已有值。

直接执行 `cargo run` 或二进制不会自动读取根目录 `.env`，需显式导出：

```bash
set -a
. ./.env
set +a
cargo run -p nvr
```

`.env` 内容应同时兼容 Makefile 赋值和 shell 赋值。简单路径直接写 `KEY=value`；复杂引号、包含空格的值建议通过 shell 单独导出，并避免在 `.env` 中重复定义。账号、密码和 token 只写入未入库的本地文件。

### 安装包运行

可以在安装目录执行：

```bash
NVR_DB_DIR=/mnt/data/nvr NVR_LOG_DIR=/mnt/data/nvr/logs ./start.sh run --data-dir /mnt/data/nvr/records
```

当前 [通用启动脚本](../packaging/common/start.sh) 还支持安装目录下的 `nvr.env`。已有进程环境优先，文件只为未设置的变量补默认值：

```dotenv
# 与 start.sh 放在同一目录
NVR_DB_DIR=/mnt/data/nvr
NVR_LOG_DIR=/mnt/data/nvr/logs
NVR_DATA_DIR=/mnt/data/nvr/records
NVR_ZLM_RTSP_PORT=8556
NVR_ZLM_RTMP_PORT=8557
```

`nvr.env` 按行读取 `KEY=VALUE`，值原样使用。不要写 `export`、引号、行尾注释、`$HOME` 或命令替换；路径直接写绝对路径。旧安装包若没有读取 `nvr.env` 的逻辑，需继续显式传入变量。

### Docker 运行

挂载已经存在的**父目录**，由 NVR 启动时创建数据目录及其子目录。下面的参数可加入使用安装包启动脚本的 `docker run` 命令。宿主机只需提供可写的 `/mnt/data/nvr`，无需提前创建 `records`。

```bash
-e NVR_LOG_DIR=/mnt/data/nvr/logs \
-e NVR_DB_DIR=/mnt/data/nvr \
-e NVR_DATA_DIR=/mnt/data/nvr/records \
--mount type=bind,src=/mnt/data/nvr,dst=/mnt/data/nvr
```

只设置环境变量不会挂载宿主机目录。修改 Docker 创建时的环境变量或挂载配置需要重建容器。修改安装包的 `nvr.env` 后重启服务即可生效，前提是进程环境没有覆盖对应变量。

### RK3588 部署示例

板端通过 Docker 传入 `NVR_DATA_DIR=/mnt/data/nvr/records`，父目录的挂载方式与上例相同。容器内的 `/opt/runtime.sh` 继承该变量，并设置清理开关和端口。

```sh
export NVR_DB_DIR=/mnt/data/nvr
export NVR_LOG_DIR=/mnt/data/nvr/logs
export NVR_STORAGE_CLEANUP=1
export NVR_ZLM_RTSP_PORT=8556
export NVR_ZLM_RTMP_PORT=8557
exec /opt/package/start.sh run
```

NVR 在首个设备开始录制前创建缺失的数据目录和归档目录。目录创建失败时进程会记录路径和错误并退出。

主机与容器的路径相同，可在 [设置 → 存储目录](http://192.168.1.13:18080/nvr/settings) 核对。应用日志为 `/mnt/data/nvr/logs/nvr.log`，数据库为 `/mnt/data/nvr/nvr.db`，归档分片放在 `/mnt/data/nvr/records/records/`，合并文件放在 `/mnt/data/nvr/records/record-merges/`。

## 全站时区

管理员在「设置 → 时区」选择 IANA 时区，所有账号共用。未设置时使用 `Asia/Shanghai`（北京时间）。选择 `UTC` 或 `Etc/UTC` 可按零时区显示。配置通过 `/api/system/timezone` 读写，保存在数据库的 `config/timezone` 中，服务重启后保留。其他已打开的页面在刷新或切换页面后读取新配置。

- 录像、合并任务和账户等记录继续使用 UTC Unix 时间戳或带 UTC 偏移的时间字符串。切换时区不会重写历史数据，也不会改变已排队任务的起止时刻。
- 今日回放按所选时区的两个相邻日期起点查询，包含跨午夜分片。夏令时切换日可能只有 23 小时或长达 25 小时。新增合并任务时，界面会提示避开不存在或重复的当地时间。
- 该设置不修改系统时钟、容器时区或 ZLM 生成的文件路径。缺失索引恢复仍按生成文件名时的主机时区解释目录时间，再保存为 UTC 时间戳。

## 存储目录与清理

**开启自动清理会永久删除无关文件。不要将共享盘根目录、已有资料目录或备份目录用作自动清理的目标。** 新部署保持默认关闭即可验证录像写入。

| 变量 | 默认值 | 作用和取值 |
| --- | --- | --- |
| `NVR_LOG_DIR` | 可执行文件旁的 `logs/` | 自动创建，保存应用日志 `nvr.log`。前台同时输出到终端，后台启动时轮换为 `nvr.log.prev`。须在录像目录外 |
| `NVR_DB_DIR` | 可执行文件所在目录 | 保存 SQLite 的 `nvr.db` 和配套文件。必须位于录像存储目录之外，缺失时自动创建 |
| `NVR_DATA_DIR` | 未设置 | 统一保存归档、合并文件及直播 HLS。启动参数 `--data-dir DIR` 优先。指定统一目录后，单独设置的合并路径不生效 |
| `NVR_HOST_DATA_DIR` | 未设置 | 在设置页显示对应的宿主机路径，实际挂载由容器配置决定 |
| `NVR_STORAGE_CLEANUP` | 关闭 | 仅在统一目录下设为 `1` 生效。启动时及每小时删除无关文件并恢复缺失的录像索引。启动时扫描直播目录，1 小时后复查一次遗留 TS。仅限专用目录，切勿用于共享目录 |
| `NVR_MERGE_DIR` | `<当前工作目录>/data/record-merges` | 未指定统一目录时的 MP4 合并输出目录 |
| `NVR_MERGE_TTL_HOURS` | `24` | 合并完成后的下载保留小时数，取正整数 |

### 路径优先级

1. `./nvr --data-dir DIR` 或 `./start.sh run --data-dir DIR` 优先。
2. 未传命令行参数时使用非空的 `NVR_DATA_DIR`。建议使用绝对路径，安装包脚本会先切换到安装目录。
3. 两者都未设置时，录像放在工作目录的 `data/records/`，合并目录可通过 `NVR_MERGE_DIR` 指定。此时专用目录清理不运行。

| 统一目录内的位置 | 用途 | 清理方式 |
| --- | --- | --- |
| `records/<设备 ID>/...` | 归档 TS 分片 | 按「设置 → 录制清理」的保留天数、容量上限和最低可用空间处理 |
| `record-merges/<任务 UUID>/` | 合并过程文件和最终的 `recording.mp4` | 合并完成后按 `NVR_MERGE_TTL_HOURS` 到期，删除任务不影响原始录像 |
| `www/` | ZLM 直播 HLS 分片和播放列表 | ZLM 维护直播窗口，LiteNVR 启动时检查遗留缓存，1 小时后复查一次 |

ZLM 每段目标时长 60 秒，播放列表显示最近 3 个分片，另保留 2 个已完成的分片。断流后延迟 10 秒清理，给最后一个分片的异步归档留出时间。即使没有启用 `NVR_STORAGE_CLEANUP`，ZLM 也会维护直播窗口。

目录清理独立于录像保留和合并到期策略。它按[文件布局](../nvr/src/storage/mod.rs)识别文件，跳过符号链接和其他文件系统。开启后，LiteNVR 对修改时间超过 1 小时的 TS 分片执行以下检查。

- 对 `records/<设备 ID>/年-月-日/时/分-秒_序号.ts` 下缺失索引的录像，按主机本地时区解析文件名并探测 MPEG-TS 元数据。成功后以原文件修改时间作为入库时间，恢复的录像继续遵守保留策略。无法识别或校验失败的文件保留在原处，记录错误并在下一轮重试。
- 启动时检查 `www/device/<设备 ID>/` 下的旧 TS。首次扫描结束 1 小时后，随第一次定时任务复查，覆盖重启时未满 1 小时的分片。此后不再扫描 `www/`，直到下次启动。只有对应归档已有索引、两个文件内容逐字节相同、设备播放列表及临时列表均未引用时才删除缓存。没有归档副本或内容不同的缓存会保留。

### 目录维护策略

在「设置 → 录制清理」修改下列选项。旧配置缺少字段时采用表中默认值。三个数值选项均可设为 0 关闭对应规则。

| 设置 | 配置字段 | 默认值 | 生效条件 |
| --- | --- | --- | --- |
| 最低可用空间 | `min_free_gb` | 10 GiB | 启用定时清理 |
| 无主合并文件宽限期 | `orphan_merge_hours` | 24 小时 | 统一目录且 `NVR_STORAGE_CLEANUP=1` |
| 缺失录像宽限期 | `missing_index_hours` | 24 小时 | 同上 |
| 清理空目录 | `remove_empty_dirs` | 开启 | 同上 |

启用定时清理后，启动 30 秒后首次检查可用空间，此后每分钟检查。空间不足时按时间从早到晚删除录像，跳过活跃合并任务使用的分片。阈值达到或超过文件系统总容量时跳过该规则并记录警告。保留天数和录像容量上限按设定周期执行，默认每 60 分钟一次。容量上限只计算当前录像目录内已入库且仍存在的分片。

专用目录清理在启动时和每小时运行。

- 合并文件按修改时间计算宽限期。跳过活跃任务目录，保留已完成任务的 `recording.mp4`。下载有效期仍由 `NVR_MERGE_TTL_HOURS` 控制，过期清理失败的任务会单独重试。
- 首次确认分片缺失后开始计时，重启后继续。扫描发现文件恢复时取消计时。超过宽限期后再次确认文件缺失且没有活跃合并任务引用，才删除索引。
- 从子目录向上清理至少 1 小时未修改的空目录，保留存储根目录、业务根目录及设备根目录。合并任务目录按合并宽限期和任务状态处理，直播缓存沿用上面的检查时机。

「设置 → 存储目录」打开根目录时按文件大小统计录像、合并文件、直播缓存和其他文件，并显示磁盘可用空间及总容量。目录合计仅覆盖统一目录内可读取的文件，目录外的数据库和日志不计入。最近一轮报告列出删除文件、删除空目录、恢复索引、清退失效索引和失败数量。

新增持久化文件类型时，先登记布局并补上保留测试。

**迁移已有数据**时，先停服，备份数据库及配套文件、录像和合并目录，再复制到新位置。已有录像索引保存绝对路径。Docker 部署可调整宿主机挂载源，保留容器内路径。启用清理前先检查目录内容，备份应放在该目录外。旧版升级时，将录像目录里的 `nvr.db` 及配套的 `-wal`、`-shm`、`-journal` 文件一起移到 `NVR_DB_DIR`，不要覆盖已有库。若旧文件仍在录像目录，服务会拒绝启动。

实现见 [启动脚本](../packaging/common/start.sh)、[路径配置](../nvr/src/config/mod.rs)、[合并任务](../nvr/src/record_merge/mod.rs) 和 [录像设计](agents-dot-md/design-recorder.md)。

## 录像、端口与媒体

来源：[NVR 配置](../nvr/src/config/mod.rs)、[ZLM 服务](../nvr/src/zlm/server.rs)、[编码队列](../crates/ffmpeg-bus/src/encoder.rs)、[硬解选择](../crates/ffmpeg-bus/src/hw.rs)、[DMABUF 采集](../crates/ffmpeg-bus/src/v4l2_dmabuf.rs)。

| 变量 | 默认值 | 作用和取值 |
| --- | --- | --- |
| `NVR_ZLM_RTSP_PORT` | `8554` | ZLM RTSP TCP 端口，范围 `1–65535`；非法值导致初始化失败 |
| `NVR_ZLM_RTMP_PORT` | `8555` | ZLM RTMP TCP 端口，范围 `1–65535`；非法值导致初始化失败 |
| `RUST_LOG` | Makefile、构建脚本和启动脚本提供 `info` | Rust 日志过滤，例如 `info,ffmpeg_bus=debug` |
| `FFMPEG_BUS_ENCODER_QUEUE_FRAMES` | `8` | 每个编码器前的帧队列容量，正整数；空值或非法值使用默认值。增大会增加内存占用 |
| `FFMPEG_BUS_DISABLE_HWDEC` | 未设置，允许硬解 | **只要变量存在就禁用硬解**，包括空值和 `0`；恢复硬解需 `unset`。不控制硬编码 |
| `NVR_V4L2_DMABUF` | 启用 | Rockchip V4L2 DMABUF 采集开关；仅去除首尾空白后的 `0` 关闭，`false` 不会关闭。设备不支持时回退普通 FFmpeg 采集 |
| `DISPLAY` | 继承系统环境 | X11 屏幕采集的显示地址，例如 `:0`、`:99`；还需对应显示服务可访问 |
| `YT_DLP_BIN` | `yt-dlp`，由 `PATH` 查找 | 直播平台页面解析使用的外部程序路径。离线包不附带该程序；不使用此功能时不需要设置 |

API 监听 `18080`，ZLM HTTP 监听 `8553`。当前未实现 `NVR_API_PORT` 和 `NVR_DB_URL`。数据库位置由 `NVR_DB_DIR` 单独指定，设备的录像开关和保留策略在后台设置。

## ASR、检测与语音合成

来源：[ASR 配置](../nvr/src/asr/mod.rs)、[ASR 默认值](../crates/nvr-asr/src/lib.rs)、[检测配置](../nvr/src/detect/mod.rs)、[Chat TTS](../nvr/src/chat/tts.rs)。

| 变量 | 默认值 | 作用和取值 |
| --- | --- | --- |
| `ASR_MODELS_DIR` | `third_party/asr-models` | ASR 模型根目录，包含 Silero VAD、SenseVoice 模型子目录及可选的标点模型子目录 |
| `ASR_MAX_SPEECH_SECS` | `10.0` 秒 | VAD 连续语音段的强制分段上限，正浮点数；非法值记录警告并保留默认值 |
| `ASR_EARLY_COMMIT` | `true` | 说话未结束时，提前确认稳定句子。`1`、`true`、`on` 开启；`0`、`false`、`off` 关闭；区分大小写 |
| `ASR_PARTIAL_PUNCT` | `strip` | 配置了标点模型时，中间结果的标点策略。`strip` 或 `none` 去标点；`recognizer` 保留识别器自带标点。不区分大小写。未配置标点模型时保留识别器原文 |
| `DETECT_MODELS_DIR` | `third_party/detect-models` | 检测模型及 `models.json` 所在目录；清单不存在时不阻止 NVR 启动 |
| `TTS_MODELS_DIR` | `third_party/tts-models` | Chat 语音合成模型根目录，依次尝试 `MeloTTS-RKNN2`、`vits-melo-tts-zh_en` |
| `NVR_TTS_RKNN_LIB` | `librknnrt.so` | MeloTTS RKNN 后端运行库，可以是完整路径或动态库搜索路径中的名字 |
| `NVR_CHAT_SYSTEM_PROMPT` | 内置中文语音助手提示词 | Chat 系统提示词，默认要求简短、口语化、适合朗读，避免 Markdown、列表、代码和表情 |

这些目录中的相对路径基于 NVR 工作目录解析。安装包启动脚本会切换到安装目录。模型文件仍需另行准备；设置目录不会下载模型。ASR 的其他库参数和命令行选项不自动对应环境变量，详见 [ASR 使用说明](asr.md)。

## Rockchip 板端 LLM

来源：[LLM 环境解析](../nvr/src/llm/config.rs)、[RKLLM 默认值](../crates/nvr-rkllm/src/lib.rs)。需要编译 `rockchip` feature 及兼容的模型、运行库和板端驱动。

| 变量 | 默认值 | 作用和取值 |
| --- | --- | --- |
| `NVR_PLUGIN_DIR` | Linux 安装包根目录下的 `plugins/` | 可选组件的来源目录，建议使用绝对路径。仅列出顶层普通 `.wasm` 文件。已绑定组件独立保存在数据库旁的 `plugins/`，请将两者分开。详见[随包插件](../plugins/README.md) |
| `NVR_RKNN_MODEL` | 未设置，关闭图像分类 | 由管理员指定单个 RGB 分类模型的绝对路径（`.rknn`）。首次授权请求时加载，需提供 `librknnrt.so` 和 NPU 设备。详见[插件推理](wasm-plugins/rockchip.md) |
| `NVR_LLM_MODEL` | 未设置，关闭 LLM | `.rkllm` 模型路径；空字符串也视为关闭 |
| `NVR_LLM_LIB` | `librkllmrt.so` | RKLLM 运行库路径或动态库名，须与模型转换版本兼容 |
| `NVR_LLM_TEMPLATE` | `qwen` | `qwen` 或 `deepseek-r1`，须与模型匹配 |
| `NVR_LLM_MAX_CONTEXT` | `4096` | 上下文长度，解析为整数；实际可用长度还受模型和运行库限制 |
| `NVR_LLM_MAX_NEW_TOKENS` | `512` | 单次生成 token 上限，请求可进一步降低该上限 |
| `NVR_LLM_STOP_TOKENS` | `151643,151645` | 逗号分隔的整数 token ID；必须与模型 tokenizer 匹配 |
| `NVR_LLM_IGNORE_EOS` | `false` | 仅 `1`、`true` 开启，其他非空值关闭。开启后依赖停止 token 和生成上限结束 |

这一组变量先去除首尾空白，空值按未设置处理。模型未配置时不会解析其他 LLM 参数；模型已配置而整数或模板解析失败时会报错。`RKLLM_LOG_LEVEL` 属于底层 RKLLM 运行库的变量，Rust 层未解析它，也没有在这里为它规定默认值。

## GB28181 上级平台

来源：[GB 配置](../nvr/src/gb/config.rs)。

| 变量 | 默认值 | 作用和取值 |
| --- | --- | --- |
| `NVR_GB_ENABLE` | 关闭 | 必须等于 `1` 才开启 |
| `NVR_GB_SIP_ID` | 无 | 开启时必填，平台 SIP 编码 |
| `NVR_GB_DOMAIN` | 无 | 开启时必填，SIP 域和摘要认证 realm |
| `NVR_GB_PORT` | `5060` | SIP UDP 监听端口；解析失败时使用默认值 |
| `NVR_GB_PASSWORD` | 无 | 共享注册密码；未设置或空值时使用开放认证 |
| `NVR_GB_MEDIA_IP` | `127.0.0.1` | 在 SDP 中告知设备的 RTP 接收地址，跨主机使用时填设备可达的本机 IP |

即使设置了 `NVR_GB_ENABLE=1`，缺少非空的 SIP ID 或域时仍不会启用平台。其他设备协议的账号和连接参数主要由设备配置管理。

## 原生运行库与构建依赖

| 变量 | 默认或发现方式 | 使用范围 |
| --- | --- | --- |
| `FFMPEG_DIR` | Makefile 默认仓库 `ffmpeg/`；构建脚本优先本地 SDK，再回退系统 pkg-config | FFmpeg SDK 根目录；部分运行时工具查找也会使用其 `bin/` |
| `ZLM_DIR` | 构建脚本优先仓库 `zlm/`；否则由 `rszlm-sys` 下载 | ZLMediaKit SDK 根目录 |
| `SHERPA_ONNX_LIB_DIR` | Makefile、构建脚本查找本机预编译库；未找到时由依赖处理下载 | sherpa-onnx 原生库的 `lib/` 目录，手动设置时不能是空值或不存在的路径 |
| `LD_LIBRARY_PATH` | 启动脚本在原有值前加入包内 `lib/`、`ffmpeg/lib/` | Linux 动态库搜索路径；源码运行还需考虑 ZLM 库目录 |
| `ORT_DYLIB_PATH` | 安装包启动脚本默认 `<安装目录>/lib/libonnxruntime.so` | ONNX Runtime 动态库文件路径，其他运行方式按本机实际库设置 |
| `ALSA_CONFIG_PATH` | 包内存在 ALSA 配置时默认 `<安装目录>/share/alsa/alsa.conf` | ALSA 主配置文件；已有非空变量优先 |
| `ALSA_CONFIG_DIR` | 包内存在 ALSA 配置时默认 `<安装目录>/share/alsa` | ALSA 配置目录；已有非空变量优先 |
| `ZLM_RELEASE_URL` | 见 [Cargo 配置](../.cargo/config.toml) | `rszlm-sys` 预编译下载地址；使用本地 `ZLM_DIR` 时通常无需修改 |
| `ZLM_BUILD_FROM_SOURCE` | 未设置 | 当前 `rszlm-sys` 支持用 `1`、`true`、`ON` 强制源码构建；已有本地 SDK 时优先核对依赖的选择逻辑 |
| `ZLM_GIT_ZONE`、`ZLM_GIT` | 依赖默认仓库 | 源码构建的镜像选择及 Git 仓库覆盖项；`ZLM_GIT_ZONE=gitee` 选择 Gitee 镜像 |
| `ZLM_BRANCH` | 按 `rszlm-sys` feature 选择 | 依赖选择的 ZLM 分支；自定义完整 release URL 时不要假定修改分支能切换该 URL 的资产 |
| `HTTP_PROXY`、`HTTPS_PROXY` | 未设置 | 下载和构建代理；依赖使用的下载客户端是否读取代理以其实现为准 |
| `http_proxy`、`https_proxy` | Makefile、构建脚本可从大写变量补齐 | curl、wget 等命令的代理配置 |
| `NO_PROXY`、`no_proxy` | 继承环境 | 代理绕过列表；由具体 HTTP 客户端解释 |
| `CARGO_HTTP_PROXY` | 未设置 | Cargo 下载代理。`.env.example` 中其他候选代理名不能保证被 Cargo 读取 |

构建代理使用 HTTP 代理地址；部分依赖的 ureq 构建不包含 SOCKS 支持。`ORT_LIB_LOCATION`、`ORT_PREFER_DYNAMIC_LINK` 等是第三方构建参数，不是 NVR 运行配置；需要手动调整时核对当前依赖版本的构建脚本。

## 编译与交叉打包参数

以下多数是 Makefile 参数，推荐使用 `make 目标 NAME=value`，不要把它们当作已编译 NVR 的运行配置。来源：[Makefile](../Makefile)、[构建脚本](../scripts/build.sh)、[打包脚本](../scripts/package-linux.sh)。

| 参数 | 默认值 | 作用 |
| --- | --- | --- |
| `BUILD_MODE` | `build` | `make build` 的模式，支持 `check`、`build`、`release` |
| `BUILD_ARGS` | 空 | 传给 Cargo 的参数，例如 `-p nvr --features rockchip` |
| `BUILD_JOBS` | CPU 数的一半，至少 `1` | 本机构建并发数 |
| `BUILD_NICE` | `10` | 本机构建和打包进程的 nice 优先级 |
| `FORCE_REBUILD` | 未设置 | 前端构建脚本执行时，只要该变量存在，包括 `0`，就要求重建前端；并非运行时开关 |
| `CARGO_TARGET_DIR` | Cargo 默认 `target/` | 本机 Cargo 产物目录；打包脚本另为各架构指定 `target/package/<arch>` |
| `CARGO_HOME` | `$HOME/.cargo` | Rust 工具及缓存位置；打包脚本从其 `bin/` 查找工具 |
| `CARGO_BUILD_JOBS`、`CMAKE_BUILD_PARALLEL_LEVEL` | Makefile 根据 `BUILD_JOBS` 或 `PACKAGE_JOBS` 赋值 | Cargo、CMake 并发控制；直接运行打包脚本时 Cargo 并发默认 `2` |
| `PACKAGE_ARCHS` | `amd64 arm64 rockchip` | 需要打包的 Linux 架构列表 |
| `PACKAGE_ARCHIVE` | `0` | `1` 时生成或复用 `.tar.gz` 和校验和 |
| `PACKAGE_OFFLINE` | `0` | `1` 时收集离线启动所需依赖，仍不含模型和 yt-dlp |
| `PACKAGE_JOBS` | `2` | 打包构建的 Cargo 和 CMake 并发数 |
| `PACKAGE_CONTAINER_OPTS` | `--cpus=2 --memory=4g --memory-swap=4g` | Makefile 传给 Cross 构建容器的资源参数 |
| `CROSS_CONTAINER_OPTS` | 直接运行打包脚本时提供 `--cpus=2 --memory=4g` | Cross 容器附加参数；`make package` 会用 `PACKAGE_CONTAINER_OPTS` 赋值 |
| `APT_MIRROR` | 未设置 | 构建容器的 Ubuntu apt 镜像地址，要求 `http://` 或 `https://` |
| `CROSS_TARGET_X86_64_UNKNOWN_LINUX_GNU_IMAGE` | 匹配宿主架构的项目构建镜像 | amd64 目标的 Cross 镜像，空值回退默认 |
| `CROSS_TARGET_AARCH64_UNKNOWN_LINUX_GNU_IMAGE` | 匹配宿主架构的项目构建镜像 | arm64、Rockchip 目标的 Cross 镜像，空值回退默认 |
| `RK_FFMPEG_URL` | 脚本内固定的 FFmpeg 8.1 shared RK release 资产地址 | 覆盖 Rockchip FFmpeg SDK 下载地址 |
| `RK_FFMPEG_SHA256` | 从 release 的 `checksums.sha256` 获取 | 指定 Rockchip FFmpeg 归档的 SHA-256 |
| `FFMPEG_URL` | 由安装脚本根据平台选择 | `make install-deps` 的 FFmpeg 下载地址覆盖项 |
| `ASR_LIBS_ARGS`、`ASR_MODELS_ARGS` | 空 | 分别传给 ASR 原生库、模型下载脚本的命令行参数 |
| `PACKAGE_TEST_IMAGE` | `ubuntu:22.04` | 离线安装包验证脚本的基础镜像 |

`CC_*`、`CXX_*`、`CARGO_TARGET_*_LINKER`、`CARGO_TARGET_*_RUSTFLAGS`、`PKG_CONFIG_ALLOW_CROSS` 和 `BINDGEN_EXTRA_CLANG_ARGS` 由打包脚本为目标架构设置，常规打包不需要手动配置。GNU 编译工具链和目标 glibc 兼容性见 [Rockchip 部署](rockchip.md) 和 [离线发布](releases.md)。

### 模型下载脚本

| 脚本 | 环境变量 | 默认和说明 |
| --- | --- | --- |
| `scripts/download_asr_models.sh` | `DEST` | 仓库 `third_party/asr-models` |
| 同上 | `SENSE_VOICE_MODEL` | `sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17`，下载的 release 模型名称 |
| 同上 | `PUNCT_MODEL` | `sherpa-onnx-punct-ct-transformer-zh-en-vocab272727-2024-04-12` |
| 同上 | `ASR_MODELS_BASE_URL`、`PUNCT_MODELS_BASE_URL` | 分别为脚本中的 GitHub `asr-models`、`punctuation-models` release 下载根地址 |
| `scripts/download_sherpa_onnx_libs.sh` | `DEST` | 仓库 `third_party/sherpa-onnx` |
| 同上 | `VERSION` | 优先读取 Cargo.lock 中的版本，否则 `1.13.3` |
| 同上 | `LINK` | `static`；也支持脚本列出的 `shared` 组合，仍须匹配 Cargo feature |
| 同上 | `OS`、`ARCH` | 自动检测宿主；可用脚本参数指定目标，支持组合见脚本帮助 |
| `scripts/download_tts_models.sh` | `DEST` | 仓库 `third_party/tts-models` |
| 同上 | `HF_ENDPOINT` | `https://huggingface.co`，模型下载站点 |

`DEST` 是各下载脚本自己的输出目录，不能代替服务运行时的 `ASR_MODELS_DIR`、`TTS_MODELS_DIR`。TTS 下载的 `--int8`、`--melo-rknn` 是命令行选项；脚本内部的 `INT8`、`MELO_RKNN` 不是环境配置入口。

### 前端开发和 ASR 演示

| 变量或 Make 参数 | 默认值 | 用途 |
| --- | --- | --- |
| `NVR_API_TARGET` | `http://localhost:18080` | Vite 开发服务器的 `/api`、`/socket.io`、`/media` 代理目标；可在前端目录的 `.env` 或进程环境中设置，进程环境优先，不影响生产后台 |
| `VITE_BASE_URL` | `/nvr/` | 前端构建部署前缀；当前 Vite 配置直接读取进程环境，推荐 `VITE_BASE_URL=/nvr/ npm run build`；修改后需重新构建内嵌后台 |
| `ASR_SENSEVOICE`、`ASR_PUNCT_DIR` | 模型目录下匹配到的第一个子目录 | `make asr-demo` 自动寻找模型目录 |
| `ASR_MODEL`、`ASR_TOKENS`、`ASR_VAD`、`ASR_PUNCT` | 自动发现的对应模型、词表和 VAD 路径 | 仅覆盖 `make asr-demo` 的文件参数；`ASR_PUNCT=` 关闭演示的标点模型 |
| `ASR_WAV` | SenseVoice 模型自带 `test_wavs/zh.wav` | `make asr-demo` 的输入音频 |
| `ASR_ARGS` | `--realtime` | 演示程序附加参数；离线演示可用 `ASR_ARGS="--mode offline"` |

## 集成测试与模拟设备

### 录像与浏览器测试

运行 `make e2e-merge` 前需安装前端依赖、Playwright Chromium、FFmpeg 和 ffprobe，并释放本机 NVR 与 ZLM 端口。测试使用临时数据目录。

| 变量 | 用途和默认值 |
| --- | --- |
| `NVR_E2E_BROWSER` | 设为 `1` 时运行真实浏览器下载测试，`make e2e-merge` 会自动设置。直接运行 Python 测试时默认跳过浏览器部分 |
| `PLAYWRIGHT_EXECUTABLE_PATH` | 可选的 Chrome 或 Chromium 可执行文件绝对路径，默认使用 Playwright 管理的浏览器 |

### 模型与设备测试

这些变量不改变正常运行的 NVR。需要模型或真实设备的测试，部分默认忽略并要求 `--ignored`，部分在变量缺失时直接返回；设置变量不等于自动启用全部测试。

| 变量 | 用途和默认值 |
| --- | --- |
| `RTSP_TEST_URL` | 独立 `nvr-recorder` 库的 RTSP 录制冒烟测试输入 |
| `ONVIF_TEST_HOST`、`ONVIF_TEST_PORT`、`ONVIF_TEST_USER`、`ONVIF_TEST_PASS` | ONVIF 集成测试；端口默认 `80`，用户名和密码默认空 |
| `FTP_TEST_PORT`、`FTP_TEST_ROOT`、`FTP_TEST_LOCAL` | FTP 往返测试的端口、服务端根目录及本地临时目录；运行该忽略测试时需提供 |
| `DETECT_TEST_MODEL`、`DETECT_TEST_IMAGE` | 真实检测测试的 ONNX 模型及图片路径 |
| `ASR_SMOKE_MEDIA` | NVR ASR 媒体测试输入，模型根目录沿用 `ASR_MODELS_DIR` |
| `NVR_ASR_TEST_MODEL_DIR`、`NVR_ASR_TEST_WAV` | ASR 库真实模型测试；默认仓库 `third_party/asr-models` 及模型自带 `test_wavs/zh.wav` |
| `NVR_TTS_TEST_MODEL_DIR` | CPU VITS 语音合成测试模型目录 |
| `NVR_TTS_TEST_MELO_RKNN_DIR`、`NVR_TTS_TEST_RKNN_LIB` | 板端 MeloTTS 测试模型目录及 RKNN 库覆盖项 |
| `NVR_RKLLM_TEST_MODEL`、`NVR_RKLLM_TEST_LIB` | 板端 RKLLM 真实模型测试的模型与运行库路径 |
| `FFMPEG_BUS_RK_TEST_VIDEO`、`FFMPEG_BUS_RK_TEST_ENCODER` | RKMPP 编解码测试输入及编码器；编码器默认 `h264_rkmpp` |
| `FFMPEG_BUS_RK_TEST_V4L2` | Rockchip V4L2 DMABUF 测试节点，例如实际有信号的 `/dev/video*` |
| `NVR_HDMI_TEST_CARD`、`NVR_HDMI_TEST_CONNECTOR`、`NVR_HDMI_TEST_SIBLING` | HDMI 输出测试的 DRM 卡、连接器和第二连接器 |
| `XIAOMI_USER`、`XIAOMI_PASS`、`XIAOMI_REGION` | 小米 `validate` 工具的账号、密码和区域；账号密码也可由参数提供，区域默认空 |
| `ODDITY_RTSP_SERVER_BIN` | RTSP 模拟摄像头使用的服务程序，默认 `oddity-rtsp-server` |
| `DUMMY_SERVER_ADDR`、`DUMMY_SERVER_ID`、`DUMMY_DEVICE_ID`、`DUMMY_PASSWORD`、`DUMMY_ARGS` | `make dummy` 参数；地址默认 `127.0.0.1:5060`，平台和设备编码见 Makefile，密码默认空 |

直接运行模拟脚本时，还可用脚本各自的变量：

- `scripts/start_dummy_camera.sh`：`SERVER_ADDR`、`SERVER_ID`、`DEVICE_ID`、`CHANNEL_ID`、`PASSWORD`、`DOMAIN`、`MEDIA_IP`、`LISTEN`、`FPS`、`SOURCE_FILE`、`MANUFACTURER`、`MODEL`、`FIRMWARE`、`INSTANCE`。这些名字不会配置 NVR 服务端，默认值见脚本开头。
- `scripts/start_dummy_rtsp_camera.sh`：`PORT`、`STREAM_PATH`、`WIDTH`、`HEIGHT`、`FPS`、`PRESET`、`INSTANCE`。
- `scripts/start_livesrc_push.sh`：`HOST`、`PORT`、`APP`、`STREAM`、`WIDTH`、`HEIGHT`、`FPS`、`PRESET`。
- Rockchip 端到端工具的 `RK_HOST`、`RK_USER`、`RK_PASSWORD_FILE`、`RK_API_*`、`RK_RTSP_PORT`、`RK_RTMP_PORT`、`RK_HDMI_*`、超时及报告目录等，集中说明在 [板端验收环境变量表](../e2e/rockchip/README.md)。它们由测试工具使用，不直接替代 NVR 的 `NVR_*` 配置。

`NVR_RKLLM_WORKER_TEST` 是测试程序用来区分自身子进程的内部标记，正常部署不要手动设置。
