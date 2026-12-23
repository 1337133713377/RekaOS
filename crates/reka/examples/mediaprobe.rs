//! Temporary: what Windows says about media sessions.
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;
    let old = Manager::RequestAsync()?.join()?;
    for i in 0..6 {
        for (name, manager) in [("old", old.clone()), ("new", Manager::RequestAsync()?.join()?)] {
            let current = manager.GetCurrentSession().map(|s| s.SourceAppUserModelId());
            println!("{i} {name} current: {current:?}");
            for s in manager.GetSessions()? {
                let status = s.GetPlaybackInfo().and_then(|p| p.PlaybackStatus());
                let title = s.TryGetMediaPropertiesAsync().and_then(|p| p.join()?.Title());
                println!("    {:?} {status:?} {title:?}", s.SourceAppUserModelId());
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    Ok(())
}
