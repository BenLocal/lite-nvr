.DEFAULT_GOAL := help
.PHONY: help install-deps download-asr-libs download-asr-models asr-demo xvfb install-watch zlm-sync build run watch dummy check test test-scripts test-nvr test-nvr-asr test-ffmpeg-bus \
        fmt fmt-check lint-rust lint-repo verify-formal frontend-install frontend-build frontend-dev frontend-lint \
        frontend-typecheck package clean clean-frontend

PROJECT_ROOT := $(abspath $(dir $(lastword $(MAKEFILE_LIST))))

ifneq (,$(wildcard $(PROJECT_ROOT)/.env))
include $(PROJECT_ROOT)/.env
export
endif

FFMPEG_DIR ?= $(PROJECT_ROOT)/ffmpeg
RUST_LOG   ?= info
export FFMPEG_DIR RUST_LOG

LD_LIBRARY_PATH := $(FFMPEG_DIR)/lib:$(LD_LIBRARY_PATH)

ifneq ($(strip $(ZLM_DIR)),)
export ZLM_DIR
LD_LIBRARY_PATH := $(LD_LIBRARY_PATH):$(ZLM_DIR)/lib
endif

export LD_LIBRARY_PATH

# rszlm-sys never notices a replaced ZLM: with ZLM_DIR it reruns only when the
# variable's value changes, and it skips the download once OUT_DIR has a copy.
# Cargo would keep loading the old libmk_api.so from target/*/deps, so
# `zlm-sync` cleans rszlm-sys whenever the library or ZLM_RELEASE_URL changes.
_ZLM_TARGET_DIR := $(or $(CARGO_TARGET_DIR),$(PROJECT_ROOT)/target)
_ZLM_STAMP := $(_ZLM_TARGET_DIR)/.zlm-source

# Mirror uppercase proxy vars (from .env) to lowercase so curl/wget honor them
# for both http and https (curl ignores uppercase HTTP_PROXY for http URLs).
ifneq ($(strip $(HTTPS_PROXY)),)
https_proxy ?= $(HTTPS_PROXY)
export https_proxy
endif
ifneq ($(strip $(HTTP_PROXY)),)
http_proxy ?= $(HTTP_PROXY)
export http_proxy
endif

# Prebuilt sherpa-onnx libs for crates/nvr-asr. When fetched via
# `make download-asr-libs`, auto-wire SHERPA_ONNX_LIB_DIR so the workspace
# build links them offline (static libs; no runtime LD_LIBRARY_PATH needed).
# Only set when prebuilt libs actually exist — an empty value would still be
# exported (due to the blanket `export` above) and cause sherpa-onnx-sys to
# fail, because it treats any set value as a directory path. Match the host
# arch: `make package` also fetches other arches into third_party/.
_SH_ONNX_ARCH := $(subst amd64,x64,$(subst x86_64,x64,$(shell uname -m)))
_SH_ONNX_LIBS := $(firstword $(wildcard $(PROJECT_ROOT)/third_party/sherpa-onnx/*-$(_SH_ONNX_ARCH)-*/lib))
ifneq ($(strip $(_SH_ONNX_LIBS)),)
SHERPA_ONNX_LIB_DIR := $(_SH_ONNX_LIBS)
export SHERPA_ONNX_LIB_DIR
endif

DASHBOARD_DIR := nvr-dashboard/app

# CPU limits for `make build`: parallel jobs (default: half the cores, min 1)
# and scheduling priority. Override per run, e.g.
#   make build BUILD_JOBS=4 BUILD_NICE=19
NPROC      := $(shell getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)
BUILD_JOBS ?= $(shell n=$$(( $(NPROC) / 2 )); [ $$n -lt 1 ] && n=1; echo $$n)
BUILD_NICE ?= 10

# GNU Linux package directories via host-native cross images, written to dist/.
# Add PACKAGE_ARCHIVE=1 to also generate cached tar.gz archives.
# Optional: make package PACKAGE_ARCHS=arm64 APT_MIRROR=https://mirrors.example/ubuntu
PACKAGE_ARCHS ?= amd64 arm64 rockchip
PACKAGE_ARCHIVE ?= 0
export PACKAGE_ARCHIVE
PACKAGE_OFFLINE ?= 0
export PACKAGE_OFFLINE
PACKAGE_JOBS ?= 2
PACKAGE_CONTAINER_OPTS ?= --cpus=2 --memory=4g --memory-swap=4g
export APT_MIRROR
export CROSS_TARGET_X86_64_UNKNOWN_LINUX_GNU_IMAGE
export CROSS_TARGET_AARCH64_UNKNOWN_LINUX_GNU_IMAGE

help:
	@echo "Usage: make <target>"
	@echo ""
	@echo "Setup:"
	@echo "  install-deps       Install FFmpeg & ZLMediaKit prerequisites"
	@echo "  download-asr-libs  Download prebuilt sherpa-onnx libs for nvr-asr (via HTTP(S)_PROXY)"
	@echo "  download-asr-models Download silero_vad.onnx + SenseVoice model (via HTTP(S)_PROXY)"
	@echo "  install-watch      cargo install cargo-watch"
	@echo "  frontend-install   npm ci in $(DASHBOARD_DIR)"
	@echo ""
	@echo "Build / Run:"
	@echo "  build              scripts/build.sh BUILD_MODE=check|build|release BUILD_ARGS=... (BUILD_JOBS=$(BUILD_JOBS), BUILD_NICE=$(BUILD_NICE))"
	@echo "  package            cross Linux amd64/arm64 GNU + arm64 Rockchip directories into dist/ (PACKAGE_JOBS=$(PACKAGE_JOBS))"
	@echo "                     PACKAGE_ARCHIVE=1 also writes cached tar.gz archives"
	@echo "  run                cargo run --package nvr"
	@echo "  asr-demo           Run nvr-asr streaming demo on a WAV (see ASR_* vars)"
	@echo "  dummy              Run GB28181 dummy-camera (emulated IPC) vs local NVR"
	@echo "  watch              Auto-rebuild & restart nvr on .rs changes"
	@echo "  check              cargo check --workspace"
	@echo "  frontend-build     Build dashboard SPA"
	@echo "  frontend-dev       Run dashboard dev server"
	@echo "  xvfb               Start Xvfb virtual display :99 (screen-capture tests)"
	@echo ""
	@echo "Quality:"
	@echo "  test               Run all workspace tests"
	@echo "  test-scripts       Run packaging script tests"
	@echo "  test-nvr           Run nvr crate tests"
	@echo "  test-nvr-asr       Run nvr-asr crate tests"
	@echo "  test-ffmpeg-bus    Run ffmpeg-bus crate tests"
	@echo "  fmt                cargo fmt"
	@echo "  fmt-check          cargo fmt --check"
	@echo "  lint-rust          cargo clippy await-lock checks across workspace"
	@echo "  lint-repo          Run repository invariant checks"
	@echo "  verify-formal      Run Z3 formal verification of core state machines"
	@echo "  frontend-lint      Dashboard ESLint"
	@echo "  frontend-typecheck Dashboard type check"
	@echo ""
	@echo "Cleanup:"
	@echo "  clean              cargo clean"
	@echo "  clean-frontend     Remove dashboard node_modules and dist"

install-deps:
	bash scripts/pre_install_deps.sh

# Download the prebuilt sherpa-onnx native libs (crates/nvr-asr) via the proxy
# from .env (HTTP_PROXY/HTTPS_PROXY, mirrored to lowercase above). Pass script
# flags with ASR_LIBS_ARGS, e.g.:
#   make download-asr-libs ASR_LIBS_ARGS="--shared --arch aarch64"
ASR_LIBS_ARGS ?=
download-asr-libs:
	bash scripts/download_sherpa_onnx_libs.sh $(ASR_LIBS_ARGS)

# Download the ASR models (silero_vad.onnx + SenseVoice) via the .env proxy.
# Pass script flags with ASR_MODELS_ARGS, e.g.
#   make download-asr-models ASR_MODELS_ARGS="--dest /data/models"
ASR_MODELS_ARGS ?=
download-asr-models:
	bash scripts/download_asr_models.sh $(ASR_MODELS_ARGS)

# Start the Xvfb virtual display used by screen-capture tests/pipelines.
xvfb:
	bash scripts/run_xvfb.sh

install-watch:
	cargo install cargo-watch

# Build via scripts/build.sh (env wiring, prereq checks, Rockchip SDK), e.g.
#   make build BUILD_MODE=check BUILD_ARGS="-p nvr"
#   make build BUILD_MODE=release BUILD_ARGS="-p nvr --features rockchip"
BUILD_MODE ?= build
BUILD_ARGS ?=

zlm-sync:
	@if [ -n "$(ZLM_DIR)" ]; then \
		want="dir:$$(sha256sum "$(ZLM_DIR)/lib/libmk_api.so" 2>/dev/null | cut -d' ' -f1)"; \
	else \
		want="url:$(ZLM_RELEASE_URL)$$(grep -E '^ZLM_RELEASE_URL' "$(PROJECT_ROOT)/.cargo/config.toml")"; \
	fi; \
	if [ "$$want" != "dir:" ] && [ "$$(cat "$(_ZLM_STAMP)" 2>/dev/null)" != "$$want" ]; then \
		echo "ZLMediaKit changed, cleaning rszlm-sys"; \
		cargo clean -p rszlm-sys && mkdir -p "$(_ZLM_TARGET_DIR)" && echo "$$want" > "$(_ZLM_STAMP)"; \
	fi

build: zlm-sync
	CARGO_BUILD_JOBS=$(BUILD_JOBS) CMAKE_BUILD_PARALLEL_LEVEL=$(BUILD_JOBS) \
		nice -n $(BUILD_NICE) bash scripts/build.sh $(BUILD_MODE) $(BUILD_ARGS)

package:
	CARGO_BUILD_JOBS=$(PACKAGE_JOBS) \
		CMAKE_BUILD_PARALLEL_LEVEL=$(PACKAGE_JOBS) \
		CROSS_CONTAINER_OPTS="$(PACKAGE_CONTAINER_OPTS)" \
		nice -n $(BUILD_NICE) bash scripts/package-linux.sh $(PACKAGE_ARCHS)

run: zlm-sync
	cargo run --package nvr

# GB28181 dummy-camera (emulated IPC). Defaults target the local NVR's GB SIP
# (NVR_GB_SIP_ID / NVR_GB_PORT). Override any DUMMY_* var, and pass extra flags
# via DUMMY_ARGS, e.g.:
#   make dummy DUMMY_PASSWORD=12345678
#   make dummy DUMMY_ARGS="--source-file clip.mp4 --media-ip 172.17.0.1"
DUMMY_SERVER_ADDR ?= 127.0.0.1:5060
DUMMY_SERVER_ID   ?= 34020000002000000001
DUMMY_DEVICE_ID   ?= 34020000001320000001
DUMMY_PASSWORD    ?=
DUMMY_ARGS        ?=

dummy:
	cargo run -p dummy-camera -- \
		--server-addr $(DUMMY_SERVER_ADDR) \
		--server-id   $(DUMMY_SERVER_ID) \
		--device-id   $(DUMMY_DEVICE_ID) \
		$(if $(strip $(DUMMY_PASSWORD)),--password $(DUMMY_PASSWORD)) \
		$(DUMMY_ARGS)

watch: zlm-sync
	@command -v cargo-watch >/dev/null 2>&1 || { \
		echo "cargo-watch not found. Run: make install-watch"; exit 1; }
	cargo watch -w nvr -w crates/ffmpeg-bus -w nvr-db -x 'run --package nvr'

# Run the nvr-asr streaming-correction demo. Model paths are auto-discovered
# under third_party/asr-models (from `make download-asr-models`); the sherpa
# static libs come from SHERPA_ONNX_LIB_DIR (see `make download-asr-libs`).
# Override any ASR_* var, and pass extra demo flags via ASR_ARGS, e.g.:
#   make asr-demo ASR_WAV=/path/speech-16k.wav
#   make asr-demo ASR_ARGS="--language zh --partial-ms 200"
#   make asr-demo ASR_PUNCT=          # disable punctuation (raw recognizer output)
ASR_MODELS_DIR ?= $(PROJECT_ROOT)/third_party/asr-models
ASR_SENSEVOICE ?= $(firstword $(wildcard $(ASR_MODELS_DIR)/sherpa-onnx-sense-voice-*))
ASR_PUNCT_DIR  ?= $(firstword $(wildcard $(ASR_MODELS_DIR)/sherpa-onnx-punct-*))
ASR_MODEL      ?= $(ASR_SENSEVOICE)/model.int8.onnx
ASR_TOKENS     ?= $(ASR_SENSEVOICE)/tokens.txt
ASR_VAD        ?= $(ASR_MODELS_DIR)/silero_vad.onnx
ASR_PUNCT      ?= $(if $(ASR_PUNCT_DIR),$(ASR_PUNCT_DIR)/model.onnx)
ASR_WAV        ?= $(ASR_SENSEVOICE)/test_wavs/zh.wav
ASR_ARGS       ?= --realtime

asr-demo:
	@test -n "$(strip $(ASR_SENSEVOICE))" || { \
		echo "SenseVoice model not found under $(ASR_MODELS_DIR). Run: make download-asr-models"; exit 1; }
	@test -n "$(strip $(SHERPA_ONNX_LIB_DIR))" || { \
		echo "SHERPA_ONNX_LIB_DIR unset (no sherpa libs). Run: make download-asr-libs"; exit 1; }
	cargo run -p nvr-asr --bin nvr-asr-demo -- \
		--model  $(ASR_MODEL) \
		--tokens $(ASR_TOKENS) \
		--vad    $(ASR_VAD) \
		$(if $(strip $(ASR_PUNCT)),--punct $(ASR_PUNCT)) \
		--wav    $(ASR_WAV) \
		$(ASR_ARGS)

check:
	cargo check --workspace

test: zlm-sync
	cargo test --workspace --lib --tests --no-fail-fast

test-scripts:
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s scripts/tests -p '*_test.py'

test-nvr: zlm-sync
	cargo test -p nvr

test-nvr-asr:
	cargo test -p nvr-asr

test-ffmpeg-bus:
	cargo test -p ffmpeg-bus

fmt:
	cargo fmt

fmt-check:
	cargo fmt --check

lint-rust: zlm-sync
	cargo clippy --workspace --lib --tests -- -A warnings -D clippy::await_holding_lock -D clippy::await_holding_refcell_ref

lint-repo:
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest scripts/tests/repo_invariants_test.py

verify-formal:
	PYTHONDONTWRITEBYTECODE=1 python3 scripts/formal_verify_invariants.py

frontend-install:
	cd $(DASHBOARD_DIR) && npm ci

frontend-build:
	cd $(DASHBOARD_DIR) && npm ci && npm run build

frontend-dev:
	cd $(DASHBOARD_DIR) && npm run dev

frontend-lint:
	cd $(DASHBOARD_DIR) && npm run lint

frontend-typecheck:
	cd $(DASHBOARD_DIR) && npm run type-check

clean:
	cargo clean

clean-frontend:
	rm -rf $(DASHBOARD_DIR)/dist

# Build the guest in a separate workspace, then wrap it as a WIT component.
.PHONY: plugin-example e2e-plugin
plugin-example:
	RUSTC="$$(rustup which --toolchain stable rustc)" rustup run stable cargo build --release --locked --target wasm32-unknown-unknown --manifest-path plugins/media/Cargo.toml --target-dir target/plugin-example
	wasm-tools component new target/plugin-example/wasm32-unknown-unknown/release/litenvr_audio_level.wasm -o target/plugin-example/signal-level.wasm
	wasm-tools validate target/plugin-example/signal-level.wasm
	wasm-tools component targets -w plugin plugins/wit target/plugin-example/signal-level.wasm
	RUSTC="$$(rustup which --toolchain stable rustc)" rustup run stable cargo build --features inference --release --locked --target wasm32-unknown-unknown --manifest-path plugins/media/Cargo.toml --target-dir target/plugin-example
	wasm-tools component new target/plugin-example/wasm32-unknown-unknown/release/litenvr_audio_level.wasm -o target/plugin-example/inference.wasm
	wasm-tools validate target/plugin-example/inference.wasm
	wasm-tools component targets -w plugin-ai plugins/wit target/plugin-example/inference.wasm

e2e-plugin: plugin-example
	$(MAKE) build BUILD_ARGS="-p nvr"
	bash -ec 'source scripts/build.sh env >/dev/null; NVR_PLUGIN_DIR="$$PWD/target/plugin-example" NVR_TEST_COMPONENT="$$PWD/target/plugin-example/signal-level.wasm" NVR_E2E_BROWSER=1 python3 e2e/plugin_test.py'

.PHONY: e2e-merge
e2e-merge:
	$(MAKE) build BUILD_ARGS="-p nvr"
	cd $(DASHBOARD_DIR) && npm run test:e2e -- playback.spec.ts settings.spec.ts
	bash -ec 'source scripts/build.sh env >/dev/null; python3 e2e/record_shutdown_test.py; NVR_E2E_BROWSER=1 python3 e2e/record_merge_test.py'

.PHONY: rockchip-e2e-hdmi
rockchip-e2e-hdmi:
	test ! -d .cache/rockchip-build.lock
	CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc CARGO_BUILD_JOBS=$${CARGO_BUILD_JOBS:-1} CROSS_CONTAINER_OPTS="$${CROSS_CONTAINER_OPTS:---cpus=2 --memory=4g}" cross build --release --locked -p nvr-hdmiout --example hdmiout --example dual_hdmiout --target aarch64-unknown-linux-gnu

.PHONY: rockchip-e2e-check
rockchip-e2e-check:
	python3 -m ruff check e2e/rockchip
	python3 -m ruff format --check e2e/rockchip
	shellcheck e2e/rockchip/run.sh e2e/rockchip/board/*.sh
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s e2e/rockchip -p '*_test.py'
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s e2e/rockchip/host -p '*_test.py'
	PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s e2e/rockchip/lib -p '*_test.py'
