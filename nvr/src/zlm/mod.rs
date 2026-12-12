pub mod cmd;
pub mod media_cache;
pub mod server;

#[cfg(test)]
pub(crate) fn init_for_test() {
    static ZLM_INIT: std::sync::Once = std::sync::Once::new();
    ZLM_INIT.call_once(|| {
        rszlm::init::EnvInitBuilder::default()
            .log_level(0)
            .log_mask(0)
            .thread_num(2)
            .build();
    });
}
