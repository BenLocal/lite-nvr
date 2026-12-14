wasmtime::component::bindgen!({
    path: "../../docs/wasm-plugins/wit",
    world: "plugin",
});

mod ai {
    wasmtime::component::bindgen!({
        path: "../../docs/wasm-plugins/wit",
        world: "plugin-ai",
    });
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Action {
    Classify,
    Chat(String),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub action: Action,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Completion {
    pub id: u64,
    pub status: String,
    pub body: serde_json::Value,
}

use anyhow::{Result, ensure};
use exports::litenvr::plugin::processor::{Image, Output, Payload, Sample};
use serde::{Deserialize, Serialize};
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

pub const MAX_WASM: usize = 8 << 20;
pub const WIDTH: u32 = 320;
pub const HEIGHT: u32 = 180;
pub const SAMPLES: usize = 320;
pub const MAX_REPLY: usize = 32 << 10;
const FUEL: u64 = 20_000_000;

#[derive(Clone, Copy, Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Input {
    Audio,
    Video,
}

impl Input {
    pub fn size(self) -> usize {
        match self {
            Self::Video => (WIDTH * HEIGHT * 3) as usize,
            Self::Audio => SAMPLES * 4,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Event {
    pub name: String,
    pub value: serde_json::Value,
}

fn events(output: Output) -> Result<Vec<Event>> {
    ensure!(output.processed_audio.is_none(), "暂不支持替换音频");
    ensure!(output.events.len() <= 16, "事件数量超限");
    let mut bytes = 0;
    output
        .events
        .into_iter()
        .map(|event| {
            bytes += event.name.len() + event.value.len();
            ensure!(
                bytes <= 8192 && !event.name.trim().is_empty(),
                "事件为空或过大"
            );
            Ok(Event {
                name: event.name,
                value: serde_json::from_str(&event.value)?,
            })
        })
        .collect()
}

pub struct Processor {
    bindings: Plugin,
    ai: Option<ai::PluginAi>,
    store: Store<StoreLimits>,
}

impl Processor {
    pub fn new(bytes: &[u8], settings: &str) -> Result<Self> {
        ensure!(bytes.len() <= MAX_WASM, "插件超过 8 MiB");
        let mut config = Config::new();
        config
            .consume_fuel(true)
            .memory_reservation(32 << 20)
            .memory_guard_size(64 << 10);
        let engine = Engine::new(&config)?;
        let component = Component::new(&engine, bytes)?;
        ensure!(
            component.component_type().imports(&engine).next().is_none(),
            "插件不能导入外部接口"
        );
        let limits = StoreLimitsBuilder::new()
            .memory_size(32 << 20)
            .memories(1)
            .instances(16)
            .tables(4)
            .table_elements(16384)
            .build();
        let mut store = Store::new(&engine, limits);
        store.limiter(|s| s);
        store.set_fuel(FUEL)?;
        let instance = Linker::new(&engine).instantiate(&mut store, &component)?;
        let bindings = Plugin::new(&mut store, &instance)?;
        let ai = if instance
            .get_export_index(&mut store, None, "litenvr:plugin/inference@0.1.0")
            .is_some()
        {
            Some(ai::PluginAi::new(&mut store, &instance)?)
        } else {
            None
        };
        bindings
            .litenvr_plugin_processor()
            .call_configure(&mut store, settings)?
            .map_err(anyhow::Error::msg)?;
        Ok(Self {
            store,
            bindings,
            ai,
        })
    }

    pub fn process(
        &mut self,
        kind: Input,
        bytes: Vec<u8>,
        sequence: u64,
        time_ms: u64,
        discontinuity: bool,
    ) -> Result<Vec<Event>> {
        ensure!(bytes.len() == kind.size(), "输入长度不匹配");
        let data = match kind {
            Input::Video => Payload::Video(Image {
                width: WIDTH,
                height: HEIGHT,
                rgb: bytes,
            }),
            Input::Audio => Payload::Audio(
                bytes
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                    .collect(),
            ),
        };
        self.store.set_fuel(FUEL)?;
        let sample = Sample {
            sequence,
            time_ms,
            discontinuity,
            data,
        };
        let output = self
            .bindings
            .litenvr_plugin_processor()
            .call_process(&mut self.store, &sample)?
            .map_err(anyhow::Error::msg)?;
        events(output)
    }

    pub fn take_request(&mut self) -> Result<Option<Request>> {
        use ai::exports::litenvr::plugin::inference::Operation;
        let Some(ai) = &self.ai else { return Ok(None) };
        let request = ai
            .litenvr_plugin_inference()
            .call_take_request(&mut self.store)?;
        Ok(request.map(|r| Request {
            id: r.id,
            action: match r.action {
                Operation::Classify => Action::Classify,
                Operation::Chat(prompt) => Action::Chat(prompt),
            },
        }))
    }

    pub fn complete(&mut self, result: Completion) -> Result<Vec<Event>> {
        let ai = self
            .ai
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("缺少推理回调"))?;
        self.store.set_fuel(FUEL)?;
        let notices = ai
            .litenvr_plugin_inference()
            .call_complete(
                &mut self.store,
                result.id,
                &result.status,
                &result.body.to_string(),
            )?
            .map_err(anyhow::Error::msg)?;
        events(Output {
            events: notices
                .into_iter()
                .map(|n| exports::litenvr::plugin::processor::Event {
                    name: n.name,
                    value: n.value,
                })
                .collect(),
            processed_audio: None,
        })
    }

    pub fn flush(&mut self) -> Result<Vec<Event>> {
        self.store.set_fuel(FUEL)?;
        events(
            self.bindings
                .litenvr_plugin_processor()
                .call_flush(&mut self.store)?
                .map_err(anyhow::Error::msg)?,
        )
    }
}

#[cfg(test)]
#[path = "plugin_test.rs"]
mod plugin_test;
