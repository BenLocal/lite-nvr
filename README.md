# lite-nvr

A lightweight Network Video Recorder built with Rust. It ingests video, transcodes
it with FFmpeg, and distributes it through
[ZLMediaKit](https://github.com/ZLMediaKit/ZLMediaKit) (RTSP / RTMP / HLS / FLV),
with a REST API and an embedded Vue 3 dashboard.

## Features

- **Inputs**: RTSP/RTMP, local files, screen capture (x11grab), V4L2, test patterns, GB28181, ONVIF, Xiaomi cameras, live-platform pages (via yt-dlp)
- **Processing**: FFmpeg transcoding, seamless director switching, multi-view compositing, audio mixing
- **Recording**: time-sliced segments with playback, retention cleanup, FTP/SMB offload
- **AI**: real-time speech-to-text (sherpa-onnx) and object detection (YOLO / ONNX Runtime)
- **[WASM plugins](docs/wasm-plugins/README.md)**: analyze RGB frames or mono PCM in isolated Wasmtime workers and view custom events in Settings
- **Ops**: session auth, SQLite persistence, system metrics, web dashboard

## Quick Start

Requires Rust 1.95+ (edition 2024), Node.js/npm (the dashboard is built automatically by `build.rs`) and FFmpeg 7.x+ shared libraries.

```bash
make install-deps   # download FFmpeg & ZLMediaKit into ./ffmpeg and ./zlm
make run            # = cargo run --package nvr, with LD_LIBRARY_PATH set up
```

### Persistent storage

Use `NVR_DATA_DIR=/mnt/data/nvr/records make run`, `./nvr --data-dir /mnt/data/nvr/records`
or `./start.sh run --data-dir /mnt/data/nvr/records` in a Linux package.
The command-line path takes priority over `NVR_DATA_DIR`. Either setting overrides
`NVR_MERGE_DIR`. Without a data directory, recordings go to `data/records/` under the working directory.

The media directory contains
`records/` (archived TS files), `record-merges/` (MP4 downloads and temporary files)
and `www/` (live HLS).
Set `NVR_DB_DIR` to a persistent directory outside the media directory. It defaults
to the directory containing the executable. `NVR_LOG_DIR` defaults to the
`logs/` subdirectory next to the executable and holds `nvr.log`. Before upgrading, stop NVR, back up the old database,
then move `nvr.db` and its SQLite sidecar files from the media directory to
`NVR_DB_DIR`. Keep absolute archive paths unchanged for historical playback.

Open **设置 → 存储目录** to browse files and download indexed recordings or completed
exports. For containers, `NVR_HOST_DATA_DIR` supplies an optional display path.
It does not change the mount or the directory used by the process.

**Use a dedicated directory.** Set `NVR_STORAGE_CLEANUP=1` only if LiteNVR owns
the entire data directory. At startup and every hour it permanently deletes
unrecognized regular files, including files in subdirectories. It preserves
the database and journal files, launcher logs, archived TS, live HLS and
merge artifacts. It skips symlinks and other filesystems. Recording retention
and export expiry run separately. Without an explicit data directory, this
cleanup stays off.

### Services

| Service | Address |
| --- | --- |
| REST API | `http://localhost:18080/api` |
| Dashboard | `http://localhost:18080/nvr/` |
| ZLM HTTP / HLS | `:8553` |
| ZLM RTSP | `:8554` (override with `NVR_ZLM_RTSP_PORT`) |
| ZLM RTMP | `:8555` |

A default `admin` / `admin` user is created at startup if `admin` does not exist — change the password after deployment.

V4L2 capture requires accessible video input nodes; Rockchip builds support multi-plane capture and H.264 hardware encoding. X11 capture is offered only when an accessible display and its capture dependencies are available.

For Rockchip packaging and deployment, see [`docs/rockchip.md`](docs/rockchip.md).
For offline packages and GitHub Releases, see [`docs/releases.md`](docs/releases.md).
For streaming and complete-audio transcription, see [`docs/asr.md`](docs/asr.md).
For environment variables and configuration examples, see [`docs/environment-variables.md`](docs/environment-variables.md).

## Example

Every endpoint except `POST /api/user/login` needs a token (`Authorization: Bearer <token>` or `?token=`).

```bash
TOKEN=$(curl -s -X POST http://localhost:18080/api/user/login \
  -H "Content-Type: application/json" \
  -d '{"username": "admin", "password": "admin"}' | jq -r .data.token)

# RTSP camera → ZLMediaKit
curl -X POST http://localhost:18080/api/pipe/add \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{
    "id": "cam1",
    "input": { "t": "net", "i": "rtsp://192.168.1.100:554/stream" },
    "outputs": [{ "t": "zlm", "zlm": { "app": "live", "stream": "cam1" } }]
  }'

ffplay rtsp://127.0.0.1:8554/live/cam1
```

More requests are in [`rest/api.rest`](rest/api.rest).

## Development

```bash
make help                                             # list all targets
make build BUILD_MODE=check                            # workspace check with dependency paths configured
cargo test --workspace --lib --tests --no-fail-fast
cd nvr-dashboard/app && npm run dev                   # dashboard dev server
```

Project conventions, architecture notes and environment variables are in [`AGENTS.md`](AGENTS.md) and [`docs/agents-dot-md/`](docs/agents-dot-md/).

## License

MIT
