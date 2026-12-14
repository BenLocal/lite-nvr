use super::*;
use exports::litenvr::plugin::processor::Event as GuestEvent;

fn output(count: usize, value: &str) -> Output {
    Output {
        events: (0..count)
            .map(|_| GuestEvent {
                name: "sample".into(),
                value: value.into(),
            })
            .collect(),
        processed_audio: None,
    }
}

#[test]
fn reject_invalid_guest_results() {
    assert!(events(output(17, "1")).is_err());
    assert!(events(output(1, "invalid")).is_err());
    assert!(events(output(1, &format!("{:?}", "a".repeat(8192)))).is_err());
    let mut audio = output(0, "");
    audio.processed_audio = Some(vec![0.0; SAMPLES]);
    assert!(events(audio).is_err());
    assert_eq!(events(output(1, "0.5")).unwrap()[0].value, 0.5);
}

#[test]
fn reject_core_module_and_invalid_bytes() {
    for bytes in [b"\0asm\x01\0\0\0".as_slice(), b"invalid"] {
        assert!(Processor::new(bytes, "{}").is_err());
    }
}
