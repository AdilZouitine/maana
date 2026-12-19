use super::*;
use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::mpsc;
use std::time::Duration;

pub(crate) fn watch(policy: &Policy, tick: impl FnMut() -> Result<bool>) -> Result<()> {
    let seconds = std::env::var("MAANA_SCAN_SECONDS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(900)
        .clamp(2, 900);
    follow(
        policy,
        tick,
        Duration::from_secs(seconds),
        Duration::from_secs(2),
    )
}

pub(super) fn follow(
    policy: &Policy,
    mut tick: impl FnMut() -> Result<bool>,
    poll: Duration,
    debounce: Duration,
) -> Result<()> {
    ensure!(enabled(policy), "sharing is not enabled");
    let (tx, rx) = mpsc::sync_channel(1);
    let events = tx.clone();
    let mut watcher = RecommendedWatcher::new(
        move |event: notify::Result<notify::Event>| {
            if !matches!(
                event,
                Ok(notify::Event {
                    kind: EventKind::Access(_),
                    ..
                })
            ) {
                let _ = events.try_send(());
            }
        },
        Config::default().with_follow_symlinks(false),
    )
    .ok();
    // Missed registrations or notifications are recovered by periodic scans.
    if let Some(w) = &mut watcher {
        for path in policy.roots.values() {
            if path.canonicalize().is_ok_and(|p| &p == path) && path.is_dir() {
                let _ = w.watch(path, RecursiveMode::Recursive);
            }
        }
    }
    loop {
        match tick() {
            Ok(false) => return Ok(()),
            Ok(true) => {}
            Err(_) => eprintln!("Maana sync failed. Run maana doctor."),
        }
        if rx.recv_timeout(poll).is_ok() {
            std::thread::sleep(debounce);
            let _ = rx.try_recv();
        }
    }
}
