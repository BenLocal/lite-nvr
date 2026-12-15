# 录像设计要点

> ZLM HLS 录像归档与 `nvr-recorder` 的分段、保留与外送约束；动录像/回放前先看。

原设计稿：2026-07-15「RTSP segment recorder crate (`nvr-recorder`)」及其实施计划。**注意**：该 crate 已经实现，但**至今没有接进 `nvr`**（`nvr/Cargo.toml` 不依赖它）。线上录像走的是第一节描述的 ZLM 链路。

## 一、线上录像链路（nvr + ZLM）

- 开关：设备的 `record` 字段就是 ZLM `Media` 的 `hls_enabled`。录像依赖的正是 ZLM 产出的 HLS 分片；直播预览走 FLV，与 HLS 无关，所以关掉 HLS 就等于关掉录像。
- 分段：ZLM 全局设置 `hls.segDur=60`、`hls.broadcastRecordTs=1`，每产出一个 `.ts` 分片触发一次 `on_record_ts`。ZLM 滚动保留 3 个列表分片和 2 个额外分片。断流清理延迟 10 秒，避免立即删除仍待异步复制的末片。
- 归档：`persist_record_ts` 把 ZLM 的分片**复制**（不是移动）到 `<record_dir>/<stream>/<file_name>`。指定统一数据目录时使用其下的 `records/`，否则归档目录为 `<cwd>/data/records`。随后对归档文件执行 ffprobe 取编码和分辨率，并按 `file_path` upsert 到 `record_segments`。
- 元数据语义：`start_time` 是 ZLM 给出的 epoch **秒**；`file_size` 取 ZLM 上报值与归档文件实际大小中较大的那个；`stream` 等于设备 id，回放和外送都按它分组。
- 回放：
  - 列表和播放列表会过滤掉文件已不存在的记录（只打 warn，不删行）。
  - 单段播放列表是一个只含一条 `#EXTINF` 的 VOD 播放列表，拖动进度依靠 `/segment/{id}` 支持的 Range 请求。
  - 设备当日播放列表按**本地时区**划分日界。每两个分片之间都要插入 `#EXT-X-DISCONTINUITY`：每次 ZLM 重新推流 PTS 都会归零，相邻分片的时间戳会重叠，不插的话 hls.js 拼接失败，整天的播放列表都播不下去。

## 二、保留（`nvr/src/cleanup/mod.rs`）

- 策略存在 KV 的 `record_cleanup` 中，可以在 Settings 页修改。**默认关闭**。规则依次执行：先删掉 `create_time` 早于 `max_age_days` 天的记录；如果设置了 `max_total_gb`，再从最旧的开始删，直到总量低于上限。时间比较用 `julianday` 归一化 RFC3339 与 SQLite 时间格式。先删文件，再批量删除成功项的数据库行；文件已不存在也算成功，其他删除失败保留记录供下轮重试，不计入释放空间。回放的单条、批量及按设备删除沿用相同规则，部分失败返回既有 HTTP 500 错误体。
- 执行周期每轮从配置里重新读取，改配置不需要重启；首轮延迟 30 秒，避免和启动过程争抢资源。
- 总量按数据库里的 `file_size` 求和，不扫描磁盘。不在数据库里的文件既不计入总量，也不会被清理。
- 清理**不看外送状态**：还没送出的分片照样会被删除。如果离线外送很重要，保留期要设得比外送积压的时长更长。

## 三、外送（`nvr/src/transport/`）

- 只复制不删除：本地文件保留，回放不受影响。每 30 秒扫一轮；每个目标每轮最多处理 20 个分片，按 `start_time` 从旧到新；失败最多重试 5 次，之后不再自动重试。
- Settings 页的「录像转存」支持目标新增、编辑、启停、删除和保存后连接测试；编辑密码留空保留原值。新目标默认关闭，SMB 能力由 `/api/transport/capabilities` 下发，未编译 SMB 时可保存停用配置但禁止启用。
- 目标 `config.stream_ids` 指定设备 ID（对应分片的 `stream`）：缺省或 `null` 表示全部，空数组表示不转存，非空数组仅转存所选设备。worker 在 SQL 中、LIMIT 前过滤；无需迁移，旧目标仍补送全部历史录像。
- 待送集合是“该目标下还没有 job，或者 job 失败且未达到重试上限”的分片。所以**新建或启用一个目标时，会把库里该目标设备范围内的所有历史分片都补送一遍**。
- 远端路径为 `<base_path>/<stream>/<file_name>`。SMB 后端需要开启 `--features smb` 编译。

## 四、`nvr-recorder` crate（独立库，未接入）

- 定位：从一路 RTSP 拉流，按时间切片写盘，只做 stream-copy，不转码。按段通过 `mpsc<SegmentInfo>` 发出结果，manifest 和写库策略都由调用方负责（例子 `examples/record.rs` 写 `manifest.jsonl`）。`SegmentInfo` 的字段刻意与 `record_segments` 对齐，方便以后直接映射，但这一步至今没做。
- 刻意不做：写入 `nvr-db` / 接 REST、多路调度、转码（容器装不下的编码属于配置错误）、保留清理。
- 默认值：TCP、音视频都录、60 秒一段、TS 容器、超时 5 秒、无限重连（退避 1 秒到 16 秒）。选 TS 作默认是因为抗崩溃：未写完的段也能播到断点；MP4 的 `moov` 要到 `finish()` 才写，崩溃会丢掉当前段。
- 切段规则：
  - 有视频时只在**视频关键帧**处切段（从 GOP 中间开始的 stream-copy 无法播放），第一个文件要等到第一个关键帧才打开；纯音频时任何包都可以切。
  - 不对齐模式下，按媒体时长达到 `segment_time` 切。
  - 对齐墙钟模式下，到达下一个 epoch 整数倍边界时切，因此第一段通常偏短。
- 时间戳：每段用触发该段的那个包的 DTS（没有则用 PTS）作为**公共基准**，各条流分别换算到自己的 time base 后统一减去，效果相当于 `-reset_timestamps 1`。音视频共用同一个基准才能保持同步。减出来的负值钳到 0（开段关键帧之前的音频包属于预期情况）。
- 元数据的口径：
  - `duration` 等于主流（有视频取视频）最后一个 PTS 减第一个 PTS，比真实时长少约一帧。
  - `size_bytes` 是累计写入的包载荷大小，不是文件实际大小。
  - 文件名用 strftime 格式化段开始的 **UTC** 时间，精度到秒。
- 调用方约束：
  - **必须持续消费接收端**：通道容量为 16，发送时会 await。不消费会卡住收包循环，进而导致输入广播 lag，会话被判定断开后重连。
  - 重连计数**整个生命周期内只增不减**，成功录一段也不会归零。因此有限的 `max_retries` 实际限制的是“累计失败次数”而不是“连续失败次数”，退避时长也会一直停在 `max_delay`。退避没有随机抖动。
  - 任何会话内错误（找不到所选轨道、输出打不开、`add_stream` 失败、EOF、广播 lag）都走同一条重连路径。在默认的无限重连下，永久性错误会无限重试；需要尽快失败的话，就设一个有限的 `max_retries` 或 `Some(0)`。

## 五、回放合并与下载

- 回放页跨页选择同一设备的两个及以上片段。服务端按开始时间、ZLM 文件名中的数字序号、入库时间和 ID 排序。同一秒可能产生多个分片，不能只按 ID 排序。
- 新增任务默认选中当前设备，可多选或全选。浏览器将本地时间转换为 Unix 秒，每台设备分别提交，失败时仅保留失败设备供重试。时间范围为左闭右开，合并与其有交集的完整片段，允许只有一个片段，不裁剪首尾。
- `POST /api/playback/merge/tasks` 接收 `device_id`、`file_name`，另传 `segment_ids` 或一对 `start_time`、`end_time`。GET 同路径查列表，GET `/{id}` 查详情，POST `/{id}/cancel`、`/{id}/retry`、`/{id}/delete` 管理任务。POST `/{id}/rename` 只更新下载文件名 `file_name`，保留原文件和到期时间。完成后通过鉴权的 GET `/{id}/download` 下载，支持单段 Range。
- `record_merge_tasks` 保存任务快照。Tokio 单任务串行执行，重启后从头执行未完成的任务。排队和执行期间，自动清理跳过源片段，手动删除整批拒绝。任务结束后按原保留规则清理，重试前重新检查源文件。
- 运行环境的 PATH 需包含 FFmpeg。使用 concat 和流复制生成 MP4，跳过时间空档，不转码。分辨率、编码或音频参数不一致会失败。ZLM 首帧可能有重复 DTS，允许 FFmpeg 自动修正，合并后校验轨道和时长。
- 按时间创建时先保存任务。后台每 5 秒检查一次，结束时间到达后等尾片入库，最多等到结束时间后 120 秒。届时有片段就合并已有部分，完全没有录像则标记失败，允许重试。等待期间其他任务仍可执行。
- 启动参数 `--data-dir DIR` 优先于 `NVR_DATA_DIR`。SQLite 使用独立的 `NVR_DB_DIR/nvr.db`（默认与可执行文件同目录）。指定存储目录后，归档、合并输出和直播 HLS 分别使用目录内的 `records/`、`record-merges/` 和 `www/`。新目录不会自动导入旧数据。
- 未指定统一目录时，合并文件位于 `NVR_MERGE_DIR`（默认 `<cwd>/data/record-merges`）。`NVR_MERGE_TTL_HOURS` 指定完成后保留的正整数小时数，默认 24。到期停止下载，每 30 秒清理文件，保留已过期任务记录。删除任务不删除源录像。

运行 `make e2e-merge` 验证关停入库、重启恢复和真实浏览器多设备下载。需要安装前端依赖、Playwright Chromium、FFmpeg、ffprobe，并释放本机 NVR 和 ZLM 端口。可用 `PLAYWRIGHT_EXECUTABLE_PATH` 指定本机 Chrome。


## 六、专用存储目录

- 新增持久化数据时，从 `config().data_dir()` 取得根目录，先在 `nvr/src/storage/mod.rs` 的 `managed` 登记文件布局，并在 `storage_test.rs` 增加保留测试。旧版本不认识新格式，回退前先关闭目录清理。
- `NVR_STORAGE_CLEANUP=1` 只用于专用目录。启动及每小时清理无关文件、尝试恢复超过 1 小时的无索引归档。启动时扫描 `www/`，首次小时任务再检查一次遗留 TS，覆盖重启时仍在一小时保护期内的缓存。只删除已有相同归档且播放列表不再引用的旧缓存。后续任务跳过 `www/`，直播期间由 ZLM 维护分片。
- `GET /api/system/storage?path=records` 按相对路径列出一层文件，拒绝上级目录、绝对路径和符号链接。下载使用已有的鉴权接口。
