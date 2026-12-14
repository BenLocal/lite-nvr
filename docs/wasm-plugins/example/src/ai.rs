//! Request a classification for video or a short text generation for audio.
use super::exports::litenvr::plugin::{
    inference::{Guest, Notice, Operation, Request},
    processor::Payload,
};
use super::{Output, Sample, SignalLevel};
use std::cell::{Cell, RefCell};

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(0) };
    static REQUEST: RefCell<Option<Request>> = const { RefCell::new(None) };
}

pub fn submit(sample: Sample) -> Result<Output, String> {
    if sample.time_ms >= NEXT.get() {
        let (action, delay) = match sample.data {
            Payload::Video(_) => (Operation::Classify, 2000),
            Payload::Audio(_) => (Operation::Chat("用一句话介绍你自己。".into()), 60000),
            _ => return Err("expected video or audio".into()),
        };
        REQUEST.set(Some(Request {
            id: sample.sequence,
            action,
        }));
        NEXT.set(sample.time_ms + delay);
    }
    Ok(Output {
        events: vec![],
        processed_audio: None,
    })
}

impl Guest for SignalLevel {
    fn take_request() -> Option<Request> {
        REQUEST.take()
    }

    fn complete(id: u64, status: String, body: String) -> Result<Vec<Notice>, String> {
        Ok(vec![Notice {
            name: format!("ai.{status}.{id}"),
            value: body,
        }])
    }
}
