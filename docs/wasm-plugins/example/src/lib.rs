#[cfg(feature = "inference")]
wit_bindgen::generate!({ path: "../wit", world: "plugin-ai" });
#[cfg(not(feature = "inference"))]
wit_bindgen::generate!({ path: "../wit", world: "plugin" });

#[cfg(not(feature = "inference"))]
use exports::litenvr::plugin::processor::{Event, Payload};
use exports::litenvr::plugin::processor::{Guest, Output, Sample};

struct SignalLevel;

impl Guest for SignalLevel {
    fn configure(settings: String) -> Result<(), String> {
        if settings.trim() != "{}" {
            return Err("expected empty settings".into());
        }
        Ok(())
    }

    fn process(input: Sample) -> Result<Output, String> {
        #[cfg(feature = "inference")]
        return ai::submit(input);
        #[cfg(not(feature = "inference"))]
        Self::measure(input)
    }

    fn flush() -> Result<Output, String> {
        Ok(Output {
            events: Vec::new(),
            processed_audio: None,
        })
    }
}

#[cfg(not(feature = "inference"))]
impl SignalLevel {
    fn measure(input: Sample) -> Result<Output, String> {
        let (name, value) = match input.data {
            Payload::Audio(samples) if !samples.is_empty() => {
                let power = samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32;
                ("audio.rms", power.sqrt())
            }
            Payload::Video(image) if !image.rgb.is_empty() => {
                let sum = image.rgb.iter().map(|&v| u64::from(v)).sum::<u64>();
                ("video.mean", sum as f32 / image.rgb.len() as f32)
            }
            _ => return Err("expected audio or video".into()),
        };
        Ok(Output {
            events: vec![Event {
                name: name.into(),
                value: value.to_string(),
            }],
            processed_audio: None,
        })
    }
}

#[cfg(feature = "inference")]
mod ai;

export!(SignalLevel);
