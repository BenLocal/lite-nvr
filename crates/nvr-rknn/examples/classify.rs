//! Exercise the worker with two synthetic images and a local NVR_RKNN_MODEL.
fn main() -> anyhow::Result<()> {
    nvr_rknn::run_worker_if_requested();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut classifier = nvr_rknn::Classifier::start().await?;
            let (w, h) = classifier.dimensions();
            for value in [0, 255] {
                let rgb = vec![value; (w * h * 3) as usize];
                println!("{w}x{h} {value}: {:?}", classifier.predict(&rgb).await?);
            }
            Ok(())
        })
}
